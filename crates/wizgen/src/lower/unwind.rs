use cranelift::codegen::ir::FuncRef;
use cranelift::module::Module;
use cranelift::prelude::{Block, FunctionBuilder, InstBuilder, Type as Machine, Value, types};
use wizexec::compiled::abi;
use wizir::code::{ParamMode, Reg, Root};

use super::body::Emit;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn site(&mut self) -> Value {
        self.site_at(self.pc)
    }

    pub(super) fn site_at(&mut self, pc: usize) -> Value {
        self.b.ins().iconst(
            types::I32,
            i64::from(
                self.guest
                    .map_or(abi::SiteId::CALLER.0, |guest| guest.sites + pc as u32),
            ),
        )
    }

    /// The site of a frame that has run nothing: its body.
    pub(super) fn entry_site(&mut self) -> Value {
        let guest = self.guest();
        let site = guest.sites + guest.body.code.len() as u32;
        self.b.ins().iconst(types::I32, i64::from(site))
    }

    pub(super) fn plan(&mut self, plan: u32) -> Block {
        self.scoped_plan(plan, self.typing.scope(self.pc))
    }

    fn scoped_plan(&mut self, plan: u32, scope: Option<usize>) -> Block {
        *self
            .unwind
            .entry((plan, scope))
            .or_insert_with(|| self.b.create_block())
    }

    pub(super) fn failure_block(&mut self) -> Block {
        if let Some(guest) = self.guest {
            self.plan(guest.body.unwind[self.pc])
        } else {
            self.failed
        }
    }

    pub(super) fn propagate(&mut self) {
        let block = self.failure_block();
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
        self.trap_if(invalid, abi::TrapKind::Unreachable);
    }

    pub(super) fn trap_if(&mut self, invalid: Value, kind: abi::TrapKind) {
        let trap = self.b.create_block();
        let next = self.b.create_block();
        self.b.ins().brif(invalid, trap, &[], next, &[]);
        self.b.switch_to_block(trap);
        let kind = self.b.ins().iconst(types::I32, kind as i64);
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
        self.suspended_failure();
        self.b.switch_to_block(next);
    }

    pub(super) fn suspended_failure(&mut self) {
        let block = if let Some(guest) = self.guest {
            self.plan(
                self.compiler
                    .program
                    .suspended_plan(guest.instance.body, self.pc as u32),
            )
        } else {
            self.failed
        };
        self.b.ins().jump(block, &[]);
    }

    pub(super) fn abandon(&mut self, reg: Reg, closer: FuncRef, failed: Value) -> Value {
        let Some(pointer) = self.take(reg) else {
            return failed;
        };
        self.abandon_pointer(pointer, closer, failed)
    }

    pub(super) fn abandon_returned(&mut self, pointer: Value) {
        let failed = self.b.ins().iconst(types::I32, i64::from(abi::UNWINDING));
        self.abandon_pointer(pointer, self.runtime.cleanup, failed);
    }

    fn abandon_pointer(&mut self, pointer: Value, closer: FuncRef, failed: Value) -> Value {
        let call = self.b.ins().call(closer, &[self.ctx, pointer]);
        let status = self.b.inst_results(call)[0];
        self.merge_status(failed, status)
    }

    pub(super) fn merge_status(&mut self, failed: Value, status: Value) -> Value {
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

    /// The closes run at the site of instruction `released`, or, without one, where the failure on its way out left.
    pub(super) fn collect_retired(
        &mut self,
        failed: Option<Value>,
        released: Option<usize>,
    ) -> Option<Value> {
        if !self.compiler.channels {
            return failed;
        }
        let pending = self.context_word(abi::CONTEXT_RETIRED);
        let check = self.b.create_block();
        let done = self.b.create_block();
        if failed.is_some() {
            self.b.append_block_param(done, types::I32);
        }
        let carried = failed.map(Into::into);
        self.b
            .ins()
            .brif(pending, check, &[], done, carried.as_slice());
        self.b.switch_to_block(check);
        self.b.set_cold_block(check);
        let previous = released.and_then(|pc| self.link_caller_at(pc));
        let call = self.b.ins().call(self.runtime.collect, &[self.ctx]);
        let status = self.b.inst_results(call)[0];
        self.unlink_caller(previous);
        if let Some(failed) = failed {
            let next = self.merge_status(failed, status);
            self.b.ins().jump(done, &[next.into()]);
        } else {
            let trace = self.b.create_block();
            self.b.ins().brif(status, trace, &[], done, &[]);
            self.b.switch_to_block(trace);
            let site = self.site_at(released.expect("a release between instructions"));
            self.b.ins().call(self.runtime.trace, &[self.ctx, site]);
            self.propagate();
        }
        self.b.switch_to_block(done);
        failed.map(|_| self.b.block_params(done)[0])
    }

    fn scope_call(&mut self, action: abi::ScopeAction, pc: usize) -> Value {
        let site = self.site_at(pc);
        let action = self.b.ins().iconst(types::I32, action as i64);
        let call = self
            .b
            .ins()
            .call(self.runtime.scope, &[self.ctx, action, site]);
        self.b.inst_results(call)[0]
    }

    pub(super) fn scope(&mut self, action: abi::ScopeAction) -> Result<(), String> {
        let scope = match action {
            abi::ScopeAction::Enter => self.typing.scope(self.pc),
            abi::ScopeAction::Exit => self.typing.scope(
                self.typing
                    .scope(self.pc)
                    .ok_or("scope exit without entry")?,
            ),
            abi::ScopeAction::Unwind => unreachable!(),
        };
        let previous = self.link_caller();
        let status = self.scope_call(action, self.pc);
        self.unlink_caller(previous);
        let next = self.b.create_block();
        let refused = self.b.create_block();
        self.b.ins().brif(status, refused, &[], next, &[]);
        self.b.switch_to_block(refused);
        let site = self.site();
        self.b.ins().call(self.runtime.trace, &[self.ctx, site]);
        let failed = self.scoped_plan(self.guest().body.unwind[self.pc], scope);
        self.b.ins().jump(failed, &[]);
        self.b.switch_to_block(next);
        Ok(())
    }

    fn retire_scopes(
        &mut self,
        scope: &mut Option<usize>,
        before: Option<Reg>,
        mut failed: Value,
    ) -> Value {
        while let Some(entry) = *scope {
            let plan = self.guest().body.unwind[entry];
            let owners = &self.compiler.program.cleanups[plan as usize].entries;
            if before.is_some_and(|reg| !owners.iter().any(|owner| owner.slot == reg)) {
                break;
            }
            let status = self.scope_call(abi::ScopeAction::Unwind, entry);
            failed = self.merge_status(failed, status);
            *scope = self.typing.scope(entry);
        }
        failed
    }

    fn cleanup(
        &mut self,
        plan: u32,
        unwinding: bool,
        mut scope: Option<usize>,
    ) -> Result<Value, String> {
        let plan = &self.compiler.program.cleanups[plan as usize];
        let mut failed = self.b.ins().iconst(types::I32, i64::from(unwinding));
        let released = (!unwinding).then_some(self.pc);
        for drop in &plan.entries {
            failed = self
                .collect_retired(Some(failed), released)
                .expect("cleanup status");
            failed = self.retire_scopes(&mut scope, Some(drop.slot), failed);
            for &place in &plan.vacancies {
                if place.root == Root::Local(drop.slot) {
                    failed = self.retire_index(place, failed)?;
                }
            }
            if unwinding && let Some(binding) = self.guest().body.shadowed_by(drop.slot) {
                self.release(binding);
            }
            if drop.holds_resource {
                let previous = if unwinding { None } else { self.link_caller() };
                failed = self.abandon(drop.slot, self.runtime.cleanup, failed);
                self.unlink_caller(previous);
            } else {
                self.release(drop.slot);
            }
        }
        failed = self
            .collect_retired(Some(failed), released)
            .expect("cleanup status");
        failed = self.retire_scopes(&mut scope, None, failed);
        if let Some(reg) = plan.retiring {
            let previous = if unwinding { None } else { self.link_caller() };
            failed = self.abandon(reg, self.runtime.retire, failed);
            self.unlink_caller(previous);
        }
        for &place in &plan.vacancies {
            if !plan
                .entries
                .iter()
                .any(|drop| place.root == Root::Local(drop.slot))
            {
                failed = self.retire_index(place, failed)?;
            }
        }
        Ok(failed)
    }

    pub(super) fn clean(&mut self, plan: u32) -> Result<(), String> {
        let failed = self.cleanup(plan, false, None)?;
        self.status(failed);
        Ok(())
    }

    pub(super) fn entry_failure(&mut self, entered: bool) {
        let mut failed = self.b.ins().iconst(types::I32, 1);
        for (i, param) in self.guest().body.params.iter().enumerate().rev() {
            let reg = i as Reg;
            if param.mode == ParamMode::Read {
                continue;
            }
            if param.ownership.holds_resource() {
                let closer = if entered && self.guest().body.retires_argument {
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

    pub(super) fn exits(&mut self) -> Result<(), String> {
        for ((plan, scope), block) in std::mem::take(&mut self.unwind) {
            self.b.switch_to_block(block);
            self.cleanup(plan, true, scope)?;
            self.b.ins().jump(self.failed, &[]);
        }
        self.b.switch_to_block(self.failed);
        if self.guest.is_none() {
            for reg in self.owners.registers().rev().collect::<Vec<_>>() {
                if let Some(owner) = self.take_register(reg) {
                    self.abandon_returned(owner);
                }
            }
        }
        let mut results = vec![self.b.ins().iconst(types::I32, i64::from(abi::UNWINDING))];
        for index in 1..self.b.func.signature.returns.len() {
            let ty = self.b.func.signature.returns[index].value_type;
            results.push(zero(&mut self.b, ty));
        }
        self.leave(&results);
        self.finish_owners()
    }
}

pub(super) fn zero(b: &mut FunctionBuilder<'_>, ty: Machine) -> Value {
    match ty {
        types::F32 => b.ins().f32const(0.0),
        types::F64 => b.ins().f64const(0.0),
        _ => b.ins().iconst(ty, 0),
    }
}
