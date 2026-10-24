use std::sync::Arc;

use crate::compiler_control::materialize::{Budget, Prepaid, RetirementPermit, copy_text};
use crate::compiler_control::{CompilerError, CompilerRequest};

use super::const_graph::ConstGraph;
use super::effect_check::EffectAnalysis;
use super::infer::{PreparedDiagnosticCapacity, TableStorage};
use super::transaction::TransferredVec;
use super::transaction::retire::{
    Retirement, Transferred, add, prepare_diagnostic, prepare_transfer, prepare_transfer_with,
    record, remap,
};
use super::types::Ty;
use super::types::materialize::Controlled;
use super::{AstIdentity, Checked, ExecutionModule, MainAbi, MainEntry, ModuleTables};

const MODULE_TABLE_RETIREMENT_WORK: u64 = 28;
const EXECUTION_MODULE_RETIREMENT_WORK: u64 = 8;
const CHECKED_ADDED_RETIREMENT_WORK: u64 = 5;
const NO_MAIN_RETIREMENT_WORK: u64 = 1;
const MAIN_RETIREMENT_WORK: u64 = 4;
const FILENAME_DIAGNOSTIC_ADDED_RETIREMENT_WORK: u64 = 6;

#[must_use]
pub(super) struct CheckedProducer<'a> {
    budget: &'a dyn Budget,
    permit: RetirementPermit,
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

#[must_use = "finish the checked-output publication or reject it explicitly"]
pub(crate) struct PreparedChecked {
    value: Prepaid<PartialChecked>,
}

#[must_use = "finish using the prepared temporary checked output"]
pub(crate) struct PreparedTemporaryChecked {
    value: Checked,
}

#[must_use = "publish the checked output"]
pub(crate) struct ReadyChecked(ReadyPayload);

#[must_use = "finish the module-reference scratch owner"]
pub(crate) struct ModuleReferences<'a> {
    values: TransferredVec<(String, &'a crate::ast::Module)>,
}

#[must_use = "publish or explicitly retire the filename diagnostics"]
pub(crate) struct FilenameDiagnostics {
    values: TransferredVec<FilenameDiagnostic>,
}

struct FilenameDiagnostic {
    module: usize,
    diagnostic: crate::diagnostics::Diagnostic,
    target_len: usize,
    capacity: PreparedDiagnosticCapacity,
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

impl<'a> ModuleReferences<'a> {
    pub(crate) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        Ok(Self {
            values: TransferredVec::new(budget)?,
        })
    }

    pub(crate) fn push(
        &mut self,
        budget: &dyn Budget,
        name: &str,
        module: &'a crate::ast::Module,
    ) -> Result<(), CompilerError> {
        self.values
            .try_push_with(budget, || module_reference(budget, name, module))
    }

    pub(crate) fn as_slice(&self) -> &[(String, &'a crate::ast::Module)] {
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

impl FilenameDiagnostics {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        Ok(Self {
            values: TransferredVec::new(budget)?,
        })
    }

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

    fn reject_error(self, budget: &dyn Budget, error: CompilerError) -> CompilerError {
        self.values.finish().reject_in(budget, error)
    }
}

impl Retirement for PreparedDiagnosticCapacity {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(3)?;
        Ok(3)
    }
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

impl PartialChecked {
    fn prepare_drop(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        prepare_checked_drop(
            budget,
            &self.world,
            &self.module_tables,
            Some(&self.table_storage),
            &self.const_tys,
            &self.effects,
            &self.entry,
            &self.main,
            &self.const_graph,
            &self.execution_modules,
            &self.replacement_plan,
            &self.copy_plan,
            &self.execution_identity,
        )
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "the shared walk keeps every PartialChecked and Checked owner field explicit"
)]
fn prepare_checked_drop(
    budget: &dyn Budget,
    world: &Arc<super::world::World>,
    module_tables: &Vec<ModuleTables>,
    table_storage: Option<&Vec<TableStorage>>,
    const_tys: &Vec<Ty>,
    effects: &EffectAnalysis,
    entry: &super::types::ModuleId,
    main: &Option<MainEntry>,
    const_graph: &ConstGraph,
    execution_modules: &Option<Vec<ExecutionModule>>,
    replacement_plan: &Option<super::replacement::Plan>,
    copy_plan: &Option<super::copy_variants::Plan>,
    execution_identity: &Arc<()>,
) -> Result<(), CompilerError> {
    world.prepare_drop(&Controlled(budget))?;
    budget.work(2)?;
    budget.work(1)?;
    let mut work = 1;
    work = add(budget, work, module_tables.retirement_work_in(budget)?)?;
    if let Some(table_storage) = table_storage {
        work = add(budget, work, table_storage.retirement_work_in(budget)?)?;
    }
    work = add(budget, work, const_tys.retirement_work_in(budget)?)?;
    work = add(budget, work, effects.retirement_work_in(budget)?)?;
    work = add(budget, work, entry.retirement_work_in(budget)?)?;
    work = add(budget, work, main.retirement_work_in(budget)?)?;
    work = add(budget, work, const_graph.retirement_work_in(budget)?)?;
    work = add(budget, work, execution_modules.retirement_work_in(budget)?)?;
    work = add(budget, work, replacement_plan.retirement_work_in(budget)?)?;
    work = add(budget, work, copy_plan.retirement_work_in(budget)?)?;
    work = add(budget, work, execution_identity.retirement_work_in(budget)?)?;
    budget.work(work)?;
    budget.poll()
}

impl Checked {
    /// Retires a request-scoped checked result before the request is published.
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
        prepare_checked_drop(
            budget,
            &self.world,
            &self.module_tables,
            None,
            &self.const_tys,
            &self.effects,
            &self.entry,
            &self.main,
            &self.const_graph,
            &self.execution_modules,
            &self.replacement_plan,
            &self.copy_plan,
            &self.execution_identity,
        )
    }
}

impl PreparedTemporaryChecked {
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

    pub(crate) fn checked(&self) -> &Checked {
        &self.value
    }

    pub(crate) fn finish<R, E>(self, result: Result<R, E>) -> Result<R, E> {
        drop(self.value);
        result
    }
}

impl std::ops::Deref for PreparedTemporaryChecked {
    type Target = Checked;

    fn deref(&self) -> &Self::Target {
        self.checked()
    }
}

impl PreparedChecked {
    pub(crate) fn bind_execution_modules(
        self,
        budget: &dyn Budget,
        modules: &[crate::project::ModuleData],
        fallback: Option<&crate::project::ModuleData>,
    ) -> Result<Self, CompilerError> {
        let count = match modules.len().checked_add(usize::from(fallback.is_some())) {
            Some(count) => count,
            None => return Err(self.reject_error(budget, budget.overflow_error())),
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
                &self.is_prelude,
                &self.has_syntax_errors,
            ],
        )
    }
}

pub(super) fn module_table(
    budget: &dyn Budget,
) -> Result<Transferred<ModuleTables>, CompilerError> {
    budget.nodes(1)?;
    prepare_transfer_with(budget, MODULE_TABLE_RETIREMENT_WORK)?.create(ModuleTables::default)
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

pub(super) fn module_reference<'a>(
    budget: &dyn Budget,
    name: &str,
    module: &'a crate::ast::Module,
) -> Result<Transferred<(String, &'a crate::ast::Module)>, CompilerError> {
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

impl Retirement for Arc<()> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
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
        let mut has_syntax_errors = false;
        module.visit_frontend_diagnostics_with_budget(budget, |diagnostic| {
            budget.work(1)?;
            has_syntax_errors |= diagnostic.severity == crate::diagnostics::Severity::Error;
            Ok(())
        })?;
        Ok(ExecutionModule {
            name,
            path,
            source,
            ast: AstIdentity(std::ptr::from_ref(&module.lowered.module) as usize),
            assembly: Arc::downgrade(module.execution_identity()),
            is_prelude: module.is_prelude(),
            has_syntax_errors,
        })
    })
}

pub(super) struct ExecutionTargets<'a> {
    pub(super) modules: &'a mut Option<Vec<ExecutionModule>>,
    pub(super) replacement: &'a mut Option<super::replacement::Plan>,
    pub(super) copy: &'a mut Option<super::copy_variants::Plan>,
}

pub(super) fn replace_execution_modules(
    budget: &dyn Budget,
    targets: ExecutionTargets<'_>,
    replacement: Transferred<Vec<ExecutionModule>>,
    plan: Transferred<super::replacement::Plan>,
    copy_plan: Transferred<super::copy_variants::Plan>,
) -> Result<(), CompilerError> {
    let prepared = (|| {
        budget.work(1)?;
        if let Some(previous) = targets.modules.as_ref() {
            budget.work(previous.retirement_work_in(budget)?)?;
        }
        if let Some(previous) = targets.replacement.as_ref() {
            budget.work(previous.retirement_work_in(budget)?)?;
        }
        if let Some(previous) = targets.copy.as_ref() {
            budget.work(previous.retirement_work_in(budget)?)?;
        }
        budget.poll()
    })();
    if let Err(error) = prepared {
        let error = copy_plan.reject_in(budget, error);
        let error = replacement.reject_in(budget, error);
        return Err(plan.reject_in(budget, error));
    }
    *targets.modules = Some(replacement.into_inner());
    *targets.replacement = Some(plan.into_inner());
    *targets.copy = Some(copy_plan.into_inner());
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::types::materialize::Producer;
    use crate::compiler_control::{
        CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage, LOGICAL_NODE_BYTES,
    };
    use std::cell::{Cell, RefCell};
    use std::panic::{AssertUnwindSafe, catch_unwind};

    #[derive(Clone, Copy)]
    enum PollStop {
        Error,
        Cancel,
        Panic,
    }

    struct StopAtPollBudget {
        control: CompilerControl,
        stop_at: usize,
        stop: PollStop,
        polls: Cell<usize>,
    }

    impl StopAtPollBudget {
        fn passing() -> Self {
            Self::new(usize::MAX, PollStop::Error)
        }

        fn new(stop_at: usize, stop: PollStop) -> Self {
            Self {
                control: CompilerControl::new(CompilerProfile::default()),
                stop_at,
                stop,
                polls: Cell::new(0),
            }
        }
    }

    impl Budget for StopAtPollBudget {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.control.charge(usage)
        }

        fn poll(&self) -> Result<(), CompilerError> {
            let poll = self.polls.get() + 1;
            self.polls.set(poll);
            if poll == self.stop_at {
                return match self.stop {
                    PollStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
                    PollStop::Cancel => {
                        self.control.cancel_handle().cancel();
                        self.control.poll()
                    }
                    PollStop::Panic => panic!("injected checked-output publication panic"),
                };
            }
            self.control.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }
    }

    struct AdmissionBudget {
        control: CompilerControl,
        admissions: RefCell<Vec<u64>>,
    }

    impl AdmissionBudget {
        fn new() -> Self {
            Self {
                control: CompilerControl::new(CompilerProfile::default()),
                admissions: RefCell::new(Vec::new()),
            }
        }
    }

    impl Budget for AdmissionBudget {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.control.charge(usage)
        }

        fn poll(&self) -> Result<(), CompilerError> {
            self.control.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }

        fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
            self.control.admit_retirement(work)?;
            self.admissions.borrow_mut().push(work);
            Ok(())
        }
    }

    fn empty_effect_analysis(budget: &dyn Budget) -> Result<EffectAnalysis, CompilerError> {
        budget.nodes(3)?;
        Controlled(budget).prepay_retirement(3)?;
        let analysis = EffectAnalysis::default();
        budget.poll()?;
        Ok(analysis)
    }

    fn prepared_fixture(
        budget: &dyn Budget,
        table_count: usize,
    ) -> Result<PreparedChecked, CompilerError> {
        let producer = prepare_checked(budget)?;
        let world = freeze_world(budget, super::super::world::World::new_in(budget)?)?;
        let mut tables = TransferredVec::new(budget)?;
        let mut storage = TransferredVec::new(budget)?;
        for _ in 0..table_count {
            tables.push(budget, module_table(budget)?)?;
            storage.push(budget, table_storage(budget)?)?;
        }
        let const_tys = const_types(budget, 1)?;
        let effects = empty_effect_analysis(budget)?;
        let mut graph_tables = [];
        let graph_storage = [];
        let modules = [];
        let const_graph = super::super::const_graph::check(
            budget,
            &world,
            &modules,
            &mut graph_tables,
            &graph_storage,
        )?;
        let entry = module_id(prepare_module_id(budget)?, super::super::types::ModuleId(0))?;
        let main = no_main(budget)?;
        producer.create(CheckedParts {
            world,
            module_tables: tables.finish(),
            table_storage: storage.finish(),
            const_tys,
            effects,
            entry,
            main,
            const_graph,
        })
    }

    #[test]
    fn checked_shell_admission_is_exact_and_one_under() {
        let exact = CompilerControl::new(
            CompilerLimits {
                work: 6,
                storage: 2 * LOGICAL_NODE_BYTES,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        drop(prepare_checked(&exact).unwrap());
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 6,
                storage: 2 * LOGICAL_NODE_BYTES,
                ..CompilerUsage::default()
            }
        );

        for (work, storage) in [(5, 2 * LOGICAL_NODE_BYTES), (6, 2 * LOGICAL_NODE_BYTES - 1)] {
            let one_under = CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            assert!(matches!(
                prepare_checked(&one_under),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }

        let formula = CompilerControl::new(CompilerProfile::default());
        let execution_modules = None::<Vec<ExecutionModule>>;
        let replacement_plan = None::<super::super::replacement::Plan>;
        let copy_plan = None::<super::super::copy_variants::Plan>;
        let execution_identity = Arc::new(());
        assert_eq!(
            record(
                &formula,
                [
                    &execution_modules,
                    &replacement_plan,
                    &copy_plan,
                    &execution_identity
                ]
            ),
            Ok(CHECKED_ADDED_RETIREMENT_WORK)
        );
    }

    #[test]
    fn checked_creation_final_poll_owns_error_cancel_and_panic() {
        let measured = StopAtPollBudget::passing();
        let prepared = prepared_fixture(&measured, 0).unwrap();
        let terminal = measured.polls.get();
        let identity = Arc::downgrade(&prepared.value.as_ref().execution_identity);
        assert!(matches!(
            prepared.reject::<()>(&measured, CompilerError::AllocationFailed),
            Err(CompilerError::AllocationFailed)
        ));
        assert!(identity.upgrade().is_none());

        for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
            let budget = StopAtPollBudget::new(terminal, stop);
            let result = catch_unwind(AssertUnwindSafe(|| prepared_fixture(&budget, 0)));
            match (stop, result) {
                (PollStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (PollStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (PollStop::Panic, Err(_)) => {}
                _ => panic!("unexpected checked creation outcome"),
            }
            assert_eq!(
                budget.polls.get(),
                if matches!(stop, PollStop::Panic) {
                    terminal
                } else {
                    terminal + 1
                }
            );
        }
    }

    fn marked_table() -> ModuleTables {
        let mut table = ModuleTables::default();
        table.float_exprs.insert(crate::ast::ExprId(7));
        table
    }

    #[test]
    fn table_handoff_owns_callback_error_cancel_and_panic() {
        let budget = AdmissionBudget::new();
        let mut target = marked_table();
        let saw_original = Cell::new(false);
        let result = with_module_table::<()>(&budget, &mut target, |previous| {
            saw_original.set(previous.float_exprs.contains(&crate::ast::ExprId(7)));
            assert_eq!(
                budget.admissions.borrow().as_slice(),
                [MODULE_TABLE_RETIREMENT_WORK]
            );
            Err(CompilerError::AllocationFailed)
        });
        assert_eq!(result, Err(CompilerError::AllocationFailed));
        assert!(saw_original.get());
        assert_eq!(target, ModuleTables::default());

        let budget = CompilerControl::new(CompilerProfile::default());
        let cancel = budget.cancel_handle();
        let mut target = marked_table();
        let result = with_module_table::<()>(&budget, &mut target, |previous| {
            assert!(previous.float_exprs.contains(&crate::ast::ExprId(7)));
            assert!(cancel.cancel());
            Err(CompilerError::AllocationFailed)
        });
        assert_eq!(result, Err(CompilerError::Cancelled));
        assert_eq!(target, ModuleTables::default());

        let budget = CompilerControl::new(CompilerProfile::default());
        let mut target = marked_table();
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                let _: Result<(), CompilerError> =
                    with_module_table(&budget, &mut target, |previous| {
                        assert!(previous.float_exprs.contains(&crate::ast::ExprId(7)));
                        panic!("injected table-check panic")
                    });
            }))
            .is_err()
        );
        assert_eq!(target, ModuleTables::default());
    }

    #[test]
    fn table_handoff_final_poll_owns_error_cancel_and_panic() {
        let measured = StopAtPollBudget::passing();
        let mut target = marked_table();
        with_module_table(&measured, &mut target, |mut previous| {
            previous.float_exprs.insert(crate::ast::ExprId(8));
            Ok(((), previous))
        })
        .unwrap();
        let terminal = measured.polls.get();
        assert!(target.float_exprs.contains(&crate::ast::ExprId(8)));

        for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
            let budget = StopAtPollBudget::new(terminal, stop);
            let mut target = marked_table();
            let checked = Cell::new(false);
            let result = catch_unwind(AssertUnwindSafe(|| {
                with_module_table(&budget, &mut target, |mut previous| {
                    checked.set(true);
                    previous.float_exprs.insert(crate::ast::ExprId(8));
                    Ok(((), previous))
                })
            }));
            match (stop, result) {
                (PollStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (PollStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (PollStop::Panic, Err(_)) => {}
                _ => panic!("unexpected table handoff outcome"),
            }
            assert!(checked.get());
            assert_eq!(target, ModuleTables::default());
        }
    }

    fn filename_candidates(
        budget: &dyn Budget,
        modules: [usize; 2],
    ) -> Result<FilenameDiagnostics, CompilerError> {
        let mut diagnostics = FilenameDiagnostics::new(budget)?;
        let result = (|| {
            diagnostics.push_noncanonical(
                budget,
                modules[0],
                "FirstName",
                Some(copy_text(budget, "first_name")?),
            )?;
            diagnostics.push_noncanonical(
                budget,
                modules[1],
                "SecondName",
                Some(copy_text(budget, "second_name")?),
            )
        })();
        match result {
            Ok(()) => Ok(diagnostics),
            Err(error) => Err(diagnostics.reject_error(budget, error)),
        }
    }

    fn empty_filename_targets() -> (Vec<ModuleTables>, Vec<TableStorage>) {
        (
            vec![ModuleTables::default(), ModuleTables::default()],
            vec![TableStorage::default(), TableStorage::default()],
        )
    }

    fn filename_publication_control(work: u64, storage: u64) -> CompilerControl {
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
    fn filename_publication_has_a_fixed_exact_bill() {
        let construction = CompilerControl::new(CompilerProfile::default());
        let diagnostics = filename_candidates(&construction, [0, 1]).unwrap();
        let (mut tables, storage) = empty_filename_targets();
        let exact = filename_publication_control(20, 64);
        publish_filename_diagnostics(&exact, &mut tables, &storage, diagnostics).unwrap();
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 20,
                storage: 64,
                ..CompilerUsage::default()
            }
        );
        assert_eq!(tables[0].diagnostics.len(), 1);
        assert_eq!(tables[1].diagnostics.len(), 1);
        assert!(tables[0].diagnostics[0].message.contains("first_name.wzi"));
        assert!(tables[1].diagnostics[0].message.contains("second_name.wzi"));
        assert_eq!(storage[0].diagnostic_capacity(), 4);
        assert_eq!(storage[1].diagnostic_capacity(), 4);

        for budget in [
            filename_publication_control(19, 64),
            filename_publication_control(20, 63),
        ] {
            let construction = CompilerControl::new(CompilerProfile::default());
            let diagnostics = filename_candidates(&construction, [0, 1]).unwrap();
            let (mut tables, storage) = empty_filename_targets();
            assert!(matches!(
                publish_filename_diagnostics(&budget, &mut tables, &storage, diagnostics),
                Err(CompilerError::BudgetExceeded { .. })
            ));
            assert!(tables.iter().all(|table| table.diagnostics.is_empty()));
            assert!(
                storage
                    .iter()
                    .all(|storage| storage.diagnostic_capacity() == 0)
            );
        }
    }

    #[test]
    fn filename_publication_is_atomic_at_the_terminal_poll() {
        for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
            let construction = CompilerControl::new(CompilerProfile::default());
            let diagnostics = filename_candidates(&construction, [0, 1]).unwrap();
            let (mut tables, storage) = empty_filename_targets();
            let budget = StopAtPollBudget::new(3, stop);
            let result = catch_unwind(AssertUnwindSafe(|| {
                publish_filename_diagnostics(&budget, &mut tables, &storage, diagnostics)
            }));
            match (stop, result) {
                (PollStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (PollStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (PollStop::Panic, Err(_)) => {}
                _ => panic!("unexpected filename publication outcome"),
            }
            assert!(tables.iter().all(|table| table.diagnostics.is_empty()));
            assert!(
                storage
                    .iter()
                    .all(|storage| storage.diagnostic_capacity() == 0)
            );
        }
    }

    #[test]
    fn duplicate_filename_targets_reject_without_publication() {
        let construction = CompilerControl::new(CompilerProfile::default());
        let diagnostics = filename_candidates(&construction, [0, 0]).unwrap();
        let (mut tables, storage) = empty_filename_targets();
        let budget = CompilerControl::new(CompilerProfile::default());
        assert_eq!(
            publish_filename_diagnostics(&budget, &mut tables, &storage, diagnostics),
            Err(CompilerError::Invalidated)
        );
        assert!(tables.iter().all(|table| table.diagnostics.is_empty()));
        assert!(
            storage
                .iter()
                .all(|storage| storage.diagnostic_capacity() == 0)
        );
    }

    #[test]
    fn filename_builder_failure_rejects_the_whole_partial() {
        let budget = CompilerControl::new(CompilerProfile::default());
        let prepared = prepared_fixture(&budget, 2).unwrap();
        let identity = Arc::downgrade(&prepared.value.as_ref().execution_identity);
        let result = prepared.with_filename_diagnostics(&budget, |diagnostics| {
            diagnostics.push_noncanonical(
                &budget,
                0,
                "BadName",
                Some(copy_text(&budget, "bad_name")?),
            )?;
            Err(CompilerError::AllocationFailed)
        });
        assert!(matches!(result, Err(CompilerError::AllocationFailed)));
        assert!(identity.upgrade().is_none());
    }

    #[test]
    fn checked_publication_rejects_unsettled_storage() {
        let budget = CompilerControl::new(CompilerProfile::default());
        let prepared = prepared_fixture(&budget, 1).unwrap();
        let identity = Arc::downgrade(&prepared.value.as_ref().execution_identity);
        let mut values = std::collections::HashMap::<u32, u32>::new();
        let credit = prepared.value.as_ref().table_storage[0]
            .linear_temps
            .prepare_remove(&budget, &mut values)
            .unwrap();
        let result = prepared.prepare_publish(&budget, Ok(()));
        assert!(matches!(result, Err(CompilerError::Invalidated)));
        assert!(identity.upgrade().is_none());
        drop(credit);
    }

    #[test]
    fn checked_publication_terminal_owns_error_cancel_and_panic() {
        for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
            let construction = CompilerControl::new(CompilerProfile::default());
            let prepared = prepared_fixture(&construction, 1).unwrap();
            let identity = Arc::downgrade(&prepared.value.as_ref().execution_identity);
            let budget = StopAtPollBudget::new(1, stop);
            let result = catch_unwind(AssertUnwindSafe(|| {
                prepared.prepare_publish(&budget, Ok(()))
            }));
            match (stop, result) {
                (PollStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (PollStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (PollStop::Panic, Err(_)) => {}
                _ => panic!("unexpected checked publication outcome"),
            }
            assert!(identity.upgrade().is_none());
        }

        fn assert_send_sync<T: Send + Sync>(_: &T) {}
        let budget = CompilerControl::new(CompilerProfile::default());
        let ready = prepared_fixture(&budget, 1)
            .unwrap()
            .prepare_publish(&budget, Ok(()))
            .unwrap();
        assert_send_sync(&ready);
        let checked = ready.publish();
        assert_send_sync(&checked);
        let checked = checked.prepare_temporary(&budget).unwrap();
        assert_send_sync(&checked);
        checked.finish(Ok::<(), CompilerError>(())).unwrap();
    }

    fn prepared_with_execution(
        budget: &dyn Budget,
        module: &crate::project::ModuleData,
    ) -> PreparedChecked {
        prepared_fixture(budget, 1)
            .unwrap()
            .bind_execution_modules(budget, std::slice::from_ref(module), None)
            .unwrap()
    }

    fn published_with_execution(
        budget: &dyn Budget,
        module: &crate::project::ModuleData,
    ) -> Checked {
        prepared_with_execution(budget, module)
            .prepare_publish(budget, Ok(()))
            .unwrap()
            .publish()
    }

    const WORLD_PREPARATION_WORK: u64 = 5_189 + 98;
    const WORLD_PREPARATION_STORAGE: u64 = 1_072;
    const MODULE_TABLES_FORMULA: (u64, u64, u64) = (1 + 28, 1 + 28, 0);
    const CONST_TYS_FORMULA: (u64, u64, u64) = (2, 2, 0);
    const EFFECTS_FORMULA: (u64, u64, u64) = (3, 3, 0);
    const ENTRY_FORMULA: (u64, u64, u64) = (1, 1, 0);
    const MAIN_FORMULA: (u64, u64, u64) = (1, 1, 0);
    const CONST_GRAPH_FORMULA: (u64, u64, u64) = (3, 3, 0);
    const EXECUTION_MODULES_FORMULA: (u64, u64, u64) = (10, 10, 0);
    const REPLACEMENT_PLAN_FORMULA: (u64, u64, u64) = (3, 3, 0);
    const COPY_PLAN_FORMULA: (u64, u64, u64) = (6, 6, 0);
    const EXECUTION_IDENTITY_FORMULA: (u64, u64, u64) = (1, 1, 0);
    const OUTER_RECORD_WORK: u64 = 1;
    const FIELD_RETIREMENT_WORK: u64 = MODULE_TABLES_FORMULA.0
        + CONST_TYS_FORMULA.0
        + EFFECTS_FORMULA.0
        + ENTRY_FORMULA.0
        + MAIN_FORMULA.0
        + CONST_GRAPH_FORMULA.0
        + EXECUTION_MODULES_FORMULA.0
        + REPLACEMENT_PLAN_FORMULA.0
        + COPY_PLAN_FORMULA.0
        + EXECUTION_IDENTITY_FORMULA.0;
    const FIELD_FORMULA_WORK: u64 = MODULE_TABLES_FORMULA.1
        + CONST_TYS_FORMULA.1
        + EFFECTS_FORMULA.1
        + ENTRY_FORMULA.1
        + MAIN_FORMULA.1
        + CONST_GRAPH_FORMULA.1
        + EXECUTION_MODULES_FORMULA.1
        + REPLACEMENT_PLAN_FORMULA.1
        + COPY_PLAN_FORMULA.1
        + EXECUTION_IDENTITY_FORMULA.1;
    const FIELD_FORMULA_STORAGE: u64 = MODULE_TABLES_FORMULA.2
        + CONST_TYS_FORMULA.2
        + EFFECTS_FORMULA.2
        + ENTRY_FORMULA.2
        + MAIN_FORMULA.2
        + CONST_GRAPH_FORMULA.2
        + EXECUTION_MODULES_FORMULA.2
        + REPLACEMENT_PLAN_FORMULA.2
        + COPY_PLAN_FORMULA.2
        + EXECUTION_IDENTITY_FORMULA.2;
    const CHECKED_RETIREMENT_FIXTURE_WORK: u64 = 2
        + WORLD_PREPARATION_WORK
        + OUTER_RECORD_WORK
        + FIELD_FORMULA_WORK
        + OUTER_RECORD_WORK
        + FIELD_RETIREMENT_WORK;
    const CHECKED_RETIREMENT_FIXTURE_STORAGE: u64 =
        WORLD_PREPARATION_STORAGE + FIELD_FORMULA_STORAGE;

    fn assert_retirement_formula(value: &dyn Retirement, expected: (u64, u64, u64)) {
        let budget = CompilerControl::new(CompilerProfile::default());
        assert_eq!(value.retirement_work_in(&budget), Ok(expected.0));
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work: expected.1,
                storage: expected.2,
                ..CompilerUsage::default()
            }
        );
    }

    #[test]
    fn temporary_checked_retirement_matches_every_owned_field() {
        let module =
            crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap();
        let construction = CompilerControl::new(CompilerProfile::default());
        let checked = published_with_execution(&construction, &module);
        let world = CompilerControl::new(CompilerProfile::default());
        checked.world.prepare_drop(&Controlled(&world)).unwrap();
        assert_eq!(
            world.usage(),
            CompilerUsage {
                work: WORLD_PREPARATION_WORK,
                storage: WORLD_PREPARATION_STORAGE,
                ..CompilerUsage::default()
            }
        );
        assert_retirement_formula(&checked.module_tables, MODULE_TABLES_FORMULA);
        assert_retirement_formula(&checked.const_tys, CONST_TYS_FORMULA);
        assert_retirement_formula(&checked.effects, EFFECTS_FORMULA);
        assert_retirement_formula(&checked.entry, ENTRY_FORMULA);
        assert_retirement_formula(&checked.main, MAIN_FORMULA);
        assert_retirement_formula(&checked.const_graph, CONST_GRAPH_FORMULA);
        assert_retirement_formula(&checked.execution_modules, EXECUTION_MODULES_FORMULA);
        assert_retirement_formula(&checked.replacement_plan, REPLACEMENT_PLAN_FORMULA);
        assert_retirement_formula(&checked.copy_plan, COPY_PLAN_FORMULA);
        assert_retirement_formula(&checked.execution_identity, EXECUTION_IDENTITY_FORMULA);
        assert_eq!(FIELD_RETIREMENT_WORK, 59);
        assert_eq!(FIELD_FORMULA_WORK, 59);
        assert_eq!(CHECKED_RETIREMENT_FIXTURE_WORK, 5_287 + 2 + 118 + 2);
        assert_eq!(CHECKED_RETIREMENT_FIXTURE_STORAGE, 1_072);

        let cleanup = CompilerControl::new(CompilerProfile::default());
        drop(checked.prepare_temporary(&cleanup).unwrap());
    }

    #[test]
    fn temporary_checked_retirement_is_exact_and_one_under() {
        let module =
            crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap();

        let construction = CompilerControl::new(CompilerProfile::default());
        let checked = published_with_execution(&construction, &module);
        let identity = Arc::downgrade(checked.execution_identity());
        let measured = CompilerControl::new(CompilerProfile::default());
        let checked = checked.prepare_temporary(&measured).unwrap();
        assert_eq!(
            measured.usage(),
            CompilerUsage {
                work: CHECKED_RETIREMENT_FIXTURE_WORK,
                storage: CHECKED_RETIREMENT_FIXTURE_STORAGE,
                ..CompilerUsage::default()
            }
        );
        assert!(identity.upgrade().is_some());
        drop(checked);
        assert!(identity.upgrade().is_none());

        let construction = CompilerControl::new(CompilerProfile::default());
        let checked = published_with_execution(&construction, &module);
        let exact = CompilerRequest::new(
            CompilerLimits {
                work: CHECKED_RETIREMENT_FIXTURE_WORK,
                storage: CHECKED_RETIREMENT_FIXTURE_STORAGE,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        checked.retire_with_request(&exact).unwrap();
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: CHECKED_RETIREMENT_FIXTURE_WORK,
                storage: CHECKED_RETIREMENT_FIXTURE_STORAGE,
                ..CompilerUsage::default()
            }
        );

        for (work, storage) in [
            (
                CHECKED_RETIREMENT_FIXTURE_WORK - 1,
                CHECKED_RETIREMENT_FIXTURE_STORAGE,
            ),
            (
                CHECKED_RETIREMENT_FIXTURE_WORK,
                CHECKED_RETIREMENT_FIXTURE_STORAGE - 1,
            ),
        ] {
            let construction = CompilerControl::new(CompilerProfile::default());
            let checked = published_with_execution(&construction, &module);
            let identity = Arc::downgrade(checked.execution_identity());
            let one_under = CompilerRequest::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            assert!(matches!(
                checked.retire_with_request(&one_under),
                Err(CompilerError::BudgetExceeded { .. })
            ));
            assert!(identity.upgrade().is_none());
        }
    }

    #[test]
    fn temporary_checked_retirement_owns_every_poll_exit() {
        let module =
            crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap();
        let construction = CompilerControl::new(CompilerProfile::default());
        let checked = published_with_execution(&construction, &module);
        let passing = StopAtPollBudget::passing();
        let checked = checked.prepare_temporary(&passing).unwrap();
        let polls = passing.polls.get();
        assert!(polls > 1);
        drop(checked);

        for stop_at in 1..=polls {
            for stop in [PollStop::Error, PollStop::Cancel, PollStop::Panic] {
                let construction = CompilerControl::new(CompilerProfile::default());
                let checked = published_with_execution(&construction, &module);
                let identity = Arc::downgrade(checked.execution_identity());
                let budget = StopAtPollBudget::new(stop_at, stop);
                let result = catch_unwind(AssertUnwindSafe(|| checked.prepare_temporary(&budget)));
                match (stop, result) {
                    (PollStop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (PollStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (PollStop::Panic, Err(_)) => {}
                    _ => panic!("unexpected temporary Checked retirement outcome"),
                }
                assert!(identity.upgrade().is_none());
            }
        }
    }

    #[test]
    fn prepared_temporary_checked_drops_without_more_control_work() {
        let module =
            crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap();

        let construction = CompilerControl::new(CompilerProfile::default());
        let checked = published_with_execution(&construction, &module);
        let identity = Arc::downgrade(checked.execution_identity());
        let budget = CompilerControl::new(CompilerProfile::default());
        let checked = checked.prepare_temporary(&budget).unwrap();
        let usage = budget.usage();
        assert!(budget.cancel_handle().cancel());
        assert_eq!(
            checked.finish::<(), _>(Err(CompilerError::AllocationFailed)),
            Err(CompilerError::AllocationFailed)
        );
        assert_eq!(budget.usage(), usage);
        assert!(identity.upgrade().is_none());

        let construction = CompilerControl::new(CompilerProfile::default());
        let checked = published_with_execution(&construction, &module);
        let identity = Arc::downgrade(checked.execution_identity());
        let budget = CompilerControl::new(CompilerProfile::default());
        let checked = checked.prepare_temporary(&budget).unwrap();
        let usage = budget.usage();
        assert!(
            catch_unwind(AssertUnwindSafe(move || {
                let _checked = checked;
                panic!("injected post-publication consumer panic");
            }))
            .is_err()
        );
        assert_eq!(budget.usage(), usage);
        assert!(identity.upgrade().is_none());
    }

    #[test]
    fn full_partial_rejection_owns_nested_graphs_on_every_exit() {
        let module =
            crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap();

        let ordinary = CompilerControl::new(CompilerProfile::default());
        let prepared = prepared_with_execution(&ordinary, &module);
        assert_eq!(prepared.value.as_ref().module_tables.len(), 1);
        assert_eq!(prepared.value.as_ref().table_storage.len(), 1);
        assert_eq!(prepared.value.as_ref().const_tys.len(), 1);
        assert!(prepared.value.as_ref().effects.fns.is_empty());
        assert!(prepared.value.as_ref().const_graph.order.is_empty());
        assert_eq!(
            prepared
                .value
                .as_ref()
                .execution_modules
                .as_ref()
                .unwrap()
                .len(),
            1
        );
        let identity = Arc::downgrade(&prepared.value.as_ref().execution_identity);
        assert!(matches!(
            prepared.reject::<()>(&ordinary, CompilerError::AllocationFailed),
            Err(CompilerError::AllocationFailed)
        ));
        assert!(identity.upgrade().is_none());

        let cancelled = CompilerControl::new(CompilerProfile::default());
        let prepared = prepared_with_execution(&cancelled, &module);
        let identity = Arc::downgrade(&prepared.value.as_ref().execution_identity);
        assert!(cancelled.cancel_handle().cancel());
        assert!(matches!(
            prepared.reject::<()>(&cancelled, CompilerError::AllocationFailed),
            Err(CompilerError::Cancelled)
        ));
        assert!(identity.upgrade().is_none());

        let construction = CompilerControl::new(CompilerProfile::default());
        let prepared = prepared_with_execution(&construction, &module);
        let identity = Arc::downgrade(&prepared.value.as_ref().execution_identity);
        let panicking = StopAtPollBudget::new(1, PollStop::Panic);
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                let _: Result<(), CompilerError> =
                    prepared.reject(&panicking, CompilerError::AllocationFailed);
            }))
            .is_err()
        );
        assert!(identity.upgrade().is_none());
    }

    #[test]
    fn module_table_owner_matches_the_retirement_formula() {
        let budget = CompilerControl::new(CompilerProfile::default());
        let empty = ModuleTables::default();
        let empty_work = empty.retirement_work_in(&budget).unwrap();
        assert_eq!(MODULE_TABLE_RETIREMENT_WORK, empty_work);

        let table = module_table(&budget).unwrap();
        assert!(table.as_ref().diagnostics.is_empty());
        table.retire_in(&budget).unwrap();
    }

    #[test]
    fn marked_name_provenance_participates_in_table_equality_and_retirement() {
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut first = ModuleTables::default();
        let mut second = ModuleTables::default();
        let name = crate::ast::ExprId(3);
        let mark = super::super::MarkedName {
            declaration: crate::span::Span::new(4, 10),
            boundary: crate::span::Span::new(1, 30),
        };
        first.marked_names.insert(name, mark);
        assert_ne!(first, second);
        assert_eq!(
            first.retirement_work_in(&budget).unwrap(),
            MODULE_TABLE_RETIREMENT_WORK + 3
        );
        second.marked_names.insert(name, mark);
        assert_eq!(first, second);
        second.marked_names.get_mut(&name).unwrap().boundary.end += 1;
        assert_ne!(first, second);
    }

    #[test]
    fn execution_module_owner_matches_its_retirement_formula() {
        let module =
            crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap();
        let budget = CompilerControl::new(CompilerProfile::default());
        let module = execution_module(&budget, &module).unwrap();
        assert_eq!(
            module.as_ref().retirement_work_in(&budget).unwrap(),
            EXECUTION_MODULE_RETIREMENT_WORK
        );
        module.retire_in(&budget).unwrap();
    }

    #[test]
    fn replacement_preserves_the_original_until_publication() {
        let module =
            crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap();
        let budget = CompilerControl::new(CompilerProfile::default());
        let first = execution_modules(&budget, std::slice::from_ref(&module), None).unwrap();
        let mut target = None;
        let mut target_plan = None;
        let mut target_copy = None;
        let first_plan = empty_replacement_plan(&budget);
        let first_copy = empty_copy_plan(&budget);
        replace_execution_modules(
            &budget,
            ExecutionTargets {
                modules: &mut target,
                replacement: &mut target_plan,
                copy: &mut target_copy,
            },
            first,
            first_plan,
            first_copy,
        )
        .unwrap();
        let original = target.as_ref().unwrap().as_ptr();
        let original_plan = std::ptr::from_ref(target_plan.as_ref().unwrap());

        let cancelled = CompilerControl::new(CompilerProfile::default());
        let replacement =
            execution_modules(&cancelled, std::slice::from_ref(&module), None).unwrap();
        let replacement_plan = empty_replacement_plan(&cancelled);
        let replacement_copy = empty_copy_plan(&cancelled);
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            replace_execution_modules(
                &cancelled,
                ExecutionTargets {
                    modules: &mut target,
                    replacement: &mut target_plan,
                    copy: &mut target_copy,
                },
                replacement,
                replacement_plan,
                replacement_copy,
            ),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(target.as_ref().unwrap().as_ptr(), original);
        assert_eq!(
            std::ptr::from_ref(target_plan.as_ref().unwrap()),
            original_plan
        );
    }

    fn empty_replacement_plan(budget: &dyn Budget) -> Transferred<super::super::replacement::Plan> {
        super::super::replacement::build(budget, &super::super::world::World::new(), &[], None, &[])
            .unwrap()
    }

    fn empty_copy_plan(budget: &dyn Budget) -> Transferred<super::super::copy_variants::Plan> {
        super::super::copy_variants::build(
            budget,
            &super::super::world::World::new(),
            &[],
            None,
            &[],
        )
        .unwrap()
    }

    #[test]
    fn paired_replacement_keeps_option_shells_and_retires_old_payloads() {
        let measured = CompilerControl::new(CompilerProfile::default());
        let (copy_build, copy_retirement) = {
            let plan = empty_copy_plan(&measured);
            let built = measured.usage().work;
            let counted = CompilerControl::new(CompilerProfile::default());
            let billed = plan.as_ref().retirement_work_in(&counted).unwrap();
            plan.retire_in(&measured).unwrap();
            (built, counted.usage().work + billed)
        };
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut target = None;
        let mut target_plan = None;
        let mut target_copy = None;

        let first = TransferredVec::<ExecutionModule>::new(&budget)
            .unwrap()
            .finish();
        let first_plan = empty_replacement_plan(&budget);
        let first_copy = empty_copy_plan(&budget);
        replace_execution_modules(
            &budget,
            ExecutionTargets {
                modules: &mut target,
                replacement: &mut target_plan,
                copy: &mut target_copy,
            },
            first,
            first_plan,
            first_copy,
        )
        .unwrap();
        assert_eq!(budget.usage().work, 5 + copy_build);

        let second = TransferredVec::<ExecutionModule>::new(&budget)
            .unwrap()
            .finish();
        let second_plan = empty_replacement_plan(&budget);
        let second_copy = empty_copy_plan(&budget);
        replace_execution_modules(
            &budget,
            ExecutionTargets {
                modules: &mut target,
                replacement: &mut target_plan,
                copy: &mut target_copy,
            },
            second,
            second_plan,
            second_copy,
        )
        .unwrap();
        assert_eq!(budget.usage().work, 16 + 2 * copy_build + copy_retirement);
    }

    #[test]
    fn const_type_shells_and_elements_are_transferred() {
        let budget = CompilerControl::new(CompilerProfile::default());
        let types = const_types(&budget, 3).unwrap();
        assert_eq!(types.as_ref(), &[Ty::Error, Ty::Error, Ty::Error]);
        types.retire_in(&budget).unwrap();
    }
}
