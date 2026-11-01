use std::cell::Cell;
use std::ops::Deref;

use crate::check::transaction::retire::{
    PreparedDiagnosticAppend, PreparedDiagnosticBatch, Transferred, prepare_diagnostic_append,
    prepare_diagnostic_batch, prepare_transfer, publish_optional_diagnostic,
};
use crate::check::transaction::{Journal, JournalStorage, MapStorage};
use crate::check::types::{Unifier, UnifierStorage};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::reserve_vec;

use super::{BodyContext, CheckResult, ModuleTables, Probes};

#[derive(Default)]
pub(in crate::check) struct TableStorage {
    pub(in crate::check) diagnostics: Cell<u64>,
    pub(in crate::check) name_resolutions: MapStorage,
    pub(in crate::check) marked_names: MapStorage,
    pub(in crate::check) storage_roots: MapStorage,
    pub(in crate::check) call_resolutions: MapStorage,
    pub(in crate::check) call_type_args: MapStorage,
    pub(in crate::check) dictionaries: MapStorage,
    pub(in crate::check) field_resolutions: MapStorage,
    pub(in crate::check) index_kind: MapStorage,
    pub(in crate::check) pattern_resolutions: MapStorage,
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

impl TableStorage {
    pub(in crate::check) fn settled(&self) -> bool {
        self.map_storages().into_iter().all(MapStorage::settled)
    }

    pub(super) fn map_storages(&self) -> [&MapStorage; 23] {
        [
            &self.name_resolutions,
            &self.marked_names,
            &self.storage_roots,
            &self.call_resolutions,
            &self.call_type_args,
            &self.dictionaries,
            &self.field_resolutions,
            &self.index_kind,
            &self.pattern_resolutions,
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
    #[must_use]
    pub(in crate::check) fn with_diagnostics(capacity: u64) -> Self {
        Self {
            diagnostics: Cell::new(capacity),
            ..Self::default()
        }
    }

    pub(in crate::check) fn prepare_diagnostic<'table_storage>(
        &'table_storage self,
        budget: &'table_storage dyn Budget,
        diagnostics: &'table_storage mut Vec<crate::diagnostics::Diagnostic>,
    ) -> CheckResult<PreparedDiagnosticAppend<'table_storage>> {
        prepare_diagnostic_append(budget, &self.diagnostics, diagnostics)
    }

    pub(in crate::check) fn prepare_diagnostic_batch<'table_storage>(
        &'table_storage self,
        budget: &'table_storage dyn Budget,
        diagnostics: &'table_storage mut Vec<crate::diagnostics::Diagnostic>,
        batch: Transferred<Vec<crate::diagnostics::Diagnostic>>,
    ) -> CheckResult<PreparedDiagnosticBatch<'table_storage>> {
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

#[derive(Clone, Copy)]
#[must_use]
pub(in crate::check) struct PreparedDiagnosticCapacity {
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
        unifier: &Unifier,
        tables: &Journal<ModuleTables>,
        bodies: &Journal<Vec<BodyContext>>,
        probes: &Probes,
    ) -> Self {
        Self {
            unifier: UnifierStorage::new(unifier),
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

impl<'bindings> IntoIterator for &'bindings ScopeBindings {
    type Item = &'bindings (String, ScopeBinding);
    type IntoIter = std::slice::Iter<'bindings, (String, ScopeBinding)>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ScopeBinding {
    Local(u32),
    Marked(super::MarkedName),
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

#[cfg(test)]
mod tests;
