use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::NonNull;

use crate::execution::{CallDepth, CallOwnership, DepthRefusal, FailureSite, TaskKey};
use crate::interp::value::{Heap, TaskResult, Value as GuestValue};
use crate::native::SlotTag;
use wizir::code::{BodyId, Reg};

use super::objects::{
    NativeCallFrame, NativeCaller, NativeContinuation, NativeContinuationFrame, NativeObject,
    NativePendingHandle, NativeSlot, NativeSpawn, NativeSpawnDestination, NativeStartedTask,
};
use super::state::{NativeState, is_owned_tag};
use super::tasks::NativeScalarTask;
use super::{
    CompiledBody, CompiledProgram, HELPER_FALLBACK, HELPER_SUCCESS, NATIVE_MACHINE_DEPTH,
    NativeChunk, NativeExit, NativeHost, NativeTrap, NativeTrapKind, SLOT_BLOCK_BORROWED,
    SLOT_BLOCK_OBJECT, SLOT_BORROWED, SLOT_INT_LIST_BORROWED, SLOT_INT_LIST_OBJECT,
    SLOT_INT_MAP_BORROWED, SLOT_INT_MAP_OBJECT, SLOT_OBJECT, SLOT_OPAQUE,
    SLOT_SHARED_INT_LIST_BORROWED, SLOT_SHARED_INT_LIST_OBJECT, SLOT_SHARED_INT_MAP_BORROWED,
    SLOT_SHARED_INT_MAP_OBJECT, SLOT_UNINIT, STATUS_CALL, STATUS_FINISHED, STATUS_GUARD_FAILED,
    STATUS_HANDOFF, STATUS_INVALID_PC, STATUS_SPAWN, STATUS_VM_FALLBACK, STATUS_YIELDED,
    ScalarType, TRAP_RAISED, count_transition, direct_stack_floor, stack,
};

struct ExportedWindow {
    body: BodyId,
    pc: u32,
    ownership: Option<CallOwnership>,
    caller: Option<NativeCaller>,
    registers: Vec<i64>,
}

impl CompiledProgram {
    pub fn run_chunk(
        &self,
        state: &mut NativeState,
        host: &mut dyn NativeHost,
        task: TaskKey,
        fuel: u32,
    ) -> Result<(NativeChunk, u32), String> {
        let chunk = self.drive_chunk(state, host, task, fuel);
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
                return Ok((NativeChunk::Yielded, 0));
            }
            let compiled = self.compiled(state.body)?;
            let exit = if let Some((value, tag)) = state.summary.take() {
                NativeExit {
                    value,
                    tag: tag as u32,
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
                        self.enter_call_exit(state, host.depth(), task, active, &exit)?
                    {
                        return Ok((refused, remaining));
                    }
                    remaining -= 1;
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
                STATUS_HANDOFF => continue,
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
            if let Some(chunk) = Self::finished_chunk(compiled, state, host.depth(), active, &exit)?
            {
                return Ok((chunk, remaining));
            }
        }
    }

    #[inline]
    fn enter_machine<'host>(
        &self,
        compiled: &CompiledBody,
        state: &mut NativeState,
        host: &mut (dyn NativeHost + 'host),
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
        let shared = std::ptr::from_mut(&mut *host);
        #[expect(
            clippy::transmute_ptr_to_ptr,
            reason = "only the trait object's lifetime changes, which no pointer cast may do"
        )]
        // SAFETY: only the trait object's lifetime is erased. Helpers reach the host through this
        // pointer only during the entry call below, while `host` stays reborrowed and unused, and
        // the pointer is cleared before `host` is used again.
        let erased = unsafe {
            std::mem::transmute::<*mut (dyn NativeHost + 'host), *mut (dyn NativeHost + 'static)>(
                shared,
            )
        };
        state.host = NonNull::new(erased);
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

    /// The chunk that ends a refused call; `None` when the callee's frame was entered.
    fn enter_call_exit(
        &self,
        state: &mut NativeState,
        depth: &mut CallDepth,
        task: TaskKey,
        active: BodyId,
        exit: &NativeExit,
    ) -> Result<Option<NativeChunk>, String> {
        let target = BodyId(exit.target);
        let callee = self.compiled(target)?;
        state.enter_call(exit, callee.registers);
        match depth.admit() {
            Ok(owner) => {
                state.ownership = Some(CallOwnership::Guest(owner));
                Ok(None)
            }
            Err(refusal) => {
                state.ownership = Some(CallOwnership::Refused);
                Ok(Some(
                    self.refused_call(refusal, task, active, exit.pc, target),
                ))
            }
        }
    }

    /// The chunk for a finished body; `None` when a returning frame continues in its caller.
    fn finished_chunk(
        compiled: &CompiledBody,
        state: &mut NativeState,
        depth: &mut CallDepth,
        active: BodyId,
        exit: &NativeExit,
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
        if i64::from(exit.tag) == SLOT_UNINIT || i64::from(exit.tag) == SLOT_OPAQUE {
            return Ok(Some(NativeChunk::VmFallback));
        }
        if state.finish_call(exit.value, i64::from(exit.tag), depth) {
            return Ok(None);
        }
        let Some(kind) = ScalarType::from_tag(i64::from(exit.tag)) else {
            return Ok(Some(NativeChunk::VmFallback));
        };
        if compiled
            .facts
            .result
            .is_some_and(|expected| expected != kind)
        {
            return Err(format!(
                "body {} returned a different native scalar kind",
                active.0
            ));
        }
        Ok(Some(NativeChunk::Returned(kind.decode(exit.value))))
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

    pub(super) fn enter_call(&mut self, exit: &NativeExit, registers: u32) {
        let mut child = self.register_pool.pop().unwrap_or_default();
        child.clear();
        child.resize(registers as usize * 2, 0);
        for (dst, source) in (exit.start..exit.start + exit.count).enumerate() {
            let at = source as usize * 2;
            child[dst * 2..dst * 2 + 2].copy_from_slice(&self.registers[at..at + 2]);
            self.registers[at + 1] = SLOT_UNINIT;
        }
        let parent = std::mem::replace(&mut self.registers, child);
        self.call_frames.push(NativeCallFrame {
            body: self.body,
            registers: parent,
            call_pc: exit.pc,
            pc: exit.pc + 1,
            dst: exit.dst,
            arg_start: exit.start,
            arg_count: exit.count,
            ownership: self.ownership.take(),
        });
        self.body = BodyId(exit.target);
        self.pc = 0;
        self.summary =
            (exit.tag != SLOT_UNINIT as u32).then_some((exit.value, i64::from(exit.tag)));
    }

    pub(super) fn finish_call(
        &mut self,
        mut value: i64,
        mut tag: i64,
        depth: &mut CallDepth,
    ) -> bool {
        if self.call_frames.is_empty() {
            return false;
        }
        if let Some(reg) = self
            .registers
            .as_chunks::<2>()
            .0
            .iter()
            .position(|slot| slot[0] == value && slot[1] == tag)
        {
            let reg = reg as Reg;
            if self.borrowed(reg) {
                assert!(
                    self.clone_object(reg, reg),
                    "a native returned borrow retains its owner"
                );
                value = self.registers[reg as usize * 2];
                tag = self.registers[reg as usize * 2 + 1];
            }
            self.registers[reg as usize * 2 + 1] = SLOT_UNINIT;
        }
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
        self.pc = frame.pc;
        self.discard_object(frame.dst);
        let at = frame.dst as usize * 2;
        self.registers[at] = value;
        self.registers[at + 1] = tag;
        ownership.retire(depth);
        self.ownership = frame.ownership;
        true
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
            })
            .collect::<Vec<_>>();
        windows.push(ExportedWindow {
            body: self.body,
            pc: self.pc,
            ownership: self.ownership.take(),
            caller: None,
            registers: std::mem::take(&mut self.registers),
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
                slots.push(if let Some((frame, reg)) = origin {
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
            });
            caller = window.caller;
        }
        NativeContinuation { frames }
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
        body: BodyId(caller_body),
        registers,
        call_pc,
        pc: call_pc + 1,
        dst,
        arg_start,
        arg_count,
        ownership: if root { state.ownership.take() } else { None },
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

fn owner_tag(tag: i64) -> Option<i64> {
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
