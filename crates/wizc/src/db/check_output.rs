use std::sync::Arc;

use crate::check::{PreparedChecked, ReadyChecked};
use crate::compiler_control::materialize::{Budget, Prepaid, RetirementPermit, reserve_vec};
use crate::compiler_control::{CompilerError, CompilerUsage, LOGICAL_SLOT_BYTES};
use crate::project::ModuleData;

use super::operation::Request;
use super::queries::CheckedProgram;

const CHECKED_ARC_RETIREMENT_WORK: u64 = 2;
const CHECKED_PROGRAM_RETIREMENT_WORK: u64 = 2;
const CHECKED_PROGRAM_ARC_RETIREMENT_WORK: u64 = 2;
const CHECKED_PROGRAM_NODES: u64 = 3;
const CHECKED_PROGRAM_HANDLES: u64 = 2;

#[must_use]
pub(super) struct CheckedProgramProducer {
    checked_arc: RetirementPermit,
    program: RetirementPermit,
    program_arc: RetirementPermit,
}

#[must_use = "finish or reject the analyzed-module handles"]
pub(super) struct ModuleSources {
    values: Prepaid<Vec<Arc<ModuleData>>>,
    program_len: usize,
    expected_len: usize,
}

#[must_use]
pub(super) struct ResultHandleProducer {
    permit: RetirementPermit,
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

    pub(super) fn publish_recording(
        self,
        modules: Vec<ModuleData>,
        ready: ReadyChecked,
        inference: Option<crate::check::InferenceArchive>,
    ) -> Arc<CheckedProgram> {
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

impl ModuleSources {
    pub(super) fn prepare(
        budget: &dyn Budget,
        program_len: usize,
        has_fallback: bool,
    ) -> Result<Self, CompilerError> {
        let count = program_len
            .checked_add(usize::from(has_fallback))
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
        let count = match u64::try_from(self.values.as_ref().len()) {
            Ok(count) => count,
            Err(_) => {
                let error = budget.overflow_error();
                return match result {
                    Ok(checked) => checked.reject(budget, error),
                    Err(_) => Err(error),
                };
            }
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
            (Err(error), Ok(())) => Err(error),
            (Err(_), Err(error)) => Err(error),
        }
    }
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

pub(super) fn copy_modules(
    request: &Request,
    sources: &ModuleSources,
) -> Result<Vec<ModuleData>, CompilerError> {
    crate::project::copy_modules(request, sources.program_modules())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{
        CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage, LOGICAL_NODE_BYTES,
    };

    fn control(work: u64, storage: u64) -> CompilerControl {
        CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }

    #[test]
    fn checked_program_shells_have_fixed_exact_boundaries() {
        let storage = 3 * LOGICAL_NODE_BYTES + 2 * LOGICAL_SLOT_BYTES;
        let exact = control(6, storage);
        drop(CheckedProgramProducer::prepare(&exact).unwrap());
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 6,
                storage,
                ..CompilerUsage::default()
            }
        );

        for one_under in [control(5, storage), control(6, storage - 1)] {
            assert!(matches!(
                CheckedProgramProducer::prepare(&one_under),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }
    }

    #[test]
    fn returned_arc_handle_has_fixed_exact_boundaries() {
        let exact = control(1, LOGICAL_SLOT_BYTES);
        let value = Arc::new(());
        let result = ResultHandleProducer::prepare(&exact)
            .unwrap()
            .create(&value);
        assert!(Arc::ptr_eq(&result, &value));
        assert_eq!(Arc::strong_count(&value), 2);
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 1,
                storage: LOGICAL_SLOT_BYTES,
                ..CompilerUsage::default()
            }
        );
        drop(result);

        for one_under in [
            control(0, LOGICAL_SLOT_BYTES),
            control(1, LOGICAL_SLOT_BYTES - 1),
        ] {
            assert!(matches!(
                ResultHandleProducer::prepare(&one_under),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }
    }

    #[test]
    fn analyzed_module_handles_are_prepaid_before_cloning() {
        let module =
            Arc::new(crate::project::analyze_source("main", "main.wzi", String::new()).unwrap());
        let exact = control(5, 4 * LOGICAL_SLOT_BYTES);
        let mut sources = ModuleSources::prepare(&exact, 2, false).unwrap();
        sources.push(&exact, || Arc::clone(&module)).unwrap();
        sources.push(&exact, || Arc::clone(&module)).unwrap();
        assert_eq!(sources.program_modules().len(), 2);
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 5,
                storage: 4 * LOGICAL_SLOT_BYTES,
                ..CompilerUsage::default()
            }
        );
        drop(sources);

        let one_work_under = control(4, 4 * LOGICAL_SLOT_BYTES);
        let mut sources = ModuleSources::prepare(&one_work_under, 2, false).unwrap();
        sources
            .push(&one_work_under, || Arc::clone(&module))
            .unwrap();
        assert!(matches!(
            sources.push(&one_work_under, || Arc::clone(&module)),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(sources.values.as_ref().len(), 1);

        let one_storage_under = control(1, 4 * LOGICAL_SLOT_BYTES - 1);
        assert!(matches!(
            ModuleSources::prepare(&one_storage_under, 2, false),
            Err(CompilerError::BudgetExceeded { .. })
        ));

        let cancelled = CompilerControl::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            ModuleSources::prepare(&cancelled, 2, false).err(),
            Some(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), CompilerUsage::default());
    }
}
