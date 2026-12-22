use std::cell::RefCell;

use wizexec::interp::value::{ClosureValue, Heap, TaskResult, Value};
use wizexec::runtime::observations::{Kind, Supervision};
pub(super) use wizexec::scheduler::is_contained;
use wizexec::scheduler::{fault_value, restart_limit};
use wizir::code::Reg;

use super::tasks::{Domain, WaitReason};
use super::{Site, Slot, Trap, Vm};

impl Vm<'_> {
    /// Runs the body as the one child of a fault domain and answers `Result<T, Fault>`; parks, and so
    /// re-runs, until the domain is quiet.
    pub(super) fn supervise(
        &mut self,
        base: usize,
        dst: Reg,
        closure: Reg,
        policy: Option<Reg>,
        site: Site,
    ) -> Trap<()> {
        if !self.dirty.is_empty() {
            return Err(self.callback_parked(site));
        }
        let drawn = self.drawn_domain();
        if drawn.is_some() {
            self.resume_plan(self.frames.len() - 1);
        }
        if let Some(panic) = self.pending_failure(site) {
            return Err(panic);
        }
        if let Some(scope) = self.awaited_failure_scope() {
            self.retry();
            return self.park(Some(WaitReason::Scope(scope)), site);
        }
        match drawn {
            Some(scope) => self.settle_domain(scope, base, dst, site),
            None => self.draw_domain(base, closure, policy, site),
        }
    }

    fn drawn_domain(&self) -> Option<usize> {
        let frame = self.frames.len() - 1;
        let pc = self.frames[frame].pc;
        let scope = *self.task(self.current).open.last()?;
        self.scope(scope)
            .domain
            .as_ref()
            .filter(|domain| domain.frame == frame && domain.pc == pc)
            .map(|_| scope)
    }

    fn draw_domain(
        &mut self,
        base: usize,
        closure: Reg,
        policy: Option<Reg>,
        site: Site,
    ) -> Trap<()> {
        let invalid = |vm: &Self| {
            vm.raise_boxed(
                site.module,
                site.span,
                "invalid WIR operand for `supervise`".into(),
            )
        };
        let limit = match policy {
            None => Some(0),
            Some(reg) => restart_limit(&self.read_reg(base, reg)),
        };
        let (Some(limit), Value::Closure(thunk)) = (limit, self.read_reg(base, closure)) else {
            return Err(invalid(self));
        };
        let result = wizexec::interp::heap::PayloadSlot::reserve(|bytes| {
            self.memory.reserve(self.current_key(), bytes).map(Some)
        })
        .map_err(|limit| self.allocation_failure(limit, site))?;
        self.open_scope(site);
        let scope = *self
            .task(self.current)
            .open
            .last()
            .expect("the scope just opened");
        let handle = self.start_incarnation(&thunk, site)?;
        self.regs[base + closure as usize] = Slot::Uninit;
        if let Some(policy) = policy {
            self.regs[base + policy as usize] = Slot::Uninit;
        }
        let frame = self.frames.len() - 1;
        self.resume_plan(frame);
        let pc = self.frames[frame].pc;
        self.scope_mut(scope).domain = Some(Domain {
            result,
            frame,
            pc,
            site,
            limit,
            restarts: 0,
            thunk: (limit > 0).then_some(thunk),
            handle,
            cleanup_failed: false,
        });
        self.retry();
        self.park(Some(WaitReason::Scope(scope)), site)
    }

    fn settle_domain(&mut self, scope: usize, base: usize, dst: Reg, site: Site) -> Trap<()> {
        if self.scope(scope).live > 0 {
            self.retry();
            return self.park(Some(WaitReason::Scope(scope)), site);
        }
        let failure = self.scope_mut(scope).failure.take();
        let mut domain = self
            .scope_mut(scope)
            .domain
            .take()
            .expect("a drawn domain keeps its record");
        let panic = match failure {
            None => match finished(&domain.handle) {
                Some(value) => {
                    self.leave_scope(scope);
                    self.set_reg(
                        base,
                        dst,
                        domain.result.variant(self.program.world.result, 0, value),
                    );
                    return Ok(());
                }
                None => return Err(self.cancellation(site)),
            },
            Some(mut panic) => {
                panic.unwind_module = site.module;
                panic.unwind_span = site.span;
                panic
            }
        };
        if !is_contained(&panic) {
            return Err(panic);
        }
        if domain.restarts < domain.limit {
            self.observe_supervision(
                Supervision::Restarted,
                domain.restarts,
                domain.restarts + 1,
                site,
            );
            domain.restarts += 1;
            let thunk = domain.thunk.clone().expect("a restart keeps its thunk");
            domain.handle = self.start_incarnation(&thunk, domain.site)?;
            self.scope_mut(scope).domain = Some(domain);
            self.retry();
            return self.park(Some(WaitReason::Scope(scope)), site);
        }
        self.leave_scope(scope);
        let fault = fault_value(
            panic,
            domain.restarts,
            (site.module, site.span),
            &self.program.locations,
            &|text| self.capability_state.redact(text),
            &self.memory,
            self.current_key(),
        )
        .map_err(|(limit, cause)| {
            let mut failure = self.allocation_failure(limit, site);
            failure.suppress(*cause);
            failure
        })?;
        self.observe_supervision(
            Supervision::Returned,
            domain.restarts,
            domain.restarts,
            site,
        );
        self.set_reg(
            base,
            dst,
            domain.result.variant(self.program.world.result, 1, fault),
        );
        Ok(())
    }

    /// Starts the body as a fresh child; a restart enters the same thunk again.
    fn start_incarnation(
        &mut self,
        thunk: &Heap<ClosureValue>,
        site: Site,
    ) -> Trap<Heap<RefCell<TaskResult>>> {
        match self.start_task(Value::Closure(thunk.clone()), site)? {
            Value::Task(handle) => Ok(handle),
            _ => unreachable!("a started task answers its handle"),
        }
    }

    /// `incarnation` is the run that failed; `restarts` counts the re-entries made once this
    /// outcome is settled.
    fn observe_supervision(
        &mut self,
        outcome: Supervision,
        incarnation: u32,
        restarts: u32,
        site: Site,
    ) {
        self.observe_transition(
            self.current_key(),
            Kind::Supervised {
                outcome,
                incarnation,
                restarts,
            },
            Some(site),
        );
    }
}

/// The body's value, taken out of its handle.
fn finished(handle: &Heap<RefCell<TaskResult>>) -> Option<Value> {
    match std::mem::replace(&mut *handle.borrow_mut(), TaskResult::Exited) {
        TaskResult::Done(value) => Some(value),
        _ => None,
    }
}
