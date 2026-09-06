use crate::RootDatabase;
use crate::compiler_control::{
    CompilerError, CompilerProfile, CompilerRequest, LOGICAL_NODE_BYTES,
};
use crate::db::{AnalysisPurpose, AnalysisRole, Db, ModuleFile, SourceFile};

use super::{ModuleData, PRELUDE, check_modules_inner, file_key};

pub(super) fn role(path: &str) -> AnalysisRole {
    AnalysisRole {
        root: file_key(path).into(),
        purpose: AnalysisPurpose::Check,
    }
}

pub fn analyze_source(name: &str, path: &str, source: String) -> Result<ModuleData, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let value =
        analyze_source_with_request(&request, &RootDatabase::default(), name, path, source)?;
    request.try_publish()?;
    Ok(value)
}

pub fn analyze_source_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    name: &str,
    path: &str,
    source: String,
) -> Result<ModuleData, CompilerError> {
    request.poll()?;
    analyze(request, db, &role(path), name, path, source, false)
}

pub(crate) fn reanalyze_source(
    request: &CompilerRequest,
    db: &RootDatabase,
    role: &AnalysisRole,
    module: &ModuleData,
    name: &str,
    path: &str,
    source: String,
) -> Result<ModuleData, CompilerError> {
    if module.is_prelude() {
        prelude(request, db, role)
    } else {
        analyze(request, db, role, name, path, source, false)
    }
}

pub(crate) fn input(
    request: &CompilerRequest,
    db: &dyn Db,
    name: &str,
    path: &str,
    source: String,
    is_prelude: bool,
) -> Result<ModuleFile, CompilerError> {
    crate::db::operation::require_detached(request)?;
    if is_prelude {
        return prelude_input(request, db);
    }
    request.admit_module(path, &source, name, false)?;
    let control = request.control();
    let path = control.copy_text(path)?;
    let name = control.copy_text(name)?;
    control.charge_work(2)?;
    control.charge_storage(2 * LOGICAL_NODE_BYTES)?;
    control.poll()?;
    let file = SourceFile::new(db, path, source);
    let module = ModuleFile::new(db, file, name);
    control.poll()?;
    Ok(module)
}

pub(super) fn analyze(
    request: &CompilerRequest,
    db: &dyn Db,
    role: &AnalysisRole,
    name: &str,
    path: &str,
    source: String,
    is_prelude: bool,
) -> Result<ModuleData, CompilerError> {
    let input = input(request, db, name, path, source, is_prelude)?;
    analyze_input(request, db, role, input)
}

fn analyze_input(
    request: &CompilerRequest,
    db: &dyn Db,
    role: &AnalysisRole,
    input: ModuleFile,
) -> Result<ModuleData, CompilerError> {
    let value = request.analyze_in(db, input, role)?;
    value.copy_with_meter(request.control())
}

pub(crate) fn prelude(
    request: &CompilerRequest,
    db: &dyn Db,
    role: &AnalysisRole,
) -> Result<ModuleData, CompilerError> {
    let input = prelude_input(request, db)?;
    analyze_input(request, db, role, input)
}

pub(crate) fn prelude_input(
    request: &CompilerRequest,
    db: &dyn Db,
) -> Result<ModuleFile, CompilerError> {
    db.implicit_prelude().get(request, db)
}

pub fn with_prelude(modules: Vec<ModuleData>) -> Result<Vec<ModuleData>, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let value = with_prelude_with_request(&request, &RootDatabase::default(), modules)?;
    request.try_publish()?;
    Ok(value)
}

pub fn with_prelude_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    mut modules: Vec<ModuleData>,
) -> Result<Vec<ModuleData>, CompilerError> {
    request.poll()?;
    let role = role(modules.first().map_or(PRELUDE, |module| &module.path));
    super::append_prelude_with_analyzer(
        request,
        &mut modules,
        &mut |name, path, source, prelude| analyze(request, db, &role, name, path, source, prelude),
    )?;
    Ok(modules)
}

pub fn check_modules(
    modules: &[ModuleData],
    entry: usize,
) -> Result<crate::check::Checked, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let value = check_modules_with_request(&request, &RootDatabase::default(), modules, entry)?;
    request.try_publish()?;
    Ok(value)
}

pub fn check_modules_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    modules: &[ModuleData],
    entry: usize,
) -> Result<crate::check::Checked, CompilerError> {
    request.poll()?;
    let role = role(modules.get(entry).map_or(PRELUDE, |module| &module.path));
    check_modules_in(request, db, &role, modules, entry)
}

pub(crate) fn check_modules_in(
    request: &CompilerRequest,
    db: &RootDatabase,
    role: &AnalysisRole,
    modules: &[ModuleData],
    entry: usize,
) -> Result<crate::check::Checked, CompilerError> {
    for module in modules {
        module.validate_analysis(request.control())?;
    }
    for module in modules {
        request.control().charge_work(1)?;
        request.admit_source(&module.path, &module.source)?;
        let input = input(
            request,
            db,
            &module.name,
            &module.path,
            request.control().copy_text(&module.source)?,
            module.is_prelude(),
        )?;
        request.analyze_in(db, input, role)?;
    }
    let fallback = if modules.iter().any(ModuleData::is_prelude) {
        None
    } else {
        Some(prelude(request, db, role)?)
    };
    request.admit_modules(modules, entry, fallback.as_ref())?;
    request.control().poll()?;
    let checked = check_modules_inner(request.control(), modules, entry, fallback.as_ref())
        .map_err(|error| request.control().stop_error(error))?;
    request.control().poll()?;
    Ok(checked)
}
