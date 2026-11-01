use std::sync::Arc;

use crate::check::{InferenceArchive, PreparedChecked, ReadyChecked};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{Prepaid, RetirementPermit, reserve_vec};
use crate::compiler_control::{CompilerError, CompilerUsage, LOGICAL_SLOT_BYTES};
use crate::project::ModuleData;

use super::queries::CheckedProgram;

const CHECKED_ARC_RETIREMENT_WORK: u64 = 2;
const CHECKED_PROGRAM_RETIREMENT_WORK: u64 = 2;
const CHECKED_PROGRAM_ARC_RETIREMENT_WORK: u64 = 2;
const CHECKED_PROGRAM_NODES: u64 = 3;
const CHECKED_PROGRAM_HANDLES: u64 = 2;

pub(super) struct CheckOutput {
    pub(super) modules: Vec<ModuleData>,
    pub(super) ready: ReadyChecked,
    pub(super) inference: Option<InferenceArchive>,
}

#[must_use]
pub(super) struct CheckedProgramProducer {
    checked_arc: RetirementPermit,
    program: RetirementPermit,
    program_arc: RetirementPermit,
}

impl CheckedProgramProducer {
    pub(super) fn prepare(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(CHECKED_PROGRAM_NODES)?;
        budget.storage(
            CHECKED_PROGRAM_HANDLES
                .checked_mul(LOGICAL_SLOT_BYTES)
                .ok_or_else(|| budget.overflow_error())?,
        )?;
        Ok(Self {
            checked_arc: RetirementPermit::new(budget, CHECKED_ARC_RETIREMENT_WORK)?,
            program: RetirementPermit::new(budget, CHECKED_PROGRAM_RETIREMENT_WORK)?,
            program_arc: RetirementPermit::new(budget, CHECKED_PROGRAM_ARC_RETIREMENT_WORK)?,
        })
    }

    pub(super) fn publish(self, output: CheckOutput) -> Arc<CheckedProgram> {
        let CheckOutput {
            modules,
            ready,
            inference,
        } = output;
        let checked = self
            .checked_arc
            .create(|| Arc::new(ready.publish()))
            .into_inner();
        let program = self
            .program
            .create(|| CheckedProgram {
                modules,
                checked,
                inference,
            })
            .into_inner();
        self.program_arc.create(|| Arc::new(program)).into_inner()
    }
}

#[must_use = "finish the analyzed-module handles"]
pub(super) struct AnalyzedModules {
    values: Prepaid<Vec<Arc<ModuleData>>>,
    program_len: usize,
    expected_len: usize,
}

impl AnalyzedModules {
    pub(super) fn prepare(
        budget: &dyn Budget,
        program_len: usize,
        implicit_prelude: bool,
    ) -> Result<Self, CompilerError> {
        let count = program_len
            .checked_add(usize::from(implicit_prelude))
            .ok_or_else(|| budget.overflow_error())?;
        let mut values = RetirementPermit::new(budget, 1)?.create(Vec::new);
        let mut capacity = 0;
        reserve_vec(budget, values.as_mut(), &mut capacity, count)?;
        Ok(Self {
            values,
            program_len,
            expected_len: count,
        })
    }

    pub(super) fn push(
        &mut self,
        budget: &dyn Budget,
        make: impl FnOnce() -> Arc<ModuleData>,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        if self.values.as_ref().len() >= self.expected_len {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let value = RetirementPermit::new(budget, 1)?.create(make);
        budget.poll()?;
        self.values.as_mut().push(value.into_inner());
        Ok(())
    }

    pub(super) fn program_modules(&self) -> &[Arc<ModuleData>] {
        &self.values.as_ref()[..self.program_len]
    }

    pub(super) fn fallback(&self) -> Option<&ModuleData> {
        self.values.as_ref().get(self.program_len).map(Arc::as_ref)
    }

    pub(super) fn finish_checked(
        self,
        budget: &dyn Budget,
        result: Result<PreparedChecked, CompilerError>,
    ) -> Result<PreparedChecked, CompilerError> {
        let Ok(count) = u64::try_from(self.values.as_ref().len()) else {
            let error = budget.overflow_error();
            return match result {
                Ok(checked) => checked.reject(budget, error),
                Err(_) => Err(error),
            };
        };
        let cleanup = count
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())
            .and_then(|work| budget.work(work))
            .and_then(|()| budget.poll());
        drop(self);
        match (result, cleanup) {
            (Ok(checked), Ok(())) => Ok(checked),
            (Ok(checked), Err(error)) => checked.reject(budget, error),
            (Err(error), Ok(())) | (Err(_), Err(error)) => Err(error),
        }
    }
}

#[must_use]
pub(super) struct ResultHandleProducer {
    permit: RetirementPermit,
}

impl ResultHandleProducer {
    pub(super) fn prepare(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.charge(CompilerUsage {
            storage: LOGICAL_SLOT_BYTES,
            ..CompilerUsage::default()
        })?;
        Ok(Self {
            permit: RetirementPermit::new(budget, 1)?,
        })
    }

    pub(super) fn create<T>(self, value: &Arc<T>) -> Arc<T> {
        self.permit.create(|| Arc::clone(value)).into_inner()
    }
}

#[cfg(test)]
mod tests;
