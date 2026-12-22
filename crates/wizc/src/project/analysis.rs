use std::path::Path;

use crate::RootDatabase;
use crate::check;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{text_eq, u64_len};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerRequest, CompilerUsage};
use crate::db::{AnalysisPurpose, AnalysisRole, Db, ModuleFile};
use crate::level::Level;

use super::identity::is_virtual_uri_in;
use super::paths::{os_str_text_in, path_file_stem_in};
use super::{
    ModuleData, ModuleOrigin, PRELUDE, file_key_arc_with_request, path_text_with_request,
    publish_default,
};

#[derive(Clone, Copy)]
pub(crate) struct PreviousCheck<'previous> {
    pub(crate) archive: Option<&'previous check::InferenceArchive>,
    pub(crate) world: Option<(&'previous check::Checked, &'previous [ModuleData])>,
}

pub(crate) fn check_path_role_with_request(
    request: &CompilerRequest,
    path: &Path,
) -> Result<AnalysisRole, CompilerError> {
    let path = path_text_with_request(request, path)?;
    check_role_with_request(request, &path)
}

pub fn analyze_source(name: &str, path: &str, source: String) -> Result<ModuleData, CompilerError> {
    publish_default(|request| {
        analyze_source_with_request(
            request,
            &RootDatabase::default(),
            name,
            path,
            source,
            Level::CURRENT,
        )
    })
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the buffer assembler callback takes the source its caller copied"
)]
pub fn analyze_source_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    name: &str,
    path: &str,
    source: String,
    level: Level,
) -> Result<ModuleData, CompilerError> {
    request.poll()?;
    let role = check_role_with_request(request, path)?;
    db.with_database(|db| {
        analyze(
            request,
            db,
            &role,
            name,
            path,
            &source,
            ModuleOrigin::Program(level),
        )
    })
}

pub fn with_prelude(modules: Vec<ModuleData>) -> Result<Vec<ModuleData>, CompilerError> {
    publish_default(|request| with_prelude_with_request(request, &RootDatabase::default(), modules))
}

pub fn with_prelude_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    mut modules: Vec<ModuleData>,
) -> Result<Vec<ModuleData>, CompilerError> {
    request.poll()?;
    let role = check_role_with_request(
        request,
        modules.first().map_or(PRELUDE, |module| &module.path),
    )?;
    db.with_database(|db| {
        super::append_prelude_with_analyzer(
            request,
            &mut modules,
            &mut |name, path, source, origin| {
                analyze(request, db, &role, name, path, source, origin)
            },
        )
    })?;
    Ok(modules)
}

pub(super) fn analyze(
    request: &CompilerRequest,
    db: &dyn Db,
    role: &AnalysisRole,
    name: &str,
    path: &str,
    source: &str,
    origin: ModuleOrigin,
) -> Result<ModuleData, CompilerError> {
    let input = module_input(request, db, name, path, source, origin)?;
    analyze_input(request, db, role, input)
}

pub(crate) fn prelude_with_request(
    request: &CompilerRequest,
    db: &dyn Db,
    role: &AnalysisRole,
) -> Result<ModuleData, CompilerError> {
    let input = ModuleFile::prelude(request, db)?;
    analyze_input(request, db, role, input)
}

pub(crate) fn module_input(
    request: &CompilerRequest,
    db: &dyn Db,
    name: &str,
    path: &str,
    source: &str,
    origin: ModuleOrigin,
) -> Result<ModuleFile, CompilerError> {
    crate::db::operation::require_detached(request)?;
    let ModuleOrigin::Program(level) = origin else {
        let Some(source) = crate::standard::named(request.control(), name)? else {
            return Err(request.control().stop_error(CompilerError::Invalidated));
        };
        return ModuleFile::standard(request, db, source, path);
    };
    ModuleFile::new(request, db, path, source, name, level)
}

pub fn check_modules(
    modules: &[ModuleData],
    entry: usize,
) -> Result<crate::check::Checked, CompilerError> {
    publish_default(|request| {
        check_modules_with_request(request, &RootDatabase::default(), modules, entry)
    })
}

pub fn check_modules_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    modules: &[ModuleData],
    entry: usize,
) -> Result<crate::check::Checked, CompilerError> {
    request.poll()?;
    let role = check_role_with_request(
        request,
        modules.get(entry).map_or(PRELUDE, |module| &module.path),
    )?;
    check_in_use(request, db, &role, modules, entry, false)
}

/// Checks a REPL session's modules, its own first.
pub(crate) fn check_session_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    modules: &[ModuleData],
) -> Result<crate::check::Checked, CompilerError> {
    request.poll()?;
    let role = check_role_with_request(
        request,
        modules.first().map_or(PRELUDE, |module| &module.path),
    )?;
    check_in_use(request, db, &role, modules, 0, true)
}

pub(crate) fn check_role_with_request(
    request: &CompilerRequest,
    path: &str,
) -> Result<AnalysisRole, CompilerError> {
    Ok(AnalysisRole {
        root: file_key_arc_with_request(request, path)?,
        purpose: AnalysisPurpose::Check,
    })
}

pub(super) fn check_loaded(
    budget: &dyn Budget,
    modules: &[ModuleData],
    entry: usize,
    fallback_prelude: Option<&ModuleData>,
    session: bool,
) -> Result<check::PreparedChecked, CompilerError> {
    check_loaded_with(budget, modules, entry, fallback_prelude, session, None)
}

pub(crate) fn check_loaded_recording(
    budget: &dyn Budget,
    modules: &[ModuleData],
    entry: usize,
    fallback_prelude: Option<&ModuleData>,
    previous: PreviousCheck<'_>,
    counters: &check::InferenceCounters,
    output: &mut Option<check::InferenceArchive>,
) -> Result<check::PreparedChecked, CompilerError> {
    let fallback = if prelude_position(budget, modules)?.is_none() {
        fallback_prelude
    } else {
        None
    };
    check::with_inference_sources(budget, modules, fallback, |sources| {
        let mut inference = check::InferenceRequest {
            sources,
            previous: previous.archive,
            previous_world: previous
                .world
                .map(|(checked, previous_modules)| check::WorldReuse {
                    checked,
                    previous_modules,
                    modules,
                    fallback,
                }),
            counters,
            output: None,
        };
        let result = check_loaded_with(
            budget,
            modules,
            entry,
            fallback_prelude,
            false,
            Some(&mut inference),
        );
        *output = inference.output;
        result
    })
}

fn analyze_input(
    request: &CompilerRequest,
    db: &dyn Db,
    role: &AnalysisRole,
    input: ModuleFile,
) -> Result<ModuleData, CompilerError> {
    let value = request.analyze_for_role(db, input, role)?;
    value.copy_in(request.control())
}

fn check_in_use(
    request: &CompilerRequest,
    db: &RootDatabase,
    role: &AnalysisRole,
    modules: &[ModuleData],
    entry: usize,
    session: bool,
) -> Result<crate::check::Checked, CompilerError> {
    db.with_database(|db| check_admitted(request, db, role, modules, entry, session))
}

fn loaded_packages(
    budget: &dyn Budget,
    modules: &[ModuleData],
) -> Result<Option<std::sync::Arc<crate::package::Packages>>, CompilerError> {
    let mut scopes = Vec::new();
    for module in modules {
        budget.work(1)?;
        scopes.extend(module.package.iter().cloned());
    }
    Ok((!scopes.is_empty()).then(|| std::sync::Arc::new(crate::package::Packages::of(scopes))))
}

fn module_references<'modules>(
    budget: &dyn Budget,
    modules: &'modules [ModuleData],
) -> Result<check::ModuleReferences<'modules>, CompilerError> {
    let mut refs = check::ModuleReferences::new(budget)?;
    for module in modules {
        refs.push(budget, &module.name, module.ast())?;
    }
    Ok(refs)
}

fn standard_modules<'packages>(
    budget: &dyn Budget,
    modules: &[ModuleData],
    prelude: usize,
    packages: Option<&'packages std::sync::Arc<crate::package::Packages>>,
) -> Result<check::StandardModules<'packages>, CompilerError> {
    let mut positions = [None; crate::standard::MODULE_COUNT];
    for (at, source) in positions.iter_mut().zip(crate::standard::MODULES) {
        *at = standard_position(budget, modules, source.name)?;
    }
    Ok(check::StandardModules {
        prelude,
        modules: positions,
        packages,
        session: false,
    })
}

/// Resolve imports in a loaded project without requiring its definitions or bodies to type-check.
pub fn imports_resolve(modules: &[ModuleData]) -> Result<bool, CompilerError> {
    publish_default(|request| {
        let budget = request.control();
        let refs = module_references(budget, modules)?;
        let prelude = prelude_position(budget, modules)?.ok_or(CompilerError::Invalidated)?;
        let packages = loaded_packages(budget, modules)?;
        let standard = standard_modules(budget, modules, prelude, packages.as_ref())?;
        let result = check::imports_resolve(budget, refs.as_slice(), standard);
        refs.finish(budget, result)
    })
}

fn check_loaded_with(
    budget: &dyn Budget,
    modules: &[ModuleData],
    entry: usize,
    fallback_prelude: Option<&ModuleData>,
    session: bool,
    inference: Option<&mut check::InferenceRequest<'_>>,
) -> Result<check::PreparedChecked, CompilerError> {
    let mut refs = module_references(budget, modules)?;
    let (prelude, bound_fallback) = if let Some(prelude) = prelude_position(budget, modules)? {
        (prelude, None)
    } else {
        let Some(prelude) = fallback_prelude else {
            return Err(budget.stop_error(CompilerError::Invalidated));
        };
        budget.work(1)?;
        if !prelude.is_prelude() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let prelude_index = refs.as_slice().len();
        refs.push(budget, PRELUDE, prelude.ast())?;
        (prelude_index, Some(prelude))
    };
    let packages = loaded_packages(budget, modules)?;
    let standard = check::StandardModules {
        session,
        ..standard_modules(budget, modules, prelude, packages.as_ref())?
    };
    let result = match inference {
        Some(inference) => check::check_loaded_program_recording(
            budget,
            refs.as_slice(),
            entry,
            standard,
            inference,
        ),
        None => check::check_loaded_program(budget, refs.as_slice(), entry, standard),
    };
    let checked = refs.finish_checked(budget, result)?;
    let checked = checked.with_filename_diagnostics(budget, |diagnostics| {
        for (index, module) in modules.iter().enumerate() {
            budget.work(1)?;
            if module.is_standard() {
                continue;
            }
            append_filename_diagnostic(budget, diagnostics, index, &module.path)?;
        }
        Ok(())
    })?;
    checked.bind_execution_modules(budget, modules, bound_fallback)
}

fn prelude_position(
    budget: &dyn Budget,
    modules: &[ModuleData],
) -> Result<Option<usize>, CompilerError> {
    for (index, module) in modules.iter().enumerate() {
        budget.work(1)?;
        if module.is_prelude() {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn check_admitted(
    request: &CompilerRequest,
    db: &dyn Db,
    role: &AnalysisRole,
    modules: &[ModuleData],
    entry: usize,
    session: bool,
) -> Result<crate::check::Checked, CompilerError> {
    for module in modules {
        module.validate_analysis(request.control())?;
    }
    request.control().restart_diagnostics();
    for module in modules {
        request.control().charge_work(1)?;
        request.admit_source(&module.path, &module.source)?;
        let input = module_input(
            request,
            db,
            module.input_name(),
            &module.path,
            &request.control().copy_text(&module.source)?,
            module.origin(),
        )?;
        request.analyze_for_role(db, input, role)?;
    }
    let fallback = if prelude_position(request.control(), modules)?.is_some() {
        None
    } else {
        Some(prelude_with_request(request, db, role)?)
    };
    request.admit_modules(modules, entry, fallback.as_ref())?;
    request.control().poll()?;
    let checked = check_loaded(
        request.control(),
        modules,
        entry,
        fallback.as_ref(),
        session,
    )
    .map_err(|error| request.control().stop_error(error))?;
    let checked = checked
        .prepare_publish(request.control(), request.control().poll())
        .map(check::ReadyChecked::publish)?;
    charge_shown_diagnostics(request.control(), modules, &checked)?;
    Ok(checked)
}

/// A checked program's count becomes exactly what its answer shows, whatever its phases charged as they
/// ran or a reuse skipped; a speculation keeps none.
pub(crate) fn charge_shown_diagnostics(
    control: &CompilerControl,
    modules: &[ModuleData],
    checked: &check::Checked,
) -> Result<(), CompilerError> {
    if control.speculating() {
        return Ok(());
    }
    let tables = checked.module_tables();
    if modules.len() > tables.len() {
        return Err(control.stop_error(CompilerError::Invalidated));
    }
    let mut shown = 0usize;
    for (module, table) in modules.iter().zip(tables) {
        control.charge_work(1)?;
        let held = module.visit_shown_diagnostics_in(control, &table.diagnostics, |_| Ok(()))?;
        shown = shown
            .checked_add(held)
            .ok_or_else(|| control.overflow_error())?;
    }
    control.restart_diagnostics();
    control.charge(CompilerUsage {
        diagnostics: u64_len(control, shown)?,
        ..CompilerUsage::default()
    })
}

fn standard_position(
    budget: &dyn Budget,
    modules: &[ModuleData],
    name: &str,
) -> Result<Option<usize>, CompilerError> {
    for (index, module) in modules.iter().enumerate() {
        budget.work(1)?;
        if module.is_standard() && text_eq(budget, &module.name, name)? {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn append_filename_diagnostic(
    budget: &dyn Budget,
    diagnostics: &mut check::FilenameDiagnostics,
    module: usize,
    path: &str,
) -> Result<(), CompilerError> {
    if is_virtual_uri_in(budget, path)? {
        return Ok(());
    }
    let path = Path::new(path);
    let Some(stem) = path_file_stem_in(budget, path)? else {
        return Ok(());
    };
    let Some(stem) = os_str_text_in(budget, stem)? else {
        return Ok(());
    };
    if crate::naming::is_canonical_in(budget, stem, crate::naming::NameClass::Snake)? {
        return Ok(());
    }
    let canonical = crate::naming::canonicalize_in(budget, stem, crate::naming::NameClass::Snake)?;
    diagnostics.push_noncanonical(budget, module, stem, canonical)
}
