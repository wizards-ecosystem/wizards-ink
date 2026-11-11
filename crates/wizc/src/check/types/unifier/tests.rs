mod lifecycle;
mod marking;
mod probes;
mod reads;
mod retirement;
mod structure;
mod terms;
mod transactions;

use std::cell::{Cell, RefCell};
use std::fmt::Debug;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::types::materialize::Controlled;
use crate::check::types::*;
use crate::compiler_control::materialize::doubles::sampled_stops;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{
    CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage, LOGICAL_NODE_BYTES,
    LOGICAL_SLOT_BYTES,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopAt {
    Admission(usize),
    Poll(usize),
}

struct StopBudget {
    control: CompilerControl,
    target: Option<(StopAt, InjectedStop)>,
    admissions: Cell<usize>,
    polls: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl StopBudget {
    fn new(target: Option<(StopAt, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            admissions: Cell::new(0),
            polls: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }

    fn stop(&self, at: StopAt) -> Result<(), CompilerError> {
        let Some((target, stop)) = self.target else {
            return Ok(());
        };
        if target != at {
            return Ok(());
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            InjectedStop::Error => Err(CompilerError::Invalidated),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected unifier stop"),
        }
    }

    fn assert_admissions(&self, expected: &[u64]) {
        assert_eq!(self.admitted.borrow().as_slice(), expected);
    }
}

impl Budget for StopBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        self.stop(StopAt::Poll(poll))?;
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        self.admitted.borrow_mut().push(work);
        let admission = self.admissions.get() + 1;
        self.admissions.set(admission);
        self.stop(StopAt::Admission(admission))
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn limited(work: u64, storage: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn boundary<T>(
    work: u64,
    storage: u64,
    run: impl Fn(&dyn Budget) -> Result<T, CompilerError>,
    check: impl Fn(T),
) {
    for (w, s) in [(work, storage), (work + 1, storage + 1)] {
        let budget = limited(w, s);
        check(run(&budget).unwrap());
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
    }
    for (w, s) in [(work - 1, storage), (work, storage - 1)] {
        let budget = limited(w, s);
        let result = run(&budget);
        assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        assert!(matches!(
            budget.stop_reason(),
            Some(CompilerError::BudgetExceeded { .. })
        ));
    }
}

fn assert_stopped<T: Debug>(
    budget: &StopBudget,
    stop: InjectedStop,
    run: impl FnOnce() -> Result<T, CompilerError>,
) {
    match stop {
        InjectedStop::Error | InjectedStop::Cancel => {
            let expected = match stop {
                InjectedStop::Error => CompilerError::Invalidated,
                InjectedStop::Cancel => CompilerError::Cancelled,
                InjectedStop::Panic => unreachable!(),
            };
            match run() {
                Err(error) => assert_eq!(error, expected),
                Ok(value) => panic!("operation succeeded with {value:?}"),
            }
        }
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
    assert_eq!(
        budget.control.usage(),
        budget.usage_at_stop.get().expect("injected stop usage")
    );
}

fn lifecycle_targets(admissions: usize, polls: usize) -> Vec<StopAt> {
    sampled_stops(admissions)
        .map(StopAt::Admission)
        .chain(sampled_stops(polls).map(StopAt::Poll))
        .collect()
}

fn assert_admitted_prefix(budget: &StopBudget, expected: &[u64]) {
    let admitted = budget.admitted.borrow();
    assert_eq!(admitted.as_slice(), &expected[..admitted.len()]);
}

fn snapshot(unifier: &Unifier) -> Unifier {
    Unifier {
        bindings: unifier.bindings.clone(),
        trail: unifier.trail.clone(),
        row_trail: unifier.row_trail.clone(),
        transactions: unifier.transactions,
        term_heads: unifier.term_heads.clone(),
    }
}

fn unifier_bound_to(ty: Ty) -> Unifier {
    Unifier {
        bindings: vec![Some(ty)]
            .into_iter()
            .map(super::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: 0,
        term_heads: std::collections::HashMap::new(),
    }
}

#[test]
fn controlled_unification_preserves_left_to_right_parent_mismatch_and_probe_isolation() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    let first = unifier.fresh_in(&budget, &storage).unwrap();
    let later = unifier.fresh_in(&budget, &storage).unwrap();
    let left = Ty::Fn(
        vec![first.clone(), Ty::Int, later.clone()],
        Box::new(Ty::Bool),
        crate::check::types::Row::free(),
    );
    let right = Ty::Fn(
        vec![Ty::Str, Ty::Bool, Ty::Float],
        Box::new(Ty::Str),
        crate::check::types::Row::free(),
    );
    let checkpoint = unifier.checkpoint();
    assert_eq!(
        unifier.unify_in(&left, &right, &budget, &storage),
        Ok(Err((left, right)))
    );
    assert_eq!(unifier.known_in(&first, &budget), Ok(Ty::Str));
    assert_eq!(unifier.is_resolved_in(&later, &budget), Ok(false));
    assert_eq!(
        unifier.probe_with(&later, &Ty::Float, &Controlled(&budget)),
        Ok(true)
    );
    assert_eq!(unifier.is_resolved_in(&later, &budget), Ok(false));
    assert_eq!(unifier.trail.len(), 1);
    unifier.rollback(checkpoint);
    assert_eq!(unifier.known_in(&first, &budget), Ok(first));
}
