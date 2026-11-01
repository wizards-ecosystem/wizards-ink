use super::*;
use crate::compiler_control::CompilerProfile;

use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::transaction::TransferredVec;
use crate::check::transaction::retire::{prepare_diagnostic, prepare_optional_diagnostic};
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerError, CompilerLimits, CompilerUsage};
use crate::diagnostics::Severity;
use crate::span::Span;

struct FinalPollBudget {
    control: CompilerControl,
    stop: InjectedStop,
}

impl FinalPollBudget {
    fn new(stop: InjectedStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            stop,
        }
    }
}

impl Budget for FinalPollBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        match self.stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected reserve final-poll panic"),
        }
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

struct StopAtPollBudget {
    control: CompilerControl,
    stop_at: usize,
    stop: InjectedStop,
    polls: Cell<usize>,
}

impl StopAtPollBudget {
    fn new(stop_at: usize, stop: InjectedStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            stop_at,
            stop,
            polls: Cell::new(0),
        }
    }
}

impl Budget for StopAtPollBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if poll == self.stop_at {
            return match self.stop {
                InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
                InjectedStop::Cancel => {
                    self.control.cancel_handle().cancel();
                    self.control.poll()
                }
                InjectedStop::Panic => panic!("injected diagnostic publication panic"),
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
}

fn publish_diagnostic(
    budget: &dyn Budget,
    storage: &TableStorage,
    diagnostics: &mut Vec<crate::diagnostics::Diagnostic>,
    built: &Cell<bool>,
) -> CheckResult<()> {
    let producer = prepare_diagnostic(budget, Severity::Error, "fixture", Span::new(0, 1))?;
    let prepared = storage.prepare_diagnostic(budget, diagnostics)?;
    prepared.try_publish(producer, || {
        built.set(true);
        Ok(String::new())
    })
}

fn publish_diagnostic_batch(
    budget: &dyn Budget,
    storage: &TableStorage,
    diagnostics: &mut Vec<crate::diagnostics::Diagnostic>,
    count: usize,
) -> CheckResult<()> {
    let mut batch = TransferredVec::new(budget)?;
    for index in 0..count {
        let code = if index == 0 { "first" } else { "second" };
        let producer =
            prepare_diagnostic(budget, Severity::Error, code, Span::new(index as u32, 1))?;
        batch.try_push_with(budget, || producer.try_create(|| Ok(String::new())))?;
    }
    storage
        .prepare_diagnostic_batch(budget, diagnostics, batch.finish())?
        .commit()?;
    Ok(())
}

fn publish_optional_fixture(
    budget: &dyn Budget,
    storage: &TableStorage,
    diagnostics: &mut Vec<crate::diagnostics::Diagnostic>,
    some: bool,
    built: &Cell<bool>,
) -> CheckResult<()> {
    let producer = prepare_optional_diagnostic(budget)?;
    let diagnostic = producer.try_create(|| {
        if !some {
            return Ok(None);
        }
        let producer = prepare_diagnostic(budget, Severity::Error, "optional", Span::new(0, 1))?;
        producer
            .try_create(|| {
                built.set(true);
                Ok(String::new())
            })
            .map(Some)
    })?;
    storage.publish_optional_diagnostic(budget, diagnostics, diagnostic)
}

#[test]
fn capacity_commits_only_a_successful_closure() {
    let cell = Cell::new(4);
    assert_eq!(
        capacity(&cell, |logical| {
            *logical = 8;
            Ok(17)
        }),
        Ok(17)
    );
    assert_eq!(cell.get(), 8);

    assert_eq!(
        capacity(&cell, |logical| {
            *logical = 16;
            Err::<(), _>(CompilerError::Invalidated)
        }),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(cell.get(), 8);
}

#[test]
fn prepared_diagnostic_capacity_is_exact_and_commits_explicitly() {
    let exact = CompilerControl::new(
        CompilerLimits {
            work: 1,
            storage: 32,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let storage = TableStorage::default();
    let mut diagnostics = Vec::new();
    let prepared = storage
        .prepare_diagnostic_capacity(&exact, &mut diagnostics, 1)
        .unwrap();
    assert_eq!(storage.diagnostic_capacity(), 0);
    assert!(diagnostics.is_empty());
    storage.commit_diagnostic_capacity(prepared);
    assert_eq!(storage.diagnostic_capacity(), 4);
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 1,
            storage: 32,
            ..CompilerUsage::default()
        }
    );

    for (work, bytes) in [(0, 32), (1, 31)] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage: bytes,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let storage = TableStorage::default();
        let mut diagnostics = Vec::new();
        assert!(matches!(
            storage.prepare_diagnostic_capacity(&budget, &mut diagnostics, 1),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(storage.diagnostic_capacity(), 0);
        assert!(diagnostics.is_empty());
    }
}

#[test]
fn reserve_final_poll_never_commits_a_stopped_capacity() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let cell = Cell::new(4);
        let mut values = vec![0_u8];
        let budget = FinalPollBudget::new(stop);
        let result = catch_unwind(AssertUnwindSafe(|| {
            capacity(&cell, |logical| {
                reserve_vec(&budget, &mut values, logical, 5)
            })
        }));

        match (stop, result) {
            (InjectedStop::Error, Ok(result)) => {
                assert_eq!(result, Err(CompilerError::Invalidated));
            }
            (InjectedStop::Cancel, Ok(result)) => {
                assert_eq!(result, Err(CompilerError::Cancelled));
            }
            (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected reserve outcome"),
        }
        assert_eq!(cell.get(), 4);
        assert_eq!(values, [0]);
        assert_eq!(
            budget.control.usage(),
            CompilerUsage {
                work: 1,
                storage: 32,
                ..CompilerUsage::default()
            }
        );
    }
}

#[test]
fn naming_diagnostic_capacity_survives_the_table_handoff() {
    let storage = TableStorage::with_diagnostics(4);
    let mut diagnostics = vec![0u8];
    diagnostics.reserve_exact(64);
    let budget = CompilerControl::new(
        CompilerLimits {
            work: 0,
            storage: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    capacity(&storage.diagnostics, |capacity| {
        reserve_vec(&budget, &mut diagnostics, capacity, 2)
    })
    .unwrap();
    assert_eq!(storage.diagnostics.get(), 4);
    assert_eq!(budget.usage(), CompilerUsage::default());

    for limit in [31, 32] {
        let storage = TableStorage::with_diagnostics(4);
        let budget = CompilerControl::new(
            CompilerLimits {
                work: 1,
                storage: limit,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = capacity(&storage.diagnostics, |capacity| {
            reserve_vec(&budget, &mut diagnostics, capacity, 5)
        });
        if limit == 31 {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(storage.diagnostics.get(), 4);
            assert_eq!(budget.usage(), CompilerUsage::default());
        } else {
            result.unwrap();
            assert_eq!(storage.diagnostics.get(), 8);
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 1,
                    storage: 32,
                    ..CompilerUsage::default()
                }
            );
        }
        assert_eq!(diagnostics, [0]);
    }
}

#[test]
fn prepared_diagnostic_has_exact_and_one_under_accounting() {
    let exact = CompilerControl::new(
        CompilerLimits {
            work: 6,
            storage: 96,
            diagnostics: 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let storage = TableStorage::default();
    let mut diagnostics = Vec::new();
    let built = Cell::new(false);
    publish_diagnostic(&exact, &storage, &mut diagnostics, &built).unwrap();
    assert!(built.get());
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, "fixture");
    assert_eq!(storage.diagnostic_capacity(), 4);
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 6,
            storage: 96,
            diagnostics: 1,
            ..CompilerUsage::default()
        }
    );

    for (work, bytes, quota, expected_usage) in [
        (
            5,
            96,
            1,
            CompilerUsage {
                work: 5,
                storage: 64,
                diagnostics: 1,
                ..CompilerUsage::default()
            },
        ),
        (
            6,
            95,
            1,
            CompilerUsage {
                work: 6,
                storage: 64,
                diagnostics: 1,
                ..CompilerUsage::default()
            },
        ),
        (6, 96, 0, CompilerUsage::default()),
    ] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage: bytes,
                diagnostics: quota,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let storage = TableStorage::default();
        let mut diagnostics = Vec::new();
        let built = Cell::new(false);
        assert!(matches!(
            publish_diagnostic(&budget, &storage, &mut diagnostics, &built),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert!(!built.get());
        assert!(diagnostics.is_empty());
        assert_eq!(storage.diagnostic_capacity(), 0);
        assert_eq!(budget.usage(), expected_usage);
    }
}

#[test]
fn prepared_diagnostic_final_poll_is_atomic_on_error_cancel_and_panic() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopAtPollBudget::new(4, stop);
        let storage = TableStorage::default();
        let mut diagnostics = Vec::new();
        let built = Cell::new(false);
        let result = catch_unwind(AssertUnwindSafe(|| {
            publish_diagnostic(&budget, &storage, &mut diagnostics, &built)
        }));

        match (stop, result) {
            (InjectedStop::Error, Ok(result)) => {
                assert_eq!(result, Err(CompilerError::Invalidated));
            }
            (InjectedStop::Cancel, Ok(result)) => {
                assert_eq!(result, Err(CompilerError::Cancelled));
            }
            (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected diagnostic publication outcome"),
        }
        assert!(built.get());
        assert!(diagnostics.is_empty());
        assert_eq!(storage.diagnostic_capacity(), 0);
        assert_eq!(
            budget.control.usage(),
            CompilerUsage {
                work: 6,
                storage: 96,
                diagnostics: 1,
                ..CompilerUsage::default()
            }
        );
    }
}

#[test]
fn optional_diagnostic_terminal_has_exact_and_one_under_accounting() {
    for (some, work, bytes, quota, length, capacity) in
        [(false, 3, 64, 0, 0, 0), (true, 10, 160, 1, 1, 4)]
    {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage: bytes,
                diagnostics: quota,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let storage = TableStorage::default();
        let mut diagnostics = Vec::new();
        let built = Cell::new(false);
        publish_optional_fixture(&budget, &storage, &mut diagnostics, some, &built).unwrap();
        assert_eq!(built.get(), some);
        assert_eq!(diagnostics.len(), length);
        if let Some(diagnostic) = diagnostics.first() {
            assert_eq!(diagnostic.code, "optional");
        }
        assert_eq!(storage.diagnostic_capacity(), capacity);
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage: bytes,
                diagnostics: quota,
                ..CompilerUsage::default()
            }
        );
    }

    for (work, bytes, quota, expected_usage, built) in [
        (
            9,
            160,
            1,
            CompilerUsage {
                work: 9,
                storage: 128,
                diagnostics: 1,
                ..CompilerUsage::default()
            },
            true,
        ),
        (
            10,
            159,
            1,
            CompilerUsage {
                work: 10,
                storage: 128,
                diagnostics: 1,
                ..CompilerUsage::default()
            },
            true,
        ),
        (
            10,
            160,
            0,
            CompilerUsage {
                work: 2,
                storage: 64,
                ..CompilerUsage::default()
            },
            false,
        ),
    ] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage: bytes,
                diagnostics: quota,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let storage = TableStorage::default();
        let mut diagnostics = Vec::new();
        let was_built = Cell::new(false);
        assert!(matches!(
            publish_optional_fixture(&budget, &storage, &mut diagnostics, true, &was_built,),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(was_built.get(), built);
        assert!(diagnostics.is_empty());
        assert_eq!(storage.diagnostic_capacity(), 0);
        assert_eq!(budget.usage(), expected_usage);
    }
}

#[test]
fn optional_diagnostic_terminal_is_atomic_on_error_cancel_and_panic() {
    for stop_at in [5, 6, 7] {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopAtPollBudget::new(stop_at, stop);
            let storage = TableStorage::default();
            let mut diagnostics = Vec::new();
            let built = Cell::new(false);
            let result = catch_unwind(AssertUnwindSafe(|| {
                publish_optional_fixture(&budget, &storage, &mut diagnostics, true, &built)
            }));
            match (stop, result) {
                (InjectedStop::Error, Ok(result)) => {
                    assert_eq!(result, Err(CompilerError::Invalidated));
                }
                (InjectedStop::Cancel, Ok(result)) => {
                    assert_eq!(result, Err(CompilerError::Cancelled));
                }
                (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("unexpected optional diagnostic terminal outcome"),
            }
            assert!(built.get());
            assert!(diagnostics.is_empty());
            assert_eq!(storage.diagnostic_capacity(), 0);
            assert_eq!(
                budget.control.usage(),
                if stop_at == 5 {
                    CompilerUsage {
                        work: 8,
                        storage: 128,
                        diagnostics: 1,
                        ..CompilerUsage::default()
                    }
                } else {
                    CompilerUsage {
                        work: 10,
                        storage: 160,
                        diagnostics: 1,
                        ..CompilerUsage::default()
                    }
                }
            );
            assert_eq!(
                budget.polls.get(),
                if matches!(stop, InjectedStop::Panic) {
                    stop_at
                } else {
                    stop_at + 1
                }
            );
        }
    }
}

#[test]
fn prepared_diagnostic_batch_has_exact_and_one_under_accounting() {
    for (count, work, bytes, quota) in [(0, 2, 0, 0), (1, 9, 192, 1), (2, 16, 320, 2)] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage: bytes,
                diagnostics: quota,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let storage = TableStorage::default();
        let mut diagnostics = Vec::new();
        publish_diagnostic_batch(&budget, &storage, &mut diagnostics, count).unwrap();
        assert_eq!(diagnostics.len(), count);
        let codes = diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>();
        assert_eq!(codes.as_slice(), &["first", "second"][..count]);
        assert_eq!(
            storage.diagnostic_capacity(),
            if count == 0 { 0 } else { 4 }
        );
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage: bytes,
                diagnostics: quota,
                ..CompilerUsage::default()
            }
        );
    }

    for (work, bytes, expected_usage) in [
        (
            15,
            320,
            CompilerUsage {
                work: 13,
                storage: 288,
                diagnostics: 2,
                ..CompilerUsage::default()
            },
        ),
        (
            16,
            319,
            CompilerUsage {
                work: 16,
                storage: 288,
                diagnostics: 2,
                ..CompilerUsage::default()
            },
        ),
    ] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage: bytes,
                diagnostics: 2,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let storage = TableStorage::default();
        let mut diagnostics = Vec::new();
        assert!(matches!(
            publish_diagnostic_batch(&budget, &storage, &mut diagnostics, 2),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert!(diagnostics.is_empty());
        assert_eq!(storage.diagnostic_capacity(), 0);
        assert_eq!(budget.usage(), expected_usage);
    }
}

#[test]
fn prepared_diagnostic_batch_final_poll_is_atomic_on_error_cancel_and_panic() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopAtPollBudget::new(10, stop);
        let storage = TableStorage::default();
        let mut diagnostics = Vec::new();
        let result = catch_unwind(AssertUnwindSafe(|| {
            publish_diagnostic_batch(&budget, &storage, &mut diagnostics, 2)
        }));

        match (stop, result) {
            (InjectedStop::Error, Ok(result)) => {
                assert_eq!(result, Err(CompilerError::Invalidated));
            }
            (InjectedStop::Cancel, Ok(result)) => {
                assert_eq!(result, Err(CompilerError::Cancelled));
            }
            (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected diagnostic batch outcome"),
        }
        assert!(diagnostics.is_empty());
        assert_eq!(storage.diagnostic_capacity(), 0);
        assert_eq!(
            budget.control.usage(),
            CompilerUsage {
                work: 16,
                storage: 320,
                diagnostics: 2,
                ..CompilerUsage::default()
            }
        );
    }
}
