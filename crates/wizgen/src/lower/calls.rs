use cranelift::codegen::ir::{MemFlagsData, StackSlotData, StackSlotKind};
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Value, types};
use wizexec::compiled::abi;
use wizir::code::{BodyId, Op, ParamMode, Reg, Shape, Type};

use super::body::Emit;
use super::signatures::parts;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn context_word(&mut self, offset: i32) -> Value {
        self.b
            .ins()
            .load(types::I32, MemFlagsData::trusted(), self.ctx, offset)
    }

    pub(super) fn link_caller(&mut self) -> Option<Value> {
        self.link_caller_at(self.pc)
    }

    pub(super) fn link_caller_at(&mut self, pc: usize) -> Option<Value> {
        if !self.compiler.tasks || self.guest.is_none() {
            return None;
        }
        let slot = *self.caller.get_or_insert_with(|| {
            self.b.create_sized_stack_slot(StackSlotData::new(
                StackSlotKind::ExplicitSlot,
                size_of::<abi::Caller>() as u32,
                3,
            ))
        });
        let previous = self.b.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            self.ctx,
            abi::CONTEXT_CALLER,
        );
        let site = self.site_at(pc);
        let frame = self.b.ins().stack_addr(types::I64, slot, 0);
        self.b.ins().store(
            MemFlagsData::trusted(),
            previous,
            frame,
            std::mem::offset_of!(abi::Caller, previous) as i32,
        );
        self.b.ins().store(
            MemFlagsData::trusted(),
            site,
            frame,
            std::mem::offset_of!(abi::Caller, site) as i32,
        );
        self.b.ins().store(
            MemFlagsData::trusted(),
            frame,
            self.ctx,
            abi::CONTEXT_CALLER,
        );
        Some(previous)
    }

    pub(super) fn unlink_caller(&mut self, previous: Option<Value>) {
        if let Some(previous) = previous {
            self.b.ins().store(
                MemFlagsData::trusted(),
                previous,
                self.ctx,
                abi::CONTEXT_CALLER,
            );
        }
    }

    fn admission(&mut self, mode: abi::Admission) {
        let value = self.b.ins().iconst(types::I32, mode as i64);
        self.b.ins().store(
            MemFlagsData::trusted(),
            value,
            self.ctx,
            abi::CONTEXT_ADMISSION,
        );
    }

    pub(super) fn synthetic(&mut self) {
        self.admission(abi::Admission::Synthetic);
    }

    pub(super) fn require_frame(&mut self) {
        let floor = self.b.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            self.ctx,
            abi::CONTEXT_FLOOR,
        );
        let sp = self.b.ins().get_stack_pointer(types::I64);
        let room = self.b.ins().icmp(IntCC::UnsignedGreaterThan, sp, floor);
        let ready = self.b.create_block();
        let failed = self.b.create_block();
        self.b.ins().brif(room, ready, &[], failed, &[]);
        self.b.switch_to_block(failed);
        self.b.set_cold_block(failed);
        let site = self.site();
        self.b
            .ins()
            .call(self.runtime.stack_exhausted, &[self.ctx, site]);
        self.propagate();
        self.b.switch_to_block(ready);
    }

    fn stack_budget(&mut self) -> (Value, Value) {
        let flags = MemFlagsData::trusted();
        let counter = self
            .b
            .ins()
            .load(types::I64, flags, self.ctx, abi::CONTEXT_MEMORY);
        let remaining = self
            .b
            .ins()
            .load(types::I64, flags, counter, abi::MEMORY_REMAINING);
        (counter, remaining)
    }

    fn admit_stack(&mut self, admission: Value) {
        let Some((caller, charge)) = self.caller_stack else {
            return;
        };
        let sp = self.b.ins().get_stack_pointer(types::I64);
        let bytes = self.b.ins().isub(caller, sp);
        let cleanup =
            self.b
                .ins()
                .icmp_imm_s(IntCC::Equal, admission, abi::Admission::Cleanup as i64);
        let zero = self.b.ins().iconst(types::I64, 0);
        let bytes = self.b.ins().select(cleanup, zero, bytes);
        let (counter, remaining) = self.stack_budget();
        let exceeded = self
            .b
            .ins()
            .icmp(IntCC::UnsignedGreaterThan, bytes, remaining);
        let refused = self.b.create_block();
        let entered = self.b.create_block();
        self.b.ins().brif(exceeded, refused, &[], entered, &[]);
        self.b.switch_to_block(refused);
        self.b.set_cold_block(refused);
        let site = self.entry_site();
        self.b
            .ins()
            .call(self.runtime.memory, &[self.ctx, bytes, site]);
        self.entry_failure(false);
        self.b.switch_to_block(entered);
        self.b.def_var(charge, bytes);
        let remaining = self.b.ins().isub(remaining, bytes);
        self.b.ins().store(
            MemFlagsData::trusted(),
            remaining,
            counter,
            abi::MEMORY_REMAINING,
        );
        self.b.ins().store(
            MemFlagsData::trusted(),
            sp,
            self.ctx,
            abi::CONTEXT_STACK_CURSOR,
        );
    }

    pub(super) fn release_stack(&mut self) {
        let Some((caller, charge)) = self.caller_stack else {
            return;
        };
        let flags = MemFlagsData::trusted();
        let bytes = self.b.use_var(charge);
        let (counter, remaining) = self.stack_budget();
        let minimum = self
            .b
            .ins()
            .load(types::I64, flags, counter, abi::MEMORY_MINIMUM);
        let minimum = self.b.ins().umin(minimum, remaining);
        self.b
            .ins()
            .store(flags, minimum, counter, abi::MEMORY_MINIMUM);
        let remaining = self.b.ins().iadd(remaining, bytes);
        self.b
            .ins()
            .store(flags, remaining, counter, abi::MEMORY_REMAINING);
        self.b
            .ins()
            .store(flags, caller, self.ctx, abi::CONTEXT_STACK_CURSOR);
    }

    pub(super) fn enter(&mut self) -> Result<(), String> {
        let admission = self.context_word(abi::CONTEXT_ADMISSION);
        self.admission(abi::Admission::Guest);
        let guest = self
            .b
            .ins()
            .icmp_imm_s(IntCC::Equal, admission, abi::Admission::Guest as i64);
        let charge = self.b.ins().uextend(types::I32, guest);
        let depth = self.b.ins().iadd(self.caller_depth, charge);
        let limit = self.context_word(abi::CONTEXT_DEPTH_LIMIT);
        let exceeded = self.b.ins().icmp(IntCC::UnsignedGreaterThan, depth, limit);
        let refused = self.b.create_block();
        let entered = self.b.create_block();
        self.b.ins().brif(exceeded, refused, &[], entered, &[]);
        self.b.switch_to_block(refused);
        let site = self.entry_site();
        self.b.ins().call(self.runtime.depth, &[self.ctx, site]);
        self.entry_failure(false);
        self.b.switch_to_block(entered);
        self.admit_stack(admission);
        self.b
            .ins()
            .store(MemFlagsData::trusted(), depth, self.ctx, abi::CONTEXT_DEPTH);
        let tick =
            self.b
                .ins()
                .icmp_imm_s(IntCC::NotEqual, admission, abi::Admission::Synthetic as i64);
        let tick = self.b.ins().uextend(types::I32, tick);
        self.bind_environment()?;
        let site = self.entry_site();
        self.consume_fuel(tick, admission, site);
        Ok(())
    }

    pub(super) fn checkpoint(&mut self) {
        let zero = self.b.ins().iconst(types::I32, 0);
        self.reach_checkpoint(zero);
    }

    pub(super) fn charge_iteration(&mut self) {
        let one = self.b.ins().iconst(types::I32, 1);
        self.reach_checkpoint(one);
    }

    fn reach_checkpoint(&mut self, tick: Value) {
        let inside = self
            .b
            .ins()
            .iconst(types::I32, abi::Admission::Cleanup as i64);
        let site = self.site();
        self.consume_fuel(tick, inside, site);
    }

    fn consume_fuel(&mut self, tick: Value, entry: Value, site: Value) {
        let interrupt = self.context_word(abi::CONTEXT_INTERRUPT);
        let fuel = self.context_word(abi::CONTEXT_FUEL);
        let left = self.b.ins().isub(fuel, tick);
        self.b
            .ins()
            .store(MemFlagsData::trusted(), left, self.ctx, abi::CONTEXT_FUEL);
        let empty = self.b.ins().icmp_imm_s(IntCC::Equal, left, 0);
        let empty = self.b.ins().uextend(types::I32, empty);
        let needed = self.b.ins().bor(interrupt, empty);
        let check = self.b.create_block();
        let done = self.b.create_block();
        self.b.ins().brif(needed, check, &[], done, &[]);
        self.b.switch_to_block(check);
        let call = self
            .b
            .ins()
            .call(self.runtime.checkpoint, &[self.ctx, site, entry]);
        let status = self.b.inst_results(call)[0];
        let plan = self.failure_block();
        self.b.ins().brif(status, plan, &[], done, &[]);
        self.b.switch_to_block(done);
    }

    pub(super) fn call(
        &mut self,
        dst: Reg,
        target: BodyId,
        start: Reg,
        count: u32,
        writes: u32,
    ) -> Result<(), String> {
        let program = self.compiler.program;
        let callee = program.body(target);
        if callee.params.len() != count as usize || callee.site.is_some() {
            return Err(format!("invalid direct call to {}", callee.name));
        }
        let id = self.compiler.declare(target)?;
        let function = self.compiler.module.declare_func_in_func(id, self.b.func);
        if self.guest.is_some() {
            self.require_frame();
        }
        let mut writebacks = self.direct_updates(callee, start, writes)?;
        let bottom = matches!(program.types.get(callee.result), Some(Shape::Never));
        let layout = if bottom {
            None
        } else {
            Some(self.result_layout()?)
        };
        let returned_layout = if bottom {
            None
        } else {
            Some(self.compiler.layout(callee.result)?)
        };
        let width = returned_layout.map_or(0, |id| parts(self.compiler.layouts.layout(id)).len());
        let mut converted = self.prepare_arguments(callee, start, &writebacks)?;
        let mut borrowed = Vec::new();
        let mut offset = 1 + width;
        let mut args = vec![self.ctx];
        let mut lent = Vec::new();
        for (i, param) in callee.params.iter().enumerate() {
            if param.mode == ParamMode::Inout {
                let update = writebacks
                    .iter_mut()
                    .find(|u| u.param == i as Reg)
                    .ok_or("missing inout writeback")?;
                let param_layout = self
                    .compiler
                    .layout(callee.entry[i].id().ok_or("untyped inout")?)?;
                args.extend(self.pass_update(
                    update,
                    converted[i].take(),
                    param_layout,
                    &mut offset,
                )?);
                continue;
            }
            let reg = start + i as u32;
            if let Some(values) = converted[i].take() {
                if let Type::Lent(ty) = callee.entry[i] {
                    let id = self.compiler.layout(ty)?;
                    if self.counted_layout(id) {
                        borrowed.push(values[0]);
                    }
                    lent.push(reg);
                } else {
                    self.release(reg);
                }
                args.extend(values);
                continue;
            }
            let values = self.read(reg)?;
            if matches!(callee.entry[i], Type::Lent(_)) {
                lent.push(reg);
            } else if matches!(self.typing.before(self.pc, reg), Some(Type::Lent(_))) {
                let id = self.read_layout(reg)?;
                if self.counted_layout(id) {
                    self.retain(values[0]);
                }
            } else {
                self.take(reg);
            }
            args.extend(values);
        }
        if self.guest.is_some_and(|guest| {
            matches!(
                guest.body.code[self.pc],
                Op::ConstRef(..) | Op::CallDefault(..)
            )
        }) {
            self.synthetic();
        }
        let previous = self.link_caller();
        let call = self.b.ins().call(function, &args);
        self.unlink_caller(previous);
        let returned = self.b.inst_results(call).to_vec();
        for pointer in borrowed {
            self.release_pointer(pointer);
        }
        for reg in lent {
            self.release(reg);
        }
        self.status(returned[0]);
        let Some(layout) = layout else {
            let kind = self
                .b
                .ins()
                .iconst(types::I32, abi::TrapKind::Unreachable as i64);
            self.raise(kind);
            return Ok(());
        };
        self.deliver(
            dst,
            &writebacks,
            &returned,
            returned_layout.expect("returning call"),
            layout,
        )
    }

    pub(super) fn finish(&mut self, reg: Reg) -> Result<(), String> {
        let mut results = vec![self.b.ins().iconst(types::I32, i64::from(abi::RETURNED))];
        let values = self.read(reg)?;
        if self
            .guest()
            .body
            .params
            .get(reg as usize)
            .is_some_and(|p| p.mode == ParamMode::Inout)
        {
            let layout = self.read_layout(reg)?;
            if !matches!(
                self.compiler.layouts.layout(layout).form,
                super::layouts::Form::Scalar(_)
            ) {
                self.retain(values[0]);
            }
        } else {
            self.take(reg);
        }
        results.extend(values);
        for (i, param) in self.guest().body.params.iter().enumerate() {
            if param.mode == ParamMode::Inout {
                let ty = self.parameter(i)?.id().ok_or("untyped inout")?;
                results.extend(self.read_as(i as Reg, ty)?);
                self.take(i as Reg);
            }
        }
        self.leave(&results);
        Ok(())
    }
}
