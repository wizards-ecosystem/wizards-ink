use std::cell::RefCell;

use crate::check::types::StructId;
use crate::check::world::TypeDef;
use crate::execution::FailureCause;
use crate::interp::value::{ClosureValue, FaultChain, Heap, TaskResult, Value, WzList};
use crate::interp::{Panic, failure_location, render_with};
use crate::runtime::observations::{Kind, Supervision};
use crate::vm::code::Reg;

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
        let limit = policy.map_or(0, |reg| restart_limit(&self.read_reg(base, reg)));
        let Value::Closure(thunk) = self.read_reg(base, closure) else {
            unreachable!("`supervise` lowers its body to a closure")
        };
        self.open_scope();
        let scope = *self
            .task(self.current)
            .open
            .last()
            .expect("the scope just opened");
        let handle = self.start_incarnation(&thunk, site)?;
        self.regs[base + closure as usize] = Slot::Uninit;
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
        if !matches!(
            panic.cause,
            FailureCause::Panic | FailureCause::ResourceLimit(_)
        ) {
            return Err(panic);
        }
        if domain.restarts < domain.limit {
            domain.restarts += 1;
            self.observe_supervision(Supervision::Restarted, &domain, site);
            let thunk = domain.thunk.clone().expect("a restart keeps its thunk");
            domain.handle = self.start_incarnation(&thunk, domain.site)?;
            self.scope_mut(scope).domain = Some(domain);
            self.retry();
            return self.park(Some(WaitReason::Scope(scope)), site);
        }
        self.observe_supervision(Supervision::Returned, &domain, site);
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

    fn observe_supervision(&mut self, outcome: Supervision, domain: &Domain, site: Site) {
        self.observe_transition(
            self.current_key(),
            Kind::Supervised {
                outcome,
                incarnation: domain.restarts,
                restarts: domain.restarts,
            },
            Some(site),
        );
    }

    fn result_value(&self, variant: u32, payload: Value) -> Value {
        Value::Enum {
            id: self.checked.world.result,
            variant,
            payload: Heap::new(vec![payload]),
        }
    }

    fn fault_value(&self, panic: &Panic, restarts: u32, site: Site) -> Value {
        let world = &self.checked.world;
        let prelude = world
            .prelude_module
            .expect("a running program has the prelude");
        let Some(TypeDef::Struct(fault)) = world.declared_type(prelude, "Fault") else {
            unreachable!("the prelude declares `Fault`")
        };
        self.fault_of(fault, panic, restarts, site)
    }

    fn fault_of(&self, fault: StructId, panic: &Panic, restarts: u32, site: Site) -> Value {
        let locations = &self.program.locations;
        let report = render_with(panic, locations);
        let summary = report.lines().next().unwrap_or_default().to_string();
        let suppressed = contained(panic)
            .into_iter()
            .map(|failure| self.fault_of(fault, failure, restarts, site))
            .collect();
        let kind = match panic.cause {
            FailureCause::ResourceLimit(_) => 1,
            _ => 0,
        };
        Value::Struct {
            id: fault,
            fields: Heap::new(vec![
                Value::Enum {
                    id: self.checked.world.fault_kind,
                    variant: kind,
                    payload: Heap::new(Vec::new()),
                },
                Value::str(panic.message.clone()),
                Value::str(summary),
                Value::str(report),
                Value::str(failure_location(panic, locations)),
                Value::Int(i64::from(restarts)),
                Value::Int(i64::from(restarts)),
                Value::List(WzList::new(suppressed)),
                Value::FaultChain(Heap::new(FaultChain {
                    panic: panic.clone(),
                    supervisor: (site.module, site.span),
                })),
            ]),
        }
    }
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

fn restart_limit(policy: &Value) -> u32 {
    let Value::Struct { fields, .. } = policy else {
        unreachable!("a policy is a `Restart`")
    };
    let Value::Int(limit) = fields[0] else {
        unreachable!("a `Restart` holds an Int limit")
    };
    u32::try_from(limit).unwrap_or(u32::MAX)
}

/// The body's value, taken out of its handle.
fn finished(handle: &Heap<RefCell<TaskResult>>) -> Option<Value> {
    match std::mem::replace(&mut *handle.borrow_mut(), TaskResult::Exited) {
        TaskResult::Done(value) => Some(value),
        _ => None,
    }
}
