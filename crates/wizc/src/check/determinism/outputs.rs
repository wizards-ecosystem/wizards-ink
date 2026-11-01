use crate::check::ModuleTables;
use crate::check::infer::{PreparedDiagnosticCapacity, TableStorage};
use crate::check::transaction::TransferredVec;
use crate::check::transaction::retire::{self, Retirement};
use crate::check::types::ModuleId;
use crate::check::world;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{self, RetirementPermit};
use crate::diagnostics::Diagnostic;

use super::BodyDiagnostics;

const PREPARED_OUTPUT_RETIREMENT: u64 = 5;
const OUTPUTS_SHELL_RETIREMENT: u64 = 2;

pub(super) struct Outputs {
    modules: Vec<ModuleDiagnostics>,
    capacity: u64,
}

impl Outputs {
    pub(super) fn new(budget: &dyn Budget, count: usize) -> Result<Self, CompilerError> {
        budget.work(1)?;
        budget.nodes(1)?;
        let permit = RetirementPermit::new(budget, OUTPUTS_SHELL_RETIREMENT)?;
        let mut outputs = permit
            .create(|| Self {
                modules: Vec::new(),
                capacity: 0,
            })
            .into_inner();
        if count != 0
            && let Err(error) =
                materialize::reserve_vec(budget, &mut outputs.modules, &mut outputs.capacity, count)
        {
            return Err(outputs.reject(budget, error));
        }
        for _ in 0..count {
            if let Err(error) = budget.nodes(1) {
                return Err(outputs.reject(budget, error));
            }
            let prepared = match RetirementPermit::new(budget, PREPARED_OUTPUT_RETIREMENT) {
                Ok(permit) => permit,
                Err(error) => return Err(outputs.reject(budget, error)),
            };
            let diagnostics = match TransferredVec::new(budget) {
                Ok(diagnostics) => diagnostics,
                Err(error) => return Err(outputs.reject(budget, error)),
            };
            outputs.modules.push(
                prepared
                    .create(|| ModuleDiagnostics {
                        diagnostics,
                        prepared: PreparedOutput {
                            target_len: 0,
                            capacity: PreparedDiagnosticCapacity::EMPTY,
                        },
                    })
                    .into_inner(),
            );
        }
        Ok(outputs)
    }

    pub(super) fn reject(self, budget: &dyn Budget, mut error: CompilerError) -> CompilerError {
        error = retire::reject_owner(budget, OutputsShell, error);
        for module in self.modules {
            error = module.diagnostics.finish().reject_in(budget, error);
            error = retire::reject_owner(budget, module.prepared, error);
        }
        error
    }

    pub(super) fn push(
        &mut self,
        budget: &dyn Budget,
        module: ModuleId,
        diagnostic: retire::Transferred<Diagnostic>,
    ) -> Result<(), CompilerError> {
        let Some(output) = self.module_diagnostics(module) else {
            return diagnostic
                .finish_in(budget, Err(budget.stop_error(CompilerError::Invalidated)));
        };
        output.diagnostics.push(budget, diagnostic)
    }

    pub(super) fn pop(
        &mut self,
        budget: &dyn Budget,
        module: ModuleId,
    ) -> Result<(), CompilerError> {
        let output = self
            .module_diagnostics(module)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        output.diagnostics.pop_retired_scratch(budget)?.into_inner();
        Ok(())
    }

    pub(super) fn extend(
        &mut self,
        budget: &dyn Budget,
        result: BodyDiagnostics,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        let BodyDiagnostics { diagnostics, reads } = result;
        retire::finish(budget, reads, Ok(()))?;
        budget.work(1)?;
        for (module, diagnostic) in diagnostics.finish().into_inner() {
            budget.work(3)?;
            self.push(budget, module, retire::Transferred::from_owned(diagnostic))?;
        }
        Ok(())
    }

    pub(super) fn publish(
        mut self,
        budget: &dyn Budget,
        tables: &mut [ModuleTables],
        storage: &[TableStorage],
    ) -> Result<(), CompilerError> {
        if let Err(error) = self.prepare(budget, tables, storage) {
            return Err(self.reject(budget, error));
        }

        for (index, output) in self.modules.into_iter().enumerate() {
            let table = &mut tables[index];
            assert_eq!(
                table.diagnostics.len(),
                output.prepared.target_len,
                "changed prepared determinism diagnostic target",
            );
            storage[index].commit_diagnostic_capacity(output.prepared.capacity);
            let diagnostics = output.diagnostics.finish().into_inner();
            debug_assert!(
                table.diagnostics.capacity() - table.diagnostics.len() >= diagnostics.len()
            );
            table.diagnostics.extend(diagnostics);
        }
        Ok(())
    }

    fn module_diagnostics(&mut self, module: ModuleId) -> Option<&mut ModuleDiagnostics> {
        let index = (module.0 as usize).checked_sub(world::STD_MODULES)?;
        self.modules.get_mut(index)
    }

    fn prepare(
        &mut self,
        budget: &dyn Budget,
        tables: &mut [ModuleTables],
        storage: &[TableStorage],
    ) -> Result<(), CompilerError> {
        if self.modules.len() != tables.len() || tables.len() != storage.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let mut diagnostic_count = 0_u64;
        for index in 0..self.modules.len() {
            budget.work(1)?;
            let output = &mut self.modules[index];
            let table = &mut tables[index];
            let additional = output.diagnostics.as_slice().len();
            diagnostic_count = diagnostic_count
                .checked_add(u64::try_from(additional).map_err(|_| budget.overflow_error())?)
                .ok_or_else(|| budget.overflow_error())?;
            let target_len = table.diagnostics.len();
            let capacity = storage[index].prepare_diagnostic_capacity(
                budget,
                &mut table.diagnostics,
                additional,
            )?;
            output.prepared = PreparedOutput {
                target_len,
                capacity,
            };
        }
        let modules = u64::try_from(self.modules.len()).map_err(|_| budget.overflow_error())?;
        let retirement = modules
            .checked_mul(PREPARED_OUTPUT_RETIREMENT + 1)
            .and_then(|work| work.checked_add(OUTPUTS_SHELL_RETIREMENT))
            .ok_or_else(|| budget.overflow_error())?;
        budget.work(
            retirement
                .checked_add(diagnostic_count)
                .ok_or_else(|| budget.overflow_error())?,
        )?;
        budget.poll()
    }
}

struct ModuleDiagnostics {
    diagnostics: TransferredVec<Diagnostic>,
    prepared: PreparedOutput,
}

#[derive(Clone, Copy)]
struct PreparedOutput {
    target_len: usize,
    capacity: PreparedDiagnosticCapacity,
}

impl Retirement for PreparedOutput {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.target_len, &self.capacity])
    }
}

struct OutputsShell;

impl Retirement for OutputsShell {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(2)?;
        Ok(2)
    }
}
