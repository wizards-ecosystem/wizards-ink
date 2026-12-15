use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Value, types};
use wizexec::compiled::abi;
use wizir::code::{BodyId, Mode, Op, ParamMode, Reg, Shape, Type, Writeback};

use super::body::Emit;
use super::places::Target;
use super::signatures::parts;

impl<M: Module> Emit<'_, '_, '_, M> {
    fn context_word(&mut self, offset: i32) -> Value {
        self.b
            .ins()
            .load(types::I32, MemFlagsData::trusted(), self.ctx, offset)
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
        let site = self.site();
        self.b.ins().call(self.runtime.depth, &[self.ctx, site]);
        self.entry_failure();
        self.b.switch_to_block(entered);
        self.b
            .ins()
            .store(MemFlagsData::trusted(), depth, self.ctx, abi::CONTEXT_DEPTH);
        let tick =
            self.b
                .ins()
                .icmp_imm_s(IntCC::NotEqual, admission, abi::Admission::Synthetic as i64);
        let tick = self.b.ins().uextend(types::I32, tick);
        self.bind_environment()?;
        self.consume_fuel(tick);
        Ok(())
    }

    pub(super) fn checkpoint(&mut self) {
        let one = self.b.ins().iconst(types::I32, 1);
        self.consume_fuel(one);
    }

    fn consume_fuel(&mut self, tick: Value) {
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
        let site = self.site();
        let call = self
            .b
            .ins()
            .call(self.runtime.checkpoint, &[self.ctx, site]);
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
        let mut writebacks = Vec::new();
        for &write in &program.writebacks[writes as usize] {
            let target = self.project(write.source.place, true)?;
            writebacks.push((target, write, 0usize));
        }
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
        if !writebacks.is_empty()
            && let (Some(source), Some(target)) = (returned_layout, layout)
            && !self.compatible(source, target)
        {
            return Err("erased result requires adapted writebacks".to_owned());
        }
        let mut converted = self.prepare_arguments(callee, start)?;
        let mut borrowed = Vec::new();
        let mut offset = 1 + width;
        let mut args = vec![self.ctx];
        let mut lent = Vec::new();
        for (i, param) in callee.params.iter().enumerate() {
            if param.mode == ParamMode::Inout {
                let (destination, write, output) = writebacks
                    .iter_mut()
                    .find(|(_, write, _)| write.param == i as u32)
                    .ok_or("missing inout writeback")?;
                let target = *destination;
                let param_layout = self
                    .compiler
                    .layout(callee.entry[i].id().ok_or("untyped inout parameter")?)?;
                if !self.compatible(target.layout, param_layout) {
                    return Err("erased inout requires an adapted writeback".to_owned());
                }
                let values = self.load_target(target)?;
                *output = offset;
                offset += values.len();
                if self.counted_layout(target.layout) {
                    if write.source.mode == Mode::Copy {
                        self.retain(values[0]);
                    } else {
                        self.move_out(target, values[0]);
                    }
                }
                args.extend(values);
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
        let call = self.b.ins().call(function, &args);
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
        for (index, &(target, write, start)) in writebacks.iter().enumerate() {
            let size = parts(self.compiler.layouts.layout(target.layout)).len();
            let values = &returned[start..start + size];
            if let Some(window) = target.window {
                let failed = self.b.create_block();
                self.splice(target.backing(), window, values, failed)?;
                self.release_pointer(values[0]);
                let done = self.b.create_block();
                self.b.ins().jump(done, &[]);
                self.b.switch_to_block(failed);
                self.b.set_cold_block(failed);
                self.failed_delivery(&writebacks[index..], &returned, layout);
                self.b.switch_to_block(done);
            } else {
                if write.source.mode == Mode::Copy && self.counted_layout(target.layout) {
                    let previous = self.load_target(target)?;
                    self.release_pointer(previous[0]);
                }
                self.store_target(target, values)?;
            }
        }
        self.deliver_result(
            dst,
            returned_layout.expect("returning call"),
            &returned[1..][..width],
            layout,
        )
    }

    fn failed_delivery(
        &mut self,
        pending: &[(Target, Writeback, usize)],
        returned: &[Value],
        result: abi::LayoutId,
    ) {
        let depth = self.context_word(abi::CONTEXT_DEPTH);
        let occupied = self.b.ins().iadd_imm_s(depth, 1);
        self.b.ins().store(
            MemFlagsData::trusted(),
            occupied,
            self.ctx,
            abi::CONTEXT_DEPTH,
        );
        for &(target, _, start) in pending.iter().rev() {
            if self.counted_layout(target.layout) {
                self.abandon_returned(returned[start]);
            }
        }
        if self.counted_layout(result) {
            self.abandon_returned(returned[1]);
        }
        self.b
            .ins()
            .store(MemFlagsData::trusted(), depth, self.ctx, abi::CONTEXT_DEPTH);
        let plan = self.plan(pending[0].1.return_plan);
        self.b.ins().jump(plan, &[]);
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
                let ty = self.guest().body.entry[i].id().ok_or("untyped inout")?;
                results.extend(self.read_as(i as Reg, ty)?);
                self.take(i as Reg);
            }
        }
        self.leave(&results);
        Ok(())
    }
}
