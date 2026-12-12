use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::NonNull;

use crate::execution::{CallDepth, CallOwnership, DepthRefusal, FUEL, FailureSite, TaskKey};
use crate::interp::heap::deactivate_frame;
use crate::interp::value::{
    Capture, Heap, PlaceError, TaskResult, Value as GuestValue, cleanup_plan, cleanup_values,
};
use crate::native::SlotTag;
use wizir::code::{BodyId, Callee, Mode, Op, ParamMode, Place, Program, Reg, Root};
use wizir::ids::ConstId;
use wizir::span::Span;

use super::cleanup::NativeDelivery;
use super::hosted::{
    call_builtin, place_steps, with_mut_place_root, with_place_root, write_selected_place,
};
use super::objects::{
    NativeCallFrame, NativeCaller, NativeContinuation, NativeContinuationFrame, NativeObject,
    NativePendingHandle, NativeSlot, NativeSpawn, NativeSpawnDestination, NativeStartedTask,
};
use super::state::{NativeState, is_owned_tag};
use super::tasks::NativeScalarTask;
use super::{
    CompiledBody, CompiledProgram, HELPER_DELIVERY, HELPER_FALLBACK, HELPER_RAISED, HELPER_SUCCESS,
    LocalWriteback, NATIVE_MACHINE_DEPTH, NativeChunk, NativeExit, NativeHost, NativeSchedule,
    NativeTrap, NativeTrapKind, SLOT_BLOCK_BORROWED, SLOT_BLOCK_OBJECT, SLOT_BORROWED,
    SLOT_INT_LIST_BORROWED, SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_BORROWED, SLOT_INT_MAP_OBJECT,
    SLOT_OBJECT, SLOT_OPAQUE, SLOT_SHARED_INT_LIST_BORROWED, SLOT_SHARED_INT_LIST_OBJECT,
    SLOT_SHARED_INT_MAP_BORROWED, SLOT_SHARED_INT_MAP_OBJECT, SLOT_UNINIT, SLOT_UNIT, STATUS_CALL,
    STATUS_CLEANUP, STATUS_FINISHED, STATUS_GUARD_FAILED, STATUS_HANDOFF, STATUS_INVALID_PC,
    STATUS_RETIRE, STATUS_SCHEDULE, STATUS_SPAWN, STATUS_SYNTHETIC, STATUS_VALUE_CALL,
    STATUS_VM_FALLBACK, STATUS_YIELDED, ScalarType, ScheduleOp, TRAP_RAISED, count_transition,
    direct_stack_floor, native_host_wait, stack,
};

enum ReturnedWriteback {
    Register([i64; 2]),
    Value(GuestValue),
}

enum WritebackFailure {
    Unavailable,
    At(Span, PlaceError),
}

struct ExportedWindow {
    body: BodyId,
    pc: u32,
    ownership: Option<CallOwnership>,
    caller: Option<NativeCaller>,
    registers: Vec<i64>,
    captures: Vec<Capture>,
}

impl CompiledProgram {
    pub fn start_spawned(
        &self,
        program: &Program,
        closure: Heap<crate::interp::value::ClosureValue>,
    ) -> Result<NativeState, String> {
        let closure = closure
            .try_unwrap()
            .map_err(|_| "a spawn owns its closure")?;
        self.start_task_body(
            program,
            closure.module,
            closure.site,
            closure.instance,
            closure.captures,
        )
    }

    pub(super) fn restart_task(
        &self,
        program: &Program,
        closure: &crate::interp::value::ClosureValue,
    ) -> Result<NativeState, String> {
        self.start_task_body(
            program,
            closure.module,
            closure.site,
            closure.instance,
            closure.captures.clone(),
        )
    }

    fn start_task_body(
        &self,
        program: &Program,
        module: wizir::ids::ModuleId,
        site: wizir::ids::ClosureId,
        instance: u32,
        captures: Vec<Capture>,
    ) -> Result<NativeState, String> {
        let body = program.closure_target(module, site, instance);
        if !self.supports_region(body, 0) {
            return Err(format!("spawned body {} has no compiled entry", body.0));
        }
        let mut state = self.start_region(body)?;
        state.set_captures(captures);
        Ok(state)
    }

    pub fn run_chunk(
        &self,
        state: &mut NativeState,
        host: &mut dyn NativeHost,
        task: TaskKey,
        fuel: u32,
    ) -> Result<(NativeChunk, u32), String> {
        let chunk = self.drive_chunk(state, host, task, fuel);
        if state.reuse_frames {
            deactivate_frame();
        }
        match chunk {
            Ok((NativeChunk::VmFallback | NativeChunk::GuardFailed, _)) => {
                count_transition(|count| count.vm_fallbacks += 1);
            }
            Ok((NativeChunk::Yielded, _)) => count_transition(|count| count.yields += 1),
            _ => {}
        }
        chunk
    }

    fn drive_chunk(
        &self,
        state: &mut NativeState,
        host: &mut dyn NativeHost,
        task: TaskKey,
        fuel: u32,
    ) -> Result<(NativeChunk, u32), String> {
        let mut remaining = fuel;
        loop {
            if remaining == 0 {
                if !state.evaluating_constant() {
                    return Ok((NativeChunk::Yielded, 0));
                }
                remaining = FUEL;
            }
            let compiled = self.compiled(state.body)?;
            state.activate_heap_frame(compiled.reuse_capacity);
            let summary = state.summary.take();
            let exit = if summary.is_some() {
                NativeExit {
                    fuel: remaining,
                    ..NativeExit::default()
                }
            } else {
                self.enter_machine(compiled, state, host, remaining)?
            };
            let active = state.body;
            let compiled = self.compiled(active)?;
            state.pc = exit.pc;
            remaining = exit.fuel;
            match exit.status {
                STATUS_CALL => {
                    count_transition(|count| count.call_exits += 1);
                    if let Some(refused) =
                        self.enter_call_exit(state, host, task, &exit, Vec::new())
                    {
                        return Ok((refused, remaining));
                    }
                    remaining -= 1;
                    continue;
                }
                STATUS_VALUE_CALL => {
                    count_transition(|count| count.call_exits += 1);
                    if let Some(refused) = self.enter_value_call(state, host, task, &exit) {
                        return Ok((refused, remaining));
                    }
                    remaining -= 1;
                    continue;
                }
                STATUS_SYNTHETIC => {
                    if let Some(chunk) = self.enter_synthetic(state, host, &exit) {
                        return Ok((chunk, remaining));
                    }
                    continue;
                }
                STATUS_SPAWN => {
                    count_transition(|count| count.spawn_exits += 1);
                    return Ok((
                        NativeChunk::Spawn {
                            dst: exit.dst,
                            src: exit.start,
                        },
                        remaining,
                    ));
                }
                STATUS_CLEANUP => {
                    let chunk = match host.program().body(active).code[exit.pc as usize] {
                        Op::Cleanup(dst, plan) => NativeChunk::Cleanup { dst, plan },
                        Op::MapLit(dst, start, pairs, true) => {
                            NativeChunk::MapLiteral { dst, start, pairs }
                        }
                        Op::Call(dst, Callee::Builtin(_), _, _, _) => {
                            NativeChunk::CallDelivery { dst }
                        }
                        _ => return Err(format!("body {} exited at an invalid cleanup", active.0)),
                    };
                    return Ok((chunk, remaining));
                }
                STATUS_RETIRE => return Ok((NativeChunk::Retire, remaining)),
                STATUS_SCHEDULE => {
                    use crate::scheduler::channels::Operation;
                    let channel = |op| NativeSchedule::Channel {
                        op,
                        dst: exit.dst,
                        start: exit.start,
                    };
                    let request = match exit.target {
                        op if op == ScheduleOp::ScopeEnter as u32 => NativeSchedule::ScopeEnter,
                        op if op == ScheduleOp::ScopeExit as u32 => NativeSchedule::ScopeExit,
                        op if op == ScheduleOp::Join as u32 => NativeSchedule::Join {
                            dst: exit.dst,
                            handle: exit.start,
                        },
                        op if op == ScheduleOp::Supervise as u32 => NativeSchedule::Supervise {
                            dst: exit.dst,
                            closure: exit.start,
                            policy: (exit.count != Reg::MAX).then_some(exit.count),
                        },
                        op if op == ScheduleOp::ChannelOpen as u32 => channel(Operation::Open),
                        op if op == ScheduleOp::ChannelSend as u32 => channel(Operation::Send),
                        op if op == ScheduleOp::ChannelReceive as u32 => {
                            channel(Operation::Receive)
                        }
                        op if op == ScheduleOp::ChannelClose as u32 => channel(Operation::Close),
                        op if op == ScheduleOp::HostWait as u32 => {
                            let program = host.program();
                            let Op::Call(_, Callee::Builtin(id), _, _, 0) =
                                program.body(active).code[exit.pc as usize]
                            else {
                                return Err("a host wait requires a checked builtin call".into());
                            };
                            let kind =
                                native_host_wait(program.world.builtins[id.0 as usize].row.kind)
                                    .ok_or("a native host wait requires a parking operation")?;
                            NativeSchedule::HostWait {
                                kind,
                                dst: exit.dst,
                                start: exit.start,
                                count: exit.count,
                            }
                        }
                        op => return Err(format!("unknown native scheduling request {op}")),
                    };
                    return Ok((NativeChunk::Schedule(request), remaining));
                }
                STATUS_HANDOFF => continue,
                STATUS_YIELDED if state.evaluating_constant() => continue,
                STATUS_YIELDED => return Ok((NativeChunk::Yielded, remaining)),
                STATUS_VM_FALLBACK => return Ok((NativeChunk::VmFallback, remaining)),
                STATUS_GUARD_FAILED => return Ok((NativeChunk::GuardFailed, remaining)),
                STATUS_INVALID_PC => {
                    return Err(format!(
                        "body {} resumed at invalid native instruction {}",
                        active.0, exit.pc
                    ));
                }
                STATUS_FINISHED => {}
                status => {
                    return Err(format!(
                        "body {} returned unknown native status {status}",
                        active.0
                    ));
                }
            }
            if let Some(chunk) =
                self.finished_chunk(compiled, state, host, active, &exit, summary)?
            {
                return Ok((chunk, remaining));
            }
        }
    }

    #[inline]
    fn enter_machine(
        &self,
        compiled: &CompiledBody,
        state: &mut NativeState,
        host: &mut dyn NativeHost,
        fuel: u32,
    ) -> Result<NativeExit, String> {
        let mut exit = NativeExit {
            pc: state.pc,
            fuel,
            ..NativeExit::default()
        };
        let depth = host.depth();
        state.task_profile = depth.profile();
        let mut windows = self.machine_windows.borrow_mut();
        if windows.is_empty() {
            windows.resize(self.machine_stride * NATIVE_MACHINE_DEPTH as usize, 0);
        }
        let limit = depth.profile().max_call_depth();
        state.call_allowance = limit
            .saturating_sub(depth.active())
            .min(NATIVE_MACHINE_DEPTH);
        // Generated code bounds its window writes only by the allowance.
        debug_assert!(
            state.call_allowance as usize * self.machine_stride <= windows.len(),
            "each admitted direct call has a register window"
        );
        let here = 0_u8;
        let here = std::hint::black_box(&raw const here) as usize;
        state.stack_floor = direct_stack_floor(here, stack::low_bound(here), self.stack_reserve);
        state.machine_base = windows.as_mut_ptr();
        // SAFETY: JIT-only. One past this compiled entry's borrowed window buffer.
        state.machine_end = unsafe { state.machine_base.add(windows.len()) };
        state.machine_stride = self.machine_stride;
        let mut entered: &mut dyn NativeHost = &mut *host;
        state.host = Some(NonNull::from(&mut entered).cast());
        let registers = state.registers.as_mut_ptr();
        let state_ptr = std::ptr::from_mut(&mut *state);
        // SAFETY: JIT-only. `entry` has the `NativeFn` ABI and stays executable
        // through `self._code`, as `CompiledProgram::new` requires; all three pointers name live,
        // exclusively accessed storage for this call, and the window
        // buffer stays borrowed until it returns.
        unsafe { (compiled.entry)(state_ptr, registers, &raw mut exit) };
        state.host = None;
        #[cfg(debug_assertions)]
        assert!(
            super::invariants::unique_tags_hold(state),
            "compiled code writes in place only through storage nothing else shares"
        );
        state.flush_counts();
        state.machine_base = std::ptr::null_mut();
        state.machine_end = std::ptr::null_mut();
        drop(windows);
        state.admit_staged_calls(host.depth())?;
        Ok(exit)
    }

    /// The chunk that ends a refused call; `None` when the callee's frame was entered. A callee
    /// compiled code cannot enter at its start is left to the VM, which makes the call itself.
    fn enter_call_exit(
        &self,
        state: &mut NativeState,
        host: &mut dyn NativeHost,
        task: TaskKey,
        exit: &NativeExit,
        captures: Vec<Capture>,
    ) -> Option<NativeChunk> {
        let active = state.body;
        let target = BodyId(exit.target);
        let Some(callee) = self
            .bodies
            .get(target.0 as usize)
            .and_then(Option::as_ref)
            .filter(|callee| callee.facts.entries.first() == Some(&true))
        else {
            return Some(NativeChunk::VmFallback);
        };
        let writebacks = self.bodies[active.0 as usize]
            .as_ref()
            .and_then(|caller| caller.writebacks.get(&exit.pc))
            .map_or(&[][..], Vec::as_slice);
        if writebacks.iter().any(|entry| entry.fields.is_none()) {
            let program = host.program();
            match state.seat_projected_writebacks(program, exit.start, writebacks) {
                Ok(()) => {}
                Err(WritebackFailure::Unavailable) => return Some(NativeChunk::VmFallback),
                Err(WritebackFailure::At(span, error)) => {
                    let module = program.body(active).module;
                    return Some(NativeChunk::Raised(host.raise(
                        module,
                        span,
                        error.to_string(),
                    )));
                }
            }
        } else if !state.seat_writebacks(exit.start, writebacks) {
            return Some(NativeChunk::VmFallback);
        }
        for (slot, param) in host.program().body(target).params.iter().enumerate() {
            let reg = exit.start + slot as Reg;
            if param.mode == ParamMode::ByValue && state.borrowed(reg) {
                let value = state
                    .take_value(reg)
                    .expect("a borrowed argument has a value");
                state.write_value(reg, value);
            }
        }
        state.enter_call(exit, callee, None, captures);
        state.box_parameters(&host.program().body(target).cells, exit.count);
        match host.depth().admit() {
            Ok(owner) => {
                state.ownership = Some(CallOwnership::Guest(owner));
                None
            }
            Err(refusal) => {
                state.ownership = Some(CallOwnership::Refused);
                Some(self.refused_call(refusal, task, active, exit.pc, target))
            }
        }
    }

    fn enter_value_call(
        &self,
        state: &mut NativeState,
        host: &mut dyn NativeHost,
        task: TaskKey,
        exit: &NativeExit,
    ) -> Option<NativeChunk> {
        let program = host.program();
        let body = program.body(state.body);
        let op @ Op::Call(dst, callee, start, count, 0) = body.code[exit.pc as usize] else {
            return Some(NativeChunk::VmFallback);
        };
        let end = start + count;
        if !(start..end).all(|reg| state.holds_value(reg)) {
            return Some(NativeChunk::VmFallback);
        }
        if let Callee::Bound(dictionary, index) = callee {
            let Some(arm) =
                state.with_value(dictionary, |value| value.bound_arm(program, index, count))
            else {
                return Some(NativeChunk::VmFallback);
            };
            let (declaration, bounds) = match arm {
                Ok(arm) => arm,
                Err(message) => {
                    return Some(NativeChunk::Raised(host.raise(
                        body.module,
                        body.spans[exit.pc as usize],
                        message.into(),
                    )));
                }
            };
            let Some(target) = program.callee_body(Callee::Dictionary(declaration)) else {
                return Some(NativeChunk::VmFallback);
            };
            if !self.supports_region(target, 0) {
                return Some(NativeChunk::VmFallback);
            }
            let call = NativeExit {
                target: target.0,
                dst,
                start,
                count: count + bounds.len() as u32,
                ..*exit
            };
            for (slot, value) in (end..).zip(bounds) {
                state.write_value(slot, value);
            }
            return self.enter_call_exit(state, host, task, &call, Vec::new());
        }
        let Callee::Value(reg) = callee else {
            return Some(NativeChunk::VmFallback);
        };
        let Some(value) = state.with_value(reg, GuestValue::clone) else {
            return Some(NativeChunk::VmFallback);
        };
        let (target, captures) = match value {
            GuestValue::Builtin(id) => {
                if host.schedules_native_tasks()
                    && let Some(kind) =
                        native_host_wait(program.world.builtins[id.0 as usize].row.kind)
                {
                    return Some(NativeChunk::Schedule(NativeSchedule::HostWait {
                        kind,
                        dst,
                        start,
                        count,
                    }));
                }
                return match call_builtin(state, host, op, id, exit.pc) {
                    HELPER_SUCCESS => {
                        state.pc = exit.pc + 1;
                        None
                    }
                    HELPER_RAISED => Some(NativeChunk::Raised(
                        state
                            .raised
                            .take()
                            .expect("a failed builtin raised a panic"),
                    )),
                    HELPER_DELIVERY => Some(NativeChunk::CallDelivery { dst }),
                    _ => Some(NativeChunk::VmFallback),
                };
            }
            GuestValue::Fn(function) => {
                let id = program
                    .world
                    .fn_id(function.module, function.site, function.instance);
                (program.fns[id.0 as usize], Vec::new())
            }
            GuestValue::Closure(closure) => (
                program.closure_target(closure.module, closure.site, closure.instance),
                closure.captures.clone(),
            ),
            GuestValue::StructCtor(_) | GuestValue::VariantCtor(_, _) => {
                let args =
                    (start..end).map(|reg| state.take_value(reg).expect("a checked call argument"));
                let result = match value {
                    GuestValue::StructCtor(id) => GuestValue::new_struct(id, args),
                    GuestValue::VariantCtor(id, variant) => GuestValue::new_enum(id, variant, args),
                    _ => unreachable!(),
                };
                state.write_value(dst, result);
                state.pc = exit.pc + 1;
                return None;
            }
            _ => return Some(NativeChunk::VmFallback),
        };
        if !self.supports_region(target, 0) {
            return Some(NativeChunk::VmFallback);
        }
        for reg in start..end {
            if state.borrowed(reg) {
                let value = state.take_value(reg).expect("a checked borrowed argument");
                state.write_value(reg, value);
            }
        }
        let call = NativeExit {
            target: target.0,
            dst,
            start,
            count,
            ..*exit
        };
        self.enter_call_exit(state, host, task, &call, captures)
    }

    fn enter_synthetic(
        &self,
        state: &mut NativeState,
        host: &mut dyn NativeHost,
        exit: &NativeExit,
    ) -> Option<NativeChunk> {
        let caller = host.program().body(state.body);
        let (dst, target, cache) = match caller.code[exit.pc as usize] {
            Op::CallDefault(dst, body) => (dst, body, None),
            Op::ConstRef(dst, id) => {
                let site = (caller.module, caller.spans[exit.pc as usize]);
                match host.constants().load(id) {
                    Some(Ok(value)) => {
                        state.write_value(dst, value);
                        state.pc = exit.pc + 1;
                        return None;
                    }
                    Some(Err(mut panic)) => {
                        (panic.unwind_module, panic.unwind_span) = site;
                        return Some(NativeChunk::Raised(panic));
                    }
                    None => (dst, host.program().consts[id.0 as usize], Some(id)),
                }
            }
            _ => unreachable!("a synthetic call evaluates a default or a constant"),
        };
        let Ok(callee) = self.compiled(target) else {
            return Some(NativeChunk::VmFallback);
        };
        if callee.facts.entries.first() != Some(&true) {
            return Some(NativeChunk::VmFallback);
        }
        let call = NativeExit {
            target: target.0,
            dst,
            pc: exit.pc,
            ..NativeExit::default()
        };
        state.enter_call(&call, callee, cache, Vec::new());
        state.ownership = Some(CallOwnership::Synthetic);
        None
    }

    /// The chunk for a finished body; `None` when a returning frame continues in its caller.
    fn finished_chunk(
        &self,
        compiled: &CompiledBody,
        state: &mut NativeState,
        host: &mut dyn NativeHost,
        active: BodyId,
        exit: &NativeExit,
        summary: Option<(i64, i64)>,
    ) -> Result<Option<NativeChunk>, String> {
        if exit.trap == TRAP_RAISED {
            return state
                .raised
                .take()
                .map(|panic| Some(NativeChunk::Raised(panic)))
                .ok_or_else(|| format!("body {} raised no panic", active.0));
        }
        if let Some(kind) = NativeTrapKind::from_raw(exit.trap) {
            return Ok(Some(NativeChunk::Trapped(NativeTrap {
                body: BodyId(exit.trap_body),
                pc: exit.pc,
                kind,
            })));
        }
        if exit.trap != 0 {
            return Err(format!(
                "body {} returned unknown native trap {}",
                active.0, exit.trap
            ));
        }
        let source = summary.is_none().then_some(exit.result);
        let (value, tag) = summary.unwrap_or_else(|| {
            let [value, tag] = state.registers.as_chunks::<2>().0[exit.result as usize];
            (value, tag)
        });
        if matches!(tag, SLOT_UNINIT | SLOT_OPAQUE) {
            return Ok(Some(NativeChunk::VmFallback));
        }
        if let Some(caller) = state.call_frames.last() {
            let writebacks = self.compiled(caller.body)?.writebacks.get(&caller.call_pc);
            let writebacks = writebacks.map_or(&[][..], Vec::as_slice);
            if writebacks.iter().any(|entry| {
                let tag = state.registers[entry.param as usize * 2 + 1];
                tag == SLOT_OPAQUE || owner_tag(tag).is_some()
            }) {
                return Ok(Some(NativeChunk::VmFallback));
            }
            if writebacks.iter().any(|entry| entry.fields.is_none()) {
                let source = source.expect("a projected inout call returns a register");
                return Ok(state.finish_projected_call(source, host, writebacks));
            }
            let (dst, cache_const) = (caller.dst, caller.cache_const);
            state.finish_call(value, tag, source, host.depth(), writebacks);
            if let Some(id) = cache_const {
                let value = state
                    .with_value(dst, GuestValue::clone)
                    .expect("a returned constant");
                host.constants().remember_value(id, value);
            }
            return Ok(None);
        }
        if compiled
            .facts
            .result
            .is_some_and(|expected| Some(expected) != ScalarType::from_tag(tag))
        {
            return Err(format!(
                "body {} returned a different native scalar kind",
                active.0
            ));
        }
        let register = source.ok_or_else(|| format!("body {} returned no register", active.0))?;
        Ok(Some(NativeChunk::Returned(register)))
    }

    fn refused_call(
        &self,
        refusal: DepthRefusal,
        task: TaskKey,
        caller: BodyId,
        pc: u32,
        target: BodyId,
    ) -> NativeChunk {
        let identity = &self.identities[caller.0 as usize];
        let site = FailureSite::Source {
            module: identity.module,
            span: self.spans[caller.0 as usize][pc as usize],
        };
        NativeChunk::ResourceLimit(refusal.at(
            task,
            site,
            self.identities[target.0 as usize].clone(),
        ))
    }
}

impl NativeState {
    pub(super) fn is_direct_window(&self, window: *const i64, len: usize) -> bool {
        let base = self.machine_base as usize;
        let Some(bytes) = (window as usize).checked_sub(base) else {
            return false;
        };
        let offset = bytes / size_of::<i64>();
        let capacity = (self.machine_end as usize - base) / size_of::<i64>();
        base != 0
            && bytes % size_of::<i64>() == 0
            && self.machine_stride != 0
            && offset.is_multiple_of(self.machine_stride)
            && len <= self.machine_stride
            && offset + self.machine_stride <= capacity
    }

    fn seat_writebacks(&mut self, start: Reg, writebacks: &[LocalWriteback]) -> bool {
        if writebacks.iter().any(|entry| {
            let dst = start + entry.param;
            self.registers[dst as usize * 2 + 1] == SLOT_OPAQUE || !self.can_seat_writeback(entry)
        }) {
            return false;
        }
        for entry in writebacks {
            let dst = start + entry.param;
            if entry.cell {
                let cell = self
                    .place_cell(entry.root)
                    .expect("validated writeback cell");
                let value = match entry.mode {
                    Mode::Copy => cell.borrow().copy_fields(entry.fields()),
                    Mode::Move => cell.borrow_mut().take_place(&entry.steps()).ok(),
                    Mode::Borrow => unreachable!("writeback copies or moves"),
                }
                .expect("validated writeback path");
                self.write_value(dst, value);
                continue;
            }
            let root = entry.register().expect("a register writeback");
            if !entry.fields().is_empty() {
                let fields = entry.fields().iter().copied();
                let value = if entry.mode == Mode::Copy {
                    self.copy_field_path(root, fields)
                } else {
                    self.take_field_path(root, fields)
                };
                self.write_value(dst, value);
            } else if entry.mode == Mode::Copy {
                assert!(self.clone_object(dst, root));
            } else {
                let slot = &mut self.registers.as_chunks_mut::<2>().0[root as usize];
                let moved = std::mem::replace(slot, [0, SLOT_UNIT]);
                self.write_slot(dst, moved);
            }
        }
        true
    }

    fn can_seat_writeback(&mut self, entry: &LocalWriteback) -> bool {
        if entry.cell {
            return self.place_cell(entry.root).is_some_and(|cell| {
                let value = cell.borrow();
                entry
                    .fields()
                    .iter()
                    .try_fold(&*value, |value, &field| value.field(field))
                    .is_some()
            });
        }
        let root = entry.register().expect("a register writeback");
        if entry.fields().is_empty() {
            self.holds_value(root) && (entry.mode == Mode::Copy || !self.borrowed(root))
        } else {
            self.can_write_field_path(root, entry.fields().iter().copied())
        }
    }

    fn seat_projected_writebacks(
        &mut self,
        program: &Program,
        start: Reg,
        writebacks: &[LocalWriteback],
    ) -> Result<(), WritebackFailure> {
        let prepared = writebacks
            .iter()
            .map(|entry| {
                let dst = start + entry.param;
                if self.registers[dst as usize * 2 + 1] == SLOT_OPAQUE
                    || (entry.cell && self.place_cell(entry.root).is_none())
                {
                    return Err(WritebackFailure::Unavailable);
                }
                let steps =
                    place_steps(self, program, entry.path).ok_or(WritebackFailure::Unavailable)?;
                with_place_root(self, entry.root, |value| value.visit_place(&steps, |_| ()))
                    .ok_or(WritebackFailure::Unavailable)?
                    .map_err(|error| match error {
                        PlaceError::Invalid => WritebackFailure::Unavailable,
                        error => WritebackFailure::At(entry.span, error),
                    })?;
                Ok((entry, steps))
            })
            .collect::<Result<Vec<_>, _>>()?;
        for (entry, steps) in prepared {
            let value = match entry.mode {
                Mode::Copy => with_place_root(self, entry.root, |value| {
                    value.visit_place(&steps, GuestValue::clone)
                }),
                Mode::Move => {
                    with_mut_place_root(self, entry.root, |value| value.take_place(&steps))
                }
                Mode::Borrow => unreachable!("writeback copies or moves"),
            }
            .unwrap_or(Err(PlaceError::Invalid))
            .map_err(|error| WritebackFailure::At(entry.span, error))?;
            self.write_value(start + entry.param, value);
        }
        Ok(())
    }

    fn evaluating_constant(&self) -> bool {
        self.call_frames
            .iter()
            .any(|frame| frame.cache_const.is_some())
    }

    fn enter_call(
        &mut self,
        exit: &NativeExit,
        callee: &CompiledBody,
        cache_const: Option<ConstId>,
        captures: Vec<Capture>,
    ) {
        let mut child = self.register_pool.pop().unwrap_or_default();
        child.clear();
        child.resize(callee.registers as usize * 2, 0);
        for (dst, source) in (exit.start..exit.start + exit.count).enumerate() {
            let at = source as usize * 2;
            child[dst * 2..dst * 2 + 2].copy_from_slice(&self.registers[at..at + 2]);
            self.registers[at + 1] = SLOT_UNINIT;
        }
        let parent = std::mem::replace(&mut self.registers, child);
        self.call_frames.push(NativeCallFrame {
            cache_const,
            body: self.body,
            registers: parent,
            captures: std::mem::replace(&mut self.captures, captures),
            call_pc: exit.pc,
            pc: exit.pc + 1,
            dst: exit.dst,
            arg_start: exit.start,
            arg_count: exit.count,
            ownership: self.ownership.take(),
            heap_frame: self.heap_frame.take(),
        });
        self.body = BodyId(exit.target);
        self.pc = 0;
        self.activate_heap_frame(callee.reuse_capacity);
        self.summary =
            (exit.tag != SLOT_UNINIT as u32).then_some((exit.value, i64::from(exit.tag)));
    }

    fn finish_call(
        &mut self,
        value: i64,
        tag: i64,
        source: Option<Reg>,
        depth: &mut CallDepth,
        writebacks: &[LocalWriteback],
    ) {
        let returned_inout = writebacks.iter().find(|entry| Some(entry.param) == source);
        if let Some(reg) = source
            && returned_inout.is_none()
        {
            self.registers[reg as usize * 2 + 1] = SLOT_UNINIT;
        }
        let finals: Vec<_> = writebacks
            .iter()
            .map(|entry| {
                let detached = if let Some(cell) = self.cell(entry.param) {
                    let value = std::mem::replace(&mut *cell.borrow_mut(), GuestValue::unit());
                    ReturnedWriteback::Value(value)
                } else if entry.whole_register().is_some() {
                    let slot = &mut self.registers.as_chunks_mut::<2>().0[entry.param as usize];
                    let mut final_slot = std::mem::replace(slot, [0, SLOT_UNINIT]);
                    if final_slot[1] == SLOT_UNINIT {
                        final_slot = [0, SLOT_UNIT];
                    }
                    ReturnedWriteback::Register(final_slot)
                } else {
                    let value = self
                        .take_value(entry.param)
                        .unwrap_or_else(GuestValue::unit);
                    ReturnedWriteback::Value(value)
                };
                (entry, detached)
            })
            .collect();
        let (dst, ownership) = self.restore_caller();
        for (entry, detached) in finals {
            match detached {
                ReturnedWriteback::Register(slot) => {
                    self.write_slot(
                        entry.whole_register().expect("a whole register writeback"),
                        slot,
                    );
                }
                ReturnedWriteback::Value(value) => self.put_writeback(entry, value),
            }
        }
        if let Some(entry) = returned_inout {
            if let Some(root) = entry.whole_register() {
                assert!(self.clone_object(dst, root));
            } else {
                let result = if entry.cell {
                    let cell = self
                        .place_cell(entry.root)
                        .expect("validated writeback cell");
                    cell.borrow()
                        .copy_fields(entry.fields())
                        .expect("written return place")
                } else {
                    let root = entry.register().expect("a register writeback");
                    self.copy_field_path(root, entry.fields().iter().copied())
                };
                self.write_value(dst, result);
            }
        } else {
            self.write_slot(dst, [value, tag]);
        }
        ownership.retire(depth);
    }

    fn restore_caller(&mut self) -> (Reg, CallOwnership) {
        for reg in 0..self.register_count() as Reg {
            self.clear_register(reg);
        }
        let ownership = self
            .ownership
            .take()
            .expect("a nested native call owns admission");
        let frame = self
            .call_frames
            .pop()
            .expect("a nested native call keeps its caller");
        let child = std::mem::replace(&mut self.registers, frame.registers);
        self.register_pool.push(child);
        self.body = frame.body;
        self.captures = frame.captures;
        self.heap_frame = frame.heap_frame;
        self.activate_heap_frame(0);
        self.pc = frame.pc;
        self.ownership = frame.ownership;
        (frame.dst, ownership)
    }

    fn finish_projected_call(
        &mut self,
        source: Reg,
        host: &mut dyn NativeHost,
        writebacks: &[LocalWriteback],
    ) -> Option<NativeChunk> {
        let value = if writebacks.iter().any(|entry| entry.param == source) {
            with_place_root(self, Root::Local(source), GuestValue::clone)
        } else {
            self.take_value(source)
        }
        .expect("a returning call has a result");
        let finals: Vec<_> = writebacks
            .iter()
            .map(|entry| {
                let value = if let Some(cell) = self.cell(entry.param) {
                    std::mem::replace(&mut *cell.borrow_mut(), GuestValue::unit())
                } else {
                    self.take_value(entry.param)
                        .unwrap_or_else(GuestValue::unit)
                };
                (entry, value)
            })
            .collect();
        let call_pc = self
            .call_frames
            .last()
            .expect("a returning native call")
            .call_pc;
        let (dst, ownership) = self.restore_caller();
        let program = host.program();
        let body = program.body(self.body);
        let mut finals = finals.into_iter();
        while let Some((entry, final_value)) = finals.next() {
            let place = Place {
                root: entry.root,
                path: entry.path,
            };
            let mut final_value = Some(final_value);
            if let Err(error) = write_selected_place(self, program, body, place, &mut final_value) {
                self.pc = call_pc;
                self.return_unwind = Some(entry.return_plan);
                let site = (body.module, entry.span);
                let failure = host.raise(site.0, site.1, error.to_string());
                let owned =
                    std::iter::once(final_value.expect("a refused writeback keeps its value"))
                        .chain(finals.map(|(_, value)| value))
                        .collect();
                let mut leaves = cleanup_values(owned, &program.world);
                leaves.extend(cleanup_plan(value, &program.world, &[]));
                if leaves.is_empty() {
                    ownership.retire(host.depth());
                    return Some(NativeChunk::Raised(failure));
                }
                self.delivery = Some(NativeDelivery {
                    leaves,
                    value: None,
                    failure: Some(failure),
                    ownership: Some(ownership),
                    site: Some(site),
                });
                return Some(NativeChunk::CallDelivery { dst });
            }
        }
        ownership.retire(host.depth());
        self.write_value(dst, value);
        None
    }

    fn put_writeback(&mut self, entry: &LocalWriteback, value: GuestValue) {
        if entry.cell {
            self.place_cell(entry.root)
                .expect("validated writeback cell")
                .borrow_mut()
                .write_place(&entry.steps(), &mut Some(value))
                .expect("validated writeback path");
            return;
        }
        let Root::Local(root) = entry.root else {
            unreachable!("a register writeback")
        };
        if entry.fields().is_empty() {
            self.write_value(root, value);
        } else {
            drop(self.replace_field_path(root, entry.fields().iter().copied(), value));
        }
    }

    pub fn has_started_tasks(&self) -> bool {
        !self.started.is_empty()
    }

    pub fn take_started_tasks(&mut self) -> Vec<NativeStartedTask> {
        std::mem::take(&mut self.started)
    }

    pub(super) fn start_task(&mut self, dst: Reg, src: Reg, pc: u32) -> i32 {
        let mut depth = CallDepth::new(self.task_profile);
        let Ok(permit) = depth.admit() else {
            return HELPER_FALLBACK;
        };
        let Some(spawn) = self.take_spawn(dst, src) else {
            depth.retire(permit);
            return HELPER_FALLBACK;
        };
        let handle = self.publish_spawn(spawn.dst);
        self.started.push(NativeStartedTask {
            body: spawn.body,
            captures: spawn.captures,
            caller_body: spawn.caller_body,
            pc,
            handle,
            depth,
            ownership: CallOwnership::Guest(permit),
        });
        HELPER_SUCCESS
    }

    pub fn take_spawn(&mut self, dst: Reg, src: Reg) -> Option<NativeSpawn> {
        if [dst, src]
            .into_iter()
            .any(|reg| reg as usize >= self.register_count())
        {
            return None;
        }
        if !self
            .object_handle(src)
            .and_then(|handle| self.objects[handle].as_ref())
            .is_some_and(|object| matches!(object, NativeObject::ScalarClosure(_)))
        {
            return None;
        }
        let Some(NativeObject::ScalarClosure(closure)) = self.take_native_object(src) else {
            unreachable!("a validated native spawn consumes its closure")
        };
        Some(NativeSpawn {
            body: closure.plan.body,
            captures: closure.captures(),
            caller_body: self.body,
            pc: self.pc,
            dst: NativeSpawnDestination {
                register: dst,
                result_scalar: closure.plan.result_scalar,
            },
        })
    }

    pub fn publish_spawn(&mut self, destination: NativeSpawnDestination) -> NativePendingHandle {
        let dst = destination.register;
        if destination.result_scalar.is_none() {
            let handle = Heap::new(RefCell::new(TaskResult::Cancelled));
            self.write_guest(dst, GuestValue::Task(handle.clone()));
            NativePendingHandle::Heap(handle)
        } else {
            let handle = NativeScalarTask::new(self.task_arena());
            self.write_object(dst, NativeObject::ScalarTask(handle.clone()));
            NativePendingHandle::Compact(handle)
        }
    }

    pub fn resume_spawn(&mut self, pc: u32) {
        self.pc = pc;
    }

    pub fn into_continuation(mut self) -> NativeContinuation {
        count_transition(|count| count.exports += 1);
        let mut windows = std::mem::take(&mut self.call_frames)
            .into_iter()
            .map(|frame| ExportedWindow {
                body: frame.body,
                pc: frame.pc,
                ownership: frame.ownership,
                caller: Some(NativeCaller {
                    body: frame.body,
                    call_pc: frame.call_pc,
                    pc: frame.pc,
                    dst: frame.dst,
                    arg_start: frame.arg_start,
                    arg_count: frame.arg_count,
                }),
                registers: frame.registers,
                captures: frame.captures,
            })
            .collect::<Vec<_>>();
        windows.push(ExportedWindow {
            body: self.body,
            pc: self.pc,
            ownership: self.ownership.take(),
            caller: None,
            registers: std::mem::take(&mut self.registers),
            captures: std::mem::take(&mut self.captures),
        });
        let mut owners = HashMap::new();
        for (frame, window) in windows.iter().enumerate() {
            for (reg, slot) in window.registers.as_chunks::<2>().0.iter().enumerate() {
                if is_owned_tag(slot[1]) {
                    owners
                        .entry((slot[1], slot[0]))
                        .or_insert((frame, reg as Reg));
                }
            }
        }
        let origins = windows
            .iter()
            .map(|window| {
                window
                    .registers
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|slot| {
                        owner_tag(slot[1]).map(|tag| {
                            *owners
                                .get(&(tag, slot[0]))
                                .expect("every native borrowed register retains its exact owner")
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let mut caller = None;
        let mut frames = Vec::with_capacity(windows.len());
        for (window, origins) in windows.into_iter().zip(origins) {
            self.registers = window.registers;
            let mut slots = Vec::with_capacity(self.register_count());
            for (reg, origin) in origins.into_iter().enumerate() {
                let reg = reg as Reg;
                slots.push(if self.borrows_place(reg) {
                    self.export_place_loan(reg)
                } else if let Some((frame, reg)) = origin {
                    NativeSlot::Borrowed { frame, reg }
                } else if let Some(value) = self.read(reg) {
                    NativeSlot::Scalar(value)
                } else if self.owned(reg) {
                    NativeSlot::Owned(
                        self.take_native_object(reg)
                            .expect("native ownership has an object"),
                    )
                } else if self.registers[reg as usize * 2 + 1] == SLOT_OPAQUE {
                    assert!(frames.is_empty(), "only the VM root retains opaque slots");
                    NativeSlot::Opaque
                } else {
                    assert_eq!(self.registers[reg as usize * 2 + 1], SLOT_UNINIT);
                    NativeSlot::Uninit
                });
            }
            frames.push(NativeContinuationFrame {
                body: window.body,
                pc: window.pc,
                ownership: window.ownership,
                caller,
                slots,
                captures: window.captures,
            });
            caller = window.caller;
        }
        NativeContinuation {
            frames,
            return_unwind: self.return_unwind,
        }
    }

    /// Admissions for the frames compiled code staged, outermost first.
    fn admit_staged_calls(&mut self, depth: &mut CallDepth) -> Result<(), String> {
        let inline = std::mem::take(&mut self.inline_calls) as usize;
        if std::mem::take(&mut self.staging_failed) {
            return Err("a direct call staged an invalid register window".to_string());
        }
        if inline == 0 {
            return Ok(());
        }
        let first = self.call_frames.len() + 1 - inline;
        let mut permit = || {
            depth
                .admit()
                .map(CallOwnership::Guest)
                .map_err(|_| "an inline admission exceeded the call allowance".to_string())
        };
        for frame in &mut self.call_frames[first..] {
            frame.ownership = Some(permit()?);
        }
        self.ownership = Some(permit()?);
        Ok(())
    }

    fn copy_window(&mut self, window: *const i64, registers: u32, root: bool) -> Option<Vec<i64>> {
        let len = usize::try_from(registers).ok()?.checked_mul(2)?;
        if root {
            return (window == self.registers.as_ptr() && len == self.registers.len())
                .then(|| std::mem::take(&mut self.registers));
        }
        if !self.is_direct_window(window, len) {
            return None;
        }
        // SAFETY: the window lies inside the borrowed window buffer, and
        // compiled code published every tag in it before handing it over.
        let slots = unsafe { std::slice::from_raw_parts(window, len) };
        let mut copy = self.register_pool.pop().unwrap_or_default();
        copy.clear();
        copy.extend_from_slice(slots);
        Some(copy)
    }
}

/// A refused admission starts nothing, and the spawn leaves compiled code for the VM's ordinary refusal.
#[expect(
    clippy::missing_safety_doc,
    reason = "the helper ABI: compiled code is the only caller, passing what the SAFETY comments rely on"
)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_spawn(
    state: *mut NativeState,
    dst: u32,
    src: u32,
    pc: u32,
) -> i32 {
    // SAFETY: the native entry ABI passes an exclusive pointer to its live
    // state and suspends that borrow for the complete helper call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return HELPER_FALLBACK;
    };
    state.start_task(dst, src, pc)
}

/// The first call also hands over the innermost callee; the call from the entry's own frame completes the chain.
#[expect(
    clippy::missing_safety_doc,
    reason = "the helper ABI: compiled code is the only caller, passing what the SAFETY comments rely on"
)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_stage_call(
    state: *mut NativeState,
    caller_window: *const i64,
    caller_body: u32,
    caller_registers: u32,
    call_pc: u32,
    dst: u32,
    arg_start: u32,
    arg_count: u32,
    callee_window: *const i64,
    callee_body: u32,
    callee_registers: u32,
    root: u32,
) {
    // SAFETY: the native entry ABI passes an exclusive pointer to its live
    // state and suspends that borrow for the complete helper call.
    let Some(state) = (unsafe { state.as_mut() }) else {
        return;
    };
    let root = root != 0;
    debug_assert!(
        state.heap_frame.is_none(),
        "direct calls cannot share their caller's pool"
    );
    let in_range = arg_start
        .checked_add(arg_count)
        .is_some_and(|end| end <= caller_registers)
        && dst < caller_registers
        && (!root || caller_body == state.body.0);
    if state.staging_failed || !in_range {
        state.staging_failed = true;
        return;
    }
    if state.staged_active.is_none() {
        let Some(registers) = state.copy_window(callee_window, callee_registers, false) else {
            state.staging_failed = true;
            return;
        };
        state.staged_active = Some((BodyId(callee_body), registers));
    }
    let Some(registers) = state.copy_window(caller_window, caller_registers, root) else {
        state.staging_failed = true;
        return;
    };
    state.staged.push(NativeCallFrame {
        cache_const: None,
        body: BodyId(caller_body),
        registers,
        captures: if root {
            std::mem::take(&mut state.captures)
        } else {
            Vec::new()
        },
        call_pc,
        pc: call_pc + 1,
        dst,
        arg_start,
        arg_count,
        ownership: if root { state.ownership.take() } else { None },
        heap_frame: None,
    });
    state.inline_calls += 1;
    if root {
        let (body, registers) = state
            .staged_active
            .take()
            .expect("a staged chain has an innermost frame");
        let mut staged = std::mem::take(&mut state.staged);
        state.call_frames.extend(staged.drain(..).rev());
        state.staged = staged;
        state.body = body;
        state.registers = registers;
    }
}

pub(super) fn owner_tag(tag: i64) -> Option<i64> {
    Some(match tag {
        SLOT_BORROWED => SLOT_OBJECT,
        SLOT_INT_LIST_BORROWED => SLOT_INT_LIST_OBJECT,
        SLOT_SHARED_INT_LIST_BORROWED => SLOT_SHARED_INT_LIST_OBJECT,
        SLOT_INT_MAP_BORROWED => SLOT_INT_MAP_OBJECT,
        SLOT_SHARED_INT_MAP_BORROWED => SLOT_SHARED_INT_MAP_OBJECT,
        SLOT_BLOCK_BORROWED => SLOT_BLOCK_OBJECT,
        _ => return None,
    })
}
