use std::collections::BTreeSet;
use std::rc::Rc;

use wizexec::execution::{FailureCause, FailureSite};
use wizexec::interp::heap::{TaskActivation, TaskContext};
use wizexec::interp::value::{Capture, Value, ValueProjection};
use wizexec::interp::{StackEntry, heap};
use wizexec::native::{NativeChunk, NativeObject, NativeSlot, NativeValue};
use wizexec::runtime::RuntimeDriver;
use wizexec::runtime::observations::{CrossingSite, NativeTransition};
use wizir::code::{BodyId, Callee, Op, Reg, resume_plan};

use super::tasks::{PendingNativeTask, PreparedTask, SchedulerTaskHandle, TaskState};
use super::{FUEL, Ret, Site, Slot, Trap, Vm};

impl Vm<'_> {
    pub(super) fn step_native(&mut self, index: usize) -> Trap<Option<Value>> {
        let mut state = self.frames[index]
            .native
            .take()
            .expect("a native continuation");
        let native = self.native.expect("a native program");
        let (chunk, fuel) = if let Some(chunk) = self.frames[index].native_chunk.take() {
            chunk
        } else {
            let key = self.current_key();
            let fuel = self.fuel;
            native
                .run_chunk(&mut state, self, key, fuel)
                .expect("native eligibility and saved state agree")
        };
        self.fuel = fuel;
        self.register_started_tasks(&mut state);
        self.observe_native_transition(&state, &chunk);
        match chunk {
            NativeChunk::Spawn { dst, src } => self.spawn_from_native(index, state, dst, src),
            NativeChunk::Schedule(_)
            | NativeChunk::Retire
            | NativeChunk::Cleanup { .. }
            | NativeChunk::MapLiteral { .. }
            | NativeChunk::CallDelivery { .. } => {
                unreachable!("only standalone code hands scheduling or cleanup to its runtime")
            }
            NativeChunk::Yielded if self.failure_pending() => {
                self.export_state(index, state);
                Ok(None)
            }
            NativeChunk::Yielded => {
                self.keep_native(index, state);
                Ok(None)
            }
            NativeChunk::VmFallback => {
                let active = self.export_state(index, state);
                self.frames[active].native_suppressed_pc = Some(self.frames[active].pc);
                Ok(None)
            }
            NativeChunk::GuardFailed => {
                let active = self.export_state(index, state);
                let frame = &mut self.frames[active];
                frame.native_suppressed_pc = Some(frame.pc);
                if let Some(region) = native.guarded_region(frame.body, frame.pc) {
                    frame.native_refused.push(region);
                }
                Ok(None)
            }
            NativeChunk::Returned(register) => {
                let pc = state.current().1 as usize;
                let frame = &self.frames[index];
                let retires_root =
                    frame.caller_base == usize::MAX && frame.persistent_slots.is_none();
                let writebacks = &self.program.writebacks[frame.writebacks as usize];
                if let Some(value) = state.read(register)
                    && state.owns_nothing()
                    && writebacks.is_empty()
                {
                    let base = frame.base;
                    self.frames[index].native_resident = false;
                    if !retires_root {
                        return Ok(Some(self.finish_frame(value.into_guest())?));
                    }
                    self.set_reg(base, register, value.into_guest());
                } else {
                    let active = self.export_state(index, state);
                    assert_eq!(
                        active, index,
                        "nested native calls retire before the root returns"
                    );
                }
                self.frames[index].pc = pc;
                self.frames[index].native_suppressed_pc = Some(pc);
                Ok(None)
            }
            NativeChunk::Trapped(trap) => {
                self.export_state(index, state);
                let body = self.program.body(trap.body);
                Err(self.raise_boxed(
                    body.module,
                    body.spans[trap.pc as usize],
                    trap.kind.message().to_string(),
                ))
            }
            NativeChunk::Raised(mut panic) => {
                self.export_state(index, state);
                panic.stack.clone_from(self.stack.as_ref());
                Err(panic)
            }
            NativeChunk::ResourceLimit(cause) => self.native_resource_limit(index, state, cause),
        }
    }

    pub(super) fn import_native(&mut self, index: usize) {
        debug_assert!(self.frames[index].native.is_none());
        let (body, base, pc) = {
            let frame = &self.frames[index];
            (frame.body, frame.base, frame.pc)
        };
        let mut state = self
            .native
            .expect("a native region requires a native program")
            .start_region(body)
            .expect("a supported native region has compiled state");
        state.set_pc(pc);
        state.set_captures(std::mem::take(&mut self.frames[index].captures));
        let body_info = self.program.body(body);
        let registers = body_info.registers as usize;
        let field_owners: BTreeSet<_> = self.regs[base..base + registers]
            .iter()
            .filter_map(|slot| match slot {
                Slot::BorrowedPlace { owner, .. } => Some(*owner),
                _ => None,
            })
            .collect();
        let linear = self.linear[body.0 as usize].before(pc).to_vec();
        for reg in 0..registers {
            let at = base + reg;
            if linear.contains(&(reg as Reg)) || field_owners.contains(&at) {
                state.mark_opaque(reg as Reg);
                continue;
            }
            if let Slot::Cell(cell) = &self.regs[at] {
                state.write_object(reg as Reg, NativeObject::Cell(cell.clone()));
                continue;
            }
            if matches!(self.regs[at], Slot::Native(_)) {
                let Slot::Native(value) = std::mem::replace(&mut self.regs[at], Slot::Uninit)
                else {
                    unreachable!("the slot just matched as native")
                };
                state.write_object(reg as Reg, value);
                continue;
            }
            if matches!(&self.regs[at], Slot::Direct(value) if wizexec::native::NativeState::can_own(value))
            {
                let Slot::Direct(value) = std::mem::replace(&mut self.regs[at], Slot::Uninit)
                else {
                    unreachable!("the slot just matched as direct")
                };
                state.write_owned_aggregate(reg as Reg, value);
                continue;
            }
            let value = match &self.regs[at] {
                Slot::Int(value) => Some(NativeValue::Int(*value)),
                Slot::Float(value) => Some(NativeValue::Float(*value)),
                Slot::Bool(value) => Some(NativeValue::Bool(*value)),
                Slot::Unit => Some(NativeValue::Unit),
                Slot::Direct(value) if wizexec::native::NativeValue::of_guest(value).is_some() => {
                    wizexec::native::NativeValue::of_guest(value)
                }
                Slot::Native(_) => unreachable!("native slots were imported first"),
                Slot::BorrowedPlace { .. } => {
                    state.mark_opaque(reg as Reg);
                    continue;
                }
                Slot::Borrowed(_) => continue,
                Slot::Cell(_) => unreachable!("cell slots were imported first"),
                Slot::Direct(_) => {
                    state.mark_opaque(reg as Reg);
                    None
                }
                Slot::Uninit => None,
            };
            if let Some(value) = value {
                state.write(reg as Reg, value);
            }
        }
        for reg in 0..registers {
            let owner = match &self.regs[base + reg] {
                Slot::Borrowed(owner) => *owner,
                _ => continue,
            };
            if matches!(self.resolved_slot(owner), Slot::BorrowedPlace { .. }) {
                state.mark_opaque(reg as Reg);
                continue;
            }
            let value = if (base..base + registers).contains(&owner) {
                let owner_reg = (owner - base) as Reg;
                if state.write_borrowed(reg as Reg, owner_reg) {
                    None
                } else if matches!(self.regs[owner], Slot::Uninit)
                    && state.read(owner_reg).is_none()
                {
                    // A loan register outlives its call; once the owner has moved it is dead.
                    continue;
                } else {
                    state.read(owner_reg).or_else(|| {
                        wizexec::native::NativeValue::of_guest(&self.read_absolute(owner))
                    })
                }
            } else {
                wizexec::native::NativeValue::of_guest(&self.read_absolute(owner))
            };
            match value {
                Some(value) => state.write(reg as Reg, value),
                None if !state.borrowed(reg as Reg) => state.mark_opaque(reg as Reg),
                None => {}
            }
        }
        let frame = &mut self.frames[index];
        frame.native = Some(Box::new(state));
        frame.native_resident = true;
    }

    /// Hands a resident native continuation to VM frames, so an unwind or failure site sees them
    /// all.
    pub(super) fn export_resident_native(&mut self) {
        if let Some(index) = self.frames.len().checked_sub(1)
            && self.frames[index].native_resident
            && self.frames[index].native.is_some()
        {
            self.export_native(index);
        }
    }

    pub(super) fn export_native(&mut self, index: usize) -> usize {
        assert_eq!(
            index + 1,
            self.frames.len(),
            "the native owner is the active VM frame"
        );
        let state = self.frames[index]
            .native
            .take()
            .expect("a native continuation");
        let continuation = (*state).into_continuation();
        let mut next_base = self.frames[index].base;
        let bases: Vec<_> = continuation
            .frames
            .iter()
            .map(|frame| {
                let base = next_base;
                next_base += self.program.body(frame.body).registers as usize;
                base
            })
            .collect();
        for (offset, frame) in continuation.frames.into_iter().enumerate() {
            let at = index + offset;
            if offset == 0 {
                assert_eq!(
                    frame.body, self.frames[index].body,
                    "handoff preserves the root body"
                );
                assert!(
                    frame.ownership.is_none() && frame.caller.is_none(),
                    "the root frame keeps its VM admission and caller"
                );
            } else {
                let caller = frame
                    .caller
                    .expect("a nested continuation retains its caller");
                let parent = &mut self.frames[at - 1];
                assert_eq!(parent.body, caller.body);
                assert_eq!(parent.pc, caller.pc as usize);
                let parent_base = parent.base;
                let caller_info = self.program.body(caller.body);
                let op = caller_info.code[caller.call_pc as usize];
                let (writebacks, cache_const) =
                    match op {
                        Op::Call(
                            dst,
                            callee @ (Callee::Fn(_) | Callee::Dictionary(_)),
                            start,
                            count,
                            writebacks,
                        ) => {
                            assert_eq!(
                                (dst, start, count),
                                (caller.dst, caller.arg_start, caller.arg_count)
                            );
                            assert_eq!(self.program.callee_body(callee), Some(frame.body));
                            (writebacks, None)
                        }
                        Op::Call(dst, Callee::Value(_), start, count, 0) => {
                            assert_eq!(
                                (dst, start, count),
                                (caller.dst, caller.arg_start, caller.arg_count)
                            );
                            (0, None)
                        }
                        Op::Call(dst, Callee::Bound(_, index), start, count, 0) => {
                            assert_eq!((dst, start), (caller.dst, caller.arg_start));
                            assert!(caller.arg_count >= count);
                            assert!(self.program.bound_calls[index as usize].arms.iter().any(
                                |&arm| {
                                    self.program.callee_body(Callee::Dictionary(arm))
                                        == Some(frame.body)
                                        && self.program.dictionary_calls[arm as usize].params.len()
                                            == caller.arg_count as usize
                                }
                            ));
                            (0, None)
                        }
                        Op::CallDefault(dst, body) => {
                            assert_eq!(
                                (dst, 0, 0),
                                (caller.dst, caller.arg_start, caller.arg_count)
                            );
                            assert_eq!(body, frame.body);
                            (0, None)
                        }
                        Op::ConstRef(dst, id) => {
                            assert_eq!(
                                (dst, 0, 0),
                                (caller.dst, caller.arg_start, caller.arg_count)
                            );
                            assert_eq!(self.program.consts[id.0 as usize], frame.body);
                            (0, Some(id))
                        }
                        _ => unreachable!("handoff retains the original call"),
                    };
                parent.plan = self.program.suspended_plan(caller.body, caller.call_pc);
                parent.taken.clear();
                let site = Site {
                    module: caller_info.module,
                    span: caller_info.spans[caller.call_pc as usize],
                };
                let named = matches!(op, Op::Call(..));
                if named {
                    let callee = self.program.body(frame.body);
                    Rc::make_mut(&mut self.stack).push(StackEntry {
                        name: callee.name.as_str().into(),
                        module: site.module,
                        span: site.span,
                    });
                }
                let ret = Ret {
                    dst: caller.dst,
                    caller_base: parent_base,
                    writebacks,
                    named,
                    cache_const,
                };
                self.push_owned_frame(
                    frame.body,
                    Vec::new(),
                    Vec::new(),
                    ret,
                    site,
                    frame
                        .ownership
                        .expect("a nested continuation owns its admission"),
                );
            }
            let base = self.frames[at].base;
            assert_eq!(base, bases[offset]);
            assert_eq!(
                frame.slots.len(),
                self.program.body(frame.body).registers as usize
            );
            self.export_slots(base, frame.slots, offset, &bases);
            self.frames[at].captures = frame.captures;
            self.frames[at].pc = frame.pc as usize;
            self.frames[at].native_resident = false;
            if frame.pc != 0 {
                self.frames[at].entry_params = None;
            } else if offset != 0 {
                let params = self.program.body(frame.body).params.len();
                self.frames[at].entry_params = Some(params);
            }
        }
        self.restore_active_plan(continuation.return_unwind);
        self.frames.len() - 1
    }

    /// A native closure task's first chunk, run before it has a frame; `false` when that finished
    /// the task.
    pub(super) fn start_native_task(&mut self, id: usize, pending: PendingNativeTask) -> bool {
        let cancelling = self.task(id).cancelling;
        // A drop in the first chunk defers to the child's own queue under the turn budget.
        match &self.task(id).heap {
            Some(heap) => heap.activate(),
            None => self.task_mut(id).heap = Some(TaskContext::new(TaskActivation::Active)),
        }
        self.stack = pending.stack;
        self.fuel = FUEL;
        let native = self
            .native
            .expect("a native task requires a native program");
        let mut started = None;
        if !cancelling && native.supports_closure(pending.body, &pending.captures) {
            let mut state = native
                .start_closure(pending.body, &pending.captures)
                .expect("native closure eligibility and capture initialization agree");
            let entry = state.root_pc();
            // The fuel left after the entry, as in the frame `enter_task` pushes.
            let key = self.current_key();
            let fuel = self.fuel.saturating_sub(1);
            let span = self.separations.is_some().then(heap::SeparationSpan::begin);
            let chunk = native
                .run_chunk(&mut state, self, key, fuel)
                .expect("native closure eligibility and execution agree");
            let returned = match chunk {
                (NativeChunk::Returned(register), _) => state.read(register),
                _ => None,
            }
            .filter(|_| state.owns_nothing() && !state.has_started_tasks());
            if span.is_some() {
                self.observe_separations(Some(if returned.is_some() {
                    self.observed_site(pending.site)
                } else {
                    self.native_site(&state)
                }));
            }
            drop(span);
            if let Some(value) = returned {
                self.observe_transition(
                    self.current_key(),
                    wizexec::runtime::observations::Kind::Native {
                        transition: wizexec::runtime::observations::NativeTransition::Returned,
                    },
                    Some(pending.site),
                );
                self.fuel = chunk.1;
                let root = self
                    .task_mut(id)
                    .entry
                    .take()
                    .expect("a child reserves its root before publication");
                root.retire(&mut self.task_mut(id).depth);
                native.keep_closure_state(state);
                self.complete_task(value.into_guest());
                return false;
            }
            started = Some((state, entry, chunk));
        }
        let captures = pending
            .captures
            .into_iter()
            .map(|value| Capture::Snapshot(value.into_guest()))
            .collect();
        self.enter_task(pending.body, captures, pending.site);
        if let Some((mut state, entry, chunk)) = started {
            let frame = self.frames.last_mut().expect("the admitted child root");
            frame.pc = entry as usize;
            state.set_captures(std::mem::take(&mut frame.captures));
            frame.native_chunk = Some(chunk);
            if frame.pc != 0 {
                frame.entry_params = None;
                frame.plan = resume_plan(
                    &self.program.cleanups,
                    self.program.body(frame.body).unwind[frame.pc],
                );
            }
            frame.native = Some(Box::new(state));
            frame.native_resident = true;
        }
        true
    }

    /// Registers the tasks a chunk started, in order, before the VM acts on the chunk.
    fn register_started_tasks(&mut self, state: &mut wizexec::native::NativeState) {
        for task in state.take_started_tasks() {
            let caller = self.program.body(task.caller_body);
            let site = Site {
                module: caller.module,
                span: caller.spans[task.pc as usize],
            };
            let key = self.task_slot();
            let linear = self.result_linear(task.caller_body, task.pc as usize);
            self.register_native_task(
                PreparedTask {
                    key,
                    depth: task.depth,
                    ownership: task.ownership,
                },
                task.body,
                task.captures,
                task.handle,
                linear,
                site,
            );
        }
    }

    fn observe_native_transition(
        &mut self,
        state: &wizexec::native::NativeState,
        chunk: &NativeChunk,
    ) {
        let transition = match chunk {
            NativeChunk::Spawn { .. } => NativeTransition::Spawn,
            NativeChunk::Schedule(_)
            | NativeChunk::Retire
            | NativeChunk::Cleanup { .. }
            | NativeChunk::MapLiteral { .. }
            | NativeChunk::CallDelivery { .. } => {
                unreachable!("only standalone code hands scheduling or cleanup to its runtime")
            }
            NativeChunk::Yielded => NativeTransition::Yielded,
            NativeChunk::VmFallback => NativeTransition::Fallback,
            NativeChunk::GuardFailed => NativeTransition::GuardFailed,
            NativeChunk::Returned(_) => NativeTransition::Returned,
            NativeChunk::Trapped(_) | NativeChunk::Raised(_) => NativeTransition::Trapped,
            NativeChunk::ResourceLimit(_) => NativeTransition::ResourceLimit,
        };
        let site = self.native_site(state);
        self.observe_separations(Some(site));
        let key = self.current_key();
        self.driver
            .observe(wizexec::runtime::observations::Observation {
                task: Some(wizexec::runtime::observations::Task {
                    slot: key.slot,
                    generation: key.generation,
                }),
                site: Some(site),
                kind: wizexec::runtime::observations::Kind::Native { transition },
            });
    }

    fn spawn_from_native(
        &mut self,
        index: usize,
        mut state: Box<wizexec::native::NativeState>,
        dst: Reg,
        src: Reg,
    ) -> Trap<Option<Value>> {
        let Some(spawn) = state.take_spawn(dst, src) else {
            let active = self.export_state(index, state);
            self.frames[active].native_suppressed_pc = Some(self.frames[active].pc);
            return Ok(None);
        };
        let caller = self.program.body(spawn.caller_body);
        let site = Site {
            module: caller.module,
            span: caller.spans[spawn.pc as usize],
        };
        let prepared = match self.prepare_task(spawn.body, site) {
            Ok(prepared) => prepared,
            Err(mut failure) => {
                self.export_state(index, state);
                failure.stack.clone_from(self.stack.as_ref());
                return Err(failure);
            }
        };
        let handle = state.publish_spawn(spawn.dst);
        state.resume_spawn(spawn.pc + 1);
        self.keep_native(index, state);
        let linear = self.result_linear(spawn.caller_body, spawn.pc as usize);
        self.register_native_task(prepared, spawn.body, spawn.captures, handle, linear, site);
        Ok(None)
    }

    fn export_state(&mut self, index: usize, state: Box<wizexec::native::NativeState>) -> usize {
        self.frames[index].native = Some(state);
        self.export_native(index)
    }

    /// Keeps a continuation that will resume natively on its frame across the scheduler's turn.
    fn keep_native(&mut self, index: usize, state: Box<wizexec::native::NativeState>) {
        let frame = &mut self.frames[index];
        frame.pc = state.root_pc() as usize;
        frame.native = Some(state);
        frame.native_resident = true;
    }

    fn finish_frame(&mut self, value: Value) -> Trap<Value> {
        self.finish_frame_slot(Slot::from_value(value))
    }

    fn native_resource_limit(
        &mut self,
        index: usize,
        state: Box<wizexec::native::NativeState>,
        cause: wizexec::execution::ResourceLimit,
    ) -> Trap<Option<Value>> {
        let active = self.export_state(index, state);
        let frame = &self.frames[active];
        let info = self.program.body(frame.body);
        assert!(
            frame.entry_params.is_some(),
            "an unstarted callee owns its parameters"
        );
        let site = match cause.site {
            FailureSite::Source { module, span } => Site { module, span },
            FailureSite::HostEntry => Site {
                module: info.module,
                span: info.span,
            },
        };
        let mut failure = self.raise_boxed(site.module, site.span, cause.to_string());
        failure.unwind_module = info.module;
        failure.unwind_span = info.span;
        failure.cause = FailureCause::ResourceLimit(cause);
        Err(failure)
    }

    fn export_slots(
        &mut self,
        base: usize,
        slots: Vec<NativeSlot>,
        offset: usize,
        bases: &[usize],
    ) {
        for (reg, slot) in slots.into_iter().enumerate() {
            let value = match slot {
                NativeSlot::Opaque => {
                    assert_eq!(offset, 0, "opaque values retain their original VM owner");
                    continue;
                }
                NativeSlot::Uninit => Slot::Uninit,
                NativeSlot::Scalar(NativeValue::Int(value)) => Slot::Int(value),
                NativeSlot::Scalar(NativeValue::Float(value)) => Slot::Float(value),
                NativeSlot::Scalar(NativeValue::Bool(value)) => Slot::Bool(value),
                NativeSlot::Scalar(NativeValue::Unit) => Slot::Unit,
                NativeSlot::Scalar(value) => Slot::Direct(value.into_guest()),
                NativeSlot::Owned(NativeObject::Cell(cell)) => Slot::Cell(cell),
                NativeSlot::Owned(value) => Slot::Native(value),
                NativeSlot::Borrowed { frame, reg } => Slot::Borrowed(bases[frame] + reg as usize),
                NativeSlot::BorrowedPlace { frame, reg, fields } => Slot::BorrowedPlace {
                    owner: bases[frame] + reg as usize,
                    path: fields
                        .into_iter()
                        .map(|field| ValueProjection::Field(field as usize))
                        .collect(),
                },
            };
            self.regs[base + reg] = value;
        }
    }

    fn restore_active_plan(&mut self, return_unwind: Option<u32>) {
        let active = self.frames.last_mut().expect("an exported continuation");
        active.plan = return_unwind.unwrap_or_else(|| {
            self.program
                .body(active.body)
                .unwind
                .get(active.pc)
                .copied()
                .unwrap_or(0)
        });
        active.taken.clear();
    }

    fn native_site(
        &self,
        state: &wizexec::native::NativeState,
    ) -> wizexec::runtime::observations::SourceSite {
        let (body, pc) = state.current();
        let info = self.program.body(body);
        wizexec::runtime::observations::SourceSite {
            module: info.module.0,
            span: info.spans.get(pc as usize).copied().unwrap_or(info.span),
            body: Some(body.0),
            pc: info.spans.get(pc as usize).map(|_| pc),
        }
    }

    fn register_native_task(
        &mut self,
        prepared: PreparedTask,
        body: BodyId,
        captures: Vec<NativeValue>,
        handle: wizexec::native::NativePendingHandle,
        linear: bool,
        site: Site,
    ) {
        for capture in &captures {
            self.observe_crossing(CrossingSite::Spawn, &capture.into_guest(), 0);
        }
        let heap = !self
            .native
            .expect("a native task requires a native program")
            .supports_closure(body, &captures);
        let state = TaskState::ReadyNative(PendingNativeTask {
            body,
            captures,
            site,
            stack: Rc::clone(&self.stack),
        });
        let handle = match handle {
            wizexec::native::NativePendingHandle::Heap(handle) => SchedulerTaskHandle::Heap(handle),
            wizexec::native::NativePendingHandle::Compact(handle) => {
                SchedulerTaskHandle::Compact(handle)
            }
        };
        self.register_task_state(prepared, state, handle, linear, heap);
    }
}
