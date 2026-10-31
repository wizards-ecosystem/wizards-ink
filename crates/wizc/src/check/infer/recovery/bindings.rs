use std::collections::HashMap;

use crate::check::infer::CheckResult;
use crate::check::transaction::retire::{Retirement, add};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, copy_text, reserve_map, reserve_vec};
use crate::span::Span;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct BorrowedName<'text>(&'text str);

impl Retirement for BorrowedName<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        budget.work(1)?;
        Ok(1)
    }
}

#[derive(Default)]
struct Entries {
    values: Vec<Vec<Span>>,
    capacity: u64,
}

impl Retirement for Entries {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        budget.work(1)?;
        add(budget, 1, self.values.retirement_work_in(budget)?)
    }
}

#[derive(Default)]
pub(super) struct Scope {
    names: Vec<String>,
    capacity: u64,
}

impl Retirement for Scope {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        budget.work(1)?;
        add(budget, 1, self.names.retirement_work_in(budget)?)
    }
}

#[derive(Default)]
pub(in crate::check::infer) struct Bindings {
    active: HashMap<String, Entries>,
    active_capacity: u64,
    pub(super) scopes: Vec<Scope>,
    scope_capacity: u64,
}

impl Bindings {
    pub(in crate::check::infer) fn push_scope(&mut self, budget: &dyn Budget) -> CheckResult<()> {
        budget.work(1)?;
        budget.nodes(1)?;
        let required = self
            .scopes
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.scopes, &mut self.scope_capacity, required)?;
        self.scopes.push(Scope::default());
        Ok(())
    }

    pub(super) fn pop_scope(&mut self, budget: &dyn Budget) -> CheckResult<()> {
        budget.work(1)?;
        self.prepare_pop(budget)?;
        let scope = self.scopes.pop().expect("prepared recovery scope");
        for name in scope.names.into_iter().rev() {
            let entries = self
                .active
                .get_mut(&name)
                .expect("prepared recovery binding");
            entries.values.pop();
            if entries.values.is_empty() {
                self.active.remove(&name);
            }
        }
        Ok(())
    }

    pub(in crate::check::infer) fn bind(
        &mut self,
        budget: &dyn Budget,
        name: String,
        mut declarations: Vec<Span>,
    ) -> CheckResult<()> {
        budget.work(1)?;
        let count = u64::try_from(declarations.len()).map_err(|_| budget.overflow_error())?;
        budget.sort(
            count,
            count
                .checked_mul(8)
                .ok_or_else(|| budget.overflow_error())?,
        )?;
        declarations.sort_unstable_by_key(|span| (span.start, span.end));
        budget.work(count)?;
        declarations.dedup();
        let bytes = u64::try_from(name.len()).map_err(|_| budget.overflow_error())?;
        budget.lookup(bytes)?;
        let exists = self.active.contains_key(&name);
        let required = self
            .active
            .len()
            .checked_add(usize::from(!exists))
            .ok_or_else(|| budget.overflow_error())?;
        reserve_map(
            budget,
            &mut self.active,
            &mut self.active_capacity,
            required,
        )?;
        let scope = self
            .scopes
            .last_mut()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let required = scope
            .names
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut scope.names, &mut scope.capacity, required)?;
        let mut prepared = None;
        budget.lookup(bytes)?;
        if let Some(entries) = self.active.get_mut(&name) {
            let required = entries
                .values
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_vec(budget, &mut entries.values, &mut entries.capacity, required)?;
        } else {
            budget.nodes(1)?;
            let key = copy_text(budget, &name)?;
            let mut entries = Entries::default();
            reserve_vec(budget, &mut entries.values, &mut entries.capacity, 1)?;
            prepared = Some((key, entries));
        }
        budget.lookup(bytes)?;
        budget.work(2)?;
        budget.poll()?;
        if let Some((key, mut entries)) = prepared {
            entries.values.push(declarations);
            self.active.insert(key, entries);
        } else {
            self.active
                .get_mut(&name)
                .expect("prepared recovery binding")
                .values
                .push(declarations);
        }
        scope.names.push(name);
        Ok(())
    }

    pub(in crate::check::infer) fn resolve(
        &self,
        budget: &dyn Budget,
        name: &str,
    ) -> CheckResult<Option<&[Span]>> {
        budget.lookup(u64::try_from(name.len()).map_err(|_| budget.overflow_error())?)?;
        Ok(self
            .active
            .get(name)
            .and_then(|entries| entries.values.last())
            .map(Vec::as_slice))
    }

    fn prepare_pop(&self, budget: &dyn Budget) -> CheckResult<()> {
        let scope = self
            .scopes
            .last()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let mut counts = HashMap::<BorrowedName<'_>, usize>::new();
        let mut capacity = 0;
        let mut apply = 0;
        for name in scope.names.iter().rev() {
            budget.work(1)?;
            let bytes = u64::try_from(name.len()).map_err(|_| budget.overflow_error())?;
            let key = BorrowedName(name);
            budget.lookup(bytes)?;
            let previous = counts.get(&key).copied();
            let count = previous
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            if previous.is_none() {
                budget.nodes(1)?;
                let required = counts
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
                reserve_map(budget, &mut counts, &mut capacity, required)?;
            }
            budget.lookup(bytes)?;
            if previous.is_some() {
                *counts.get_mut(&key).expect("counted recovery name") = count;
            } else {
                counts.insert(key, count);
            }
            apply = add(budget, apply, add(budget, 2, bytes)?)?;
        }
        let mut retirement = scope.retirement_work_in(budget)?;
        for (name, count) in &counts {
            budget.work(1)?;
            let bytes = u64::try_from(name.0.len()).map_err(|_| budget.overflow_error())?;
            budget.lookup(bytes)?;
            let (key, entries) = self
                .active
                .get_key_value(name.0)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            let retained = entries
                .values
                .len()
                .checked_sub(*count)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            if retained == 0 {
                budget.work(1)?;
                retirement = add(budget, retirement, 1)?;
                retirement = add(budget, retirement, key.retirement_work_in(budget)?)?;
                retirement = add(budget, retirement, entries.retirement_work_in(budget)?)?;
                apply = add(budget, apply, add(budget, 1, bytes)?)?;
            } else {
                for declarations in &entries.values[retained..] {
                    retirement = add(budget, retirement, declarations.retirement_work_in(budget)?)?;
                }
            }
        }
        retirement = add(budget, retirement, counts.retirement_work_in(budget)?)?;
        budget.work(add(budget, retirement, apply)?)?;
        budget.poll()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
