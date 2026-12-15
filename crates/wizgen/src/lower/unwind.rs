use cranelift::codegen::ir::{FuncRef, MemFlagsData};
use cranelift::module::Module;
use cranelift::prelude::{Block, InstBuilder, Value, types};
use wizexec::compiled::abi;
use wizir::code::{ParamMode, Reg};

use super::body::Emit;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn site(&mut self) -> Value {
        self.b
            .ins()
            .iconst(types::I32, i64::from(self.sites + self.pc as u32))
    }

    pub(super) fn plan(&mut self, plan: u32) -> Block {
        *self
            .unwind
            .entry(plan)
            .or_insert_with(|| self.b.create_block())
    }

    pub(super) fn propagate(&mut self) {
        let block = self.plan(self.body.unwind[self.pc]);
        self.b.ins().jump(block, &[]);
    }

    pub(super) fn raise(&mut self, kind: Value) {
        let site = self.site();
        self.b
            .ins()
            .call(self.runtime.trap, &[self.ctx, kind, site]);
        self.propagate();
    }

    pub(super) fn invalid_if(&mut self, invalid: Value) {
        let trap = self.b.create_block();
        let next = self.b.create_block();
        self.b.ins().brif(invalid, trap, &[], next, &[]);
        self.b.switch_to_block(trap);
        let kind = self
            .b
            .ins()
            .iconst(types::I32, abi::TrapKind::Unreachable as i64);
        self.raise(kind);
        self.b.switch_to_block(next);
    }

    pub(super) fn allocated(&mut self, pointer: Value) {
        let next = self.b.create_block();
        let trace = self.b.create_block();
        self.b.ins().brif(pointer, next, &[], trace, &[]);
        self.b.switch_to_block(trace);
        let site = self.site();
        self.b.ins().call(self.runtime.trace, &[self.ctx, site]);
        self.propagate();
        self.b.switch_to_block(next);
    }

    pub(super) fn status(&mut self, status: Value) {
        let next = self.b.create_block();
        let trace = self.b.create_block();
        self.b.ins().brif(status, trace, &[], next, &[]);
        self.b.switch_to_block(trace);
        let site = self.site();
        self.b.ins().call(self.runtime.trace, &[self.ctx, site]);
        let block = self.plan(
            self.compiler
                .program
                .suspended_plan(self.id, self.pc as u32),
        );
        self.b.ins().jump(block, &[]);
        self.b.switch_to_block(next);
    }

    fn abandon(&mut self, reg: Reg, closer: FuncRef, failed: Value) -> Value {
        let Some(pointer) = self.take(reg) else {
            return failed;
        };
        let call = self.b.ins().call(closer, &[self.ctx, pointer]);
        let status = self.b.inst_results(call)[0];
        let suppress = self.b.create_block();
        let done = self.b.create_block();
        let secondary = self.b.ins().band(failed, status);
        self.b.ins().brif(secondary, suppress, &[], done, &[]);
        self.b.switch_to_block(suppress);
        self.b.ins().call(self.runtime.suppress, &[self.ctx]);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(done);
        self.b.ins().bor(failed, status)
    }

    fn cleanup(&mut self, plan: u32, unwinding: bool) -> Result<Value, String> {
        let plan = &self.compiler.program.cleanups[plan as usize];
        if !plan.vacancies.is_empty() {
            return Err("native list vacancy cleanup is unavailable".to_owned());
        }
        let mut failed = self.b.ins().iconst(types::I32, i64::from(unwinding));
        for drop in &plan.entries {
            if drop.holds_resource {
                failed = self.abandon(drop.slot, self.runtime.cleanup, failed);
            } else {
                self.release(drop.slot);
            }
        }
        if let Some(reg) = plan.retiring {
            failed = self.abandon(reg, self.runtime.retire, failed);
        }
        Ok(failed)
    }

    pub(super) fn clean(&mut self, plan: u32) -> Result<(), String> {
        let failed = self.cleanup(plan, false)?;
        self.status(failed);
        Ok(())
    }

    pub(super) fn entry_failure(&mut self) {
        let mut failed = self.b.ins().iconst(types::I32, 1);
        let retiring = self.compiler.program.cleanups[self.body.unwind[0] as usize].retiring;
        for (i, param) in self.body.params.iter().enumerate().rev() {
            let reg = i as Reg;
            if param.mode == ParamMode::Read {
                continue;
            }
            if param.ownership.holds_resource() {
                let closer = if retiring == Some(reg) {
                    self.runtime.retire
                } else {
                    self.runtime.cleanup
                };
                failed = self.abandon(reg, closer, failed);
            } else {
                self.release(reg);
            }
        }
        self.b.ins().jump(self.failed, &[]);
    }

    pub(super) fn leave(&mut self, results: &[Value]) {
        for reg in self.owners.keys().copied().collect::<Vec<_>>() {
            self.release(reg);
        }
        let depth = self.b.ins().load(
            types::I32,
            MemFlagsData::trusted(),
            self.ctx,
            abi::CONTEXT_DEPTH,
        );
        let depth = self.b.ins().iadd_imm_s(depth, -1);
        self.b
            .ins()
            .store(MemFlagsData::trusted(), depth, self.ctx, abi::CONTEXT_DEPTH);
        self.b.ins().return_(results);
    }

    pub(super) fn exits(&mut self) -> Result<(), String> {
        for (plan, block) in std::mem::take(&mut self.unwind) {
            self.b.switch_to_block(block);
            self.cleanup(plan, true)?;
            self.b.ins().jump(self.failed, &[]);
        }
        self.b.switch_to_block(self.failed);
        let mut results = vec![self.b.ins().iconst(types::I32, i64::from(abi::UNWINDING))];
        for index in 1..self.b.func.signature.returns.len() {
            let ty = self.b.func.signature.returns[index].value_type;
            let zero = match ty {
                types::F32 => self.b.ins().f32const(0.0),
                types::F64 => self.b.ins().f64const(0.0),
                _ => self.b.ins().iconst(ty, 0),
            };
            results.push(zero);
        }
        self.leave(&results);
        Ok(())
    }
}
