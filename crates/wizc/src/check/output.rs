use std::sync::Arc;

use crate::compiler_control::materialize::{Budget, Prepaid, RetirementPermit, copy_text};
use crate::compiler_control::{CompilerError, CompilerRequest};

use super::const_graph::ConstGraph;
use super::effects::EffectAnalysis;
use super::infer::{PreparedDiagnosticCapacity, TableStorage};
use super::transaction::TransferredVec;
use super::transaction::retire::{
    Retirement, Transferred, add, optional_retirement_work, prepare_diagnostic, prepare_transfer,
    prepare_transfer_with, record, remap,
};
use super::types::Ty;
use super::types::materialize::Controlled;
use super::{AstIdentity, Checked, ExecutionModule, MainAbi, MainEntry, ModuleTables};

const MODULE_TABLE_RETIREMENT_WORK: u64 = 29;
const EXECUTION_MODULE_RETIREMENT_WORK: u64 = 8;
const CHECKED_ADDED_RETIREMENT_WORK: u64 = 5;
const NO_MAIN_RETIREMENT_WORK: u64 = 1;
const MAIN_RETIREMENT_WORK: u64 = 4;
const FILENAME_DIAGNOSTIC_ADDED_RETIREMENT_WORK: u64 = 6;

#[must_use]
pub(super) struct CheckedProducer<'budget> {
    budget: &'budget dyn Budget,
    permit: RetirementPermit,
}

impl CheckedProducer<'_> {
    pub(super) fn create(self, parts: CheckedParts) -> Result<PreparedChecked, CompilerError> {
        let CheckedParts {
            world,
            module_tables,
            table_storage,
            const_tys,
            effects,
            entry,
            main,
            const_graph,
        } = parts;
        let checked = PreparedChecked {
            value: self.permit.create(|| PartialChecked {
                world,
                module_tables: module_tables.into_inner(),
                table_storage: table_storage.into_inner(),
                const_tys: const_tys.into_inner(),
                effects,
                entry: entry.into_inner(),
                main: main.into_inner(),
                const_graph,
                execution_modules: None,
                replacement_plan: None,
                copy_plan: None,
                execution_identity: Arc::new(()),
            }),
        };
        match self.budget.poll() {
            Ok(()) => Ok(checked),
            Err(error) => Err(checked.reject_error(self.budget, error)),
        }
    }
}

pub(super) struct CheckedParts {
    pub(super) world: Arc<super::world::World>,
    pub(super) module_tables: Transferred<Vec<ModuleTables>>,
    pub(super) table_storage: Transferred<Vec<TableStorage>>,
    pub(super) const_tys: Transferred<Vec<Ty>>,
    pub(super) effects: EffectAnalysis,
    pub(super) entry: Transferred<super::types::ModuleId>,
    pub(super) main: Transferred<Option<MainEntry>>,
    pub(super) const_graph: ConstGraph,
}

struct PartialChecked {
    world: Arc<super::world::World>,
    module_tables: Vec<ModuleTables>,
    table_storage: Vec<TableStorage>,
    const_tys: Vec<Ty>,
    effects: EffectAnalysis,
    entry: super::types::ModuleId,
    main: Option<MainEntry>,
    const_graph: ConstGraph,
    execution_modules: Option<Vec<ExecutionModule>>,
    replacement_plan: Option<super::replacement::Plan>,
    copy_plan: Option<super::copy_variants::Plan>,
    execution_identity: Arc<()>,
}

impl PartialChecked {
    fn prepare_drop(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        CheckedOwners {
            world: &self.world,
            module_tables: &self.module_tables,
            table_storage: Some(self.table_storage.as_slice()),
            const_tys: &self.const_tys,
            effects: &self.effects,
            entry: &self.entry,
            main: self.main.as_ref(),
            const_graph: &self.const_graph,
            execution_modules: self.execution_modules.as_deref(),
            replacement_plan: self.replacement_plan.as_ref(),
            copy_plan: self.copy_plan.as_ref(),
            execution_identity: &self.execution_identity,
        }
        .prepare_drop(budget)
    }
}

#[must_use = "finish the checked-output publication or reject it explicitly"]
pub(crate) struct PreparedChecked {
    value: Prepaid<PartialChecked>,
}

impl PreparedChecked {
    pub(crate) fn bind_execution_modules(
        self,
        budget: &dyn Budget,
        modules: &[crate::project::ModuleData],
        fallback: Option<&crate::project::ModuleData>,
    ) -> Result<Self, CompilerError> {
        let Some(count) = modules.len().checked_add(usize::from(fallback.is_some())) else {
            return Err(self.reject_error(budget, budget.overflow_error()));
        };
        if count != self.value.as_ref().module_tables.len() {
            let error = budget.stop_error(CompilerError::Invalidated);
            return Err(self.reject_error(budget, error));
        }
        let replacement = match execution_modules(budget, modules, fallback) {
            Ok(replacement) => replacement,
            Err(error) => return Err(self.reject_error(budget, error)),
        };
        let plan = match super::replacement::build(
            budget,
            &self.value.as_ref().world,
            modules,
            fallback,
            &self.value.as_ref().module_tables,
        ) {
            Ok(plan) => plan,
            Err(error) => {
                let error = replacement.reject_in(budget, error);
                return Err(self.reject_error(budget, error));
            }
        };
        let copy_plan = match super::copy_variants::build(
            budget,
            &self.value.as_ref().world,
            modules,
            fallback,
            &self.value.as_ref().module_tables,
        ) {
            Ok(copy_plan) => copy_plan,
            Err(error) => {
                let error = plan.reject_in(budget, error);
                let error = replacement.reject_in(budget, error);
                return Err(self.reject_error(budget, error));
            }
        };
        let mut checked = self;
        let partial = checked.value.as_mut();
        let result = replace_execution_modules(
            budget,
            ExecutionTargets {
                modules: &mut partial.execution_modules,
                replacement: &mut partial.replacement_plan,
                copy: &mut partial.copy_plan,
            },
            replacement,
            plan,
            copy_plan,
        );
        match result {
            Ok(()) => Ok(checked),
            Err(error) => Err(checked.reject_error(budget, error)),
        }
    }

    pub(crate) fn with_filename_diagnostics(
        self,
        budget: &dyn Budget,
        build: impl FnOnce(&mut FilenameDiagnostics) -> Result<(), CompilerError>,
    ) -> Result<Self, CompilerError> {
        let mut diagnostics = match FilenameDiagnostics::new(budget) {
            Ok(diagnostics) => diagnostics,
            Err(error) => return Err(self.reject_error(budget, error)),
        };
        if let Err(error) = build(&mut diagnostics) {
            let error = diagnostics.reject_error(budget, error);
            return Err(self.reject_error(budget, error));
        }
        let mut checked = self;
        let result = {
            let partial = checked.value.as_mut();
            publish_filename_diagnostics(
                budget,
                &mut partial.module_tables,
                &partial.table_storage,
                diagnostics,
            )
        };
        match result {
            Ok(()) => Ok(checked),
            Err(error) => Err(checked.reject_error(budget, error)),
        }
    }

    pub(crate) fn prepare_publish(
        self,
        budget: &dyn Budget,
        gate: Result<(), CompilerError>,
    ) -> Result<ReadyChecked, CompilerError> {
        if let Err(error) = gate {
            return Err(self.reject_error(budget, error));
        }
        let prepared = (|| {
            for storage in &self.value.as_ref().table_storage {
                if !storage.settled() {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
            }
            let work = self
                .value
                .as_ref()
                .table_storage
                .retirement_work_in(budget)?;
            budget.work(work)?;
            budget.poll()
        })();
        if let Err(error) = prepared {
            return Err(self.reject_error(budget, error));
        }
        let PartialChecked {
            world,
            module_tables,
            table_storage,
            const_tys,
            effects,
            entry,
            main,
            const_graph,
            execution_modules,
            replacement_plan,
            copy_plan,
            execution_identity,
        } = self.value.into_inner();
        drop(table_storage);
        Ok(ReadyChecked(ReadyPayload {
            world,
            module_tables,
            const_tys,
            effects,
            entry,
            main,
            const_graph,
            execution_modules,
            replacement_plan,
            copy_plan,
            execution_identity,
        }))
    }

    pub(crate) fn reject<T>(
        self,
        budget: &dyn Budget,
        error: CompilerError,
    ) -> Result<T, CompilerError> {
        Err(self.reject_error(budget, error))
    }

    fn reject_error(self, budget: &dyn Budget, error: CompilerError) -> CompilerError {
        let mut value = self.value.into_inner();
        let prepared = value.prepare_drop(budget);
        let stopped = budget.poll();
        drop(value);
        match stopped {
            Err(stopped) => stopped,
            Ok(()) => prepared.err().unwrap_or(error),
        }
    }
}

#[must_use = "finish using the prepared temporary checked output"]
pub(crate) struct PreparedTemporaryChecked {
    value: Checked,
}

impl PreparedTemporaryChecked {
    pub(crate) fn checked(&self) -> &Checked {
        &self.value
    }

    pub(crate) fn finish<R, E>(self, result: Result<R, E>) -> Result<R, E> {
        drop(self.value);
        result
    }

    fn new(budget: &dyn Budget, mut value: Checked) -> Result<Self, CompilerError> {
        let retirement = budget.poll().and_then(|()| value.prepare_drop(budget));
        match retirement {
            Ok(()) => Ok(Self { value }),
            Err(error) => {
                drop(value);
                Err(error)
            }
        }
    }
}

impl std::ops::Deref for PreparedTemporaryChecked {
    type Target = Checked;

    fn deref(&self) -> &Self::Target {
        self.checked()
    }
}

#[must_use = "publish the checked output"]
pub(crate) struct ReadyChecked(ReadyPayload);

impl ReadyChecked {
    pub(crate) fn publish(self) -> Checked {
        let checked = self.0;
        Checked {
            world: checked.world,
            module_tables: checked.module_tables,
            const_tys: checked.const_tys,
            effects: checked.effects,
            entry: checked.entry,
            main: checked.main,
            const_graph: checked.const_graph,
            execution_modules: checked.execution_modules,
            replacement_plan: checked.replacement_plan,
            copy_plan: checked.copy_plan,
            execution_identity: checked.execution_identity,
        }
    }
}

#[must_use = "finish the module-reference scratch owner"]
pub(crate) struct ModuleReferences<'values> {
    values: TransferredVec<(String, &'values crate::ast::Module)>,
}

impl<'values> ModuleReferences<'values> {
    pub(crate) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        Ok(Self {
            values: TransferredVec::new(budget)?,
        })
    }

    pub(crate) fn push(
        &mut self,
        budget: &dyn Budget,
        name: &str,
        module: &'values crate::ast::Module,
    ) -> Result<(), CompilerError> {
        self.values
            .try_push_with(budget, || module_reference(budget, name, module))
    }

    pub(crate) fn as_slice(&self) -> &[(String, &'values crate::ast::Module)] {
        self.values.as_slice()
    }

    pub(crate) fn finish<R>(
        self,
        budget: &dyn Budget,
        result: Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        let values = self.values.finish();
        match result {
            Ok(value) => values.retire_in(budget).map(|()| value),
            Err(error) => Err(values.reject_in(budget, error)),
        }
    }

    pub(crate) fn finish_checked(
        self,
        budget: &dyn Budget,
        result: Result<PreparedChecked, CompilerError>,
    ) -> Result<PreparedChecked, CompilerError> {
        let values = self.values.finish();
        let checked = match result {
            Ok(checked) => checked,
            Err(error) => {
                return Err(values.reject_in(budget, error));
            }
        };
        match values.retire_in(budget) {
            Ok(()) => Ok(checked),
            Err(error) => checked.reject(budget, error),
        }
    }
}

#[must_use = "publish or explicitly retire the filename diagnostics"]
pub(crate) struct FilenameDiagnostics {
    values: TransferredVec<FilenameDiagnostic>,
}

impl FilenameDiagnostics {
    pub(crate) fn push_noncanonical(
        &mut self,
        budget: &dyn Budget,
        module: usize,
        stem: &str,
        canonical: Option<String>,
    ) -> Result<(), CompilerError> {
        match canonical {
            Some(canonical) => {
                let result =
                    self.push_noncanonical_message(budget, module, stem, Some(canonical.as_str()));
                super::transaction::retire::finish(budget, canonical, result)
            }
            None => self.push_noncanonical_message(budget, module, stem, None),
        }
    }

    fn push_noncanonical_message(
        &mut self,
        budget: &dyn Budget,
        module: usize,
        stem: &str,
        canonical: Option<&str>,
    ) -> Result<(), CompilerError> {
        self.values.try_push_with(budget, || {
            let producer = prepare_diagnostic(
                budget,
                crate::diagnostics::Severity::Error,
                "noncanonical-name",
                crate::span::Span::new(0, 0),
            )?;
            let diagnostic = producer.try_create(|| match canonical {
                Some(canonical) => crate::compiler_control::materialize::format_text(
                    budget,
                    format_args!(
                        "`{stem}` is not a canonical module filename; use \
                         `{canonical}.wzi` (snake_case)"
                    ),
                ),
                None => crate::compiler_control::materialize::format_text(
                    budget,
                    format_args!("`{stem}` is not a canonical module filename (snake_case)"),
                ),
            })?;
            remap(
                budget,
                diagnostic,
                FILENAME_DIAGNOSTIC_ADDED_RETIREMENT_WORK,
                |diagnostic| FilenameDiagnostic {
                    module,
                    diagnostic,
                    target_len: 0,
                    capacity: PreparedDiagnosticCapacity::EMPTY,
                },
            )
        })
    }

    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        Ok(Self {
            values: TransferredVec::new(budget)?,
        })
    }

    fn reject_error(self, budget: &dyn Budget, error: CompilerError) -> CompilerError {
        self.values.finish().reject_in(budget, error)
    }
}

struct FilenameDiagnostic {
    module: usize,
    diagnostic: crate::diagnostics::Diagnostic,
    target_len: usize,
    capacity: PreparedDiagnosticCapacity,
}

impl Retirement for FilenameDiagnostic {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        record(
            budget,
            [
                &self.module as &dyn Retirement,
                &self.diagnostic,
                &self.target_len,
                &self.capacity,
            ],
        )
    }
}

struct ReadyPayload {
    world: Arc<super::world::World>,
    module_tables: Vec<ModuleTables>,
    const_tys: Vec<Ty>,
    effects: EffectAnalysis,
    entry: super::types::ModuleId,
    main: Option<MainEntry>,
    const_graph: ConstGraph,
    execution_modules: Option<Vec<ExecutionModule>>,
    replacement_plan: Option<super::replacement::Plan>,
    copy_plan: Option<super::copy_variants::Plan>,
    execution_identity: Arc<()>,
}

pub(super) struct ExecutionTargets<'modules> {
    pub(super) modules: &'modules mut Option<Vec<ExecutionModule>>,
    pub(super) replacement: &'modules mut Option<super::replacement::Plan>,
    pub(super) copy: &'modules mut Option<super::copy_variants::Plan>,
}

struct CheckedOwners<'owners> {
    world: &'owners Arc<super::world::World>,
    module_tables: &'owners [ModuleTables],
    table_storage: Option<&'owners [TableStorage]>,
    const_tys: &'owners [Ty],
    effects: &'owners EffectAnalysis,
    entry: &'owners super::types::ModuleId,
    main: Option<&'owners MainEntry>,
    const_graph: &'owners ConstGraph,
    execution_modules: Option<&'owners [ExecutionModule]>,
    replacement_plan: Option<&'owners super::replacement::Plan>,
    copy_plan: Option<&'owners super::copy_variants::Plan>,
    execution_identity: &'owners Arc<()>,
}

impl CheckedOwners<'_> {
    fn prepare_drop(self, budget: &dyn Budget) -> Result<(), CompilerError> {
        self.world.prepare_drop(&Controlled(budget))?;
        budget.work(2)?;
        budget.work(1)?;
        let mut work = 1;
        work = add(budget, work, self.module_tables.retirement_work_in(budget)?)?;
        if let Some(table_storage) = self.table_storage {
            work = add(budget, work, table_storage.retirement_work_in(budget)?)?;
        }
        work = add(budget, work, self.const_tys.retirement_work_in(budget)?)?;
        work = add(budget, work, self.effects.retirement_work_in(budget)?)?;
        work = add(budget, work, self.entry.retirement_work_in(budget)?)?;
        work = add(budget, work, optional_retirement_work(self.main, budget)?)?;
        work = add(budget, work, self.const_graph.retirement_work_in(budget)?)?;
        work = add(
            budget,
            work,
            optional_retirement_work(self.execution_modules, budget)?,
        )?;
        work = add(
            budget,
            work,
            optional_retirement_work(self.replacement_plan, budget)?,
        )?;
        work = add(
            budget,
            work,
            optional_retirement_work(self.copy_plan, budget)?,
        )?;
        work = add(
            budget,
            work,
            self.execution_identity.retirement_work_in(budget)?,
        )?;
        budget.work(work)?;
        budget.poll()
    }
}

impl Retirement for PreparedDiagnosticCapacity {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(3)?;
        Ok(3)
    }
}

impl Checked {
    /// Retirement of a request-scoped result before the request is published.
    pub fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        drop(self.prepare_temporary(request.control())?);
        Ok(())
    }

    pub(crate) fn prepare_temporary(
        self,
        budget: &dyn Budget,
    ) -> Result<PreparedTemporaryChecked, CompilerError> {
        PreparedTemporaryChecked::new(budget, self)
    }

    fn prepare_drop(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        CheckedOwners {
            world: &self.world,
            module_tables: &self.module_tables,
            table_storage: None,
            const_tys: &self.const_tys,
            effects: &self.effects,
            entry: &self.entry,
            main: self.main.as_ref(),
            const_graph: &self.const_graph,
            execution_modules: self.execution_modules.as_deref(),
            replacement_plan: self.replacement_plan.as_ref(),
            copy_plan: self.copy_plan.as_ref(),
            execution_identity: &self.execution_identity,
        }
        .prepare_drop(budget)
    }
}

impl Retirement for ExecutionModule {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        record(
            budget,
            [
                &self.name,
                &self.path,
                &self.source,
                &self.ast,
                &self.assembly,
                &self.prelude,
                &self.malformed,
            ],
        )
    }
}

impl Retirement for Arc<()> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

impl Retirement for AstIdentity {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

impl Retirement for crate::check::MainAbi {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

impl Retirement for crate::check::MainEntry {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        record(budget, [&self.function, &self.abi])
    }
}

pub(super) fn freeze_world(
    budget: &dyn Budget,
    world: super::world::World,
) -> Result<Arc<super::world::World>, CompilerError> {
    budget.work(1)?;
    budget.nodes(2)?;
    budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
    super::transaction::retire::admit(budget, 2, || Arc::new(world))
}

pub(super) fn prepare_checked(budget: &dyn Budget) -> Result<CheckedProducer<'_>, CompilerError> {
    budget.work(1)?;
    budget.nodes(2)?;
    Ok(CheckedProducer {
        budget,
        permit: RetirementPermit::new(budget, CHECKED_ADDED_RETIREMENT_WORK)?,
    })
}

pub(super) fn table_storage(
    budget: &dyn Budget,
) -> Result<Transferred<TableStorage>, CompilerError> {
    budget.nodes(1)?;
    prepare_transfer_with(budget, 1)?.create(TableStorage::default)
}

pub(super) fn module_id(
    producer: super::transaction::retire::TransferProducer<'_, super::types::ModuleId>,
    value: super::types::ModuleId,
) -> Result<Transferred<super::types::ModuleId>, CompilerError> {
    producer.create(|| value)
}

pub(super) fn prepare_module_id(
    budget: &dyn Budget,
) -> Result<super::transaction::retire::TransferProducer<'_, super::types::ModuleId>, CompilerError>
{
    prepare_transfer_with(budget, 1)
}

pub(super) fn module_reference<'module>(
    budget: &dyn Budget,
    name: &str,
    module: &'module crate::ast::Module,
) -> Result<Transferred<(String, &'module crate::ast::Module)>, CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    prepare_transfer::<(String, &crate::ast::Module)>(budget)?
        .try_create(|| Ok((copy_text(budget, name)?, module)))
}

pub(super) fn no_main(
    budget: &dyn Budget,
) -> Result<Transferred<Option<MainEntry>>, CompilerError> {
    prepare_transfer_with(budget, NO_MAIN_RETIREMENT_WORK)?.create(|| None)
}

pub(super) fn main_entry(
    budget: &dyn Budget,
    function: super::types::FnId,
    abi: MainAbi,
) -> Result<Transferred<Option<MainEntry>>, CompilerError> {
    prepare_transfer_with(budget, MAIN_RETIREMENT_WORK)?
        .create(|| Some(MainEntry { function, abi }))
}

pub(super) fn with_module_table<R>(
    budget: &dyn Budget,
    target: &mut ModuleTables,
    check: impl FnOnce(ModuleTables) -> Result<(R, ModuleTables), CompilerError>,
) -> Result<R, CompilerError> {
    let placeholder = module_table(budget)?;
    let prepared = (|| {
        let work = placeholder.as_ref().retirement_work_in(budget)?;
        budget.work(work)?;
        budget.poll()
    })();
    if let Err(error) = prepared {
        return Err(placeholder.reject_in(budget, error));
    }
    let previous = std::mem::replace(target, placeholder.into_inner());
    let result = check(previous);
    match result {
        Ok((result, checked)) => {
            if let Err(error) = budget.poll() {
                drop(checked);
                return Err(error);
            }
            let placeholder = std::mem::replace(target, checked);
            drop(placeholder);
            Ok(result)
        }
        Err(error) => {
            budget.poll()?;
            Err(error)
        }
    }
}

pub(super) fn module_table(
    budget: &dyn Budget,
) -> Result<Transferred<ModuleTables>, CompilerError> {
    budget.nodes(1)?;
    prepare_transfer_with(budget, MODULE_TABLE_RETIREMENT_WORK)?.create(ModuleTables::default)
}

pub(super) fn const_types(
    budget: &dyn Budget,
    count: usize,
) -> Result<Transferred<Vec<Ty>>, CompilerError> {
    let mut types = TransferredVec::new(budget)?;
    let result = (|| {
        for _ in 0..count {
            let ty = prepare_transfer_with(budget, 1)?.create(|| Ty::Error)?;
            types.push(budget, ty)?;
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(types.finish()),
        Err(error) => Err(types.finish().reject_in(budget, error)),
    }
}

pub(super) fn replace_const_type(
    budget: &dyn Budget,
    target: &mut Ty,
    replacement: super::types::PrepaidTy,
) -> Result<(), CompilerError> {
    let prepared = target
        .retirement_work_in(budget)
        .and_then(|work| budget.work(work))
        .and_then(|()| budget.poll());
    if let Err(error) = prepared {
        drop(replacement);
        return Err(error);
    }
    let previous = std::mem::replace(target, replacement.transfer());
    drop(previous);
    Ok(())
}

pub(super) fn execution_modules(
    budget: &dyn Budget,
    modules: &[crate::project::ModuleData],
    fallback: Option<&crate::project::ModuleData>,
) -> Result<Transferred<Vec<ExecutionModule>>, CompilerError> {
    let mut bound = TransferredVec::new(budget)?;
    let result = (|| {
        for module in modules {
            bound.try_push_with(budget, || execution_module(budget, module))?;
        }
        if let Some(module) = fallback {
            bound.try_push_with(budget, || execution_module(budget, module))?;
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(bound.finish()),
        Err(error) => Err(bound.finish().reject_in(budget, error)),
    }
}

pub(super) fn replace_execution_modules(
    budget: &dyn Budget,
    targets: ExecutionTargets<'_>,
    replacement: Transferred<Vec<ExecutionModule>>,
    plan: Transferred<super::replacement::Plan>,
    copy_plan: Transferred<super::copy_variants::Plan>,
) -> Result<(), CompilerError> {
    let ExecutionTargets {
        modules,
        replacement: replacement_plan,
        copy,
    } = targets;
    let prepared = (|| {
        budget.work(1)?;
        if let Some(previous) = modules.as_ref() {
            budget.work(previous.retirement_work_in(budget)?)?;
        }
        if let Some(previous) = replacement_plan.as_ref() {
            budget.work(previous.retirement_work_in(budget)?)?;
        }
        if let Some(previous) = copy.as_ref() {
            budget.work(previous.retirement_work_in(budget)?)?;
        }
        budget.poll()
    })();
    if let Err(error) = prepared {
        let error = copy_plan.reject_in(budget, error);
        let error = replacement.reject_in(budget, error);
        return Err(plan.reject_in(budget, error));
    }
    *modules = Some(replacement.into_inner());
    *replacement_plan = Some(plan.into_inner());
    *copy = Some(copy_plan.into_inner());
    Ok(())
}

fn publish_filename_diagnostics(
    budget: &dyn Budget,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
    mut diagnostics: FilenameDiagnostics,
) -> Result<(), CompilerError> {
    let prepared = (|| {
        if tables.len() != storage.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let entries = diagnostics.values.as_mut_slice();
        for index in 0..entries.len() {
            budget.work(1)?;
            let (previous, current) = entries.split_at_mut(index);
            let entry = &mut current[0];
            for previous in previous {
                budget.work(1)?;
                if previous.module == entry.module {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
            }
            let Some(table) = tables.get_mut(entry.module) else {
                return Err(budget.stop_error(CompilerError::Invalidated));
            };
            let Some(storage) = storage.get(entry.module) else {
                return Err(budget.stop_error(CompilerError::Invalidated));
            };
            entry.target_len = table.diagnostics.len();
            entry.capacity =
                storage.prepare_diagnostic_capacity(budget, &mut table.diagnostics, 1)?;
        }
        let count = u64::try_from(entries.len()).map_err(|_| budget.overflow_error())?;
        let wrapper_retirement = count
            .checked_mul(FILENAME_DIAGNOSTIC_ADDED_RETIREMENT_WORK)
            .and_then(|work| work.checked_add(1))
            .ok_or_else(|| budget.overflow_error())?;
        budget.work(
            wrapper_retirement
                .checked_add(count)
                .ok_or_else(|| budget.overflow_error())?,
        )?;
        budget.poll()
    })();
    if let Err(error) = prepared {
        return Err(diagnostics.reject_error(budget, error));
    }

    for entry in diagnostics.values.finish().into_inner() {
        let table = &mut tables[entry.module];
        let storage = &storage[entry.module];
        assert_eq!(
            table.diagnostics.len(),
            entry.target_len,
            "changed prepared filename diagnostic target"
        );
        storage.commit_diagnostic_capacity(entry.capacity);
        debug_assert!(table.diagnostics.len() < table.diagnostics.capacity());
        table.diagnostics.push(entry.diagnostic);
    }
    Ok(())
}

fn execution_module(
    budget: &dyn Budget,
    module: &crate::project::ModuleData,
) -> Result<Transferred<ExecutionModule>, CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
    let producer = prepare_transfer_with(budget, EXECUTION_MODULE_RETIREMENT_WORK)?;
    producer.try_create(|| {
        let name = copy_text(budget, &module.name)?;
        let path = copy_text(budget, &module.path)?;
        let source = copy_text(budget, &module.source)?;
        let mut malformed = false;
        module.visit_frontend_diagnostics_with_budget(budget, |diagnostic| {
            budget.work(1)?;
            malformed |= diagnostic.severity == crate::diagnostics::Severity::Error;
            Ok(())
        })?;
        Ok(ExecutionModule {
            name,
            path,
            source,
            ast: AstIdentity(std::ptr::from_ref(&module.lowered.module) as usize),
            assembly: Arc::downgrade(module.execution_identity()),
            prelude: module.is_prelude(),
            malformed,
        })
    })
}

#[cfg(test)]
mod tests;
