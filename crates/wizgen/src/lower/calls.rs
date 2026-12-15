use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Value, types};
use wizexec::compiled::abi;
use wizir::code::{BodyId, Mode, ParamMode, Reg, Shape, Type};

use super::body::Emit;
use super::places::Location;
use super::signatures::parts;

impl<M: Module> Emit<'_, '_, '_, M> {
    fn context_word(&mut self, offset: i32) -> Value {
        self.b
            .ins()
            .load(types::I32, MemFlagsData::trusted(), self.ctx, offset)
    }

    pub(super) fn enter(&mut self) {
        let depth = self.context_word(abi::CONTEXT_DEPTH);
        let depth = self.b.ins().iadd_imm_s(depth, 1);
        self.b
            .ins()
            .store(MemFlagsData::trusted(), depth, self.ctx, abi::CONTEXT_DEPTH);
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
        self.checkpoint(false);
    }

    pub(super) fn checkpoint(&mut self, tick: bool) {
        let mut needed = self.context_word(abi::CONTEXT_INTERRUPT);
        if tick {
            let fuel = self.context_word(abi::CONTEXT_FUEL);
            let left = self.b.ins().iadd_imm_s(fuel, -1);
            self.b
                .ins()
                .store(MemFlagsData::trusted(), left, self.ctx, abi::CONTEXT_FUEL);
            let empty = self.b.ins().icmp_imm_s(IntCC::Equal, left, 0);
            let empty = self.b.ins().uextend(types::I32, empty);
            needed = self.b.ins().bor(needed, empty);
        }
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
        let plan = self.plan(self.body.unwind[self.pc]);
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
        self.checkpoint(true);
        let mut writebacks = Vec::new();
        for (i, param) in callee.params.iter().enumerate() {
            if param.mode == ParamMode::Inout {
                let write = program.writebacks[writes as usize]
                    .iter()
                    .find(|write| write.param == i as u32)
                    .ok_or("missing inout writeback")?;
                let target = self.project(write.source.place, true)?;
                writebacks.push((target, write.source.mode == Mode::Copy));
            }
        }
        let mut destinations = writebacks.iter().copied();
        let mut args = vec![self.ctx];
        let mut lent = Vec::new();
        for (i, param) in callee.params.iter().enumerate() {
            if param.mode == ParamMode::Inout {
                let (target, copy) = destinations.next().ok_or("missing inout destination")?;
                let values = self.load_target(target)?;
                if self.counted_layout(target.layout) {
                    if copy {
                        self.retain(values[0]);
                    } else {
                        match target.location {
                            Location::Register(reg) => {
                                self.take(reg);
                            }
                            Location::Memory(address) => {
                                let empty = self.b.ins().iconst(types::I64, 0);
                                self.b
                                    .ins()
                                    .store(MemFlagsData::trusted(), empty, address, 0);
                            }
                            Location::Window(_) => {
                                return Err(
                                    "native slice replacement needs a backing sequence".to_owned()
                                );
                            }
                        }
                    }
                }
                args.extend(values);
                continue;
            }
            let reg = start + i as u32;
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
        let call = self.b.ins().call(function, &args);
        let returned = self.b.inst_results(call).to_vec();
        for reg in lent {
            self.release(reg);
        }
        self.status(returned[0]);
        let bottom = matches!(program.types.get(callee.result), Some(Shape::Never));
        if bottom {
            let kind = self
                .b
                .ins()
                .iconst(types::I32, abi::TrapKind::Unreachable as i64);
            self.raise(kind);
            return Ok(());
        }
        let layout = self.result_layout()?;
        let width = parts(self.compiler.layouts.layout(layout)).len();
        let mut next = 1 + width;
        for (target, copy) in writebacks {
            let width = parts(self.compiler.layouts.layout(target.layout)).len();
            if copy && self.counted_layout(target.layout) {
                let previous = self.load_target(target)?;
                self.release_pointer(previous[0]);
            }
            self.store_target(target, &returned[next..next + width])?;
            next += width;
        }
        self.write(dst, &returned[1..][..width])
    }

    pub(super) fn finish(&mut self, reg: Reg) -> Result<(), String> {
        let mut results = vec![self.b.ins().iconst(types::I32, i64::from(abi::RETURNED))];
        let values = self.read(reg)?;
        if self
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
        for (i, param) in self.body.params.iter().enumerate() {
            if param.mode == ParamMode::Inout {
                let ty = self.body.entry[i].id().ok_or("untyped inout")?;
                results.extend(self.read_as(i as Reg, ty)?);
                self.take(i as Reg);
            }
        }
        self.leave(&results);
        Ok(())
    }
}
