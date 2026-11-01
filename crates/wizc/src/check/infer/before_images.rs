use crate::check::transaction::copy::{BeforeImage, charge_before_image};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{BodyContext, CaptureInfo, CaptureKey, LocalInfo, ScopeBindings};

impl BeforeImage for LocalInfo {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        Ok(Self {
            assignable: self.assignable,
            parameter: self.parameter,
            ty: self.ty.copy_in(budget)?,
            binding: self.binding,
            used: self.used,
        })
    }
}

impl BeforeImage for CaptureInfo {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        Ok(Self {
            source: self.source,
            key: self.key.copy_in(budget)?,
            ty: self.ty.copy_in(budget)?,
            mutability: self.mutability,
        })
    }
}

impl BeforeImage for CaptureKey {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        Ok(match self {
            Self::Name(name) => Self::Name(name.copy_in(budget)?),
            Self::Dictionary(bound) => Self::Dictionary(*bound),
        })
    }
}

impl BeforeImage for BodyContext {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        Ok(Self {
            storage: self.storage,
            key: self.key,
            return_type: self.return_type.copy_in(budget)?,
            escaping: self.escaping,
            recovery: self.recovery,
            locals: self.locals.copy_in(budget)?,
            scopes: self.scopes.copy_in(budget)?,
            captures: self.captures.copy_in(budget)?,
            cells: self.cells.copy_in(budget)?,
            capture_cells: self.capture_cells.copy_in(budget)?,
            loop_depth: self.loop_depth,
        })
    }
}

impl BeforeImage for ScopeBindings {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        Ok(Self {
            storage: self.storage,
            entries: self.entries.copy_in(budget)?,
        })
    }
}

impl BeforeImage for super::resources::ScopeBinding {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        Ok(*self)
    }
}

impl BeforeImage for super::MarkedName {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        Ok(*self)
    }
}

impl BeforeImage for super::BoundWitness {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        Ok(Self {
            param: self.param,
            interface: self.interface,
            args: self.args.copy_in(budget)?,
        })
    }
}

impl BeforeImage for super::PendingInout {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        use crate::check::transaction::retire::Retirement;
        use crate::compiler_control::materialize::RetirementPermit;
        let work = self.retirement_work_in(budget)?;
        let copied = RetirementPermit::new(budget, work)?.try_create(
            || -> Result<Self, CompilerError> {
                charge_before_image(budget)?;
                Ok(Self {
                    call: self.call,
                    param: self.param,
                    ty: self.ty.copy_in(budget)?,
                    bounds: self.bounds.copy_in(budget)?,
                })
            },
        )?;
        budget.poll()?;
        Ok(copied.into_inner())
    }
}
