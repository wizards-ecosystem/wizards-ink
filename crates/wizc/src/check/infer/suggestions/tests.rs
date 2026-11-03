use super::*;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Trace {
    Charge(CompilerUsage),
    Admission(u64),
    Poll,
}

struct TraceBudget {
    control: CompilerControl,
    trace: RefCell<Vec<Trace>>,
}

impl TraceBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            trace: RefCell::new(Vec::new()),
        }
    }
}

impl Budget for TraceBudget {
    fn charge(&self, usage: CompilerUsage) -> CheckResult<()> {
        self.trace.borrow_mut().push(Trace::Charge(usage));
        self.control.charge(usage)
    }

    fn poll(&self) -> CheckResult<()> {
        self.trace.borrow_mut().push(Trace::Poll);
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> CheckResult<()> {
        self.trace.borrow_mut().push(Trace::Admission(work));
        self.control.admit_retirement(work)
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct StopAtPoll {
    control: CompilerControl,
    target: usize,
    stop: InjectedStop,
    polls: Cell<usize>,
}

impl StopAtPoll {
    fn new(target: usize, stop: InjectedStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            stop,
            polls: Cell::new(0),
        }
    }
}

impl Budget for StopAtPoll {
    fn charge(&self, usage: CompilerUsage) -> CheckResult<()> {
        self.control.charge(usage)
    }

    fn poll(&self) -> CheckResult<()> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if poll == self.target {
            return match self.stop {
                InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
                InjectedStop::Cancel => {
                    self.control.cancel_handle().cancel();
                    self.control.poll()
                }
                InjectedStop::Panic => panic!("injected suggestion terminal panic"),
            };
        }
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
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

fn first_enabled<'entries>(
    budget: &dyn Budget,
    entries: impl IntoIterator<Item = (&'entries str, bool)>,
) -> CheckResult<Option<&'entries str>> {
    let candidates = BorrowedCandidates::collect(budget, |candidates| {
        for (name, enabled) in entries {
            candidates.push_candidate(budget, name, 0, enabled)?;
        }
        Ok(())
    })?;
    candidates.with_sorted(budget, |candidates| {
        Ok(candidates
            .iter()
            .find(|candidate| candidate.payload)
            .map(|candidate| candidate.name))
    })
}

#[test]
fn borrowed_candidates_have_fixed_exact_and_one_under_boundaries() {
    let exact = limited(53, 160);
    assert_eq!(
        first_enabled(&exact, [("beta", true), ("alpha", true)]),
        Ok(Some("alpha"))
    );
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 53,
            storage: 160,
            ..CompilerUsage::default()
        }
    );

    for (work, storage) in [(52, 160), (53, 159)] {
        let budget = limited(work, storage);
        assert!(matches!(
            first_enabled(&budget, [("beta", true), ("alpha", true)]),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn canonical_sort_makes_hash_insertion_order_and_refusal_trace_irrelevant() {
    fn run(order: [&'static str; 3]) -> (Option<&'static str>, Vec<Trace>) {
        let mut values = HashMap::new();
        for name in order {
            values.insert(name, name != "hidden");
        }
        let budget = TraceBudget::new();
        let result = first_enabled(
            &budget,
            values.iter().map(|(name, enabled)| (*name, *enabled)),
        )
        .unwrap();
        (result, budget.trace.into_inner())
    }

    let left = run(["zeta", "alpha", "hidden"]);
    let right = run(["hidden", "alpha", "zeta"]);
    assert_eq!(left.0, Some("alpha"));
    assert_eq!(left, right);
}

#[test]
fn candidate_terminal_rejects_error_cancellation_and_panic_before_use() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopAtPoll::new(10, stop);
        let used = Cell::new(false);
        let result = catch_unwind(AssertUnwindSafe(|| {
            let candidates = BorrowedCandidates::collect(&budget, |candidates| {
                candidates.push_candidate(&budget, "beta", 0, true)?;
                candidates.push_candidate(&budget, "alpha", 0, true)
            })?;
            candidates.with_sorted(&budget, |_| {
                used.set(true);
                Ok(())
            })
        }));
        match (stop, result) {
            (InjectedStop::Error, Ok(result)) => {
                assert_eq!(result, Err(CompilerError::Invalidated));
            }
            (InjectedStop::Cancel, Ok(result)) => assert_eq!(result, Err(CompilerError::Cancelled)),
            (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected candidate terminal outcome"),
        }
        assert!(!used.get());
    }
}

#[test]
fn candidate_collection_retires_after_an_ordinary_builder_error() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let result = BorrowedCandidates::collect(&budget, |candidates| {
        candidates.push_candidate(&budget, "owned", 0, true)?;
        Err(CompilerError::Invalidated)
    });
    match result {
        Ok(_) => panic!("failed candidate collection unexpectedly succeeded"),
        Err(error) => assert_eq!(error, CompilerError::Invalidated),
    }
}

#[test]
fn edit_distance_has_fixed_exact_and_one_under_scratch_boundaries() {
    let exact = limited(30, 352);
    assert_eq!(edit_distance_in(&exact, "a", "b"), Ok(1));
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 30,
            storage: 352,
            ..CompilerUsage::default()
        }
    );

    for (work, storage) in [(29, 352), (30, 351)] {
        let budget = limited(work, storage);
        assert!(matches!(
            edit_distance_in(&budget, "a", "b"),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn lowercase_distance_preserves_unicode_expansions() {
    let budget = CompilerControl::new(CompilerProfile::default());
    assert_eq!(lowercase_edit_distance(&budget, "İ", "i\u{307}"), Ok(0));
    assert_eq!(lowercase_edit_distance(&budget, "ΟΣ", "ος"), Ok(0));
    assert_eq!(lowercase_edit_distance(&budget, "ΟΣ", "οσ"), Ok(1));
}

#[test]
fn edit_distance_terminal_rejects_error_cancellation_and_panic() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopAtPoll::new(24, stop);
        let result = catch_unwind(AssertUnwindSafe(|| edit_distance_in(&budget, "a", "b")));
        match (stop, result) {
            (InjectedStop::Error, Ok(result)) => {
                assert_eq!(result, Err(CompilerError::Invalidated));
            }
            (InjectedStop::Cancel, Ok(result)) => assert_eq!(result, Err(CompilerError::Cancelled)),
            (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected edit-distance terminal outcome"),
        }
    }
}
