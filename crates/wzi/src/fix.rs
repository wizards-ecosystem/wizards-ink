use std::path::Path;
use std::process::ExitCode;

use wizc::api::{MachineFixSource, Session};
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::project;
use wizc::project::ModuleData;

use crate::compiler::{
    MeteredVec, charge_owned_text_retirement_walk, charge_scalar_collection_retirement_walk,
};

use super::{
    CommitChange, Failure, Format, commit_changes, compiler, exit_code, fail, fail_request,
    failure_with_request, open_session_classified_with_request, plural,
};

const FIX_ROUNDS: usize = 8;

pub(super) fn fix(
    profile: CompilerProfile,
    file: Option<&Path>,
    check_only: bool,
    format: Format,
    offline: bool,
) -> ExitCode {
    let request = CompilerRequest::new(profile);
    let db = wizc::RootDatabase::default();
    let (changes, output) = match plan_fixes(&request, &db, file, check_only, format, offline) {
        Ok(plan) => plan,
        Err(failure) => return fail_request(format, &request, failure),
    };
    if let Err(error) = request.try_publish() {
        return fail(format, error);
    }
    if !check_only && let Err(error) = commit_changes(&changes) {
        return fail(format, error);
    }
    output.print();
    exit_code(!check_only || changes.is_empty())
}

fn plan_fixes(
    request: &CompilerRequest,
    db: &wizc::RootDatabase,
    file: Option<&Path>,
    check_only: bool,
    format: Format,
    offline: bool,
) -> Result<(Vec<CommitChange>, compiler::PreparedOutput), Failure> {
    let (mut session, complete_project) =
        open_session_classified_with_request(request, file, offline)?;
    let originals = original_modules(request, &session)?;
    settle_machine_fixes(request, db, &mut session)?;
    let mut session = apply_canonical_names(request, db, session, complete_project)?;
    settle_machine_fixes(request, db, &mut session)?;
    let formatted = formatted_modules(request, db, &session, &originals)?;
    apply_pending_edits(request, &mut session, formatted)?;
    refuse_reintroduced_fixes(request, &session)?;
    let (changes, shown_paths) = changed_modules(request, &session, &originals)?;
    let output = fix_report(
        request,
        &shown_paths.items,
        check_only,
        matches!(format, Format::Json),
    )?;
    Ok((changes.items, output))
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
    db: &wizc::RootDatabase,
    session: &mut Session,
) -> Result<(), Failure> {
    for _ in 0..FIX_ROUNDS {
        let pending = pending_machine_fixes(request, db, session)?;
        if pending.items.is_empty() {
            return Ok(());
        }
        apply_pending_edits(request, session, pending)?;
    }
    Err(failure_with_request(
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
    db: &wizc::RootDatabase,
    session: Session,
    complete_project: bool,
) -> Result<Session, Failure> {
    if !complete_project {
        return Ok(session);
    }
    let change = match session.canonical_name_change_with_request(request) {
        Ok(change) => change,
        Err(wizc::api::RenameError::Rejected(failure)) => {
            let (code, message) = failure.into_parts_with_request(request)?;
            return Err(Failure::Message { code, message });
        }
        Err(wizc::api::RenameError::Compiler(error)) => return Err(error.into()),
    };
    if change.edits.is_empty() && change.renames.is_empty() {
        return Ok(session);
    }
    let (mut modules, entry) = session.into_modules_with_request(request)?;
    apply_workspace_change(request, db, &mut modules, &change)?;
    Ok(Session::from_modules_with_request(request, modules, entry)?)
}

fn formatted_modules(
    request: &CompilerRequest,
    db: &wizc::RootDatabase,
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
        match wizc::fmt::format_file_with_request(request, db, &module.path, &module.source) {
            Ok(source) => {
                if request.text_eq(&source, &module.source)? {
                    charge_owned_text_retirement_walk(request, &source)?;
                } else {
                    let path = request.copy_prepaid_text(&module.path)?;
                    formatted.push(request, (path, source))?;
                }
            }
            Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                wizc::diagnostics::charge_retirement_walk_with_request(request, &diagnostics)?;
            }
            Err(wizc::fmt::FormatError::Compiler(error)) => return Err(error),
        }
    }
    Ok(formatted)
}

fn apply_pending_edits(
    request: &CompilerRequest,
    session: &mut Session,
    pending: MeteredVec<(String, String)>,
) -> Result<(), Failure> {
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

fn refuse_reintroduced_fixes(request: &CompilerRequest, session: &Session) -> Result<(), Failure> {
    let mut found = false;
    for (index, module) in session.modules.iter().enumerate() {
        request.work(1)?;
        if !found && !module.is_prelude() {
            found = session.has_machine_fix_with_request(request, index)?;
        }
    }
    if found {
        return Err(failure_with_request(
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
) -> Result<(MeteredVec<CommitChange>, MeteredVec<String>), CompilerError> {
    let mut changes = MeteredVec::new();
    let mut shown_paths = MeteredVec::new();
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
            CommitChange {
                old_path,
                new_path,
                original: original.into_bytes(),
                source: source.into_bytes(),
            },
        )?;
        shown_paths.push(request, shown)?;
    }
    Ok((changes, shown_paths))
}

fn fix_report(
    request: &CompilerRequest,
    changed: &[String],
    check_only: bool,
    json: bool,
) -> Result<compiler::PreparedOutput, CompilerError> {
    #[derive(serde::Serialize)]
    struct Report<'fixed> {
        applied: bool,
        fixed: &'fixed [String],
    }
    let mut output = compiler::Output::new(request)?;
    if json {
        output.stdout().push_json_pretty(&Report {
            applied: !check_only,
            fixed: changed,
        })?;
        output.stdout().push_str("\n")?;
    } else {
        for path in changed {
            output.stdout().push_format(format_args!("{path}\n"))?;
        }
        if check_only && !changed.is_empty() {
            output.stderr().push_format(format_args!(
                "{} file{} would be fixed\n",
                changed.len(),
                plural(changed.len())
            ))?;
        } else if !check_only {
            output.stdout().push_format(format_args!(
                "fixed {} file{}\n",
                changed.len(),
                plural(changed.len())
            ))?;
        }
    }
    output.finish()
}

fn pending_machine_fixes(
    request: &CompilerRequest,
    db: &wizc::RootDatabase,
    session: &Session,
) -> Result<MeteredVec<(String, String)>, Failure> {
    let mut pending = MeteredVec::new();
    for (index, module) in session.modules.iter().enumerate() {
        request.work(1)?;
        if module.is_prelude() {
            continue;
        }
        let patched = match session.machine_fix_source_with_request(request, index)? {
            MachineFixSource::None => continue,
            MachineFixSource::Changed(source) => source,
            MachineFixSource::Overlapping => {
                let failure = failure_with_request(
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
    db: &wizc::RootDatabase,
    modules: &mut [ModuleData],
    change: &wizc::api::WorkspaceChange,
) -> Result<(), Failure> {
    for file_edits in &change.edits {
        request.work(1)?;
        let Some(index) = module_index_with_request(request, modules, &file_edits.file)? else {
            return Err(failure_with_request(
                request,
                "unknown-file",
                format_args!("rename produced edits for unknown file {}", file_edits.file),
            )?);
        };
        let module = &modules[index];
        let Some(source) =
            wizc::diagnostics::apply_with_request(request, &module.source, &file_edits.edits)?
        else {
            return Err(failure_with_request(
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
            return Err(failure_with_request(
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
) -> Result<(), Failure> {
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
    db: &wizc::RootDatabase,
    module: &ModuleData,
    patched: String,
    pending: &MeteredVec<(String, String)>,
) -> Result<String, Failure> {
    let diagnostics = match wizc::fmt::format_file_with_request(request, db, &module.path, &patched)
    {
        Ok(formatted) => {
            charge_owned_text_retirement_walk(request, &patched)?;
            return Ok(formatted);
        }
        Err(wizc::fmt::FormatError::Compiler(error)) => return Err(error.into()),
        Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => diagnostics,
    };
    wizc::diagnostics::charge_retirement_walk_with_request(request, &diagnostics)?;
    drop(diagnostics);
    match wizc::fmt::format_file_with_request(request, db, &module.path, &module.source) {
        Ok(formatted) => {
            let failure = failure_with_request(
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
        Err(wizc::fmt::FormatError::Compiler(error)) => Err(error.into()),
        Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
            wizc::diagnostics::charge_retirement_walk_with_request(request, &diagnostics)?;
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
