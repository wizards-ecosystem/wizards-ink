use std::cell::RefCell;
use std::rc::Rc;

use crate::coverage::{Outcome, Phase};
use wizexec::execution::{CallAdmission, CallOwnership};
use wizexec::interp::builtins::{Host, RetainMask, WaitKind, scheduling, wait_kind};
use wizexec::interp::value::{
    BLOCK_ENUM, BLOCK_STRUCT, Block, Capture, ClosureValue, Heap, Value, cleanup_plan,
    cleanup_values,
};
use wizexec::interp::{Panic, StackEntry};
use wizir::builtin::Builtin;
use wizir::code::{
    BodyId, Callee, CaptureSrc, Mode as OperandMode, Operand, Place, Reg, Root, Writeback,
};
use wizir::ids::BuiltinId;

use super::unwind::{Cleanup, CleanupAfter, Unwind};
use super::{DeliveryTarget, Invocation, Ret, Site, Slot, Trap, Vm};

impl Vm<'_> {
    pub(super) fn finish_delivery(
        &mut self,
        target: DeliveryTarget,
        owned: Vec<Value>,
        mut value: Option<Value>,
        mut primary: Option<Box<Panic>>,
        ownership: CallOwnership,
    ) -> Trap<Option<Value>> {
        let mut leaves = cleanup_values(owned, &self.program.world);
        if primary.is_some()
            && let Some(pending) = value.take()
        {
            leaves.extend(cleanup_plan(pending, &self.program.world, &[]));
        }
        if leaves.is_empty() {
            if let Some(panic) = primary {
                ownership.retire(&mut self.task_mut(self.current).depth);
                return Err(panic);
            }
            self.set_reg(
                target.base,
                target.dst,
                value.expect("a successful builtin has a value"),
            );
            ownership.retire(&mut self.task_mut(self.current).depth);
            return Ok(None);
        }
        if primary.is_some() {
            let outer = self.unwind.as_ref().map(Unwind::shield);
            self.cancel_left_children(outer, self.frames.len());
        }
        let shield_depth = self.task(self.current).open.len();
        let observations = self.cleanup_observations(
            self.frames[target.frame].observed_anchor,
            crate::coverage::CleanupMode::Delivery,
            &leaves,
        );
        self.frames[target.frame].cleanup = Some(Cleanup {
            pc: self.frames[target.frame].pc,
            leaves,
            observations,
            pending_call: None,
            pending_signal: None,
            shield_depth,
            site: target.site,
            arg: target.dst,
            after: CleanupAfter::Delivery {
                dst: target.dst,
                value,
                ownership,
            },
        });
        self.frames[target.frame].deferred = primary.take();
        self.drive_frame_cleanup(target.frame)
    }

    pub(super) fn call(
        &mut self,
        frame: usize,
        base: usize,
        call: Invocation,
        site: Site,
        admission: CallAdmission,
    ) -> Trap<Option<Value>> {
        let Site { module, span } = site;
        let Invocation {
            dst,
            callee,
            start,
            count,
            writebacks,
        } = call;
        match self.program.resolve_callee(callee) {
            Callee::Fn(id) => {
                let body = self.program.fns[id.0 as usize];
                let name = self.fn_name(id);
                let args = self.collect_slots(base, start, count);
                Rc::make_mut(&mut self.stack).push(StackEntry { name, module, span });
                self.push_frame_slots(
                    body,
                    args,
                    Vec::new(),
                    Ret {
                        dst,
                        caller_base: base,
                        writebacks,
                        named: true,
                        cache_const: None,
                    },
                    site,
                    admission,
                )?;
                Ok(None)
            }
            Callee::Builtin(id) => {
                let kind = self.program.world.builtins[id.0 as usize].row.kind;
                let retain = self.retained_call_args(frame, callee, start, count, writebacks);
                let mut args = self.collect(base, start, count, scheduling(kind));
                let target = DeliveryTarget {
                    frame,
                    base,
                    dst,
                    site,
                };
                if let Some(wait) = wait_kind(kind) {
                    return self.host_call(wait, &mut args, retain.as_slice(), target, call);
                }
                if let Some(outcome) = self.concurrency(kind, &args, site) {
                    return self.finish_concurrency(outcome, args, target, start, count);
                }
                let called = self.run_builtin(kind, args, retain.as_slice(), site);
                self.finish_builtin(frame, base, dst, writebacks, site, called)
            }
            Callee::Struct(id) => self.construct(
                DeliveryTarget {
                    frame,
                    base,
                    dst,
                    site,
                },
                call,
                (BLOCK_STRUCT, id.0, 0),
                Value::Struct,
            ),
            Callee::Variant(id, variant) => self.construct(
                DeliveryTarget {
                    frame,
                    base,
                    dst,
                    site,
                },
                call,
                (BLOCK_ENUM, id.0, variant),
                Value::Enum,
            ),
            Callee::Dictionary(_) => unreachable!("dictionary calls resolve before dispatch"),
            Callee::Value(reg) => self.call_value(frame, base, call, reg, site),
            Callee::Bound(dictionary, index) => {
                let declaration = self.bound_arm(base, call, dictionary, index, site)?;
                let count = self.program.dictionary_calls[declaration as usize]
                    .params
                    .len() as u32;
                let call = Invocation {
                    callee: Callee::Dictionary(declaration),
                    count,
                    ..call
                };
                self.call(frame, base, call, site, admission)
            }
        }
    }

    /// The call a dictionary's conformance makes of a bound requirement, with the conformance's
    /// own dictionaries copied after the arguments as that call's further parameters. The verifier
    /// proves neither the dictionary's shape nor its conformance, so either failing traps.
    fn bound_arm(
        &mut self,
        base: usize,
        call: Invocation,
        dictionary: Reg,
        index: u32,
        site: Site,
    ) -> Trap<u32> {
        let held;
        let value = match self.resolved_slot(base + dictionary as usize) {
            Slot::Direct(value) => value,
            other => {
                held = self.slot_value(other);
                &held
            }
        };
        let (declaration, bounds) = value
            .bound_arm(self.program, index, call.count)
            .map_err(|message| self.raise_boxed(site.module, site.span, message.into()))?;
        for (offset, bound) in (call.count..).zip(bounds) {
            self.set_reg(base, call.start + offset, bound);
        }
        Ok(declaration)
    }

    fn call_value(
        &mut self,
        frame: usize,
        base: usize,
        call: Invocation,
        reg: Reg,
        site: Site,
    ) -> Trap<Option<Value>> {
        let Invocation {
            dst,
            callee,
            start,
            count,
            writebacks,
        } = call;
        let value = self.read_reg(base, reg);
        let constructor = match value {
            Value::StructCtor(id) => Some(Callee::Struct(id)),
            Value::VariantCtor(id, variant) => Some(Callee::Variant(id, variant)),
            _ => None,
        };
        if let Some(callee) = constructor {
            return self.call(
                frame,
                base,
                Invocation { callee, ..call },
                site,
                CallAdmission::Guest,
            );
        }
        // A scheduling builtin behind a value parks and re-runs this
        // instruction, so its argument window must survive the retry.
        let restartable = matches!(&value, Value::Builtin(id)
            if scheduling(wizir::language::function(*id).kind));
        let retain = if matches!(&value, Value::Builtin(_)) {
            self.retained_call_args(frame, callee, start, count, writebacks)
        } else {
            RetainMask::default()
        };
        let mut args = self.collect(base, start, count, restartable);
        if let Value::Builtin(id) = &value
            && let Some(wait) = wait_kind(wizir::language::function(*id).kind)
        {
            let target = DeliveryTarget {
                frame,
                base,
                dst,
                site,
            };
            return self.host_call(wait, &mut args, retain.as_slice(), target, call);
        }
        if let Some(result) = self.enter_value(
            value,
            args,
            &retain,
            Ret {
                dst,
                caller_base: base,
                writebacks: 0,
                named: true,
                cache_const: None,
            },
            site,
            CallAdmission::Guest,
        )? {
            if restartable {
                self.clear_argument_window(base, start, count);
            }
            self.set_reg(base, dst, result);
        }
        Ok(None)
    }

    pub(super) fn finish_frame_slot(&mut self, value: Slot) -> Trap<Value> {
        let frame = self.frames.last().expect("returning frame");
        let call = frame.observed_call;
        let signal = frame.observed_anchor;
        let cleanup = frame.cleanup_observation;
        let result = self.finish_frame_slot_inner(value);
        let deferred = if let Ok((_, Some(owner))) = &result {
            let delivery = self.frames[*owner]
                .cleanup
                .as_mut()
                .expect("delivery retains its actual owner");
            delivery.pending_call = call;
            delivery.pending_signal = signal;
            true
        } else {
            false
        };
        if let Some(collector) = &mut self.coverage {
            if result.is_ok()
                && !deferred
                && let Some(anchor) = signal
            {
                collector.observe(
                    anchor,
                    wizir::code::FailureSiteKind::TryPropagation,
                    Phase::Signal,
                    Outcome::Failed,
                );
            }
            if let Some(anchor) = call.filter(|_| !deferred) {
                collector.observe_panic(
                    anchor,
                    Phase::Boundary,
                    result.as_ref().err().map(|failure| &failure.cause),
                );
            }
            if let Some(id) = cleanup {
                match &result {
                    Ok(_) => collector.cleanup_completed(id),
                    Err(failure) => collector.cleanup_failed(id, failure.message.clone()),
                }
            }
        }
        result.map(|(value, _)| value)
    }

    fn construct(
        &mut self,
        target: DeliveryTarget,
        call: Invocation,
        shape: (u8, u32, u32),
        wrap: fn(Block) -> Value,
    ) -> Trap<Option<Value>> {
        match self.collect_block(target.base, call.start, call.count, shape, target.site) {
            Ok(block) => {
                self.set_reg(target.base, target.dst, wrap(block));
                Ok(None)
            }
            Err(failure) => {
                let owned = self.collect(target.base, call.start, call.count, false);
                self.finish_delivery(target, owned, None, Some(failure), CallOwnership::Synthetic)
            }
        }
    }

    pub(super) fn collect_block(
        &mut self,
        base: usize,
        start: Reg,
        count: u32,
        (kind, id, variant): (u8, u32, u32),
        site: Site,
    ) -> Trap<Block> {
        let memory = self.memory.clone();
        Block::try_new(
            &memory,
            self.current_key(),
            kind,
            id,
            variant,
            (0..count).map(|offset| self.take_reg(base, start + offset)),
        )
        .map_err(|refusal| self.allocation_failure(refusal, site))
    }

    pub(super) fn materialize_closure(
        &mut self,
        frame: usize,
        body: BodyId,
        captures: u32,
        allocation_site: Site,
    ) -> Trap<Value> {
        let info = self.program.body(body);
        let (module, site, instance) = info.site.expect("a closure body knows its site");
        let program = self.program;
        let sources = &program.captures[captures as usize];
        let memory = self.memory.clone();
        let task = self.current_key();
        let closure = Heap::<ClosureValue>::reserve(
            &memory,
            task,
            sources.len().saturating_mul(std::mem::size_of::<Capture>()),
        )
        .map_err(|refusal| self.allocation_failure(refusal, allocation_site))?;
        let boxed = sources
            .iter()
            .filter(|source| matches!(source, CaptureSrc::Boxed(_)))
            .count();
        let mut cell_reservations = Heap::<RefCell<Value>>::reserve_nodes(&memory, task, boxed)
            .map_err(|refusal| self.allocation_failure(refusal, allocation_site))?;
        let base = self.frames[frame].base;
        let mut captured = Vec::with_capacity(sources.len());
        for source in sources {
            captured.push(match source {
                CaptureSrc::Shared(Root::Local(slot)) => match &self.regs[base + *slot as usize] {
                    Slot::Cell(cell) => Capture::Cell(cell.clone()),
                    _ => unreachable!("shared capture slots live in cells"),
                },
                CaptureSrc::Boxed(Root::Local(slot)) => {
                    let cell = cell_reservations
                        .take()
                        .expect("a boxed capture reserves a cell");
                    Capture::Cell(cell.fill(RefCell::new(self.read_reg(base, *slot))))
                }
                CaptureSrc::Snapshot(Operand {
                    place:
                        Place {
                            root: Root::Local(slot),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                }) => Capture::Snapshot(self.read_reg(base, *slot)),
                CaptureSrc::Snapshot(Operand {
                    place:
                        Place {
                            root: Root::Local(slot),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                }) => Capture::Snapshot(self.take_reg(base, *slot)),
                CaptureSrc::Shared(Root::Capture(index)) => {
                    match &self.frames[frame].captures[*index as usize] {
                        Capture::Cell(cell) => Capture::Cell(cell.clone()),
                        Capture::Snapshot(_) => unreachable!("shared sources live in cells"),
                    }
                }
                CaptureSrc::Boxed(Root::Capture(index)) => {
                    let cell = cell_reservations
                        .take()
                        .expect("a boxed capture reserves a cell");
                    Capture::Cell(cell.fill(RefCell::new(
                        self.frames[frame].captures[*index as usize].read(),
                    )))
                }
                CaptureSrc::Snapshot(Operand {
                    place:
                        Place {
                            root: Root::Capture(index),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                }) => Capture::Snapshot(self.frames[frame].captures[*index as usize].read()),
                CaptureSrc::Snapshot(Operand {
                    place:
                        Place {
                            root: Root::Capture(index),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                }) => Capture::Snapshot(self.frames[frame].captures[*index as usize].take()),
                CaptureSrc::Snapshot(_) => unreachable!("verified snapshot operand"),
            });
        }
        Ok(Value::Closure(closure.fill(ClosureValue {
            module,
            site,
            instance,
            captures: captured,
        })))
    }

    fn collect_slots(&mut self, base: usize, start: Reg, count: u32) -> Vec<Slot> {
        let mut args = std::mem::take(&mut self.spare_args);
        args.extend((0..count).map(|offset| self.move_reg(base, start + offset)));
        args
    }

    pub(super) fn run_builtin(
        &mut self,
        kind: Builtin,
        mut args: Vec<Value>,
        retain: &[bool],
        site: Site,
    ) -> wizexec::interp::builtins::Outcome {
        #[cfg(not(target_family = "wasm"))]
        if matches!(
            kind,
            Builtin::ComponentInstantiate | Builtin::ComponentCall | Builtin::ComponentClose
        ) {
            return self.component(kind, &args, site);
        }
        #[cfg(not(target_family = "wasm"))]
        if matches!(kind, Builtin::NativeCall | Builtin::NativeTwin) {
            return self.native(kind, &args, site);
        }
        let host: &mut dyn Host = self;
        host.builtin(kind, &mut args, retain, site.module, site.span)
    }

    /// Runs a built-in resource's release outside any frame: it neither parks nor starts a call.
    pub(super) fn run_release(&mut self, id: BuiltinId, value: Value, site: Site) -> Trap<()> {
        let kind = self.program.world.builtins[id.0 as usize].row.kind;
        match self.run_builtin(kind, vec![value], &[], site) {
            Ok(_) => Ok(()),
            Err(failure) => Err(failure.panic),
        }
    }

    fn retained_call_args(
        &self,
        frame: usize,
        callee: Callee,
        start: Reg,
        count: u32,
        writebacks: u32,
    ) -> RetainMask {
        let owner = &self.frames[frame];
        let pc = owner
            .pc
            .checked_sub(1)
            .expect("a call instruction is active");
        let writebacks = &self.program.writebacks[writebacks as usize];
        let linear = self.linear[owner.body.0 as usize].before(pc);
        let mut retain = RetainMask::default();
        for offset in 0..count {
            let kept = linear.contains(&(start + offset))
                && !self.program.reads_param(callee, offset as usize)
                || writebacks.iter().any(|entry| entry.param == offset);
            retain.push(kept);
        }
        retain
    }

    /// Empties the argument window into the call, which keeps an argument uniquely held and `inout`
    /// free. A scheduling op parks by rewinding onto its own instruction, so its window survives to
    /// be read again.
    fn collect(&mut self, base: usize, start: Reg, count: u32, restartable: bool) -> Vec<Value> {
        (0..count)
            .map(|offset| {
                if restartable {
                    self.read_reg(base, start + offset)
                } else {
                    self.take_reg(base, start + offset)
                }
            })
            .collect()
    }

    fn host_call(
        &mut self,
        wait: WaitKind,
        args: &mut Vec<Value>,
        retain: &[bool],
        target: DeliveryTarget,
        call: Invocation,
    ) -> Trap<Option<Value>> {
        let DeliveryTarget {
            frame,
            base,
            dst,
            site,
        } = target;
        let Invocation {
            start,
            count,
            writebacks,
            ..
        } = call;
        let outcome = match self.passes_checkpoint(site) {
            Err(panic) => {
                self.drop_host_wait();
                Err(panic)
            }
            Ok(false) => Ok(None),
            Ok(true) => {
                if let Some(completion) = self.take_completion() {
                    let host: &mut dyn Host = self;
                    Ok(Some(host.end_wait(
                        wait,
                        std::mem::take(args),
                        retain,
                        completion.result,
                        site.module,
                        site.span,
                    )))
                } else {
                    self.host_wait(wait, args, retain, site)
                }
            }
        };
        match outcome {
            Ok(None) => Ok(None),
            Ok(Some(outcome)) => {
                self.clear_argument_window(base, start, count);
                self.finish_builtin(frame, base, dst, writebacks, site, outcome)
            }
            Err(panic) => {
                self.clear_argument_window(base, start, count);
                self.fail_handoff(target, std::mem::take(args), panic)
            }
        }
    }

    fn finish_concurrency(
        &mut self,
        outcome: Trap<Option<Value>>,
        args: Vec<Value>,
        target: DeliveryTarget,
        start: Reg,
        count: u32,
    ) -> Trap<Option<Value>> {
        if !matches!(outcome, Ok(None)) {
            self.clear_argument_window(target.base, start, count);
        }
        match outcome {
            Ok(Some(value)) => {
                self.set_reg(target.base, target.dst, value);
                Ok(None)
            }
            Ok(None) => Ok(None),
            Err(panic) => self.fail_handoff(target, args, panic),
        }
    }

    fn finish_builtin(
        &mut self,
        frame: usize,
        base: usize,
        dst: Reg,
        writebacks: u32,
        site: Site,
        outcome: wizexec::interp::builtins::Outcome,
    ) -> Trap<Option<Value>> {
        let program = self.program;
        let entries = &program.writebacks[writebacks as usize];
        let (value, mut owned, primary) = match outcome {
            Ok(mut success) => {
                let mut primary = success
                    .value
                    .admit_host(&self.memory, self.current_key())
                    .err()
                    .map(|limit| self.allocation_failure(limit, site));
                if let Some(new_first) = success.writeback {
                    let entry = entries
                        .first()
                        .copied()
                        .expect("an inout builtin has a place");
                    if primary.is_some() {
                        success.owned.push(wizexec::interp::builtins::OwnedValue {
                            param: entry.param as usize,
                            value: new_first,
                        });
                    } else if let Err(failure) = self.write_place(
                        frame,
                        entry.source.place.root,
                        entry.source.place.path,
                        new_first,
                        base,
                        site,
                    ) {
                        self.frames[frame].plan = entry.return_plan;
                        primary = Some(failure.panic);
                        success.owned.push(wizexec::interp::builtins::OwnedValue {
                            param: entry.param as usize,
                            value: failure.value,
                        });
                    }
                }
                (Some(success.value), success.owned, primary)
            }
            Err(failure) => (None, failure.owned, Some(failure.panic)),
        };
        owned.sort_by_key(|owned| owned.param);
        self.finish_delivery(
            DeliveryTarget {
                frame,
                base,
                dst,
                site,
            },
            owned.into_iter().map(|owned| owned.value).collect(),
            value,
            primary,
            CallOwnership::Synthetic,
        )
    }

    /// `Some(value)` means the call finished immediately; `None` that a frame was pushed.
    pub(super) fn enter_value(
        &mut self,
        value: Value,
        args: Vec<Value>,
        retain: &RetainMask,
        ret: Ret,
        site: Site,
        admission: CallAdmission,
    ) -> Trap<Option<Value>> {
        let Site { module, span } = site;
        let (dst, base) = (ret.dst, ret.caller_base);
        match value {
            Value::Fn(value) => {
                let id = self
                    .program
                    .world
                    .fn_id(value.module, value.site, value.instance);
                let body = self.program.fns[id.0 as usize];
                let name = self.fn_name(id);
                Rc::make_mut(&mut self.stack).push(StackEntry { name, module, span });
                self.push_frame(body, args, Vec::new(), ret, site, admission)?;
                Ok(None)
            }
            Value::Closure(closure) => {
                let body =
                    self.program
                        .closure_target(closure.module, closure.site, closure.instance);
                Rc::make_mut(&mut self.stack).push(StackEntry {
                    name: std::sync::Arc::clone(&self.closure_name),
                    module,
                    span,
                });
                self.push_frame(body, args, closure.captures.clone(), ret, site, admission)?;
                Ok(None)
            }
            Value::Builtin(id) => {
                let kind = wizir::language::function(id).kind;
                if base == usize::MAX {
                    return self.foreign_builtin(kind, args, retain, site).map(Some);
                }
                if let Some(outcome) = self.concurrency(kind, &args, site) {
                    let Err(panic) = outcome else {
                        return outcome;
                    };
                    let frame = self.frames.len() - 1;
                    let target = DeliveryTarget {
                        frame,
                        base,
                        dst,
                        site,
                    };
                    return self.fail_handoff(target, args, panic);
                }
                let called = self.run_builtin(kind, args, retain.as_slice(), site);
                self.finish_builtin(self.frames.len() - 1, base, dst, 0, site, called)
            }
            Value::StructCtor(id) => self
                .foreign_construct(args, (BLOCK_STRUCT, id.0, 0), Value::Struct, site)
                .map(Some),
            Value::VariantCtor(id, variant) => self
                .foreign_construct(args, (BLOCK_ENUM, id.0, variant), Value::Enum, site)
                .map(Some),
            other => unreachable!("calling {other:?} survived checking"),
        }
    }

    fn clear_argument_window(&mut self, base: usize, start: Reg, count: u32) {
        for offset in 0..count {
            let at = base + (start + offset) as usize;
            if !matches!(self.regs[at], Slot::Cell(_)) {
                self.regs[at] = Slot::Uninit;
            }
        }
    }

    fn finish_frame_slot_inner(&mut self, value: Slot) -> Trap<(Value, Option<usize>)> {
        let frame = self.frames.last().expect("a frame");
        let (base, dst, caller_base, writebacks, cache_const) = (
            frame.base,
            frame.dst,
            frame.caller_base,
            frame.writebacks,
            frame.cache_const,
        );
        let program = self.program;
        let finals: Vec<(Writeback, Value)> = program.writebacks[writebacks as usize]
            .iter()
            .map(|writeback| (*writeback, self.take_cleanup_reg(base, writeback.param)))
            .collect();
        let retired = self.pop_frame();
        if let Some(id) = cache_const {
            let cached = self.slot_value(&value);
            self.consts.remember_value(id, cached);
        }
        if caller_base == usize::MAX {
            let value = self.materialize(value);
            retired
                .ownership
                .retire(&mut self.task_mut(self.current).depth);
            return Ok((value, None));
        }
        let mut finals = finals.into_iter();
        while let Some((writeback, final_value)) = finals.next() {
            let frame = self.frames.len() - 1;
            let caller_frame = self.frames.last().expect("caller");
            let caller = caller_frame.base;
            let module = self.program.body(caller_frame.body).module;
            let at = writeback.span;
            // The callee can shorten the list an inout argument pointed into, so this can trap.
            if let Err(failure) = self.write_place(
                frame,
                writeback.source.place.root,
                writeback.source.place.path,
                final_value,
                caller,
                Site { module, span: at },
            ) {
                self.frames[frame].plan = writeback.return_plan;
                let mut owned = vec![failure.value];
                owned.extend(finals.map(|(_, value)| value));
                let pending = self.materialize(value);
                let cleanup = self.finish_delivery(
                    DeliveryTarget {
                        frame,
                        base: caller,
                        dst,
                        site: Site { module, span: at },
                    },
                    owned,
                    Some(pending),
                    Some(failure.panic),
                    retired.ownership,
                )?;
                debug_assert!(cleanup.is_none(), "a failed delivery has no value");
                return Ok((Value::Unit, Some(frame)));
            }
        }
        self.set_slot(caller_base, dst, value);
        retired
            .ownership
            .retire(&mut self.task_mut(self.current).depth);
        Ok((Value::Unit, None))
    }
}
