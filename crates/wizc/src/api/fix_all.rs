use std::path::{Path, PathBuf};

use crate::RootDatabase;
use crate::admission::{
    MeteredVec, charge_owned_text_retirement_walk, charge_scalar_collection_retirement_walk,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::Diagnostic;
use crate::project::{self, ModuleData};

use super::fix::MachineFixSource;
use super::{RenameError, Session, WorkspaceChange};

const FIX_ROUNDS: usize = 8;

/// One module that `fix` rewrites, or moves to a new path.
#[derive(Debug)]
pub struct FixedModule {
    pub old_path: PathBuf,
    pub new_path: PathBuf,
    pub shown: String,
    pub original: String,
    pub source: String,
}

/// Fixes the compiler offers in a file another package owns, which `fix` never writes.
#[derive(Debug)]
pub struct WithheldFix {
    pub package: String,
    pub path: String,
    pub source: String,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug)]
pub struct Fixes {
    pub changed: Vec<FixedModule>,
    pub withheld: Vec<WithheldFix>,
}

#[derive(Debug)]
pub enum FixError {
    Refused { code: &'static str, message: String },
    Compiler(CompilerError),
}

impl From<CompilerError> for FixError {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl FixError {
    fn refused(
        request: &CompilerRequest,
        code: &'static str,
        arguments: std::fmt::Arguments<'_>,
    ) -> Result<Self, CompilerError> {
        Ok(Self::Refused {
            code,
            message: request.format_temporary_text(arguments)?,
        })
    }
}

impl Session {
    /// Settles machine-applicable fixes, canonical names and formatting in the root package until
    /// nothing more changes, and returns every module that differs from what was opened, with the
    /// fixes left in modules other packages own.
    pub fn fix_all_with_request(mut self, request: &CompilerRequest) -> Result<Fixes, FixError> {
        let db = RootDatabase::default();
        let complete_project = self.complete_project;
        let originals = original_modules(request, &self)?;
        settle_machine_fixes(request, &db, &mut self)?;
        let mut session = apply_canonical_names(request, &db, self, complete_project)?;
        settle_machine_fixes(request, &db, &mut session)?;
        let formatted = formatted_modules(request, &db, &session, &originals)?;
        apply_pending_edits(request, &mut session, formatted)?;
        refuse_reintroduced_fixes(request, &session)?;
        let withheld = withheld_fixes(request, &session)?.items;
        Ok(Fixes {
            changed: changed_modules(request, &session, &originals)?.items,
            withheld,
        })
    }
}

// The resolved package graph names a module's owner; the root package's label is empty.
fn root_owned(module: &ModuleData) -> bool {
    !module.is_standard()
        && module
            .package
            .as_ref()
            .is_none_or(|scope| scope.label.is_empty())
}

fn withheld_fixes(
    request: &CompilerRequest,
    session: &Session,
) -> Result<MeteredVec<WithheldFix>, CompilerError> {
    let mut withheld = MeteredVec::new();
    for (index, module) in session.modules.iter().enumerate() {
        request.work(1)?;
        if module.is_standard() || root_owned(module) {
            continue;
        }
        let diagnostics = session.machine_fix_diagnostics_with_request(request, index)?;
        if diagnostics.items.is_empty() {
            continue;
        }
        let package = module
            .package
            .as_ref()
            .map_or("", |scope| scope.label.as_str());
        withheld.push(
            request,
            WithheldFix {
                package: request.copy_prepaid_text(package)?,
                path: request.copy_prepaid_text(&module.path)?,
                source: request.copy_prepaid_text(&module.source)?,
                diagnostics: diagnostics.items,
            },
        )?;
    }
    Ok(withheld)
}

fn original_modules(
    request: &CompilerRequest,
    session: &Session,
) -> Result<MeteredVec<Option<(String, String)>>, CompilerError> {
    let mut originals = MeteredVec::new();
    for module in &session.modules {
        request.work(1)?;
        let original = if module.is_prelude() {
            None
        } else {
            Some((
                request.copy_prepaid_text(&module.path)?,
                request.copy_prepaid_text(&module.source)?,
            ))
        };
        originals.push(request, original)?;
    }
    Ok(originals)
}

fn settle_machine_fixes(
    request: &CompilerRequest,
    db: &RootDatabase,
    session: &mut Session,
) -> Result<(), FixError> {
    for _ in 0..FIX_ROUNDS {
        let pending = pending_machine_fixes(request, db, session)?;
        if pending.items.is_empty() {
            return Ok(());
        }
        apply_pending_edits(request, session, pending)?;
    }
    Err(FixError::refused(
        request,
        "fixes-do-not-settle",
        format_args!(
            "still finding fixes after {FIX_ROUNDS} rounds: two of them may be \
             undoing each other. Nothing was written."
        ),
    )?)
}

fn apply_canonical_names(
    request: &CompilerRequest,
    db: &RootDatabase,
    session: Session,
    complete_project: bool,
) -> Result<Session, FixError> {
    if !complete_project {
        return Ok(session);
    }
    let change = match session.canonical_name_change_with_request(request) {
        Ok(change) => change,
        Err(RenameError::Rejected(failure)) => {
            let (code, message) = failure.into_parts_with_request(request)?;
            return Err(FixError::Refused { code, message });
        }
        Err(RenameError::Compiler(error)) => return Err(error.into()),
    };
    if change.edits.is_empty() && change.renames.is_empty() {
        return Ok(session);
    }
    refuse_foreign_change(request, &session, &change)?;
    let (mut modules, entry) = session.into_modules_with_request(request)?;
    apply_workspace_change(request, db, &mut modules, &change)?;
    Ok(Session::from_modules_with_request(request, modules, entry)?)
}

fn refuse_foreign_change(
    request: &CompilerRequest,
    session: &Session,
    change: &WorkspaceChange,
) -> Result<(), FixError> {
    let files = change
        .edits
        .iter()
        .map(|edits| edits.file.as_str())
        .chain(change.renames.iter().map(|rename| rename.old_file.as_str()));
    for file in files {
        request.work(1)?;
        let Some(index) = module_index_with_request(request, &session.modules, file)? else {
            continue;
        };
        let module = &session.modules[index];
        if !root_owned(module) {
            let package = module
                .package
                .as_ref()
                .map_or("", |scope| scope.label.as_str());
            return Err(FixError::refused(
                request,
                "fix-outside-the-package",
                format_args!(
                    "canonical names would rewrite {}, which package `{package}` owns.                      Nothing was written.",
                    module.path
                ),
            )?);
        }
    }
    Ok(())
}

fn formatted_modules(
    request: &CompilerRequest,
    db: &RootDatabase,
    session: &Session,
    originals: &MeteredVec<Option<(String, String)>>,
) -> Result<MeteredVec<(String, String)>, CompilerError> {
    let mut formatted = MeteredVec::new();
    for (index, module) in session.modules.iter().enumerate() {
        request.work(1)?;
        let Some((old_path, old_source)) = &originals.items[index] else {
            continue;
        };
        if !module_changed(request, module, old_path, old_source)? {
            continue;
        }
        match crate::fmt::format_file_with_request(request, db, &module.path, &module.source) {
            Ok(source) => {
                if request.text_eq(&source, &module.source)? {
                    charge_owned_text_retirement_walk(request, &source)?;
                } else {
                    let path = request.copy_prepaid_text(&module.path)?;
                    formatted.push(request, (path, source))?;
                }
            }
            Err(crate::fmt::FormatError::Diagnostics(diagnostics)) => {
                crate::diagnostics::charge_retirement_walk_with_request(request, &diagnostics)?;
            }
            Err(crate::fmt::FormatError::Compiler(error)) => return Err(error),
        }
    }
    Ok(formatted)
}

fn apply_pending_edits(
    request: &CompilerRequest,
    session: &mut Session,
    pending: MeteredVec<(String, String)>,
) -> Result<(), FixError> {
    charge_scalar_collection_retirement_walk(request, pending.capacity, pending.items.len())?;
    for (path, source) in pending.items {
        let edited = edit_candidate(request, session, &path, &source);
        if request.poll().is_ok() {
            charge_owned_text_retirement_walk(request, &path)?;
            charge_owned_text_retirement_walk(request, &source)?;
        }
        drop((path, source));
        edited?;
    }
    Ok(())
}

fn refuse_reintroduced_fixes(request: &CompilerRequest, session: &Session) -> Result<(), FixError> {
    let mut found = false;
    for (index, module) in session.modules.iter().enumerate() {
        request.work(1)?;
        if !found && root_owned(module) {
            found = session.has_machine_fix_with_request(request, index)?;
        }
    }
    if found {
        return Err(FixError::refused(
            request,
            "fixes-do-not-settle",
            format_args!("formatting reintroduced a machine-applicable fix; nothing was written"),
        )?);
    }
    Ok(())
}

fn changed_modules(
    request: &CompilerRequest,
    session: &Session,
    originals: &MeteredVec<Option<(String, String)>>,
) -> Result<MeteredVec<FixedModule>, CompilerError> {
    let mut changes = MeteredVec::new();
    for (index, module) in session.modules.iter().enumerate() {
        request.work(1)?;
        let Some((old_path, old_source)) = &originals.items[index] else {
            continue;
        };
        if !module_changed(request, module, old_path, old_source)? {
            continue;
        }
        let old_path = project::copy_path_with_request(request, Path::new(old_path))?;
        let new_path = project::copy_path_with_request(request, Path::new(&module.path))?;
        let path = project::module_path_text_with_request(request, &new_path)?;
        let shown = request.copy_prepaid_text(path)?;
        let original = request.copy_prepaid_text(old_source)?;
        let source = request.copy_prepaid_text(&module.source)?;
        changes.push(
            request,
            FixedModule {
                old_path,
                new_path,
                shown,
                original,
                source,
            },
        )?;
    }
    Ok(changes)
}

fn pending_machine_fixes(
    request: &CompilerRequest,
    db: &RootDatabase,
    session: &Session,
) -> Result<MeteredVec<(String, String)>, FixError> {
    let mut pending = MeteredVec::new();
    for (index, module) in session.modules.iter().enumerate() {
        request.work(1)?;
        if !root_owned(module) {
            continue;
        }
        let patched = match session.machine_fix_source_with_request(request, index)? {
            MachineFixSource::None => continue,
            MachineFixSource::Changed(source) => source,
            MachineFixSource::Overlapping => {
                let failure = FixError::refused(
                    request,
                    "overlapping-fixes",
                    format_args!("overlapping fixes in {}", module.path),
                )?;
                charge_pending_fixes_retirement(request, &pending)?;
                return Err(failure);
            }
        };
        let patched = format_machine_fix(request, db, module, patched, &pending)?;
        if request.text_eq(&patched, &module.source)? {
            charge_owned_text_retirement_walk(request, &patched)?;
            continue;
        }
        let path = request.copy_prepaid_text(&module.path)?;
        pending.push(request, (path, patched))?;
    }
    Ok(pending)
}

fn apply_workspace_change(
    request: &CompilerRequest,
    db: &RootDatabase,
    modules: &mut [ModuleData],
    change: &WorkspaceChange,
) -> Result<(), FixError> {
    for file_edits in &change.edits {
        request.work(1)?;
        let Some(index) = module_index_with_request(request, modules, &file_edits.file)? else {
            return Err(FixError::refused(
                request,
                "unknown-file",
                format_args!("rename produced edits for unknown file {}", file_edits.file),
            )?);
        };
        let module = &modules[index];
        let Some(source) =
            crate::diagnostics::apply_with_request(request, &module.source, &file_edits.edits)?
        else {
            return Err(FixError::refused(
                request,
                "overlapping-renames",
                format_args!("rename produced overlapping edits in {}", module.path),
            )?);
        };
        project::admit_module_data_owner(request)?;
        let next =
            project::analyze_source_with_request(request, db, &module.name, &module.path, source)?;
        project::charge_module_data_retirement_walk(request)?;
        modules[index] = next;
    }
    for rename in &change.renames {
        request.work(1)?;
        let Some(index) = module_index_with_request(request, modules, &rename.old_file)? else {
            return Err(FixError::refused(
                request,
                "unknown-file",
                format_args!("rename refers to unknown file {}", rename.old_file),
            )?);
        };
        let module = &modules[index];
        let stem = project::module_stem_text_with_request(request, Path::new(&rename.new_file))?;
        let name = request.copy_prepaid_text(stem.unwrap_or(&module.name))?;
        let source = request.copy_prepaid_text(&module.source)?;
        project::admit_module_data_owner(request)?;
        let next =
            project::analyze_source_with_request(request, db, &name, &rename.new_file, source)?;
        charge_owned_text_retirement_walk(request, &name)?;
        drop(name);
        project::charge_module_data_retirement_walk(request)?;
        modules[index] = next;
    }
    Ok(())
}

fn module_changed(
    request: &CompilerRequest,
    module: &ModuleData,
    old_path: &str,
    old_source: &str,
) -> Result<bool, CompilerError> {
    let same_path = request.text_eq(&module.path, old_path)?;
    let same_source = request.text_eq(&module.source, old_source)?;
    Ok(!same_path || !same_source)
}

fn edit_candidate(
    request: &CompilerRequest,
    session: &mut Session,
    path: &str,
    source: &str,
) -> Result<(), FixError> {
    let prepared = session
        .prepare_edit_with_request(request, path, source)?
        .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
    prepared.commit();
    Ok(())
}

fn charge_pending_fixes_retirement(
    request: &CompilerRequest,
    pending: &MeteredVec<(String, String)>,
) -> Result<(), CompilerError> {
    charge_scalar_collection_retirement_walk(request, pending.capacity, pending.items.len())?;
    for (path, source) in &pending.items {
        charge_owned_text_retirement_walk(request, path)?;
        charge_owned_text_retirement_walk(request, source)?;
    }
    request.poll()
}

// A partly-fixed file may not format until a later round; a patch must not break a file that formatted before.
fn format_machine_fix(
    request: &CompilerRequest,
    db: &RootDatabase,
    module: &ModuleData,
    patched: String,
    pending: &MeteredVec<(String, String)>,
) -> Result<String, FixError> {
    let diagnostics =
        match crate::fmt::format_file_with_request(request, db, &module.path, &patched) {
            Ok(formatted) => {
                charge_owned_text_retirement_walk(request, &patched)?;
                return Ok(formatted);
            }
            Err(crate::fmt::FormatError::Compiler(error)) => return Err(error.into()),
            Err(crate::fmt::FormatError::Diagnostics(diagnostics)) => diagnostics,
        };
    crate::diagnostics::charge_retirement_walk_with_request(request, &diagnostics)?;
    drop(diagnostics);
    match crate::fmt::format_file_with_request(request, db, &module.path, &module.source) {
        Ok(formatted) => {
            let failure = FixError::refused(
                request,
                "fix-broke-the-file",
                format_args!(
                    "a fix applied to {} left source `wzi fmt` refuses, and the file \
                     parsed before it: the fix-it is wrong. Nothing was written.",
                    module.path
                ),
            )?;
            charge_owned_text_retirement_walk(request, &formatted)?;
            drop(formatted);
            charge_owned_text_retirement_walk(request, &patched)?;
            charge_pending_fixes_retirement(request, pending)?;
            Err(failure)
        }
        Err(crate::fmt::FormatError::Compiler(error)) => Err(error.into()),
        Err(crate::fmt::FormatError::Diagnostics(diagnostics)) => {
            crate::diagnostics::charge_retirement_walk_with_request(request, &diagnostics)?;
            Ok(patched)
        }
    }
}

fn module_index_with_request(
    request: &CompilerRequest,
    modules: &[ModuleData],
    file: &str,
) -> Result<Option<usize>, CompilerError> {
    for (index, module) in modules.iter().enumerate() {
        request.work(1)?;
        if !module.is_prelude() && project::same_file_with_request(request, &module.path, file)? {
            return Ok(Some(index));
        }
    }
    request.poll()?;
    Ok(None)
}
