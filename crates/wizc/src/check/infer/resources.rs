use std::cell::Cell;
use std::ops::Deref;

use super::{BodyCtx, CheckResult, ModuleTables, Probes, Unifier};
use crate::check::transaction::retire::{
    PreparedDiagnosticAppend, PreparedDiagnosticBatch, Transferred, prepare_diagnostic_append,
    prepare_diagnostic_batch, prepare_transfer, publish_optional_diagnostic,
};
use crate::check::transaction::{Journal, JournalStorage, MapStorage};
use crate::check::types::UnifierStorage;
use crate::compiler_control::materialize::{Budget, reserve_vec};

#[derive(Default)]
pub(crate) struct TableStorage {
    pub(in crate::check) diagnostics: Cell<u64>,
    pub(in crate::check) name_res: MapStorage,
    pub(in crate::check) marked_names: MapStorage,
    pub(in crate::check) storage_roots: MapStorage,
    pub(in crate::check) call_res: MapStorage,
    pub(in crate::check) call_type_args: MapStorage,
    pub(in crate::check) dictionaries: MapStorage,
    pub(in crate::check) field_res: MapStorage,
    pub(in crate::check) index_kind: MapStorage,
    pub(in crate::check) pat_res: MapStorage,
    pub(in crate::check) iter_slots: MapStorage,
    pub(in crate::check) bodies: MapStorage,
    pub(in crate::check) closures: MapStorage,
    pub(in crate::check) opt_flatten: MapStorage,
    pub(in crate::check) float_exprs: Cell<u64>,
    pub(in crate::check) hole_owed: Cell<u64>,
    pub(in crate::check) linear_exprs: MapStorage,
    pub(in crate::check) linear_temps: MapStorage,
    pub(in crate::check) linear_pats: MapStorage,
    pub(in crate::check) drops: MapStorage,
    pub(in crate::check) unwind_drops: MapStorage,
    pub(in crate::check) pre_call_drops: MapStorage,
    pub(in crate::check) writeback_drops: MapStorage,
    pub(in crate::check) bindings: Cell<u64>,
    pub(in crate::check) holes: Cell<u64>,
    pub(in crate::check) fn_flows: MapStorage,
    pub(in crate::check) expr_tys: MapStorage,
    pub(in crate::check) pat_tys: MapStorage,
}

#[derive(Clone, Copy)]
#[must_use]
pub(crate) struct PreparedDiagnosticCapacity {
    initial: u64,
    next: u64,
}

impl PreparedDiagnosticCapacity {
    pub(in crate::check) const EMPTY: Self = Self {
        initial: 0,
        next: 0,
    };

    fn commit(self, capacity: &Cell<u64>) {
        assert_eq!(
            capacity.get(),
            self.initial,
            "changed prepared diagnostic capacity"
        );
        capacity.set(self.next);
    }
}

impl TableStorage {
    pub(in crate::check) fn settled(&self) -> bool {
        self.map_storages().into_iter().all(MapStorage::settled)
    }

    pub(super) fn map_storages(&self) -> [&MapStorage; 23] {
        [
            &self.name_res,
            &self.marked_names,
            &self.storage_roots,
            &self.call_res,
            &self.call_type_args,
            &self.dictionaries,
            &self.field_res,
            &self.index_kind,
            &self.pat_res,
            &self.iter_slots,
            &self.bodies,
            &self.closures,
            &self.opt_flatten,
            &self.linear_exprs,
            &self.linear_temps,
            &self.linear_pats,
            &self.drops,
            &self.unwind_drops,
            &self.pre_call_drops,
            &self.writeback_drops,
            &self.fn_flows,
            &self.expr_tys,
            &self.pat_tys,
        ]
    }

    #[cfg(test)]
    pub(in crate::check) fn with_diagnostics(capacity: u64) -> Self {
        Self {
            diagnostics: Cell::new(capacity),
            ..Self::default()
        }
    }

    pub(in crate::check) fn prepare_diagnostic<'a>(
        &'a self,
        budget: &'a dyn Budget,
        diagnostics: &'a mut Vec<crate::diagnostics::Diagnostic>,
    ) -> CheckResult<PreparedDiagnosticAppend<'a>> {
        prepare_diagnostic_append(budget, &self.diagnostics, diagnostics)
    }

    pub(in crate::check) fn prepare_diagnostic_batch<'a>(
        &'a self,
        budget: &'a dyn Budget,
        diagnostics: &'a mut Vec<crate::diagnostics::Diagnostic>,
        batch: Transferred<Vec<crate::diagnostics::Diagnostic>>,
    ) -> CheckResult<PreparedDiagnosticBatch<'a>> {
        prepare_diagnostic_batch(budget, &self.diagnostics, diagnostics, batch)
    }

    pub(in crate::check) fn publish_optional_diagnostic(
        &self,
        budget: &dyn Budget,
        diagnostics: &mut Vec<crate::diagnostics::Diagnostic>,
        diagnostic: Transferred<Option<crate::diagnostics::Diagnostic>>,
    ) -> CheckResult<()> {
        publish_optional_diagnostic(budget, &self.diagnostics, diagnostics, diagnostic)
    }

    #[cfg(test)]
    pub(in crate::check) fn diagnostic_capacity(&self) -> u64 {
        self.diagnostics.get()
    }

    pub(in crate::check) fn prepare_diagnostic_capacity(
        &self,
        budget: &dyn Budget,
        diagnostics: &mut Vec<crate::diagnostics::Diagnostic>,
        additional: usize,
    ) -> CheckResult<PreparedDiagnosticCapacity> {
        budget.work(1)?;
        let required = diagnostics
            .len()
            .checked_add(additional)
            .ok_or_else(|| budget.overflow_error())?;
        let initial = self.diagnostics.get();
        let mut next = initial;
        reserve_vec(budget, diagnostics, &mut next, required)?;
        Ok(PreparedDiagnosticCapacity { initial, next })
    }

    pub(in crate::check) fn commit_diagnostic_capacity(
        &self,
        prepared: PreparedDiagnosticCapacity,
    ) {
        prepared.commit(&self.diagnostics);
    }
}

pub(super) fn capacity<T>(
    cell: &Cell<u64>,
    use_capacity: impl FnOnce(&mut u64) -> CheckResult<T>,
) -> CheckResult<T> {
    let mut logical = cell.get();
    let result = use_capacity(&mut logical)?;
    cell.set(logical);
    Ok(result)
}

#[derive(Default)]
pub(super) struct BodyStorage {
    pub(super) locals: u64,
    pub(super) scopes: u64,
    pub(super) captures: u64,
    pub(super) cells: u64,
    pub(super) capture_cells: u64,
}

pub(super) struct InferenceResources {
    pub(super) unifier: UnifierStorage,
    pub(super) tables: JournalStorage,
    pub(super) bodies: JournalStorage,
    pub(super) probes: super::probes::ProbeStorage,
    pub(super) obligations: u64,
    pub(super) audit: u64,
    pub(super) expr_tys: u64,
    pub(super) pat_tys: u64,
    pub(super) holes_found: u64,
    pub(super) hole_roots: u64,
    pub(super) call_type_args: u64,
    pub(super) inout_types: u64,
    pub(super) conversions: u64,
    pub(super) flows: u64,
    pub(super) row_checks: u64,
    pub(super) scope_spans: u64,
    pub(super) body_slots: u64,
    pub(super) body: Vec<BodyStorage>,
    body_capacity: u64,
    pub(super) scopes: Vec<u64>,
    scope_capacity: u64,
}

impl InferenceResources {
    pub(super) fn new(
        u: &Unifier,
        tables: &Journal<ModuleTables>,
        bodies: &Journal<Vec<BodyCtx>>,
        probes: &Probes,
    ) -> Self {
        Self {
            unifier: UnifierStorage::new(u),
            tables: JournalStorage::new(tables),
            bodies: JournalStorage::new(bodies),
            probes: super::probes::ProbeStorage::new(probes),
            obligations: 0,
            audit: 0,
            expr_tys: 0,
            pat_tys: 0,
            holes_found: 0,
            hole_roots: 0,
            call_type_args: 0,
            inout_types: 0,
            conversions: 0,
            flows: 0,
            row_checks: 0,
            scope_spans: 0,
            body_slots: 0,
            body: Vec::new(),
            body_capacity: 0,
            scopes: Vec::new(),
            scope_capacity: 0,
        }
    }

    pub(super) fn body(&mut self, budget: &dyn Budget) -> CheckResult<usize> {
        budget.work(1)?;
        budget.nodes(1)?;
        let index = self.body.len();
        reserve_vec(
            budget,
            &mut self.body,
            &mut self.body_capacity,
            index
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?,
        )?;
        self.body.push(BodyStorage::default());
        Ok(index)
    }

    pub(super) fn scope(&mut self, budget: &dyn Budget) -> CheckResult<Transferred<ScopeBindings>> {
        budget.work(1)?;
        budget.nodes(2)?;
        let index = self.scopes.len();
        reserve_vec(
            budget,
            &mut self.scopes,
            &mut self.scope_capacity,
            index
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?,
        )?;
        let scope = prepare_transfer::<ScopeBindings>(budget)?.create(|| ScopeBindings {
            storage: index,
            entries: Vec::new(),
        })?;
        self.scopes.push(0);
        Ok(scope)
    }
}

#[derive(Clone, Debug)]
pub(super) struct ScopeBindings {
    pub(super) storage: usize,
    pub(super) entries: Vec<(String, ScopeBinding)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ScopeBinding {
    Local(u32),
    Marked(super::MarkedName),
}

impl Deref for ScopeBindings {
    type Target = Vec<(String, ScopeBinding)>;
    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

impl PartialEq for ScopeBindings {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

impl PartialEq<Vec<(String, ScopeBinding)>> for ScopeBindings {
    fn eq(&self, other: &Vec<(String, ScopeBinding)>) -> bool {
        &self.entries == other
    }
}

impl<'a> IntoIterator for &'a ScopeBindings {
    type Item = &'a (String, ScopeBinding);
    type IntoIter = std::slice::Iter<'a, (String, ScopeBinding)>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use crate::check::transaction::TransferredVec;
    use crate::check::transaction::retire::{prepare_diagnostic, prepare_optional_diagnostic};
    use crate::compiler_control::{CompilerControl, CompilerError, CompilerLimits, CompilerUsage};
    use crate::diagnostics::Severity;
    use crate::span::Span;

    #[derive(Clone, Copy)]
    enum PollStop {
        Error,
        Cancel,
        Panic,
    }

    struct FinalPollBudget {
        control: CompilerControl,
        stop: PollStop,
    }

    impl FinalPollBudget {
        fn new(stop: PollStop) -> Self {
            Self {
                control: CompilerControl::new(Default::default()),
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
                PollStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
                PollStop::Cancel => {
                    self.control.cancel_handle().cancel();
                    self.control.poll()
                }
                PollStop::Panic => panic!("injected reserve final-poll panic"),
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
        stop: PollStop,
        polls: Cell<usize>,
    }

    impl StopAtPollBudget {
        fn new(stop_at: usize, stop: PollStop) -> Self {
            Self {
                control: CompilerControl::new(Default::default()),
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
                    PollStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
                    PollStop::Cancel => {
                        self.control.cancel_handle().cancel();
                        self.control.poll()
                    }
                    PollStop::Panic => panic!("injected diagnostic publication panic"),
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
            let producer =
                prepare_diagnostic(budget, Severity::Error, "optional", Span::new(0, 1))?;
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
        for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
            let cell = Cell::new(4);
            let mut values = vec![0_u8];
            let budget = FinalPollBudget::new(stop);
            let result = catch_unwind(AssertUnwindSafe(|| {
                capacity(&cell, |logical| {
                    reserve_vec(&budget, &mut values, logical, 5)
                })
            }));

            match (stop, result) {
                (PollStop::Error, Ok(result)) => {
                    assert_eq!(result, Err(CompilerError::Invalidated));
                }
                (PollStop::Cancel, Ok(result)) => {
                    assert_eq!(result, Err(CompilerError::Cancelled));
                }
                (PollStop::Panic, Err(_)) => {}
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
        for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
            let budget = StopAtPollBudget::new(4, stop);
            let storage = TableStorage::default();
            let mut diagnostics = Vec::new();
            let built = Cell::new(false);
            let result = catch_unwind(AssertUnwindSafe(|| {
                publish_diagnostic(&budget, &storage, &mut diagnostics, &built)
            }));

            match (stop, result) {
                (PollStop::Error, Ok(result)) => {
                    assert_eq!(result, Err(CompilerError::Invalidated));
                }
                (PollStop::Cancel, Ok(result)) => {
                    assert_eq!(result, Err(CompilerError::Cancelled));
                }
                (PollStop::Panic, Err(_)) => {}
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
            for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
                let budget = StopAtPollBudget::new(stop_at, stop);
                let storage = TableStorage::default();
                let mut diagnostics = Vec::new();
                let built = Cell::new(false);
                let result = catch_unwind(AssertUnwindSafe(|| {
                    publish_optional_fixture(&budget, &storage, &mut diagnostics, true, &built)
                }));
                match (stop, result) {
                    (PollStop::Error, Ok(result)) => {
                        assert_eq!(result, Err(CompilerError::Invalidated));
                    }
                    (PollStop::Cancel, Ok(result)) => {
                        assert_eq!(result, Err(CompilerError::Cancelled));
                    }
                    (PollStop::Panic, Err(_)) => {}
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
                    if matches!(stop, PollStop::Panic) {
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
        for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
            let budget = StopAtPollBudget::new(10, stop);
            let storage = TableStorage::default();
            let mut diagnostics = Vec::new();
            let result = catch_unwind(AssertUnwindSafe(|| {
                publish_diagnostic_batch(&budget, &storage, &mut diagnostics, 2)
            }));

            match (stop, result) {
                (PollStop::Error, Ok(result)) => {
                    assert_eq!(result, Err(CompilerError::Invalidated));
                }
                (PollStop::Cancel, Ok(result)) => {
                    assert_eq!(result, Err(CompilerError::Cancelled));
                }
                (PollStop::Panic, Err(_)) => {}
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
}
