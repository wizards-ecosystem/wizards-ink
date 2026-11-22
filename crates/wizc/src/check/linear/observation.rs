use crate::ast;
use crate::check::transaction::retire::{self, Retirement, add, admit};
use crate::check::types::Ty;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::reserve_next;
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
    /// A record of the state the first time evaluation reaches the observed offset.
    pub(super) fn observe_from(&mut self, at: u32) -> Result<()> {
        match self.observe {
            Some(offset) if self.observed.is_none() && at >= offset => self.observe_state(),
            _ => Ok(()),
        }
    }

    /// A record of the state on leaving the innermost block around the observed offset.
    pub(super) fn observe_within(&mut self, block: Span) -> Result<()> {
        match self.observe {
            Some(offset)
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
            if self.is_temp(status.name)? {
                continue;
            }
            let ownership = match &status.ownership {
                Ownership::Held => continue,
                Ownership::Live { moved } if moved.is_empty() => ObservedOwnership::Live,
                Ownership::Live { .. } => ObservedOwnership::PartiallyMoved,
                Ownership::Moved { .. } => ObservedOwnership::Moved,
                Ownership::Maybe { .. } => ObservedOwnership::MaybeMoved,
                Ownership::Borrowed | Ownership::Read => ObservedOwnership::Borrowed,
            };
            let name = status.name;
            let ty = status.ty.copy_in(self.budget)?;
            reserve_next(self.budget, &mut observed, &mut capacity)?;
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

    /// Temporaries share each body's slot space with its bindings, and a temporary is declared at the expression whose value it owns.
    fn is_temp(&self, declared: Span) -> Result<bool> {
        for expr in self
            .tables
            .linear_temps
            .keys()
            .chain(self.temps.values.keys())
        {
            self.budget.work(1)?;
            if self.expr_span(*expr)? == declared {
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
        let (module_plan, observed) = analyze_observing(
            budget,
            &checked.world,
            references.as_slice(),
            &checked.module_tables,
            definition,
            Some(offset),
        )?;
        retire::finish(budget, module_plan, Ok(()))?;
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
