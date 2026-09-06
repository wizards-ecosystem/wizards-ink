use super::{BodyCtx, CaptureInfo, LocalInfo, ScopeBindings};
use crate::check::transaction::copy::{BeforeImage, record};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

impl BeforeImage for LocalInfo {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        record(budget)?;
        Ok(Self {
            assignable: self.assignable,
            is_param: self.is_param,
            ty: self.ty.copy_in(budget)?,
            binding: self.binding,
            used: self.used,
        })
    }
}

impl BeforeImage for CaptureInfo {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        record(budget)?;
        Ok(Self {
            source: self.source,
            name: self.name.copy_in(budget)?,
            ty: self.ty.copy_in(budget)?,
            mutability: self.mutability,
            is_fn_param: self.is_fn_param,
        })
    }
}

impl BeforeImage for BodyCtx {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        record(budget)?;
        Ok(Self {
            storage: self.storage,
            key: self.key,
            ret: self.ret.copy_in(budget)?,
            escaping: self.escaping,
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
        record(budget)?;
        Ok(Self {
            storage: self.storage,
            entries: self.entries.copy_in(budget)?,
        })
    }
}
