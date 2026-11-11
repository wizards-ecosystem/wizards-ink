use std::borrow::Borrow;
use std::sync::Arc;

use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    RetirementPermit, admit_collection_growth, copy_text, reserve_vec,
};
use crate::compiler_control::{
    CompilerError, CompilerRequest, CompilerUsage, LOGICAL_NODE_BYTES, LOGICAL_SLOT_BYTES,
    diagnostics,
};
use crate::diagnostics::Diagnostic;

use super::ModuleData;

impl ModuleData {
    pub(crate) fn visit_frontend_diagnostics_in<'module_data>(
        &'module_data self,
        budget: &dyn Budget,
        mut visit: impl FnMut(&'module_data Diagnostic) -> Result<(), CompilerError>,
    ) -> Result<usize, CompilerError> {
        let mut count = crate::syntax::visit_in(budget, &self.lexed, &self.parsed, &mut visit)?;
        budget.work(1)?;
        if count == 0 {
            for diagnostic in &self.lowered.diagnostics {
                budget.work(1)?;
                visit(diagnostic)?;
                count = count
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
            }
        }
        budget.poll()?;
        Ok(count)
    }

    /// What a checked module's answer shows: its frontend's diagnostics, then its table's.
    pub(crate) fn visit_shown_diagnostics_in<'module_data>(
        &'module_data self,
        budget: &dyn Budget,
        table: &'module_data [Diagnostic],
        mut visit: impl FnMut(&'module_data Diagnostic) -> Result<(), CompilerError>,
    ) -> Result<usize, CompilerError> {
        let frontend = self.visit_frontend_diagnostics_in(budget, &mut visit)?;
        for diagnostic in table {
            budget.work(1)?;
            visit(diagnostic)?;
        }
        frontend
            .checked_add(table.len())
            .ok_or_else(|| budget.overflow_error())
    }

    pub(crate) fn syntax_diagnostics_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<Vec<Diagnostic>, CompilerError> {
        let mut found = Vec::new();
        let mut capacity = 0;
        self.visit_frontend_diagnostics_in(budget, |diagnostic| {
            let required = found
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            admit_collection_growth(budget, capacity, required)?;
            reserve_vec(budget, &mut found, &mut capacity, required)?;
            let slot = RetirementPermit::new(budget, 1)?;
            let diagnostic = diagnostics::copy(budget, diagnostic)?;
            found.push(slot.create(|| diagnostic).into_inner());
            Ok(())
        })?;
        let count = u64::try_from(found.len()).map_err(|_| budget.overflow_error())?;
        budget.work(
            count
                .checked_mul(2)
                .ok_or_else(|| budget.overflow_error())?,
        )?;
        budget.sort(
            count,
            count
                .checked_mul(8)
                .ok_or_else(|| budget.overflow_error())?,
        )?;
        found.sort_by_key(|diagnostic| (diagnostic.span.start, diagnostic.span.end));
        budget.poll()?;
        Ok(found)
    }

    pub(crate) fn copy_in(&self, meter: &(impl Budget + ?Sized)) -> Result<Self, CompilerError> {
        meter.charge(CompilerUsage {
            work: 1,
            storage: LOGICAL_NODE_BYTES + 4 * LOGICAL_SLOT_BYTES,
            ..CompilerUsage::default()
        })?;
        Ok(Self {
            name: copy_text(meter, &self.name)?,
            path: copy_text(meter, &self.path)?,
            source: copy_text(meter, &self.source)?,
            lexed: Arc::clone(&self.lexed),
            parsed: Arc::clone(&self.parsed),
            lowered: Arc::clone(&self.lowered),
            execution_identity: Arc::clone(&self.execution_identity),
            standard: self.standard,
            package: self.package.clone(),
        })
    }
}

pub(crate) fn copy_modules<T: Borrow<ModuleData>>(
    request: &CompilerRequest,
    modules: &[T],
) -> Result<Vec<ModuleData>, CompilerError> {
    super::admit_module_data_collection_owner(request)?;
    let meter = request.control();
    let mut copied = Vec::new();
    let mut capacity = 0;
    reserve_vec(meter, &mut copied, &mut capacity, modules.len())?;
    for module in modules {
        let module = module.borrow();
        super::admit_module_data_owner(request)?;
        meter.charge(CompilerUsage {
            work: 1,
            ..CompilerUsage::default()
        })?;
        copied.push(module.copy_in(meter)?);
    }
    meter.poll()?;
    Ok(copied)
}

#[cfg(test)]
mod tests;
