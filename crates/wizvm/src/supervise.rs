use std::cell::RefCell;

use wizexec::execution::FailureCause;
use wizexec::interp::Panic;
use wizexec::interp::report::{failure_location, render_with};
use wizexec::interp::value::{ClosureValue, Fault, Heap, TaskResult, Value};
use wizexec::runtime::observations::{Kind, Supervision};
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
        self.open_scope();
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
                    self.set_reg(base, dst, self.result_value(0, value));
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
        self.observe_supervision(
            Supervision::Returned,
            domain.restarts,
            domain.restarts,
            site,
        );
        let fault = self.fault_value(&panic, domain.restarts, site);
        self.leave_scope(scope);
        self.set_reg(base, dst, self.result_value(1, fault));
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

    fn result_value(&self, variant: u32, payload: Value) -> Value {
        Value::new_enum(self.program.world.result, variant, vec![payload])
    }

    fn fault_value(&self, panic: &Panic, restarts: u32, site: Site) -> Value {
        let locations = &self.program.locations;
        let report = self.capability_state.redact(render_with(panic, locations));
        let summary = report.lines().next().unwrap_or_default().to_string();
        let suppressed = contained(panic)
            .into_iter()
            .map(|failure| self.fault_value(failure, restarts, site))
            .collect();
        let kind = match panic.cause {
            FailureCause::ResourceLimit(_) => 1,
            FailureCause::ComponentTrap(_) => 2,
            _ => 0,
        };
        Value::Fault(Heap::new(Fault {
            panic: panic.clone(),
            supervisor: (site.module, site.span),
            kind,
            summary,
            report,
            site: self
                .capability_state
                .redact(failure_location(panic, locations)),
            restarts,
            suppressed,
        }))
    }
}

/// Whether a supervisor turns the failure into a `Fault` and not an exit.
pub(super) fn is_contained(panic: &Panic) -> bool {
    matches!(
        panic.cause,
        FailureCause::Panic | FailureCause::ResourceLimit(_) | FailureCause::ComponentTrap(_)
    )
}

/// The failures a fault reports as suppressed: cleanup failures, looking through the cancellations
/// that only carried them.
fn contained(panic: &Panic) -> Vec<&Panic> {
    let mut found = Vec::new();
    for failure in &panic.suppressed {
        if failure.cause.is_cancellation() {
            found.extend(contained(failure));
        } else if failure.cause.termination().is_none() {
            found.push(failure);
        }
    }
    found
}

/// The verifier cannot see a register's type, so a policy that is not a `Restart` traps.
fn restart_limit(policy: &Value) -> Option<u32> {
    match (policy, policy.copy_fields(&[0])) {
        (Value::Struct(_), Some(Value::Int(limit))) => u32::try_from(limit).ok(),
        _ => None,
    }
}

/// The body's value, taken out of its handle.
fn finished(handle: &Heap<RefCell<TaskResult>>) -> Option<Value> {
    match std::mem::replace(&mut *handle.borrow_mut(), TaskResult::Exited) {
        TaskResult::Done(value) => Some(value),
        _ => None,
    }
}
