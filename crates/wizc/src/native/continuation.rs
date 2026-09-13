use super::*;

impl NativeProgram {
    pub(crate) fn run_chunk(
        &self,
        state: &mut NativeState,
        depth: &mut CallDepth,
        task: TaskKey,
        fuel: u32,
    ) -> Result<(NativeChunk, u32), String> {
        let mut remaining = fuel;
        loop {
            if remaining == 0 {
                return Ok((NativeChunk::Yielded, 0));
            }
            let active = state.body;
            let compiled = self.compiled(active)?;
            let exit = if let Some((value, tag)) = state.summary.take() {
                NativeExit {
                    value,
                    kind: tag as u32,
                    fuel: remaining,
                    ..NativeExit::default()
                }
            } else {
                let mut exit = NativeExit {
                    pc: state.pc,
                    fuel: remaining,
                    ..NativeExit::default()
                };
                let registers = state.registers.as_mut_ptr();
                let state_ptr = std::ptr::from_mut(&mut *state);
                // SAFETY: `entry` has the `NativeFn` ABI and stays executable
                // through `self._module`; all three pointers name live,
                // exclusively accessed storage for this call.
                unsafe { (compiled.entry)(state_ptr, registers, &mut exit) };
                exit
            };
            state.pc = exit.pc;
            remaining = exit.fuel;
            match exit.status {
                STATUS_CALL => {
                    let target = BodyId(exit.target);
                    let callee = self.compiled(target)?;
                    state.enter_call(&exit, callee.registers);
                    match depth.admit() {
                        Ok(owner) => state.ownership = Some(CallOwnership::Guest(owner)),
                        Err(refusal) => {
                            state.ownership = Some(CallOwnership::Refused);
                            let caller = &self.identities[active.0 as usize];
                            let site = FailureSite::Source {
                                module: caller.module,
                                span: self.spans[active.0 as usize][exit.pc as usize],
                            };
                            return Ok((
                                NativeChunk::ResourceLimit(refusal.at(
                                    task,
                                    site,
                                    self.identities[target.0 as usize].clone(),
                                )),
                                remaining,
                            ));
                        }
                    }
                    remaining -= 1;
                    continue;
                }
                STATUS_SPAWN => {
                    return Ok((
                        NativeChunk::Spawn {
                            dst: exit.dst,
                            src: exit.start,
                        },
                        remaining,
                    ));
                }
                STATUS_YIELDED => return Ok((NativeChunk::Yielded, remaining)),
                STATUS_VM_FALLBACK => return Ok((NativeChunk::VmFallback, remaining)),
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
            if let Some(kind) = NativeTrapKind::from_raw(exit.trap) {
                return Ok((
                    NativeChunk::Trapped(NativeTrap {
                        body: BodyId(exit.trap_body),
                        pc: exit.pc,
                        kind,
                    }),
                    remaining,
                ));
            }
            if exit.trap != 0 {
                return Err(format!(
                    "body {} returned unknown native trap {}",
                    active.0, exit.trap
                ));
            }
            if exit.kind as i64 == SLOT_UNINIT || exit.kind as i64 == SLOT_OPAQUE {
                return Ok((NativeChunk::VmFallback, remaining));
            }
            if state.finish_call(exit.value, exit.kind as i64, depth) {
                continue;
            }
            let Some(kind) = ScalarKind::from_tag(exit.kind as i64) else {
                return Ok((NativeChunk::VmFallback, remaining));
            };
            if compiled.result.is_some_and(|expected| expected != kind) {
                return Err(format!(
                    "body {} returned a different native scalar kind",
                    active.0
                ));
            }
            return Ok((NativeChunk::Returned(kind.decode(exit.value)), remaining));
        }
    }
}

impl NativeState {
    pub(super) fn enter_call(&mut self, exit: &NativeExit, registers: u32) {
        let mut child = self.register_pool.pop().unwrap_or_default();
        child.clear();
        child.resize(registers as usize * 2, 0);
        for (dst, source) in (exit.start..exit.start + exit.count).enumerate() {
            let at = source as usize * 2;
            child[dst * 2..dst * 2 + 2].copy_from_slice(&self.registers[at..at + 2]);
            self.registers[at + 1] = SLOT_UNINIT;
        }
        let parent = mem::replace(&mut self.registers, child);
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
        self.summary = (exit.kind != SLOT_UNINIT as u32).then_some((exit.value, exit.kind as i64));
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
        let child = mem::replace(&mut self.registers, frame.registers);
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

    pub(super) fn retire_calls(&mut self, depth: &mut CallDepth) {
        loop {
            for reg in 0..self.register_count() as Reg {
                self.clear_register(reg);
            }
            if let Some(ownership) = self.ownership.take() {
                ownership.retire(depth);
            }
            let Some(frame) = self.call_frames.pop() else {
                break;
            };
            let child = mem::replace(&mut self.registers, frame.registers);
            self.register_pool.push(child);
            self.body = frame.body;
            self.ownership = frame.ownership;
        }
        self.summary = None;
    }

    pub(crate) fn take_spawn(&mut self, dst: Reg, src: Reg) -> Option<NativeSpawn> {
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
            captures: closure.captures,
            caller_body: self.body,
            pc: self.pc,
            dst,
        })
    }

    pub(crate) fn publish_spawn(&mut self, dst: Reg) -> NativePendingHandle {
        if self.materialize_elided_allocations {
            let handle = Heap::new(RefCell::new(TaskResult::Cancelled));
            self.write_object(dst, GuestValue::Task(handle.clone()));
            NativePendingHandle::Heap(handle)
        } else {
            let handle = NativeScalarTask::new(self.task_arena.clone());
            self.write_native_object(dst, NativeObject::ScalarTask(handle.clone()));
            NativePendingHandle::Compact(handle)
        }
    }

    pub(crate) fn resume_spawn(&mut self, pc: u32) {
        self.pc = pc;
    }

    pub(crate) fn into_continuation(mut self) -> NativeContinuation {
        let mut windows = mem::take(&mut self.call_frames)
            .into_iter()
            .map(|frame| {
                (
                    frame.body,
                    frame.pc,
                    frame.ownership,
                    Some(NativeCaller {
                        body: frame.body,
                        call_pc: frame.call_pc,
                        pc: frame.pc,
                        dst: frame.dst,
                        arg_start: frame.arg_start,
                        arg_count: frame.arg_count,
                    }),
                    frame.registers,
                )
            })
            .collect::<Vec<_>>();
        windows.push((
            self.body,
            self.pc,
            self.ownership.take(),
            None,
            mem::take(&mut self.registers),
        ));
        let mut owners = HashMap::new();
        for (frame, (_, _, _, _, registers)) in windows.iter().enumerate() {
            for (reg, slot) in registers.as_chunks::<2>().0.iter().enumerate() {
                if owned_tag(slot[1]) {
                    owners
                        .entry((slot[1], slot[0]))
                        .or_insert((frame, reg as Reg));
                }
            }
        }
        let origins = windows
            .iter()
            .map(|(_, _, _, _, registers)| {
                registers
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
        for ((body, pc, ownership, next_caller, registers), origins) in
            windows.into_iter().zip(origins)
        {
            self.registers = registers;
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
                body,
                pc,
                ownership,
                caller,
                slots,
            });
            caller = next_caller;
        }
        NativeContinuation { frames }
    }
}

fn owner_tag(tag: i64) -> Option<i64> {
    Some(match tag {
        SLOT_BORROWED => SLOT_OBJECT,
        SLOT_INT_LIST_BORROWED => SLOT_INT_LIST_OBJECT,
        SLOT_SHARED_INT_LIST_BORROWED => SLOT_SHARED_INT_LIST_OBJECT,
        SLOT_INT_MAP_BORROWED => SLOT_INT_MAP_OBJECT,
        SLOT_SHARED_INT_MAP_BORROWED => SLOT_SHARED_INT_MAP_OBJECT,
        SLOT_PACKED_BORROWED => SLOT_PACKED_OBJECT,
        SLOT_SHARED_PACKED_BORROWED => SLOT_SHARED_PACKED_OBJECT,
        SLOT_TREE_BORROWED => SLOT_TREE_OBJECT,
        _ => return None,
    })
}

fn owned_tag(tag: i64) -> bool {
    matches!(
        tag,
        SLOT_OBJECT
            | SLOT_INT_LIST_OBJECT
            | SLOT_SHARED_INT_LIST_OBJECT
            | SLOT_INT_MAP_OBJECT
            | SLOT_SHARED_INT_MAP_OBJECT
            | SLOT_PACKED_OBJECT
            | SLOT_SHARED_PACKED_OBJECT
            | SLOT_TREE_OBJECT
    )
}

#[cfg(test)]
mod tests;
