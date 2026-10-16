use super::*;
use crate::check::types::materialize::Controlled;
use crate::compiler_control::{
    CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage, LOGICAL_NODE_BYTES,
    LOGICAL_SLOT_BYTES,
};
use std::cell::{Cell, RefCell};
use std::fmt::Debug;
use std::panic::{AssertUnwindSafe, catch_unwind};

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

#[test]
fn inferred_terms_share_actual_owners_and_preserve_expanded_size() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut unifier = Unifier::new_in(&budget).unwrap();
    let storage = UnifierStorage::new(&unifier);
    let list = Ty::List(Box::new(Ty::Int));
    let written = Ty::Tuple(vec![list.clone(), list]);
    let first = unifier.intern_in(&written, &budget, &storage).unwrap();
    let second = unifier.intern_in(&written, &budget, &storage).unwrap();
    assert_eq!(first, second);
    assert_eq!(unifier.bindings.len(), 2);
    let Ty::Var(root) = first else {
        panic!("a shared term reference")
    };
    let super::unifier::Slot::Term {
        ty: Ty::Tuple(children),
        ..
    } = &unifier.bindings[root as usize]
    else {
        panic!("an immutable product")
    };
    assert_eq!(children, &[Ty::Var(0), Ty::Var(0)]);
    assert!(!unifier.size_exceeds_in(&second, 5, &budget).unwrap());
    assert!(unifier.size_exceeds_in(&second, 4, &budget).unwrap());
    assert_eq!(unifier.resolve_in(&second, &budget).unwrap(), written);
    let checkpoint = unifier.checkpoint();
    let additional = Ty::Map(Box::new(Ty::Str), Box::new(second.clone()));
    unifier.intern_in(&additional, &budget, &storage).unwrap();
    assert_eq!(unifier.bindings.len(), 3);
    unifier.rollback(checkpoint);
    assert_eq!(unifier.bindings.len(), 2);
    assert_eq!(unifier.term_heads.len(), 2);
    assert_eq!(
        unifier.intern_in(&written, &budget, &storage).unwrap(),
        second
    );
}

#[test]
fn canonical_term_publication_and_rollback_observe_every_stop() {
    fn operation(budget: &dyn Budget) -> Result<(), CompilerError> {
        let mut unifier = Unifier::new_in(budget)?;
        let storage = UnifierStorage::new(&unifier);
        let checkpoint = unifier.prepare_checkpoint_in(budget)?;
        let checkpoint = unifier.open_checkpoint(checkpoint);
        let shape = Ty::Tuple(vec![
            Ty::List(Box::new(Ty::Int)),
            Ty::List(Box::new(Ty::Int)),
        ]);
        let prepared = catch_unwind(AssertUnwindSafe(|| {
            let reference = unifier.intern_in(&shape, budget, &storage)?;
            assert!(!unifier.size_exceeds_in(&reference, 5, budget)?);
            let retirement = reference.retirement_work_in(budget)?;
            budget.work(retirement)?;
            budget.poll()?;
            drop(reference);
            let work = unifier.settlement_work_in(&checkpoint, true, budget)?;
            budget.work(work)?;
            budget.poll()
        }));
        unifier.rollback(checkpoint);
        assert!(unifier.bindings.is_empty());
        assert!(unifier.term_heads.is_empty());
        match prepared {
            Ok(result) => result,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }
    let measured = StopBudget::new(None);
    operation(&measured).unwrap();
    let usage = measured.control.usage();
    boundary(usage.work, usage.storage, operation, |()| {});
    for target in lifecycle_targets(measured.admissions.get(), measured.polls.get()) {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || operation(&budget));
        }
    }
}

#[test]
fn canonical_term_collisions_probe_and_repeated_rollback_preserve_owners() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let meter = Controlled(&budget);
    let mut unifier = Unifier::new_in(&budget).unwrap();
    let storage = UnifierStorage::new(&unifier);
    let insert = |unifier: &mut Unifier, ty: &Ty| {
        let value = ty.copy_prepaid_in(&budget).unwrap();
        unifier
            .intern_fingerprint(value, 7, &meter, &storage)
            .unwrap()
            .transfer()
    };
    let first = insert(&mut unifier, &Ty::Tuple(vec![Ty::Int]));
    let second = insert(&mut unifier, &Ty::Tuple(vec![Ty::Str]));
    assert_ne!(first, second);
    assert_eq!(insert(&mut unifier, &Ty::Tuple(vec![Ty::Int])), first);
    let expected = snapshot(&unifier);
    assert!(!unifier.probe_with(&first, &second, &meter).unwrap());
    assert_eq!(unifier, expected);
    for _ in 0..256 {
        let checkpoint = unifier.checkpoint();
        let reference = insert(&mut unifier, &Ty::Tuple(vec![Ty::Bool]));
        assert_eq!(unifier.shared_term_count(), 3);
        assert_eq!(
            unifier.resolve_in(&reference, &budget).unwrap(),
            Ty::Tuple(vec![Ty::Bool])
        );
        let work = unifier
            .settlement_work_in(&checkpoint, true, &budget)
            .unwrap();
        budget.work(work).unwrap();
        unifier.rollback(checkpoint);
        assert_eq!(unifier, expected);
        assert_eq!(storage.bindings.get(), 4);
        assert_eq!(storage.term_heads.get(), 4);
    }
}

#[test]
fn shared_terms_keep_substitution_variables_and_occurs_checks_distinct() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut unifier = Unifier::new_in(&budget).unwrap();
    let storage = UnifierStorage::new(&unifier);
    let variable = unifier.fresh_in(&budget, &storage).unwrap();
    let written = Ty::Tuple(vec![Ty::Param(0), Ty::Param(0)]);
    let instantiated = written
        .instantiate_in(std::slice::from_ref(&variable), &budget)
        .unwrap();
    let shared = unifier.intern_in(&instantiated, &budget, &storage).unwrap();
    assert_eq!(unifier.shared_term_count(), 1);
    assert!(
        unifier
            .unify_in(&variable, &shared, &budget, &storage)
            .unwrap()
            .is_err()
    );
    assert_eq!(unifier.shallow_in(&variable, &budget).unwrap(), variable);
    let checkpoint = unifier.checkpoint();
    unifier.mark_in(&shared, &budget, &storage).unwrap();
    assert_eq!(
        unifier.resolve_in(&shared, &budget).unwrap(),
        Ty::Tuple(vec![Ty::Error, Ty::Error])
    );
    unifier.rollback(checkpoint);
    assert_eq!(unifier.shallow_in(&variable, &budget).unwrap(), variable);
    assert!(
        unifier
            .unify_in(&variable, &Ty::Int, &budget, &storage)
            .unwrap()
            .is_ok()
    );
    assert_eq!(
        unifier.resolve_in(&shared, &budget).unwrap(),
        Ty::Tuple(vec![Ty::Int, Ty::Int])
    );
    let again = written.instantiate_in(&[variable], &budget).unwrap();
    assert_eq!(
        unifier.intern_in(&again, &budget, &storage).unwrap(),
        shared
    );
    assert_eq!(unifier.shared_term_count(), 1);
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

#[derive(Clone, Copy, Debug)]
enum Stop {
    Error,
    Cancel,
    Panic,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopAt {
    Admission(usize),
    Poll(usize),
}

struct StopBudget {
    control: CompilerControl,
    target: Option<(StopAt, Stop)>,
    admissions: Cell<usize>,
    polls: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl StopBudget {
    fn new(target: Option<(StopAt, Stop)>) -> Self {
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
            Stop::Error => Err(CompilerError::Invalidated),
            Stop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            Stop::Panic => panic!("injected unifier stop"),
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
}

fn assert_stopped<T: Debug>(
    budget: &StopBudget,
    stop: Stop,
    run: impl FnOnce() -> Result<T, CompilerError>,
) {
    match stop {
        Stop::Error | Stop::Cancel => {
            let expected = match stop {
                Stop::Error => CompilerError::Invalidated,
                Stop::Cancel => CompilerError::Cancelled,
                Stop::Panic => unreachable!(),
            };
            match run() {
                Err(error) => assert_eq!(error, expected),
                Ok(value) => panic!("operation succeeded with {value:?}"),
            }
        }
        Stop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
    assert_eq!(
        budget.control.usage(),
        budget.usage_at_stop.get().expect("injected stop usage")
    );
}

fn lifecycle_targets(admissions: usize, polls: usize) -> Vec<StopAt> {
    (1..=admissions)
        .map(StopAt::Admission)
        .chain((1..=polls).map(StopAt::Poll))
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

#[test]
fn controlled_constructor_admits_the_unifier_before_publication() {
    boundary(5, 64, Unifier::new_in, |unifier| {
        assert_eq!(unifier, Unifier::default())
    });

    let success = StopBudget::new(None);
    Unifier::new_in(&success).unwrap();
    success.assert_admissions(&[4]);
    let final_poll = success.polls.get();

    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let budget = StopBudget::new(Some((StopAt::Admission(1), stop)));
        assert_stopped(&budget, stop, || Unifier::new_in(&budget));
        budget.assert_admissions(&[4]);

        let budget = StopBudget::new(Some((StopAt::Poll(final_poll), stop)));
        assert_stopped(&budget, stop, || Unifier::new_in(&budget));
        budget.assert_admissions(&[4]);
    }
}

#[test]
fn scoped_temporary_unifier_retires_success_and_every_failure_exit() {
    const ADMISSIONS: &[u64] = &[4, 1, 1];

    boundary(
        18,
        224,
        |budget| {
            Unifier::with_temporary_in(budget, |temporary, storage| {
                temporary.fresh_in(budget, storage)?;
                Ok(17_u32)
            })
        },
        |value| assert_eq!(value, 17),
    );

    let success = StopBudget::new(None);
    assert_eq!(
        Unifier::with_temporary_in(&success, |temporary, storage| {
            temporary.fresh_in(&success, storage)?;
            Ok(17_u32)
        }),
        Ok(17)
    );
    success.assert_admissions(ADMISSIONS);
    assert_eq!(success.polls.get(), 8);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 18,
            storage: 224,
            ..CompilerUsage::default()
        }
    );

    let failed = StopBudget::new(None);
    assert_eq!(
        Unifier::with_temporary_in(&failed, |temporary, storage| {
            temporary.fresh_in(&failed, storage)?;
            Err::<u32, _>(CompilerError::AllocationFailed)
        }),
        Err(CompilerError::AllocationFailed)
    );
    failed.assert_admissions(ADMISSIONS);
    assert_eq!(failed.polls.get(), 7);
    assert_eq!(
        failed.control.usage(),
        CompilerUsage {
            work: 8,
            storage: 224,
            ..CompilerUsage::default()
        }
    );

    let cancelled = StopBudget::new(None);
    assert_eq!(
        Unifier::with_temporary_in(&cancelled, |temporary, storage| {
            temporary.fresh_in(&cancelled, storage)?;
            cancelled.control.cancel_handle().cancel();
            cancelled.poll()?;
            Ok(17_u32)
        }),
        Err(CompilerError::Cancelled)
    );
    cancelled.assert_admissions(ADMISSIONS);
    assert_eq!(cancelled.polls.get(), 8);
    assert_eq!(
        cancelled.control.usage(),
        CompilerUsage {
            work: 8,
            storage: 224,
            ..CompilerUsage::default()
        }
    );

    let panicked = StopBudget::new(None);
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            Unifier::with_temporary_in(&panicked, |temporary, storage| -> Result<u32, _> {
                temporary.fresh_in(&panicked, storage)?;
                panic!("injected temporary operation panic")
            })
        }))
        .is_err()
    );
    panicked.assert_admissions(ADMISSIONS);
    assert_eq!(panicked.polls.get(), 6);
    assert_eq!(
        panicked.control.usage(),
        CompilerUsage {
            work: 8,
            storage: 224,
            ..CompilerUsage::default()
        }
    );

    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let budget = StopBudget::new(Some((StopAt::Poll(7), stop)));
        assert_stopped(&budget, stop, || {
            Unifier::with_temporary_in(&budget, |temporary, storage| {
                temporary.fresh_in(&budget, storage)?;
                Err::<u32, _>(CompilerError::AllocationFailed)
            })
        });
        budget.assert_admissions(ADMISSIONS);
    }

    for target in lifecycle_targets(ADMISSIONS.len(), 8) {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                Unifier::with_temporary_in(&budget, |temporary, storage| {
                    temporary.fresh_in(&budget, storage)?;
                    Ok(17_u32)
                })
            });
            assert_admitted_prefix(&budget, ADMISSIONS);
        }
    }
}

fn checkpoint_unifier() -> Unifier {
    Unifier {
        bindings: vec![Some(Ty::Int)]
            .into_iter()
            .map(super::unifier::Slot::Variable)
            .collect(),
        trail: vec![(0, None)],
        row_trail: Vec::new(),
        transactions: 1,
        term_heads: std::collections::HashMap::new(),
    }
}

#[test]
fn checkpoint_preparation_admits_the_owner_before_publication() {
    let unifier = checkpoint_unifier();
    boundary(
        2,
        64,
        |budget| unifier.prepare_checkpoint_in(budget),
        |checkpoint| {
            assert_eq!(checkpoint.bindings, 1);
            assert_eq!(checkpoint.trail, 1);
            assert_eq!(checkpoint.depth, 2);
        },
    );
    assert_eq!(unifier, checkpoint_unifier());

    let success = StopBudget::new(None);
    let checkpoint = unifier.prepare_checkpoint_in(&success).unwrap();
    assert_eq!(checkpoint.bindings, 1);
    assert_eq!(checkpoint.trail, 1);
    assert_eq!(checkpoint.depth, 2);
    success.assert_admissions(&[1]);
    let final_poll = success.polls.get();
    assert_eq!(final_poll, 2);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 2,
            storage: 64,
            ..CompilerUsage::default()
        }
    );

    for target in [
        StopAt::Admission(1),
        StopAt::Poll(1),
        StopAt::Poll(final_poll),
    ] {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier
                    .prepare_checkpoint_in(&budget)
                    .map(|checkpoint| checkpoint.depth)
            });
            budget.assert_admissions(&[1]);
            assert_eq!(unifier, checkpoint_unifier());
            assert_eq!(
                budget.usage_at_stop.get(),
                Some(CompilerUsage {
                    work: 2,
                    storage: 64,
                    ..CompilerUsage::default()
                })
            );
        }
    }
}

#[test]
fn checkpoint_depth_overflow_is_rejected_before_charging() {
    let unifier = Unifier {
        transactions: u32::MAX,
        term_heads: std::collections::HashMap::new(),
        ..checkpoint_unifier()
    };
    let budget = StopBudget::new(None);
    assert!(matches!(
        unifier.prepare_checkpoint_in(&budget),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(budget.control.usage(), CompilerUsage::default());
    budget.assert_admissions(&[]);
    assert_eq!(budget.polls.get(), 0);
    assert_eq!(unifier.transactions, u32::MAX);
    assert_eq!(
        unifier.bindings,
        [Some(Ty::Int)].map(super::unifier::Slot::Variable)
    );
    assert_eq!(unifier.trail, [(0, None)]);
}

#[test]
fn fresh_is_atomic_at_every_owner_admission_and_final_poll() {
    boundary(
        3,
        160,
        |budget| {
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            unifier.fresh_in(budget, &storage)
        },
        |ty| assert_eq!(ty, Ty::Var(0)),
    );

    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert!(unifier.fresh_in(&limited(3, 159), &storage).is_err());
    assert!(unifier.bindings.is_empty());
    assert_eq!(storage.bindings.get(), 0);

    let success = StopBudget::new(None);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_eq!(unifier.fresh_in(&success, &storage), Ok(Ty::Var(0)));
    success.assert_admissions(&[1, 1]);
    let final_poll = success.polls.get();

    for target in 1..=2 {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = StopBudget::new(Some((StopAt::Admission(target), stop)));
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            assert_stopped(&budget, stop, || unifier.fresh_in(&budget, &storage));
            assert!(unifier.bindings.is_empty());
            assert_eq!(storage.bindings.get(), 4);
        }
    }

    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let budget = StopBudget::new(Some((StopAt::Poll(final_poll), stop)));
        let mut unifier = Unifier::default();
        let storage = UnifierStorage::new(&unifier);
        assert_stopped(&budget, stop, || unifier.fresh_in(&budget, &storage));
        assert!(unifier.bindings.is_empty());
        assert_eq!(storage.bindings.get(), 4);
    }
}

#[test]
fn fresh_many_admits_its_vec_shell_and_commits_the_whole_batch_once() {
    for (count, work, storage) in [(0, 2, 64), (1, 6, 256), (2, 10, 384)] {
        boundary(
            work,
            storage,
            |budget| {
                let mut unifier = Unifier::default();
                let tracked = UnifierStorage::new(&unifier);
                unifier.fresh_many_in(count, budget, &tracked)
            },
            |types| {
                assert_eq!(
                    types,
                    (0..count)
                        .map(|index| Ty::Var(index as u32))
                        .collect::<Vec<_>>()
                )
            },
        );
    }

    let success = StopBudget::new(None);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_eq!(
        unifier.fresh_many_in(2, &success, &storage),
        Ok(vec![Ty::Var(0), Ty::Var(1)])
    );
    success.assert_admissions(&[1, 1, 1, 1, 1]);
    let final_poll = success.polls.get();

    for target in 1..=5 {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = StopBudget::new(Some((StopAt::Admission(target), stop)));
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            assert_stopped(&budget, stop, || {
                unifier.fresh_many_in(2, &budget, &storage)
            });
            assert!(unifier.bindings.is_empty());
            assert_eq!(storage.bindings.get(), if target == 1 { 0 } else { 4 });
        }
    }

    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let budget = StopBudget::new(Some((StopAt::Poll(final_poll), stop)));
        let mut unifier = Unifier::default();
        let storage = UnifierStorage::new(&unifier);
        assert_stopped(&budget, stop, || {
            unifier.fresh_many_in(2, &budget, &storage)
        });
        assert!(unifier.bindings.is_empty());
        assert_eq!(storage.bindings.get(), 4);
    }

    let budget = StopBudget::new(Some((StopAt::Admission(4), Stop::Error)));
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_stopped(&budget, Stop::Error, || {
        unifier.fresh_many_in(2, &budget, &storage)
    });
    assert!(unifier.bindings.is_empty());
    assert_eq!(storage.bindings.get(), 4);
}

#[test]
fn unifier_retirement_uses_the_exact_root_binding_and_trail_formula() {
    for (unifier, expected) in [
        (Unifier::default(), 4),
        (
            Unifier {
                bindings: vec![None]
                    .into_iter()
                    .map(super::unifier::Slot::Variable)
                    .collect(),
                trail: Vec::new(),
                row_trail: Vec::new(),
                transactions: 0,
                term_heads: std::collections::HashMap::new(),
            },
            5,
        ),
        (
            Unifier {
                bindings: vec![Some(Ty::Int)]
                    .into_iter()
                    .map(super::unifier::Slot::Variable)
                    .collect(),
                trail: Vec::new(),
                row_trail: Vec::new(),
                transactions: 0,
                term_heads: std::collections::HashMap::new(),
            },
            6,
        ),
        (
            Unifier {
                bindings: vec![Some(Ty::List(Box::new(Ty::Int)))]
                    .into_iter()
                    .map(super::unifier::Slot::Variable)
                    .collect(),
                trail: vec![(0, None)],
                row_trail: Vec::new(),
                transactions: 1,
                term_heads: std::collections::HashMap::new(),
            },
            11,
        ),
    ] {
        assert_eq!(ordinary(unifier.retirement_work_with(&Ordinary)), expected);
    }

    let populated = || Unifier {
        bindings: vec![Some(Ty::Bool)]
            .into_iter()
            .map(super::unifier::Slot::Variable)
            .collect(),
        trail: vec![(0, Some(Ty::Int))],
        row_trail: Vec::new(),
        transactions: 1,
        term_heads: std::collections::HashMap::new(),
    };
    for work in [10, 11] {
        let budget = limited(work, 0);
        assert_eq!(populated().retirement_work_in(&budget), Ok(10));
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work: 10,
                ..CompilerUsage::default()
            }
        );
    }
    let refused = limited(9, 0);
    assert!(matches!(
        populated().retirement_work_in(&refused),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(matches!(
        refused.stop_reason(),
        Some(CompilerError::BudgetExceeded { .. })
    ));
    let cancelled = CompilerControl::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(
        populated().retirement_work_in(&cancelled),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());

    let success = StopBudget::new(None);
    assert_eq!(populated().retirement_work_in(&success), Ok(10));
    success.assert_admissions(&[]);
    let final_poll = success.polls.get();

    for target in 1..=final_poll {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = StopBudget::new(Some((StopAt::Poll(target), stop)));
            let unifier = populated();
            assert_stopped(&budget, stop, || unifier.retirement_work_in(&budget));
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Bool)].map(super::unifier::Slot::Variable)
            );
            assert_eq!(unifier.trail, [(0, Some(Ty::Int))]);
        }
    }
}

#[test]
fn unifier_composite_retirement_has_exact_workspace_boundaries() {
    let populated = || Unifier {
        bindings: vec![Some(Ty::Tuple(Vec::new()))]
            .into_iter()
            .map(super::unifier::Slot::Variable)
            .collect(),
        trail: vec![(0, Some(Ty::Tuple(Vec::new())))],
        row_trail: Vec::new(),
        transactions: 1,
        term_heads: std::collections::HashMap::new(),
    };
    boundary(
        16,
        320,
        |budget| populated().retirement_work_in(budget),
        |work| assert_eq!(work, 12),
    );

    let success = StopBudget::new(None);
    assert_eq!(populated().retirement_work_in(&success), Ok(12));
    success.assert_admissions(&[1, 1, 1, 1]);
    let final_poll = success.polls.get();

    for target in 1..=4 {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = StopBudget::new(Some((StopAt::Admission(target), stop)));
            let unifier = populated();
            assert_stopped(&budget, stop, || unifier.retirement_work_in(&budget));
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Tuple(Vec::new()))].map(super::unifier::Slot::Variable)
            );
            assert_eq!(unifier.trail, [(0, Some(Ty::Tuple(Vec::new())))]);
        }
    }

    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let budget = StopBudget::new(Some((StopAt::Poll(final_poll), stop)));
        let unifier = populated();
        assert_stopped(&budget, stop, || unifier.retirement_work_in(&budget));
        assert_eq!(
            unifier.bindings,
            [Some(Ty::Tuple(Vec::new()))].map(super::unifier::Slot::Variable)
        );
        assert_eq!(unifier.trail, [(0, Some(Ty::Tuple(Vec::new())))]);
    }
}

fn unifier_bound_to(ty: Ty) -> Unifier {
    Unifier {
        bindings: vec![Some(ty)]
            .into_iter()
            .map(super::unifier::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: 0,
        term_heads: std::collections::HashMap::new(),
    }
}

#[test]
fn nontransactional_set_retires_only_the_displaced_child_before_mutation() {
    for work in 0..=4 {
        let budget = limited(work, 0);
        let mut unifier = unifier_bound_to(Ty::Int);
        let result = unifier.set_with(
            0,
            Some(Ty::Bool),
            &Controlled(&budget),
            &UnifierStorage::empty(),
        );
        if work >= 3 {
            assert_eq!(result, Ok(()));
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 3,
                    ..CompilerUsage::default()
                }
            );
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Bool)].map(super::unifier::Slot::Variable)
            );
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(matches!(
                budget.stop_reason(),
                Some(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Int)].map(super::unifier::Slot::Variable)
            );
        }
        assert!(unifier.trail.is_empty());
    }
    let success = StopBudget::new(None);
    let mut unifier = unifier_bound_to(Ty::Int);
    unifier
        .set_with(
            0,
            Some(Ty::Bool),
            &Controlled(&success),
            &UnifierStorage::empty(),
        )
        .unwrap();
    success.assert_admissions(&[]);
    assert_eq!(success.polls.get(), 2);
    for target in 1..=success.polls.get() {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = StopBudget::new(Some((StopAt::Poll(target), stop)));
            let mut unifier = unifier_bound_to(Ty::Int);
            assert_stopped(&budget, stop, || {
                unifier.set_with(
                    0,
                    Some(Ty::Bool),
                    &Controlled(&budget),
                    &UnifierStorage::empty(),
                )
            });
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Int)].map(super::unifier::Slot::Variable)
            );
            assert!(unifier.trail.is_empty());
        }
    }
    let cancelled = CompilerControl::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    let mut unifier = unifier_bound_to(Ty::Int);
    assert_eq!(
        unifier.set_with(
            0,
            Some(Ty::Bool),
            &Controlled(&cancelled),
            &UnifierStorage::empty()
        ),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert!(unifier.trail.is_empty());
    assert_eq!(
        unifier.bindings,
        [Some(Ty::Int)].map(super::unifier::Slot::Variable)
    );
}

#[test]
fn nontransactional_composite_set_preserves_actual_workspace_before_mutation() {
    boundary(
        7,
        160,
        |budget| {
            let mut unifier = unifier_bound_to(Ty::Tuple(Vec::new()));
            let storage = UnifierStorage::empty();
            unifier.set_with(0, Some(Ty::Bool), &Controlled(budget), &storage)?;
            Ok(unifier)
        },
        |unifier| {
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Bool)].map(super::unifier::Slot::Variable)
            );
            assert!(unifier.trail.is_empty());
        },
    );

    let success = StopBudget::new(None);
    let mut unifier = unifier_bound_to(Ty::Tuple(Vec::new()));
    unifier
        .set_with(
            0,
            Some(Ty::Bool),
            &Controlled(&success),
            &UnifierStorage::empty(),
        )
        .unwrap();
    success.assert_admissions(&[1, 1]);
    let final_poll = success.polls.get();
    assert_eq!(final_poll, 8);

    for target in 1..=2 {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = StopBudget::new(Some((StopAt::Admission(target), stop)));
            let mut unifier = unifier_bound_to(Ty::Tuple(Vec::new()));
            assert_stopped(&budget, stop, || {
                unifier.set_with(
                    0,
                    Some(Ty::Bool),
                    &Controlled(&budget),
                    &UnifierStorage::empty(),
                )
            });
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Tuple(Vec::new()))].map(super::unifier::Slot::Variable)
            );
            assert!(unifier.trail.is_empty());
        }
    }

    for target in 1..=final_poll {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = StopBudget::new(Some((StopAt::Poll(target), stop)));
            let mut unifier = unifier_bound_to(Ty::Tuple(Vec::new()));
            assert_stopped(&budget, stop, || {
                unifier.set_with(
                    0,
                    Some(Ty::Bool),
                    &Controlled(&budget),
                    &UnifierStorage::empty(),
                )
            });
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Tuple(Vec::new()))].map(super::unifier::Slot::Variable)
            );
            assert!(unifier.trail.is_empty());
        }
    }
}

#[test]
fn transactional_set_admits_the_trail_base_and_transfers_the_old_child() {
    boundary(
        4,
        96,
        |budget| {
            let mut unifier = unifier_bound_to(Ty::Int);
            unifier.transactions = 1;
            let storage = UnifierStorage::empty();
            unifier.set_with(0, Some(Ty::Bool), &Controlled(budget), &storage)?;
            Ok(unifier)
        },
        |unifier| {
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Bool)].map(super::unifier::Slot::Variable)
            );
            assert_eq!(unifier.trail, [(0, Some(Ty::Int))]);
        },
    );

    let success = StopBudget::new(None);
    let mut unifier = unifier_bound_to(Ty::Int);
    unifier.transactions = 1;
    let storage = UnifierStorage::empty();
    unifier
        .set_with(0, Some(Ty::Bool), &Controlled(&success), &storage)
        .unwrap();
    success.assert_admissions(&[3]);
    let final_poll = success.polls.get();

    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let budget = StopBudget::new(Some((StopAt::Admission(1), stop)));
        let mut unifier = unifier_bound_to(Ty::Int);
        unifier.transactions = 1;
        let storage = UnifierStorage::empty();
        assert_stopped(&budget, stop, || {
            unifier.set_with(0, Some(Ty::Bool), &Controlled(&budget), &storage)
        });
        assert_eq!(
            unifier.bindings,
            [Some(Ty::Int)].map(super::unifier::Slot::Variable)
        );
        assert!(unifier.trail.is_empty());
        assert_eq!(storage.trail.get(), 4);

        let budget = StopBudget::new(Some((StopAt::Poll(final_poll), stop)));
        let mut unifier = unifier_bound_to(Ty::Int);
        unifier.transactions = 1;
        let storage = UnifierStorage::empty();
        assert_stopped(&budget, stop, || {
            unifier.set_with(0, Some(Ty::Bool), &Controlled(&budget), &storage)
        });
        assert_eq!(
            unifier.bindings,
            [Some(Ty::Int)].map(super::unifier::Slot::Variable)
        );
        assert!(unifier.trail.is_empty());
        assert_eq!(storage.trail.get(), 4);
    }

    let mut unifier = Unifier {
        bindings: vec![None]
            .into_iter()
            .map(super::unifier::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: 1,
        term_heads: std::collections::HashMap::new(),
    };
    let storage = UnifierStorage::empty();
    unifier
        .set_with(0, Some(Ty::Bool), &Ordinary, &storage)
        .unwrap();
    assert_eq!(
        unifier.bindings,
        [Some(Ty::Bool)].map(super::unifier::Slot::Variable)
    );
    assert_eq!(unifier.trail, [(0, None)]);
}

#[test]
fn read_primitives_have_finite_leaf_and_binding_hop_bills() {
    let unifier = Unifier::default();
    boundary(
        3,
        64,
        |b| unifier.shallow_in(&Ty::Int, b),
        |t| assert_eq!(t, Ty::Int),
    );
    boundary(
        3,
        64,
        |b| unifier.resolve_in(&Ty::Int, b),
        |t| assert_eq!(t, Ty::Int),
    );
    boundary(
        3,
        64,
        |b| unifier.known_in(&Ty::Int, b),
        |t| assert_eq!(t, Ty::Int),
    );
    boundary(
        3,
        64,
        |b| unifier.join_in(&Ty::Never, &Ty::Bool, b),
        |t| assert_eq!(t, Ty::Bool),
    );
    boundary(
        6,
        160,
        |b| unifier.size_exceeds_in(&Ty::Int, 1, b),
        |v| assert!(!v),
    );
    boundary(
        5,
        160,
        |b| unifier.size_exceeds_in(&Ty::Int, 0, b),
        |v| assert!(v),
    );
    boundary(
        6,
        160,
        |b| unifier.is_resolved_in(&Ty::Int, b),
        |v| assert!(v),
    );
    boundary(
        6,
        160,
        |b| unifier.occurs_with(0, &Ty::Int, &Controlled(b)),
        |v| assert!(!v),
    );

    let mut bound = Unifier::default();
    let variable = bound.fresh();
    bound.unify(&variable, &Ty::Int).unwrap();
    boundary(
        4,
        64,
        |b| bound.shallow_in(&variable, b),
        |t| assert_eq!(t, Ty::Int),
    );

    let mut unresolved = Unifier::default();
    let variable = unresolved.fresh();
    boundary(
        3,
        64,
        |budget| unresolved.resolve_in(&variable, budget),
        |ty| assert_eq!(ty, Ty::Error),
    );
}

#[test]
fn early_read_answer_retires_the_shell_and_live_sibling() {
    let unifier = Unifier {
        bindings: vec![None]
            .into_iter()
            .map(super::unifier::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: 0,
        term_heads: std::collections::HashMap::new(),
    };
    let snapshot = Unifier {
        bindings: vec![None]
            .into_iter()
            .map(super::unifier::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: 0,
        term_heads: std::collections::HashMap::new(),
    };
    let ty = Ty::Map(Box::new(Ty::Var(0)), Box::new(Ty::Int));

    let owner_admissions = 4;
    let visited_nodes = 2 * 3;
    let scheduled_edges = 2;
    let retired_shell_and_sibling = 2;
    let work = owner_admissions + visited_nodes + scheduled_edges + retired_shell_and_sibling;
    let storage = 4 * LOGICAL_NODE_BYTES + 4 * LOGICAL_SLOT_BYTES;
    assert_eq!((work, storage), (14, 288));

    boundary(
        work,
        storage,
        |budget| unifier.occurs_with(0, &ty, &Controlled(budget)),
        |occurs| assert!(occurs),
    );
    assert_eq!(unifier, snapshot);
}

#[test]
fn read_workspaces_stop_cleanly_at_every_shared_lifecycle_boundary() {
    type Read = fn(&Unifier, &StopBudget) -> Result<bool, CompilerError>;
    let operations: [Read; 3] = [
        |unifier, budget| unifier.size_exceeds_in(&Ty::Int, 1, budget),
        |unifier, budget| unifier.is_resolved_in(&Ty::Int, budget),
        |unifier, budget| unifier.occurs_with(0, &Ty::Int, &Controlled(budget)),
    ];

    for operation in operations {
        let success = StopBudget::new(None);
        operation(&Unifier::default(), &success).unwrap();
        success.assert_admissions(&[1, 1]);
        let finish_exit_poll = success.polls.get();
        assert_eq!(finish_exit_poll, 6);
        let pop_poll = finish_exit_poll - 2;
        let finish_entry_poll = finish_exit_poll - 1;

        for target in [
            StopAt::Admission(1),
            StopAt::Admission(2),
            StopAt::Poll(pop_poll),
            StopAt::Poll(finish_entry_poll),
            StopAt::Poll(finish_exit_poll),
        ] {
            for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
                let budget = StopBudget::new(Some((target, stop)));
                let unifier = Unifier::default();
                let snapshot = Unifier::default();
                assert_stopped(&budget, stop, || operation(&unifier, &budget));
                assert_eq!(unifier, snapshot);
                let admissions: &[u64] = if target == StopAt::Admission(1) {
                    &[1]
                } else {
                    &[1, 1]
                };
                budget.assert_admissions(admissions);
            }
        }
    }
}

#[test]
fn semantic_mismatch_and_probe_results_stay_inside_the_control_result() {
    const PUBLIC_MATCH_ADMISSIONS: &[u64] = &[1, 1];
    const PUBLIC_MISMATCH_ADMISSIONS: &[u64] = &[1; 7];
    const PROBE_MATCH_ADMISSIONS: &[u64] = &[4, 1, 1];
    const PROBE_MISMATCH_ADMISSIONS: &[u64] = &[4, 1, 1, 1, 1, 1, 1, 1];

    boundary(
        10,
        128,
        |budget| {
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            unifier.unify_in(&Ty::Int, &Ty::Int, budget, &storage)
        },
        |result| assert_eq!(result, Ok(())),
    );
    boundary(
        24,
        480,
        |budget| {
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            unifier.unify_in(&Ty::Int, &Ty::Bool, budget, &storage)
        },
        |result| assert_eq!(result, Err((Ty::Int, Ty::Bool))),
    );
    boundary(
        23,
        192,
        |b| Unifier::default().probe_with(&Ty::Int, &Ty::Int, &Controlled(b)),
        |v| assert!(v),
    );
    boundary(
        42,
        544,
        |b| Unifier::default().probe_with(&Ty::Int, &Ty::Bool, &Controlled(b)),
        |v| assert!(!v),
    );

    let success = StopBudget::new(None);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_eq!(
        unifier.unify_in(&Ty::Int, &Ty::Int, &success, &storage),
        Ok(Ok(()))
    );
    success.assert_admissions(PUBLIC_MATCH_ADMISSIONS);
    assert_eq!(success.polls.get(), 6);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 10,
            storage: 128,
            ..CompilerUsage::default()
        }
    );

    let success = StopBudget::new(None);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_eq!(
        unifier.unify_in(&Ty::Int, &Ty::Bool, &success, &storage),
        Ok(Err((Ty::Int, Ty::Bool)))
    );
    success.assert_admissions(PUBLIC_MISMATCH_ADMISSIONS);
    assert_eq!(success.polls.get(), 19);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 24,
            storage: 480,
            ..CompilerUsage::default()
        }
    );

    let success = StopBudget::new(None);
    assert_eq!(
        Unifier::default().probe_with(&Ty::Int, &Ty::Int, &Controlled(&success)),
        Ok(true)
    );
    success.assert_admissions(PROBE_MATCH_ADMISSIONS);
    assert_eq!(success.polls.get(), 11);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 23,
            storage: 192,
            ..CompilerUsage::default()
        }
    );

    let success = StopBudget::new(None);
    assert_eq!(
        Unifier::default().probe_with(&Ty::Int, &Ty::Bool, &Controlled(&success)),
        Ok(false)
    );
    success.assert_admissions(PROBE_MISMATCH_ADMISSIONS);
    assert_eq!(success.polls.get(), 27);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 42,
            storage: 544,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn scalar_mismatch_probe_cleans_up_at_every_admission_and_poll() {
    const ADMISSIONS: &[u64] = &[4, 1, 1, 1, 1, 1, 1, 1];
    const POLLS: usize = 27;

    for target in lifecycle_targets(ADMISSIONS.len(), POLLS) {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let unifier = Unifier::default();
            let before = snapshot(&unifier);
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier.probe_with(&Ty::Int, &Ty::Bool, &Controlled(&budget))
            });
            assert_admitted_prefix(&budget, ADMISSIONS);
            assert_eq!(unifier, before);
        }
    }
}

fn free_probe_unifier() -> Unifier {
    Unifier {
        bindings: vec![None]
            .into_iter()
            .map(super::unifier::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: 0,
        term_heads: std::collections::HashMap::new(),
    }
}

#[test]
fn probes_copy_bound_and_free_bindings_with_exact_bills() {
    const BOUND_ADMISSIONS: &[u64] = &[4, 1, 1, 1, 1];
    const FREE_ADMISSIONS: &[u64] = &[4, 1, 1, 1, 1, 1];

    boundary(
        32,
        352,
        |budget| unifier_bound_to(Ty::Int).probe_with(&Ty::Var(0), &Ty::Int, &Controlled(budget)),
        |compatible| assert!(compatible),
    );
    boundary(
        35,
        448,
        |budget| free_probe_unifier().probe_with(&Ty::Var(0), &Ty::Int, &Controlled(budget)),
        |compatible| assert!(compatible),
    );

    let success = StopBudget::new(None);
    let bound = unifier_bound_to(Ty::Int);
    let before = snapshot(&bound);
    assert_eq!(
        bound.probe_with(&Ty::Var(0), &Ty::Int, &Controlled(&success)),
        Ok(true)
    );
    success.assert_admissions(BOUND_ADMISSIONS);
    assert_eq!(success.polls.get(), 16);
    assert_eq!(bound, before);

    let success = StopBudget::new(None);
    let free = free_probe_unifier();
    let before = snapshot(&free);
    assert_eq!(
        free.probe_with(&Ty::Var(0), &Ty::Int, &Controlled(&success)),
        Ok(true)
    );
    success.assert_admissions(FREE_ADMISSIONS);
    assert_eq!(success.polls.get(), 21);
    assert_eq!(free, before);

    for target in lifecycle_targets(FREE_ADMISSIONS.len(), 21) {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let unifier = free_probe_unifier();
            let before = snapshot(&unifier);
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier.probe_with(&Ty::Var(0), &Ty::Int, &Controlled(&budget))
            });
            assert_admitted_prefix(&budget, FREE_ADMISSIONS);
            assert_eq!(unifier, before);
        }
    }
}

fn live_sibling_mismatch_types() -> (Ty, Ty) {
    (
        Ty::Tuple(vec![Ty::Int, Ty::List(Box::new(Ty::Str))]),
        Ty::Tuple(vec![Ty::Bool, Ty::List(Box::new(Ty::Bool))]),
    )
}

#[test]
fn nested_mismatch_retires_the_unvisited_composite_sibling_at_every_boundary() {
    let (left, right) = live_sibling_mismatch_types();
    let success = StopBudget::new(None);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_eq!(
        unifier.unify_in(&left, &right, &success, &storage),
        Ok(Err((left, right)))
    );
    let admissions = success.admitted.borrow().clone();
    let polls = success.polls.get();
    assert!(!admissions.is_empty());
    assert!(polls > admissions.len());
    assert_eq!(unifier, Unifier::default());
    assert_eq!((storage.bindings.get(), storage.trail.get()), (0, 0));

    for target in lifecycle_targets(admissions.len(), polls) {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let (left, right) = live_sibling_mismatch_types();
            let mut unifier = Unifier::default();
            let before = snapshot(&unifier);
            let storage = UnifierStorage::new(&unifier);
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier.unify_in(&left, &right, &budget, &storage)
            });
            assert_admitted_prefix(&budget, &admissions);
            assert_eq!(unifier, before);
            assert_eq!((storage.bindings.get(), storage.trail.get()), (0, 0));
        }
    }
}

#[test]
fn compatible_structural_unification_extracts_every_owned_container_form() {
    let cases = [
        ("tuple", Ty::Tuple(vec![Ty::Int, Ty::Str])),
        ("list", Ty::List(Box::new(Ty::Int))),
        ("map", Ty::Map(Box::new(Ty::Int), Box::new(Ty::Bool))),
        ("set", Ty::Set(Box::new(Ty::Int))),
        ("deque", Ty::Deque(Box::new(Ty::Int))),
        ("heap", Ty::Heap(Box::new(Ty::Int))),
        (
            "function",
            Ty::Fn(
                vec![Ty::Int, Ty::Bool],
                Box::new(Ty::Str),
                crate::check::types::Row::free(),
            ),
        ),
        ("task", Ty::Task(Box::new(Ty::Int))),
        ("channel", Ty::Chan(Box::new(Ty::Int))),
        ("struct", Ty::Struct(StructId(7), vec![Ty::Int, Ty::Bool])),
        ("enum", Ty::Enum(EnumId(9), vec![Ty::Str])),
    ];

    for (name, left) in cases {
        let right = left.clone();
        let success = StopBudget::new(None);
        let mut unifier = Unifier::default();
        let storage = UnifierStorage::new(&unifier);
        assert_eq!(
            unifier.unify_in(&left, &right, &success, &storage),
            Ok(Ok(())),
            "{name}"
        );
        assert!(!success.admitted.borrow().is_empty(), "{name}");
        assert!(success.polls.get() > 0, "{name}");
        assert_eq!(unifier, Unifier::default(), "{name}");
        assert_eq!(
            (storage.bindings.get(), storage.trail.get()),
            (0, 0),
            "{name}"
        );
    }
}

#[test]
fn map_compatibility_and_early_tuple_mismatch_have_pinned_structural_bills() {
    const MAP_ADMISSIONS: &[u64] = &[1; 52];
    const TUPLE_ADMISSIONS: &[u64] = &[1; 41];

    let map = || Ty::Map(Box::new(Ty::Int), Box::new(Ty::Bool));
    boundary(
        157,
        3232,
        |budget| {
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            unifier.unify_in(&map(), &map(), budget, &storage)
        },
        |result| assert_eq!(result, Ok(())),
    );

    let success = StopBudget::new(None);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_eq!(
        unifier.unify_in(&map(), &map(), &success, &storage),
        Ok(Ok(()))
    );
    success.assert_admissions(MAP_ADMISSIONS);
    assert_eq!(success.polls.get(), 171);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 157,
            storage: 3232,
            ..CompilerUsage::default()
        }
    );

    let tuple_left = || Ty::Tuple(vec![Ty::Int, Ty::Int]);
    let tuple_right = || Ty::Tuple(vec![Ty::Bool, Ty::Int]);
    boundary(
        127,
        2784,
        |budget| {
            let mut unifier = Unifier::default();
            let storage = UnifierStorage::new(&unifier);
            unifier.unify_in(&tuple_left(), &tuple_right(), budget, &storage)
        },
        |result| assert_eq!(result, Err((tuple_left(), tuple_right()))),
    );

    let success = StopBudget::new(None);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    assert_eq!(
        unifier.unify_in(&tuple_left(), &tuple_right(), &success, &storage),
        Ok(Err((tuple_left(), tuple_right())))
    );
    success.assert_admissions(TUPLE_ADMISSIONS);
    assert_eq!(success.polls.get(), 133);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 127,
            storage: 2784,
            ..CompilerUsage::default()
        }
    );
}

fn representative_compatible_structures() -> [(Ty, Ty); 2] {
    [
        (
            Ty::Map(Box::new(Ty::Int), Box::new(Ty::Bool)),
            Ty::Map(Box::new(Ty::Int), Box::new(Ty::Bool)),
        ),
        (
            Ty::Fn(
                vec![Ty::Int, Ty::List(Box::new(Ty::Str))],
                Box::new(Ty::Map(Box::new(Ty::Str), Box::new(Ty::Bool))),
                crate::check::types::Row::free(),
            ),
            Ty::Fn(
                vec![Ty::Int, Ty::List(Box::new(Ty::Str))],
                Box::new(Ty::Map(Box::new(Ty::Str), Box::new(Ty::Bool))),
                crate::check::types::Row::free(),
            ),
        ),
    ]
}

#[test]
fn compatible_map_and_function_extraction_clean_up_at_every_boundary() {
    for (left, right) in representative_compatible_structures() {
        let success = StopBudget::new(None);
        let mut unifier = Unifier::default();
        let storage = UnifierStorage::new(&unifier);
        assert_eq!(
            unifier.unify_in(&left, &right, &success, &storage),
            Ok(Ok(()))
        );
        let admissions = success.admitted.borrow().clone();
        let polls = success.polls.get();
        assert_eq!(unifier, Unifier::default());
        assert_eq!((storage.bindings.get(), storage.trail.get()), (0, 0));

        for target in lifecycle_targets(admissions.len(), polls) {
            for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
                let mut unifier = Unifier::default();
                let before = snapshot(&unifier);
                let storage = UnifierStorage::new(&unifier);
                let budget = StopBudget::new(Some((target, stop)));
                assert_stopped(&budget, stop, || {
                    unifier.unify_in(&left, &right, &budget, &storage)
                });
                assert_admitted_prefix(&budget, &admissions);
                assert_eq!(unifier, before);
                assert_eq!((storage.bindings.get(), storage.trail.get()), (0, 0));
            }
        }
    }
}

fn nested_bound_mismatch_unifier() -> Unifier {
    Unifier {
        bindings: vec![Some(Ty::Int)]
            .into_iter()
            .map(super::unifier::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: 0,
        term_heads: std::collections::HashMap::new(),
    }
}

#[test]
fn structural_unification_resolves_owned_variables_without_overwriting_the_source_binding() {
    let left = Ty::Tuple(vec![Ty::Var(0)]);
    let right = Ty::Tuple(vec![Ty::Bool]);
    let success = StopBudget::new(None);
    let mut unifier = nested_bound_mismatch_unifier();
    let before = snapshot(&unifier);
    assert_eq!(
        unifier.unify_in(&left, &right, &success, &UnifierStorage::empty(),),
        Ok(Err((left, right)))
    );
    assert_eq!(unifier, before);
    let admissions = success.admitted.borrow().clone();
    let polls = success.polls.get();

    for target in lifecycle_targets(admissions.len(), polls) {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let left = Ty::Tuple(vec![Ty::Var(0)]);
            let right = Ty::Tuple(vec![Ty::Bool]);
            let mut unifier = nested_bound_mismatch_unifier();
            let before = snapshot(&unifier);
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier.unify_in(&left, &right, &budget, &UnifierStorage::empty())
            });
            assert_admitted_prefix(&budget, &admissions);
            assert_eq!(unifier, before);
        }
    }
}

fn occurs_mismatch_unifier() -> Unifier {
    Unifier {
        bindings: vec![None]
            .into_iter()
            .map(super::unifier::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: 0,
        term_heads: std::collections::HashMap::new(),
    }
}

#[test]
fn occurs_mismatch_preserves_the_original_owned_pair_and_free_source() {
    const ADMISSIONS: &[u64] = &[1; 12];
    let cyclic = || Ty::List(Box::new(Ty::Var(0)));

    boundary(
        35,
        808,
        |budget| {
            let mut unifier = occurs_mismatch_unifier();
            let result =
                unifier.unify_in(&Ty::Var(0), &cyclic(), budget, &UnifierStorage::empty())?;
            Ok((result, unifier))
        },
        |(result, unifier)| {
            assert_eq!(result, Err((Ty::Var(0), cyclic())));
            assert_eq!(unifier, occurs_mismatch_unifier());
        },
    );

    let success = StopBudget::new(None);
    let mut unifier = occurs_mismatch_unifier();
    assert_eq!(
        unifier.unify_in(&Ty::Var(0), &cyclic(), &success, &UnifierStorage::empty(),),
        Ok(Err((Ty::Var(0), cyclic())))
    );
    success.assert_admissions(ADMISSIONS);
    assert_eq!(success.polls.get(), 36);
    assert_eq!(unifier, occurs_mismatch_unifier());

    let success = StopBudget::new(None);
    let mut unifier = occurs_mismatch_unifier();
    assert_eq!(
        unifier.unify_in(&cyclic(), &Ty::Var(0), &success, &UnifierStorage::empty(),),
        Ok(Err((cyclic(), Ty::Var(0))))
    );
    success.assert_admissions(ADMISSIONS);
    assert_eq!(success.polls.get(), 36);
    assert_eq!(unifier, occurs_mismatch_unifier());

    for target in lifecycle_targets(ADMISSIONS.len(), 36) {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let mut unifier = occurs_mismatch_unifier();
            let before = snapshot(&unifier);
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier.unify_in(&Ty::Var(0), &cyclic(), &budget, &UnifierStorage::empty())
            });
            assert_admitted_prefix(&budget, ADMISSIONS);
            assert_eq!(unifier, before);
        }
    }

    let unifier = occurs_mismatch_unifier();
    let before = snapshot(&unifier);
    let budget = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        unifier.probe_with(&Ty::Var(0), &cyclic(), &Controlled(&budget)),
        Ok(false)
    );
    assert_eq!(unifier, before);
}

fn open_transaction_probe_unifier() -> Unifier {
    Unifier {
        bindings: vec![Some(Ty::List(Box::new(Ty::Int))), None]
            .into_iter()
            .map(super::unifier::Slot::Variable)
            .collect(),
        trail: vec![(0, None)],
        row_trail: Vec::new(),
        transactions: 1,
        term_heads: std::collections::HashMap::new(),
    }
}

#[test]
fn probe_preserves_an_open_transaction_on_success_mismatch_and_abnormal_exit() {
    let cases = [(Ty::Var(1), Ty::Bool, true), (Ty::Var(0), Ty::Bool, false)];

    for (left, right, expected) in cases {
        let unifier = open_transaction_probe_unifier();
        let before = snapshot(&unifier);
        let success = StopBudget::new(None);
        assert_eq!(
            unifier.probe_with(&left, &right, &Controlled(&success)),
            Ok(expected)
        );
        assert_eq!(unifier, before);
        let admissions = success.admitted.borrow().clone();
        let polls = success.polls.get();
        let usage = success.control.usage();
        assert!(!admissions.is_empty());
        assert!(polls > 0);

        for target in lifecycle_targets(admissions.len(), polls) {
            for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
                let unifier = open_transaction_probe_unifier();
                let before = snapshot(&unifier);
                let budget = StopBudget::new(Some((target, stop)));
                assert_stopped(&budget, stop, || {
                    unifier.probe_with(&left, &right, &Controlled(&budget))
                });
                assert_admitted_prefix(&budget, &admissions);
                assert_eq!(unifier, before);
            }
        }

        for (work, storage) in [
            (usage.work - 1, usage.storage),
            (usage.work, usage.storage - 1),
        ] {
            let unifier = open_transaction_probe_unifier();
            let before = snapshot(&unifier);
            let budget = limited(work, storage);
            assert!(matches!(
                unifier.probe_with(&left, &right, &Controlled(&budget)),
                Err(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(unifier, before);
        }
    }
}

#[test]
fn compatibility_terminal_preserves_nonbinding_open_state_and_caller_storage() {
    let cases = [(Ty::Int, Ty::Int, true), (Ty::Int, Ty::Bool, false)];

    for (left, right, expected) in cases {
        let success = StopBudget::new(None);
        let mut unifier = open_transaction_probe_unifier();
        let before = snapshot(&unifier);
        let storage = UnifierStorage {
            bindings: Cell::new(4),
            trail: Cell::new(4),
            row_trail: Cell::new(0),
            term_heads: Cell::new(0),
        };
        assert_eq!(
            unifier.is_compatible_in(&left, &right, &success, &storage),
            Ok(expected)
        );
        assert_eq!(unifier, before);
        assert_eq!((storage.bindings.get(), storage.trail.get()), (4, 4));
        let admissions = success.admitted.borrow().clone();
        let polls = success.polls.get();

        for target in lifecycle_targets(admissions.len(), polls) {
            for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
                let budget = StopBudget::new(Some((target, stop)));
                let mut unifier = open_transaction_probe_unifier();
                let before = snapshot(&unifier);
                let storage = UnifierStorage {
                    bindings: Cell::new(4),
                    trail: Cell::new(4),
                    row_trail: Cell::new(0),
                    term_heads: Cell::new(0),
                };
                assert_stopped(&budget, stop, || {
                    unifier.is_compatible_in(&left, &right, &budget, &storage)
                });
                assert_admitted_prefix(&budget, &admissions);
                assert_eq!(unifier, before);
                assert_eq!((storage.bindings.get(), storage.trail.get()), (4, 4));
            }
        }
    }
}

#[test]
fn trail_capacity_refusal_precedes_the_binding_change() {
    for storage_limit in [543, 544] {
        let budget = limited(22, storage_limit);
        let mut unifier = Unifier::default();
        let storage = UnifierStorage::new(&unifier);
        let variable = unifier.fresh_in(&budget, &storage).unwrap();
        let checkpoint = unifier.checkpoint();
        let result = unifier.unify_in(&variable, &Ty::Int, &budget, &storage);
        if storage_limit == 543 {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(unifier.bindings[0].variable().is_none());
            assert!(unifier.trail.is_empty());
            assert_eq!(storage.trail.get(), 0);
        } else {
            assert_eq!(result, Ok(Ok(())));
            assert_eq!(unifier.bindings[0].variable(), &Some(Ty::Int));
            assert_eq!(unifier.trail.len(), 1);
            assert_eq!(storage.trail.get(), 4);
        }
        let usage = budget.usage();
        unifier.rollback(checkpoint);
        assert_eq!(budget.usage(), usage);
        assert!(!unifier.has_open_transaction());
    }
}

#[test]
fn rollback_retains_logical_capacities_without_refunding_usage() {
    let budget = limited(44, 1024);
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    for (work, bytes) in [(22, 544), (44, 1024)] {
        let checkpoint = unifier.checkpoint();
        let variable = unifier.fresh_in(&budget, &storage).unwrap();
        assert_eq!(variable, Ty::Var(0));
        assert_eq!(
            unifier.unify_in(&variable, &Ty::Int, &budget, &storage),
            Ok(Ok(()))
        );
        let before = budget.usage();
        assert_eq!(before.work, work);
        assert_eq!(before.storage, bytes);
        unifier.rollback(checkpoint);
        assert!(unifier.bindings.is_empty());
        assert!(unifier.trail.is_empty());
        assert_eq!((storage.bindings.get(), storage.trail.get()), (4, 4));
        assert_eq!(budget.usage(), before);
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

#[test]
fn marking_counts_shared_occurrences_and_only_changes_a_free_variable_once() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    let variable = unifier.fresh_in(&budget, &storage).unwrap();
    let shared = unifier.fresh_in(&budget, &storage).unwrap();
    let binding = Ty::List(Box::new(variable.clone()));
    assert_eq!(
        unifier.unify_in(&shared, &binding, &budget, &storage),
        Ok(Ok(()))
    );
    let ty = Ty::Tuple(vec![shared.clone(), shared]);
    assert_eq!(unifier.size_exceeds_in(&ty, 4, &budget), Ok(true));
    assert_eq!(unifier.size_exceeds_in(&ty, 5, &budget), Ok(false));
    assert_eq!(unifier.resolve_in(&variable, &budget), Ok(Ty::Error));
    let checkpoint = unifier.checkpoint();
    unifier.mark_in(&ty, &budget, &storage).unwrap();
    assert_eq!(unifier.trail.len(), 1);
    assert_eq!(unifier.known_in(&variable, &budget), Ok(Ty::Error));
    assert_eq!(unifier.is_resolved_in(&ty, &budget), Ok(true));
    unifier.rollback(checkpoint);
    assert_eq!(unifier.known_in(&variable, &budget), Ok(variable));
}

fn free_mark_unifier(transactional: bool) -> Unifier {
    Unifier {
        bindings: vec![None]
            .into_iter()
            .map(super::unifier::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: u32::from(transactional),
        term_heads: std::collections::HashMap::new(),
    }
}

fn duplicate_mark_unifier() -> (Unifier, Ty) {
    (
        Unifier {
            bindings: vec![None, None]
                .into_iter()
                .map(super::unifier::Slot::Variable)
                .collect(),
            trail: Vec::new(),
            row_trail: Vec::new(),
            transactions: 1,
            term_heads: std::collections::HashMap::new(),
        },
        Ty::Tuple(vec![Ty::Var(1), Ty::Var(0), Ty::Var(1)]),
    )
}

#[test]
fn marking_has_exact_resolved_free_and_duplicate_bills() {
    boundary(
        8,
        224,
        |budget| {
            let mut unifier = Unifier::default();
            unifier.mark_in(&Ty::Int, budget, &UnifierStorage::empty())?;
            Ok(unifier)
        },
        |unifier| assert_eq!(unifier, Unifier::default()),
    );
    boundary(
        14,
        384,
        |budget| {
            let mut unifier = free_mark_unifier(false);
            unifier.mark_in(&Ty::Var(0), budget, &UnifierStorage::empty())?;
            Ok(unifier)
        },
        |unifier| {
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Error)].map(super::unifier::Slot::Variable)
            );
            assert!(unifier.trail.is_empty());
        },
    );
    boundary(
        17,
        480,
        |budget| {
            let mut unifier = free_mark_unifier(true);
            unifier.mark_in(&Ty::Var(0), budget, &UnifierStorage::empty())?;
            Ok(unifier)
        },
        |unifier| {
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Error)].map(super::unifier::Slot::Variable)
            );
            assert_eq!(unifier.trail, [(0, None)]);
        },
    );
    boundary(
        43,
        864,
        |budget| {
            let (mut unifier, ty) = duplicate_mark_unifier();
            unifier.mark_in(&ty, budget, &UnifierStorage::empty())?;
            Ok(unifier)
        },
        |unifier| {
            assert_eq!(
                unifier.bindings,
                [Some(Ty::Error), Some(Ty::Error)].map(super::unifier::Slot::Variable)
            );
            assert_eq!(unifier.trail, [(1, None), (0, None)]);
        },
    );
}

#[test]
fn marking_is_atomic_at_every_workspace_and_publication_boundary() {
    const ADMISSIONS: &[u64] = &[1, 1, 1, 1, 1, 1, 1, 1, 1, 3, 1, 3];
    let (mut unifier, ty) = duplicate_mark_unifier();
    let success = StopBudget::new(None);
    unifier
        .mark_in(&ty, &success, &UnifierStorage::empty())
        .unwrap();
    success.assert_admissions(ADMISSIONS);
    assert_eq!(success.polls.get(), 28);
    assert_eq!(
        success.control.usage(),
        CompilerUsage {
            work: 43,
            storage: 864,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(
        unifier.bindings,
        [Some(Ty::Error), Some(Ty::Error)].map(super::unifier::Slot::Variable)
    );
    assert_eq!(unifier.trail, [(1, None), (0, None)]);

    for target in (1..=ADMISSIONS.len())
        .map(StopAt::Admission)
        .chain((1..=success.polls.get()).map(StopAt::Poll))
    {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let (mut unifier, ty) = duplicate_mark_unifier();
            let before = Unifier {
                bindings: unifier.bindings.clone(),
                trail: unifier.trail.clone(),
                row_trail: unifier.row_trail.clone(),
                transactions: unifier.transactions,
                term_heads: unifier.term_heads.clone(),
            };
            let budget = StopBudget::new(Some((target, stop)));
            assert_stopped(&budget, stop, || {
                unifier.mark_in(&ty, &budget, &UnifierStorage::empty())
            });
            let admitted = budget.admitted.borrow();
            assert_eq!(admitted.as_slice(), &ADMISSIONS[..admitted.len()]);
            assert_eq!(unifier, before);
        }
    }

    for (transactional, work, storage) in [
        (false, 13, 384),
        (false, 14, 383),
        (true, 42, 864),
        (true, 43, 863),
    ] {
        let (mut unifier, ty) = if transactional {
            duplicate_mark_unifier()
        } else {
            (free_mark_unifier(false), Ty::Var(0))
        };
        let before = Unifier {
            bindings: unifier.bindings.clone(),
            trail: unifier.trail.clone(),
            row_trail: unifier.row_trail.clone(),
            transactions: unifier.transactions,
            term_heads: unifier.term_heads.clone(),
        };
        let budget = limited(work, storage);
        assert!(matches!(
            unifier.mark_in(&ty, &budget, &UnifierStorage::empty()),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(unifier, before);
    }
}

#[test]
fn cancellation_is_never_reported_as_incompatible_types() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    budget.cancel_handle().cancel();
    assert_eq!(
        unifier.fresh_in(&budget, &storage),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.shallow_in(&Ty::Int, &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.resolve_in(&Ty::Int, &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.known_in(&Ty::Int, &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.size_exceeds_in(&Ty::Int, 0, &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.is_resolved_in(&Ty::Int, &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.occurs_with(0, &Ty::Int, &Controlled(&budget)),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.mark_in(&Ty::Int, &budget, &storage),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.unify_in(&Ty::Int, &Ty::Bool, &budget, &storage),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.probe_with(&Ty::Int, &Ty::Bool, &Controlled(&budget)),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        unifier.join_in(&Ty::Never, &Ty::Bool, &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(budget.usage(), CompilerUsage::default());
    assert!(unifier.bindings.is_empty());
}

#[test]
fn cancellation_after_trail_reservation_keeps_the_before_image_owner_unchanged() {
    struct CancelOnTrail(CompilerControl);

    impl Budget for CancelOnTrail {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.0.charge(usage)?;
            if self.0.usage().storage == 544 {
                self.0.cancel_handle().cancel();
            }
            Ok(())
        }

        fn poll(&self) -> Result<(), CompilerError> {
            self.0.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.0.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.0.overflow_error()
        }
    }

    let budget = CancelOnTrail(limited(22, 544));
    let mut unifier = Unifier::default();
    let storage = UnifierStorage::new(&unifier);
    let variable = unifier.fresh_in(&budget, &storage).unwrap();
    let checkpoint = unifier.checkpoint();
    assert_eq!(
        unifier.unify_in(&variable, &Ty::Int, &budget, &storage),
        Err(CompilerError::Cancelled)
    );
    assert!(unifier.bindings[0].variable().is_none());
    assert!(unifier.trail.is_empty());
    assert_eq!(storage.trail.get(), 4);
    assert_eq!(budget.0.stop_reason(), Some(CompilerError::Cancelled));
    let usage = budget.0.usage();
    unifier.rollback(checkpoint);
    assert_eq!(budget.0.usage(), usage);
    assert!(!unifier.has_open_transaction());
}
