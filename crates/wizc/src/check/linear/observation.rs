use crate::ast;
use crate::check::transaction::retire::{self, Retirement, add, admit};
use crate::check::types::Ty;
use crate::compiler_control::materialize::{Budget, reserve_vec};
use crate::span::Span;

use super::storage::{Ownership, Result};
use super::{Definition, Walk, analyze_observing, owned_vec};

/// Ownership of one linear binding, as the walk holds it at an observed position.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ObservedOwnership {
    Live,
    PartiallyMoved,
    Moved,
    MaybeMoved,
    Borrowed,
}

pub(crate) struct ObservedBinding {
    pub(crate) name: Span,
    pub(crate) ty: Ty,
    pub(crate) ownership: ObservedOwnership,
}

impl Retirement for ObservedBinding {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        add(budget, 1, self.ty.retirement_work_in(budget)?)
    }
}

impl Walk<'_> {
    /// Records the state the first time evaluation reaches the observed offset.
    pub(super) fn observe_from(&mut self, at: u32) -> Result<()> {
        match self.observe {
            Some((offset, _)) if self.observed.is_none() && at >= offset => self.observe_state(),
            _ => Ok(()),
        }
    }

    /// Records the state on leaving the innermost block around the observed offset.
    pub(super) fn observe_within(&mut self, block: Span) -> Result<()> {
        match self.observe {
            Some((offset, _))
                if self.observed.is_none() && block.start < offset && offset < block.end =>
            {
                self.observe_state()
            }
            _ => Ok(()),
        }
    }

    fn observe_state(&mut self) -> Result<()> {
        let mut observed = owned_vec(self.budget)?;
        let mut capacity = 0;
        for index in 0..self.state.len() {
            self.budget.work(1)?;
            let Some(status) = self.state.status_at(index) else {
                continue;
            };
            let slot = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
            if self.is_temp_slot(slot)? {
                continue;
            }
            let ownership = match &status.ownership {
                Ownership::Live { moved } if moved.is_empty() => ObservedOwnership::Live,
                Ownership::Live { .. } => ObservedOwnership::PartiallyMoved,
                Ownership::Moved { .. } => ObservedOwnership::Moved,
                Ownership::Maybe { .. } => ObservedOwnership::MaybeMoved,
                Ownership::Borrowed | Ownership::Read => ObservedOwnership::Borrowed,
            };
            let name = status.name;
            let ty = status.ty.copy_in(self.budget)?;
            let required = observed
                .len()
                .checked_add(1)
                .ok_or_else(|| self.budget.overflow_error())?;
            reserve_vec(self.budget, &mut observed, &mut capacity, required)?;
            self.budget.nodes(1)?;
            observed.push(admit(self.budget, 1, || ObservedBinding {
                name,
                ty,
                ownership,
            })?);
        }
        self.budget.poll()?;
        self.observed = Some(observed);
        Ok(())
    }

    /// Temporaries share the body's slot space with its bindings.
    fn is_temp_slot(&self, slot: u32) -> Result<bool> {
        let Some((_, body)) = self.observe else {
            return Ok(false);
        };
        for (expr, temp) in self.tables.linear_temps.iter().chain(&self.temps.values) {
            self.budget.work(1)?;
            let span = self.expr_span(*expr)?;
            if *temp == slot && body.start <= span.start && span.end <= body.end {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The linear bindings when a definition's walk first reaches `offset`, or `None` when it never does.
pub(crate) fn observe<'modules>(
    budget: &dyn Budget,
    checked: &crate::check::Checked,
    modules: impl Iterator<Item = (&'modules str, &'modules ast::Module)>,
    definition: Definition,
    offset: u32,
) -> Result<Option<Vec<ObservedBinding>>> {
    let mut references = crate::check::ModuleReferences::new(budget)?;
    let observed = (|| {
        for (name, module) in modules {
            references.push(budget, name, module)?;
        }
        let (output, observed) = analyze_observing(
            budget,
            &checked.world,
            references.as_slice(),
            &checked.module_tables,
            definition,
            Some(offset),
            None,
        )?;
        retire::finish(budget, output, Ok(()))?;
        Ok(observed)
    })();
    references.finish(budget, observed)
}

pub(crate) fn retire_observation(
    budget: &dyn Budget,
    observed: Vec<ObservedBinding>,
) -> Result<()> {
    retire::finish(budget, observed, Ok(()))
}
