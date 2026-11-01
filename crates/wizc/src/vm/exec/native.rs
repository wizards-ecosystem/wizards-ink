use std::collections::BTreeSet;
use std::rc::Rc;

use crate::execution::{FailureCause, FailureSite};
use crate::interp::heap::{TaskActivation, TaskContext};
use crate::interp::value::{Capture, Value};
use crate::interp::{StackEntry, heap};
use crate::runtime::RuntimeDriver;
use crate::runtime::observations::CrossingSite;
use crate::vm::code::{BodyId, Callee, Op, Reg, resume_plan};

use super::tasks::{PendingNativeTask, PreparedTask, SchedulerTaskHandle, TaskState};
use super::{FUEL, Ret, Site, Slot, Trap, Vm};

impl Vm<'_> {
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn step_native(&mut self, index: usize) -> Trap<Option<Value>> {
        use crate::native::NativeChunk;

        let mut state = self.frames[index]
            .native
            .take()
            .expect("a native continuation");
        let native = self.native.expect("a native program");
        let (chunk, fuel) = match self.frames[index].native_chunk.take() {
            Some(chunk) => chunk,
            None => {
                let key = self.current_key();
                let fuel = self.fuel;
                native
                    .run_chunk(
                        &mut state,
                        &mut self.task_mut(self.current).depth,
                        key,
                        fuel,
                    )
                    .expect("native eligibility and saved state agree")
            }
        };
        self.fuel = fuel;
        self.register_started_tasks(&mut state);
        self.observe_native_transition(&state, &chunk);
        match chunk {
            NativeChunk::Spawn { dst, src } => self.spawn_from_native(index, state, dst, src),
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
            NativeChunk::Returned(value) => {
                let value = native_value(value);
                let writebacks = self.frames[index].writebacks as usize;
                if state.owns_nothing() && self.program.writebacks[writebacks].is_empty() {
                    self.frames[index].native_resident = false;
                } else {
                    let active = self.export_state(index, state);
                    assert_eq!(
                        active, index,
                        "nested native calls retire before the root returns"
                    );
                }
                let frame = &self.frames[index];
                if frame.caller_base == usize::MAX && frame.persistent_slots.is_none() {
                    // A task's last frame returns through the VM's return, which closes
                    // what it retires.
                    let body = self.program.body(frame.body);
                    if let Some((pc, Op::Return(reg))) = body
                        .code
                        .iter()
                        .enumerate()
                        .rev()
                        .find(|(_, op)| matches!(op, Op::Return(_)))
                    {
                        let base = frame.base;
                        let reg = *reg;
                        self.frames[index].pc = pc;
                        self.frames[index].native_suppressed_pc = Some(pc);
                        self.set_reg(base, reg, value);
                        return Ok(None);
                    }
                }
                Ok(Some(self.finish_frame(value)?))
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
            NativeChunk::ResourceLimit(cause) => self.native_resource_limit(index, state, cause),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn import_native(&mut self, index: usize) {
        use crate::native::NativeValue;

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
        let body_info = self.program.body(body);
        let registers = body_info.registers as usize;
        let field_owners: BTreeSet<_> = self.regs[base..base + registers]
            .iter()
            .filter_map(|slot| match slot {
                Slot::BorrowedPlace { owner, .. } => Some(*owner),
                _ => None,
            })
            .collect();
        let ownership = self.ownership[body.0 as usize].state_before(self.program, body_info, pc);
        for (reg, class) in ownership.iter().enumerate().take(registers) {
            let at = base + reg;
            if *class == crate::vm::code::OwnershipClass::Linear || field_owners.contains(&at) {
                state.mark_opaque(reg as Reg);
                continue;
            }
            if matches!(self.regs[at], Slot::Native(_)) {
                let Slot::Native(value) = std::mem::replace(&mut self.regs[at], Slot::Uninit)
                else {
                    unreachable!("the slot just matched as native")
                };
                state.write_native_object(reg as Reg, value);
                continue;
            }
            if matches!(&self.regs[at], Slot::Direct(value) if crate::native::NativeState::can_own(value))
            {
                let Slot::Direct(value) = std::mem::replace(&mut self.regs[at], Slot::Uninit)
                else {
                    unreachable!("the slot just matched as direct")
                };
                state.write_owned(reg as Reg, value);
                continue;
            }
            let value = match &self.regs[at] {
                Slot::Int(value) => Some(NativeValue::Int(*value)),
                Slot::Float(value) => Some(NativeValue::Float(*value)),
                Slot::Bool(value) => Some(NativeValue::Bool(*value)),
                Slot::Unit => Some(NativeValue::Unit),
                Slot::Direct(value) if crate::native::scalar_ref(value).is_some() => {
                    crate::native::scalar_ref(value)
                }
                Slot::Native(_) => unreachable!("native slots were imported first"),
                Slot::BorrowedPlace { .. } => {
                    state.mark_opaque(reg as Reg);
                    continue;
                }
                Slot::Borrowed(_) => continue,
                Slot::Direct(_) | Slot::Cell(_) => {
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
            let value = if (base..base + registers).contains(&owner) {
                let owner_reg = (owner - base) as Reg;
                if state.write_borrowed(reg as Reg, owner_reg) {
                    None
                } else {
                    state
                        .read(owner_reg)
                        .or_else(|| crate::native::scalar_ref(&self.read_absolute(owner)))
                }
            } else {
                crate::native::scalar_ref(&self.read_absolute(owner))
            };
            match value {
                Some(value) => state.write(reg as Reg, value),
                None if !state.borrowed(reg as Reg) => state.mark_opaque(reg as Reg),
                None => {}
            }
        }
        let frame = &mut self.frames[index];
        frame.native = Some(state);
        frame.native_resident = true;
    }

    /// Hands a resident native continuation to VM frames, so an unwind or failure site sees them
    /// all.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn export_resident_native(&mut self) {
        if let Some(index) = self.frames.len().checked_sub(1)
            && self.frames[index].native_resident
            && self.frames[index].native.is_some()
        {
            self.export_native(index);
        }
    }

    #[cfg(not(target_family = "wasm"))]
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
        let continuation = state.into_continuation();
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
                assert!(
                    matches!(caller_info.code[caller.call_pc as usize],
                    Op::Call(dst, Callee::Fn(_) | Callee::Dictionary(_), start, count, 0)
                    if dst == caller.dst && start == caller.arg_start && count == caller.arg_count),
                    "handoff retains the original call delivery"
                );
                parent.plan = resume_plan(
                    &self.program.cleanups,
                    caller_info.unwind[caller.call_pc as usize],
                );
                parent.taken.clear();
                let site = Site {
                    module: caller_info.module,
                    span: caller_info.spans[caller.call_pc as usize],
                };
                let callee = self.program.body(frame.body);
                Rc::make_mut(&mut self.stack).push(StackEntry {
                    name: callee.name.clone(),
                    module: site.module,
                    span: site.span,
                });
                let ret = Ret {
                    dst: caller.dst,
                    caller_base: parent_base,
                    writebacks: 0,
                    named: true,
                    cache_const: None,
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
            self.frames[at].pc = frame.pc as usize;
            self.frames[at].native_resident = false;
            if frame.pc != 0 {
                self.frames[at].entry_params = None;
            } else if offset != 0 {
                let params = self.program.body(frame.body).params.len();
                self.frames[at].entry_params = Some(params);
            }
        }
        self.restore_active_plan();
        self.frames.len() - 1
    }

    /// Runs a native closure task's first chunk before it has a frame; `false` when that finished
    /// the task.
    #[cfg(not(target_family = "wasm"))]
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
            let entry = state.pc();
            // The fuel left after the entry, as in the frame `enter_task` pushes.
            let key = self.current_key();
            let fuel = self.fuel.saturating_sub(1);
            let span = self.separations.is_some().then(heap::SeparationSpan::begin);
            let chunk = native
                .run_chunk(&mut state, &mut self.task_mut(id).depth, key, fuel)
                .expect("native closure eligibility and execution agree");
            let returned = matches!(chunk, (crate::native::NativeChunk::Returned(_), _))
                && state.owns_nothing()
                && !state.started_tasks();
            if span.is_some() {
                self.observe_separations(Some(if returned {
                    self.observed_site(pending.site)
                } else {
                    self.native_site(&state)
                }));
            }
            drop(span);
            if let (crate::native::NativeChunk::Returned(value), left) = chunk
                && returned
            {
                self.observe_transition(
                    self.current_key(),
                    crate::runtime::observations::Kind::Native {
                        transition: crate::runtime::observations::NativeTransition::Returned,
                    },
                    Some(pending.site),
                );
                self.fuel = left;
                let root = self
                    .task_mut(id)
                    .entry
                    .take()
                    .expect("a child reserves its root before publication");
                root.retire(&mut self.task_mut(id).depth);
                native.keep_closure_state(state);
                self.complete_task(native_value(value));
                return false;
            }
            started = Some((state, entry, chunk));
        }
        let captures = pending
            .captures
            .into_iter()
            .map(|value| Capture::Snapshot(native_value(value)))
            .collect();
        self.enter_task(pending.body, captures, pending.site);
        if let Some((state, entry, chunk)) = started {
            let frame = self.frames.last_mut().expect("the admitted child root");
            frame.pc = entry as usize;
            frame.native_chunk = Some(chunk);
            if frame.pc != 0 {
                frame.entry_params = None;
                frame.plan = resume_plan(
                    &self.program.cleanups,
                    self.program.body(frame.body).unwind[frame.pc],
                );
            }
            frame.native = Some(state);
            frame.native_resident = true;
        }
        true
    }

    /// Registers the tasks a chunk started, in order, before the VM acts on the chunk.
    #[cfg(not(target_family = "wasm"))]
    fn register_started_tasks(&mut self, state: &mut crate::native::NativeState) {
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

    #[cfg(not(target_family = "wasm"))]
    fn observe_native_transition(
        &mut self,
        state: &crate::native::NativeState,
        chunk: &crate::native::NativeChunk,
    ) {
        use crate::native::NativeChunk;
        use crate::runtime::observations::NativeTransition;

        let transition = match chunk {
            NativeChunk::Spawn { .. } => NativeTransition::Spawn,
            NativeChunk::Yielded => NativeTransition::Yielded,
            NativeChunk::VmFallback => NativeTransition::Fallback,
            NativeChunk::GuardFailed => NativeTransition::GuardFailed,
            NativeChunk::Returned(_) => NativeTransition::Returned,
            NativeChunk::Trapped(_) => NativeTransition::Trapped,
            NativeChunk::ResourceLimit(_) => NativeTransition::ResourceLimit,
        };
        let site = self.native_site(state);
        self.observe_separations(Some(site));
        let key = self.current_key();
        self.driver
            .observe(crate::runtime::observations::Observation {
                task: Some(crate::runtime::observations::Task {
                    slot: key.slot,
                    generation: key.generation,
                }),
                site: Some(site),
                kind: crate::runtime::observations::Kind::Native { transition },
            });
    }

    #[cfg(not(target_family = "wasm"))]
    fn spawn_from_native(
        &mut self,
        index: usize,
        mut state: crate::native::NativeState,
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
                failure.stack = self.stack.as_ref().clone();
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

    #[cfg(not(target_family = "wasm"))]
    fn export_state(&mut self, index: usize, state: crate::native::NativeState) -> usize {
        self.frames[index].native = Some(state);
        self.export_native(index)
    }

    /// Keeps a continuation that will resume natively on its frame across the scheduler's turn.
    #[cfg(not(target_family = "wasm"))]
    fn keep_native(&mut self, index: usize, state: crate::native::NativeState) {
        let frame = &mut self.frames[index];
        frame.pc = state.pc() as usize;
        frame.native = Some(state);
        frame.native_resident = true;
    }

    #[cfg(not(target_family = "wasm"))]
    fn finish_frame(&mut self, value: Value) -> Trap<Value> {
        self.finish_frame_slot(Slot::from_value(value))
    }

    #[cfg(not(target_family = "wasm"))]
    fn native_resource_limit(
        &mut self,
        index: usize,
        state: crate::native::NativeState,
        cause: crate::execution::ResourceLimit,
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

    #[cfg(not(target_family = "wasm"))]
    fn export_slots(
        &mut self,
        base: usize,
        slots: Vec<crate::native::NativeSlot>,
        offset: usize,
        bases: &[usize],
    ) {
        use crate::native::{NativeSlot, NativeValue};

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
                NativeSlot::Scalar(value) => Slot::Direct(crate::native::native_value(value)),
                NativeSlot::Owned(value) => Slot::Native(value),
                NativeSlot::Borrowed { frame, reg } => Slot::Borrowed(bases[frame] + reg as usize),
            };
            self.regs[base + reg] = value;
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn restore_active_plan(&mut self) {
        let active = self.frames.last_mut().expect("an exported continuation");
        active.plan = self
            .program
            .body(active.body)
            .unwind
            .get(active.pc)
            .copied()
            .unwrap_or(0);
        active.taken.clear();
    }

    #[cfg(not(target_family = "wasm"))]
    fn native_site(
        &self,
        state: &crate::native::NativeState,
    ) -> crate::runtime::observations::SourceSite {
        let (body, pc) = state.current();
        let info = self.program.body(body);
        crate::runtime::observations::SourceSite {
            module: info.module.0,
            span: info.spans.get(pc as usize).copied().unwrap_or(info.span),
            body: Some(body.0),
            pc: info.spans.get(pc as usize).map(|_| pc),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn register_native_task(
        &mut self,
        prepared: PreparedTask,
        body: BodyId,
        captures: Vec<crate::native::NativeValue>,
        handle: crate::native::NativePendingHandle,
        linear: bool,
        site: Site,
    ) {
        for capture in &captures {
            self.observe_crossing(CrossingSite::Spawn, &native_value(*capture), 0);
        }
        let state = TaskState::ReadyNative(PendingNativeTask {
            body,
            captures,
            site,
            stack: Rc::clone(&self.stack),
        });
        let handle = match handle {
            crate::native::NativePendingHandle::Heap(handle) => SchedulerTaskHandle::Heap(handle),
            crate::native::NativePendingHandle::Compact(handle) => {
                SchedulerTaskHandle::Compact(handle)
            }
        };
        let TaskState::ReadyNative(pending) = &state else {
            unreachable!("a native task starts ready")
        };
        let heap = !self
            .native
            .expect("a native task requires a native program")
            .supports_closure(pending.body, &pending.captures);
        self.register_task_state(prepared, state, handle, linear, heap);
    }
}

#[cfg(not(target_family = "wasm"))]
fn native_value(value: crate::native::NativeValue) -> Value {
    crate::native::native_value(value)
}
