use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::traits::Trait;
use crate::check::world::builtins::Builtin;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::doubles::sampled_stops;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{
    CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage, LOGICAL_NODE_BYTES,
    LOGICAL_SLOT_BYTES,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected receiver viability stop"),
        }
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

struct RecoverablePollBudget {
    control: CompilerControl,
    target: usize,
    polls: Cell<usize>,
    usage_at_error: Cell<Option<CompilerUsage>>,
}

impl RecoverablePollBudget {
    fn new(target: usize) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            polls: Cell::new(0),
            usage_at_error: Cell::new(None),
        }
    }
}

impl Budget for RecoverablePollBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if poll == self.target && self.usage_at_error.get().is_none() {
            self.usage_at_error.set(Some(self.control.usage()));
            return Err(CompilerError::Invalidated);
        }
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

#[derive(Clone, Copy, Debug)]
enum ReceiverCase {
    Viable,
    Mismatch,
    MissingBound,
}

impl ReceiverCase {
    fn expected(self) -> ReceiverViability {
        match self {
            Self::Viable => ReceiverViability::Viable,
            Self::Mismatch => ReceiverViability::Mismatch,
            Self::MissingBound => ReceiverViability::MissingBound,
        }
    }
}

struct CancelAtCandidateAllocation {
    control: CompilerControl,
}

impl Budget for CancelAtCandidateAllocation {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().storage > 5 * LOGICAL_NODE_BYTES {
            self.control.cancel_handle().cancel();
        }
        Ok(())
    }

    fn poll(&self) -> Result<(), CompilerError> {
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

fn lifecycle_targets(admissions: usize, polls: usize) -> Vec<StopAt> {
    sampled_stops(admissions)
        .map(StopAt::Admission)
        .chain(sampled_stops(polls).map(StopAt::Poll))
        .collect()
}

fn assert_stopped(
    budget: &StopBudget,
    stop: InjectedStop,
    run: impl FnOnce() -> Result<ReceiverViability, CompilerError>,
) {
    match stop {
        InjectedStop::Error => {
            let result = run();
            assert_eq!(
                result,
                Err(CompilerError::Invalidated),
                "unexpected result at {:?}",
                budget.target
            );
        }
        InjectedStop::Cancel => {
            let result = run();
            assert_eq!(
                result,
                Err(CompilerError::Cancelled),
                "unexpected result at {:?}",
                budget.target
            );
        }
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
    assert_eq!(
        budget.control.usage(),
        budget.usage_at_stop.get().expect("injected stop usage")
    );
}

fn assert_unit_stopped(
    budget: &StopBudget,
    stop: InjectedStop,
    run: impl FnOnce() -> Result<(), CompilerError>,
) {
    match stop {
        InjectedStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
        InjectedStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
    assert_eq!(
        budget.control.usage(),
        budget.usage_at_stop.get().expect("injected stop usage")
    );
}

fn run_receiver_case(
    world: &World,
    budget: &dyn Budget,
    case: ReceiverCase,
) -> Result<ReceiverViability, CompilerError> {
    match case {
        ReceiverCase::Viable => world.receiver_viability(
            budget,
            ModuleId(0),
            &Ty::Tuple(vec![Ty::Var(7), Ty::Int]),
            &Ty::Tuple(vec![Ty::Int, Ty::Param(0)]),
            &[TraitSet::from([Trait::Hash])],
            &[],
        ),
        ReceiverCase::Mismatch => world.receiver_viability(
            budget,
            ModuleId(0),
            &Ty::Tuple(vec![Ty::Var(7), Ty::Var(7)]),
            &Ty::Tuple(vec![Ty::Int, Ty::Bool]),
            &[],
            &[],
        ),
        ReceiverCase::MissingBound => world.receiver_viability(
            budget,
            ModuleId(0),
            &Ty::Fn(
                Vec::new(),
                Box::new(Ty::Int),
                crate::check::types::Row::free(),
            ),
            &Ty::Param(0),
            &[TraitSet::from([Trait::Hash])],
            &[],
        ),
    }
}

fn builtin_id(world: &World, kind: Builtin) -> BuiltinId {
    let index = world
        .builtins
        .iter()
        .position(|info| info.kind == kind)
        .expect("builtin kind");
    BuiltinId(u32::try_from(index).expect("builtin index"))
}

fn resolve_and_retire_set_bounds(world: &World, budget: &dyn Budget) -> Result<(), CompilerError> {
    let bounds = world.builtin_param_bounds_in(builtin_id(world, Builtin::SetNew), budget)?;
    retire::finish(budget, bounds, Ok(()))
}

fn exact_candidate_control() -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work: 8,
            storage: 6 * LOGICAL_NODE_BYTES + 4 * LOGICAL_SLOT_BYTES,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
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

fn compose_candidate_tiers(budget: &dyn Budget) -> Result<(), CompilerError> {
    let mut tiers = CandidateTiers::new_in(budget)?;
    let selected = (|| {
        let candidates = UfcsCandidates::one_function_in(budget, FnId(7))?;
        tiers.push(budget, candidates)?;
        let shadowed = UfcsCandidates::one_builtin_in(budget, BuiltinId(3))?;
        tiers.push(budget, shadowed)?;
        tiers.take(budget, 0)
    })();
    tiers.finish(budget, selected)?.retire_in(budget)
}

fn compose_function_buffer(budget: &dyn Budget) -> Result<(), CompilerError> {
    let mut functions = FunctionBuffer::new_in(budget)?;
    let candidates = (|| {
        functions.push(budget, FnId(7))?;
        let id = *functions.functions().first().expect("a buffered function");
        UfcsCandidates::one_function_in(budget, id)
    })();
    functions.finish(budget, candidates)?.retire_in(budget)
}

#[test]
fn candidate_owners_prepay_cancellation_during_allocation() {
    let allocation = CancelAtCandidateAllocation {
        control: CompilerControl::new(CompilerProfile::default()),
    };
    assert!(matches!(
        UfcsCandidates::one_function_in(&allocation, FnId(7)),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(allocation.control.usage().work, 7);
    assert_eq!(allocation.control.usage().storage, 6 * LOGICAL_NODE_BYTES);
}

#[test]
fn builtin_bounds_own_every_construction_and_retirement_abnormal_exit() {
    let world = World::new();
    let trace = StopBudget::new(None);
    assert_eq!(resolve_and_retire_set_bounds(&world, &trace), Ok(()));
    assert_eq!(trace.admitted.borrow().as_slice(), &[1; 11]);
    assert_eq!(trace.polls.get(), 25);
    assert_eq!(trace.control.usage().work, 85);
    assert_eq!(trace.control.usage().storage, 736);

    for target in lifecycle_targets(11, 25) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let world = World::new();
            let budget = StopBudget::new(Some((target, stop)));
            assert_unit_stopped(&budget, stop, || {
                resolve_and_retire_set_bounds(&world, &budget)
            });
        }
    }
}

#[test]
fn candidate_tiers_and_function_buffer_composition_have_exact_bills() {
    let tiers = StopBudget::new(None);
    assert_eq!(compose_candidate_tiers(&tiers), Ok(()));
    assert_eq!(tiers.admitted.borrow().as_slice(), [2, 5, 1, 5, 1]);
    assert_eq!(tiers.polls.get(), 11);
    assert_eq!(
        tiers.control.usage(),
        CompilerUsage {
            work: 50,
            storage: 14 * LOGICAL_NODE_BYTES + 12 * LOGICAL_SLOT_BYTES,
            ..CompilerUsage::default()
        }
    );

    let functions = StopBudget::new(None);
    assert_eq!(compose_function_buffer(&functions), Ok(()));
    assert_eq!(functions.admitted.borrow().as_slice(), [2, 1, 5, 1]);
    assert_eq!(functions.polls.get(), 8);
    assert_eq!(
        functions.control.usage(),
        CompilerUsage {
            work: 31,
            storage: 9 * LOGICAL_NODE_BYTES + 8 * LOGICAL_SLOT_BYTES,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn candidate_tiers_and_function_buffer_composition_refuse_one_under() {
    let tiers_storage = 14 * LOGICAL_NODE_BYTES + 12 * LOGICAL_SLOT_BYTES;
    assert_eq!(compose_candidate_tiers(&limited(50, tiers_storage)), Ok(()));
    let work = limited(49, tiers_storage);
    assert!(matches!(
        compose_candidate_tiers(&work),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(
        work.usage(),
        CompilerUsage {
            work: 44,
            storage: tiers_storage,
            ..CompilerUsage::default()
        }
    );
    let storage = limited(50, tiers_storage - 1);
    assert!(matches!(
        compose_candidate_tiers(&storage),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(
        storage.usage(),
        CompilerUsage {
            work: 19,
            storage: tiers_storage - 4 * LOGICAL_SLOT_BYTES,
            ..CompilerUsage::default()
        }
    );

    let function_storage = 9 * LOGICAL_NODE_BYTES + 8 * LOGICAL_SLOT_BYTES;
    assert_eq!(
        compose_function_buffer(&limited(31, function_storage)),
        Ok(())
    );
    let work = limited(30, function_storage);
    assert!(matches!(
        compose_function_buffer(&work),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(
        work.usage(),
        CompilerUsage {
            work: 25,
            storage: function_storage,
            ..CompilerUsage::default()
        }
    );
    let storage = limited(31, function_storage - 1);
    assert!(matches!(
        compose_function_buffer(&storage),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(
        storage.usage(),
        CompilerUsage {
            work: 12,
            storage: function_storage - 4 * LOGICAL_SLOT_BYTES,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn candidate_tiers_and_function_buffer_own_every_composition_stop() {
    for (admissions, polls, compose) in [
        (
            5,
            11,
            compose_candidate_tiers as fn(&dyn Budget) -> Result<(), CompilerError>,
        ),
        (
            4,
            8,
            compose_function_buffer as fn(&dyn Budget) -> Result<(), CompilerError>,
        ),
    ] {
        for target in lifecycle_targets(admissions, polls) {
            for stop in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let budget = StopBudget::new(Some((target, stop)));
                assert_unit_stopped(&budget, stop, || compose(&budget));
            }
        }
    }
}

#[test]
fn composition_errors_rescue_every_prepaid_carrier() {
    for (compose, storage) in [
        (
            compose_candidate_tiers as fn(&dyn Budget) -> Result<(), CompilerError>,
            9 * LOGICAL_NODE_BYTES,
        ),
        (
            compose_function_buffer as fn(&dyn Budget) -> Result<(), CompilerError>,
            9 * LOGICAL_NODE_BYTES + 8 * LOGICAL_SLOT_BYTES,
        ),
    ] {
        let budget = RecoverablePollBudget::new(5);
        assert_eq!(compose(&budget), Err(CompilerError::Invalidated));
        assert_eq!(
            budget.usage_at_error.get(),
            Some(CompilerUsage {
                work: 12,
                storage,
                ..CompilerUsage::default()
            })
        );
        assert_eq!(
            budget.control.usage(),
            CompilerUsage {
                work: 12,
                storage,
                ..CompilerUsage::default()
            }
        );
        assert_eq!(budget.polls.get(), 7);
    }
}

#[test]
fn candidate_abnormal_drop_uses_the_prepaid_bill_at_exact_exhaustion() {
    let exact = exact_candidate_control();
    let candidates = UfcsCandidates::one_function_in(&exact, FnId(7)).unwrap();
    let exhausted = exact.usage();
    assert_eq!(exhausted.work, 8);
    drop(candidates);
    assert_eq!(exact.usage(), exhausted);
    assert_eq!(exact.poll(), Ok(()));

    let cancelled = exact_candidate_control();
    let candidates = UfcsCandidates::one_builtin_in(&cancelled, BuiltinId(3)).unwrap();
    let at_cancel = cancelled.usage();
    assert!(cancelled.cancel_handle().cancel());
    drop(candidates);
    assert_eq!(cancelled.usage(), at_cancel);
    assert_eq!(cancelled.poll(), Err(CompilerError::Cancelled));
}

#[test]
fn candidate_admission_is_exact_and_tier_transfer_adds_no_owner() {
    let candidate = StopBudget::new(None);
    let candidates = UfcsCandidates::one_function_in(&candidate, FnId(7)).unwrap();
    assert_eq!(candidate.admitted.borrow().as_slice(), &[5, 1]);
    candidates.retire_in(&candidate).unwrap();

    let tier = StopBudget::new(None);
    let mut tiers = CandidateTiers::new_in(&tier).unwrap();
    let mut candidates = UfcsCandidates::new_in(&tier).unwrap();
    candidates.function(&tier, FnId(7), false).unwrap();
    tiers.push(&tier, candidates).unwrap();
    assert_eq!(tier.admitted.borrow().as_slice(), &[2, 5, 1]);
    let candidates = tiers.take(&tier, 0).unwrap();
    let candidates = tiers.finish(&tier, Ok(candidates)).unwrap();
    candidates.retire_in(&tier).unwrap();
}

#[test]
fn candidate_orderly_retirement_has_an_exact_bill() {
    let exact = CompilerControl::new(
        CompilerLimits {
            work: 20,
            storage: 6 * LOGICAL_NODE_BYTES + 4 * LOGICAL_SLOT_BYTES,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let candidates = UfcsCandidates::one_function_in(&exact, FnId(7)).unwrap();
    assert_eq!(candidates.finish_in(&exact, Ok(())), Ok(()));
    assert_eq!(exact.usage().work, 20);

    let one_under = CompilerControl::new(
        CompilerLimits {
            work: 19,
            storage: 6 * LOGICAL_NODE_BYTES + 4 * LOGICAL_SLOT_BYTES,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let candidates = UfcsCandidates::one_function_in(&one_under, FnId(7)).unwrap();
    assert!(matches!(
        candidates.finish_in(&one_under, Ok(())),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(one_under.usage().work, 14);
}

#[test]
fn candidate_error_cleanup_uses_prepaid_rescue_and_preserves_a_sticky_stop() {
    let recoverable = CompilerControl::new(CompilerProfile::default());
    let candidates = UfcsCandidates::one_function_in(&recoverable, FnId(7)).unwrap();
    let before = recoverable.usage();
    let result: Result<(), CompilerError> =
        candidates.finish_in(&recoverable, Err(CompilerError::Invalidated));
    assert_eq!(result, Err(CompilerError::Invalidated));
    assert_eq!(recoverable.usage(), before);
    assert_eq!(recoverable.poll(), Ok(()));

    let exact = exact_candidate_control();
    let candidates = UfcsCandidates::one_function_in(&exact, FnId(7)).unwrap();
    let exhausted = exact.usage();
    let result: Result<(), CompilerError> =
        candidates.finish_in(&exact, Err(CompilerError::Invalidated));
    assert_eq!(result, Err(CompilerError::Invalidated));
    assert_eq!(exact.usage(), exhausted);
    assert_eq!(exact.poll(), Ok(()));

    let cancelled = CompilerControl::new(CompilerProfile::default());
    let candidates = UfcsCandidates::one_builtin_in(&cancelled, BuiltinId(3)).unwrap();
    let at_cancel = cancelled.usage();
    assert!(cancelled.cancel_handle().cancel());
    let result: Result<(), CompilerError> =
        candidates.finish_in(&cancelled, Err(CompilerError::Invalidated));
    assert_eq!(result, Err(CompilerError::Cancelled));
    assert_eq!(cancelled.usage(), at_cancel);
}

#[test]
fn receiver_probes_preserve_variable_aliases_and_use_distinct_scratch_state() {
    let world = World::new();
    let budget = CompilerControl::new(CompilerProfile::default());
    let candidate = Ty::Tuple(vec![Ty::Int, Ty::Bool]);
    let shared = Ty::Tuple(vec![Ty::Var(7), Ty::Var(7)]);
    let distinct = Ty::Tuple(vec![Ty::Var(7), Ty::Var(8)]);
    for _ in 0..2 {
        assert!(matches!(
            world
                .receiver_viability(&budget, ModuleId(0), &shared, &candidate, &[], &[])
                .unwrap(),
            ReceiverViability::Mismatch
        ));
        assert!(matches!(
            world
                .receiver_viability(&budget, ModuleId(0), &distinct, &candidate, &[], &[])
                .unwrap(),
            ReceiverViability::Viable
        ));
    }
    assert!(budget.usage().work > 0 && budget.usage().storage > 0);
    let before = budget.usage();
    budget.cancel_handle().cancel();
    assert!(matches!(
        world.receiver_viability(&budget, ModuleId(0), &distinct, &candidate, &[], &[]),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(budget.usage(), before);
}

#[test]
fn receiver_semantic_mismatch_is_distinct_from_the_callers_budget_stop() {
    let world = World::new();
    let budget = CompilerControl::new(CompilerProfile::default());
    assert!(matches!(
        world
            .receiver_viability(&budget, ModuleId(0), &Ty::Int, &Ty::Bool, &[], &[])
            .unwrap(),
        ReceiverViability::Mismatch
    ));
    let limited = CompilerControl::new(
        CompilerLimits {
            work: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert!(matches!(
        world.receiver_viability(&limited, ModuleId(0), &Ty::Int, &Ty::Bool, &[], &[]),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(matches!(
        world.receiver_viability(&limited, ModuleId(0), &Ty::Int, &Ty::Int, &[], &[]),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let fresh = CompilerControl::new(CompilerProfile::default());
    assert!(matches!(
        world
            .receiver_viability(&fresh, ModuleId(0), &Ty::Int, &Ty::Int, &[], &[])
            .unwrap(),
        ReceiverViability::Viable
    ));
}

#[test]
fn receiver_viability_retires_remapped_and_bound_temporaries_on_every_outcome() {
    let world = World::new();
    for case in [
        ReceiverCase::Viable,
        ReceiverCase::Mismatch,
        ReceiverCase::MissingBound,
    ] {
        let budget = CompilerControl::new(CompilerProfile::default());
        assert_eq!(
            run_receiver_case(&world, &budget, case),
            Ok(case.expected()),
            "unexpected {case:?} result"
        );
        assert!(budget.usage().work > 0);
    }
}

#[test]
fn receiver_viability_owns_every_outcome_admission_and_poll_abnormal_exit() {
    for case in [
        ReceiverCase::Viable,
        ReceiverCase::Mismatch,
        ReceiverCase::MissingBound,
    ] {
        let world = World::new();
        let trace = StopBudget::new(None);
        assert_eq!(
            run_receiver_case(&world, &trace, case),
            Ok(case.expected()),
            "unexpected {case:?} trace result"
        );
        let admitted = trace.admitted.borrow();
        let prefix = match case {
            ReceiverCase::Mismatch => &[4, 1, 1][..],
            ReceiverCase::Viable | ReceiverCase::MissingBound => &[4, 1, 1, 1, 1][..],
        };
        assert!(admitted.starts_with(prefix));
        let expected: &[(u64, usize)] = match case {
            ReceiverCase::Viable => &[(1, 168), (2, 7), (4, 2), (5, 172)],
            ReceiverCase::Mismatch => &[(1, 85), (4, 1)],
            ReceiverCase::MissingBound => &[(1, 123), (2, 7), (4, 2), (5, 172)],
        };
        assert_eq!(
            admitted.len(),
            expected.iter().map(|(_, count)| count).sum::<usize>()
        );
        for &(work, count) in expected {
            assert_eq!(
                admitted
                    .iter()
                    .filter(|admitted| **admitted == work)
                    .count(),
                count,
                "unexpected {case:?} admission count for retirement work {work}"
            );
        }
        drop(admitted);
        let targets = lifecycle_targets(trace.admissions.get(), trace.polls.get());

        for target in targets {
            for stop in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let world = World::new();
                let budget = StopBudget::new(Some((target, stop)));
                assert_stopped(&budget, stop, || run_receiver_case(&world, &budget, case));
            }
        }
    }
}
