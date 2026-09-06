use std::cell::Cell;
use std::ops::Deref;

use super::{BodyCtx, CheckResult, ModuleTables, Probes, Unifier};
use crate::check::transaction::{Journal, JournalStorage, MapStorage};
use crate::check::types::UnifierStorage;
use crate::compiler_control::materialize::{Budget, reserve_vec};

#[derive(Default)]
pub(crate) struct TableStorage {
    pub(super) diagnostics: Cell<u64>,
    pub(super) name_res: MapStorage,
    pub(super) storage_roots: MapStorage,
    pub(super) call_res: MapStorage,
    pub(super) call_type_args: MapStorage,
    pub(super) field_res: MapStorage,
    pub(super) index_kind: MapStorage,
    pub(super) pat_res: MapStorage,
    pub(super) iter_slots: MapStorage,
    pub(super) bodies: MapStorage,
    pub(super) closures: MapStorage,
    pub(super) opt_flatten: MapStorage,
    pub(super) float_exprs: Cell<u64>,
    pub(super) linear_exprs: MapStorage,
    pub(super) linear_pats: MapStorage,
    pub(super) bindings: Cell<u64>,
    pub(super) holes: Cell<u64>,
    pub(super) expr_tys: MapStorage,
    pub(super) pat_tys: MapStorage,
}

impl TableStorage {
    pub(in crate::check) fn with_diagnostics(capacity: u64) -> Self {
        Self {
            diagnostics: Cell::new(capacity),
            ..Self::default()
        }
    }

    pub(in crate::check) fn append_diagnostic(
        &self,
        budget: &dyn Budget,
        diagnostics: &mut Vec<crate::diagnostics::Diagnostic>,
        diagnostic: crate::diagnostics::Diagnostic,
    ) -> CheckResult<()> {
        budget.work(1)?;
        let required = diagnostics
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        capacity(&self.diagnostics, |capacity| {
            reserve_vec(budget, diagnostics, capacity, required)
        })?;
        diagnostics.push(diagnostic);
        Ok(())
    }
}

pub(super) fn capacity<T>(
    cell: &Cell<u64>,
    use_capacity: impl FnOnce(&mut u64) -> CheckResult<T>,
) -> CheckResult<T> {
    let mut logical = cell.get();
    let result = use_capacity(&mut logical);
    cell.set(logical);
    result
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
    pub(super) call_type_args: u64,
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
            call_type_args: 0,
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

    pub(super) fn scope(&mut self, budget: &dyn Budget) -> CheckResult<ScopeBindings> {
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
        self.scopes.push(0);
        Ok(ScopeBindings {
            storage: index,
            entries: Vec::new(),
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct ScopeBindings {
    pub(super) storage: usize,
    pub(super) entries: Vec<(String, u32)>,
}

impl Deref for ScopeBindings {
    type Target = Vec<(String, u32)>;
    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

impl PartialEq for ScopeBindings {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

impl PartialEq<Vec<(String, u32)>> for ScopeBindings {
    fn eq(&self, other: &Vec<(String, u32)>) -> bool {
        &self.entries == other
    }
}

impl<'a> IntoIterator for &'a ScopeBindings {
    type Item = &'a (String, u32);
    type IntoIter = std::slice::Iter<'a, (String, u32)>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{CompilerControl, CompilerError, CompilerLimits, CompilerUsage};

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
}
