use std::path::Path;
use std::process::ExitCode;

use wizc::api::{MachineFixSource, Session};
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::project;
use wizc::project::ModuleData;

use super::{
    CommitChange, Failure, Format, admit_collection_element, charge_owned_text_retirement_walk,
    charge_scalar_collection_retirement_walk, commit_changes, compiler, fail, fail_request,
    failure_with_request, open_session_classified_with_request,
};

/// How many in-memory rounds `wzi fix` allows before deciding it is not
/// converging.
const FIX_ROUNDS: usize = 8;

/// Applies every `MachineApplicable` fix-it, then re-formats what changed.
/// Anything less certain is left for a human: that is what applicability is for.
pub(super) fn fix(
    profile: CompilerProfile,
    file: Option<&Path>,
    check_only: bool,
    json: bool,
) -> ExitCode {
    let format = Format::of(json);
    let request = CompilerRequest::new(profile);
    let db = wizc::RootDatabase::default();
    let (mut session, complete_project) = match open_session_classified_with_request(&request, file)
    {
        Ok(opened) => opened,
        Err(error) => return fail_request(format, &request, error),
    };
    let mut originals = Vec::new();
    let mut originals_capacity = 0;
    for module in &session.modules {
        if let Err(error) = request.work(1) {
            return fail_request(format, &request, error);
        }
        let original = if module.is_prelude() {
            None
        } else {
            Some((
                match request.copy_temporary_text(&module.path) {
                    Ok(path) => path,
                    Err(error) => return fail_request(format, &request, error),
                },
                match request.copy_temporary_text(&module.source) {
                    Ok(source) => source,
                    Err(error) => return fail_request(format, &request, error),
                },
            ))
        };
        if let Err(error) = admit_collection_element(&request, originals_capacity) {
            return fail_request(format, &request, error);
        }
        if let Err(error) = request.push_vec(&mut originals, &mut originals_capacity, original) {
            return fail_request(format, &request, error);
        }
    }
    if let Err(error) = settle_machine_fixes(&request, &db, &mut session) {
        return fail_request(format, &request, error);
    }
    let canonical = if complete_project {
        match session.canonical_name_change_with_request(&request) {
            Ok(change) => Some(change),
            Err(wizc::api::RenameError::Rejected(failure)) => {
                let (code, message) = match failure.into_parts_with_request(&request) {
                    Ok(parts) => parts,
                    Err(error) => return fail_request(format, &request, error),
                };
                return fail_request(format, &request, Failure::Message { code, message });
            }
            Err(wizc::api::RenameError::Compiler(error)) => {
                return fail_request(format, &request, error);
            }
        }
    } else {
        None
    };
    let (mut modules, entry) = match session.into_modules_with_request(&request) {
        Ok(parts) => parts,
        Err(error) => return fail_request(format, &request, error),
    };
    if let Some(change) = &canonical
        && let Err(error) = apply_workspace_change(&request, &db, &mut modules, change)
    {
        return fail_request(format, &request, error);
    }
    session = match Session::from_modules_with_request(&request, modules, entry) {
        Ok(session) => session,
        Err(error) => return fail_request(format, &request, error),
    };
    if let Err(error) = settle_machine_fixes(&request, &db, &mut session) {
        return fail_request(format, &request, error);
    }

    let mut formatted = Vec::new();
    let mut formatted_capacity = 0;
    for (index, module) in session.modules.iter().enumerate() {
        if let Err(error) = request.work(1) {
            return fail_request(format, &request, error);
        }
        let Some((old_path, old_source)) = &originals[index] else {
            continue;
        };
        let path_changed = match request.text_eq(&module.path, old_path) {
            Ok(same) => !same,
            Err(error) => return fail_request(format, &request, error),
        };
        let source_changed = match request.text_eq(&module.source, old_source) {
            Ok(same) => !same,
            Err(error) => return fail_request(format, &request, error),
        };
        if path_changed || source_changed {
            match wizc::fmt::format_file_with_request(&request, &db, &module.path, &module.source) {
                Ok(source) => {
                    let changed = match request.text_eq(&source, &module.source) {
                        Ok(same) => !same,
                        Err(error) => return fail_request(format, &request, error),
                    };
                    if changed {
                        let path = match request.copy_temporary_text(&module.path) {
                            Ok(path) => path,
                            Err(error) => return fail_request(format, &request, error),
                        };
                        if let Err(error) = admit_collection_element(&request, formatted_capacity) {
                            return fail_request(format, &request, error);
                        }
                        if let Err(error) = request.push_vec(
                            &mut formatted,
                            &mut formatted_capacity,
                            (path, source),
                        ) {
                            return fail_request(format, &request, error);
                        }
                    } else {
                        if let Err(error) = charge_owned_text_retirement_walk(&request, &source) {
                            return fail_request(format, &request, error);
                        }
                        drop(source);
                    }
                }
                Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                    if let Err(error) = wizc::diagnostics::charge_retirement_walk_with_request(
                        &request,
                        &diagnostics,
                    ) {
                        return fail_request(format, &request, error);
                    }
                    drop(diagnostics);
                }
                Err(wizc::fmt::FormatError::Compiler(error)) => {
                    return fail_request(format, &request, error);
                }
            }
        }
    }
    if let Err(error) =
        charge_scalar_collection_retirement_walk(&request, formatted_capacity, formatted.len())
    {
        return fail_request(format, &request, error);
    }
    for (path, source) in formatted {
        let edited = edit_candidate(&request, &mut session, &path, &source);
        if request.poll().is_ok() {
            for text in [&path, &source] {
                if let Err(error) = charge_owned_text_retirement_walk(&request, text) {
                    return fail_request(format, &request, error);
                }
            }
        }
        drop((path, source));
        if let Err(error) = edited {
            return fail_request(format, &request, error);
        }
    }

    let formatting_reintroduced_a_fix =
        match session
            .modules
            .iter()
            .enumerate()
            .try_fold(false, |found, (index, module)| {
                request.work(1)?;
                if found || module.is_prelude() {
                    Ok(found)
                } else {
                    session.has_machine_fix_with_request(&request, index)
                }
            }) {
            Ok(found) => found,
            Err(error) => return fail_request(format, &request, error),
        };
    if formatting_reintroduced_a_fix {
        let failure = match failure_with_request(
            &request,
            "fixes-do-not-settle",
            format_args!("formatting reintroduced a machine-applicable fix; nothing was written"),
        ) {
            Ok(failure) => failure,
            Err(error) => return fail_request(format, &request, error),
        };
        return fail_request(format, &request, failure);
    }

    let mut changes = Vec::new();
    let mut changes_capacity = 0;
    let mut changed = Vec::new();
    let mut changed_capacity = 0;
    for (index, module) in session.modules.iter().enumerate() {
        if let Err(error) = request.work(1) {
            return fail_request(format, &request, error);
        }
        let Some((old_path, old_source)) = originals[index].as_ref() else {
            continue;
        };
        let same_path = match request.text_eq(&module.path, old_path) {
            Ok(same) => same,
            Err(error) => return fail_request(format, &request, error),
        };
        let same_source = match request.text_eq(&module.source, old_source) {
            Ok(same) => same,
            Err(error) => return fail_request(format, &request, error),
        };
        if same_path && same_source {
            continue;
        }
        let old_path = match project::copy_path_with_request(&request, Path::new(old_path)) {
            Ok(path) => path,
            Err(error) => return fail_request(format, &request, error),
        };
        let new_path = match project::copy_path_with_request(&request, Path::new(&module.path)) {
            Ok(path) => path,
            Err(error) => return fail_request(format, &request, error),
        };
        let shown = match project::module_path_text_with_request(&request, &new_path)
            .and_then(|path| request.copy_temporary_text(path))
        {
            Ok(path) => path,
            Err(error) => return fail_request(format, &request, error),
        };
        let original = match request.copy_temporary_text(old_source) {
            Ok(source) => source,
            Err(error) => return fail_request(format, &request, error),
        };
        let source = match request.copy_temporary_text(&module.source) {
            Ok(source) => source,
            Err(error) => return fail_request(format, &request, error),
        };
        if let Err(error) = admit_collection_element(&request, changes_capacity) {
            return fail_request(format, &request, error);
        }
        if let Err(error) = request.push_vec(
            &mut changes,
            &mut changes_capacity,
            CommitChange {
                old_path,
                new_path,
                original,
                source,
            },
        ) {
            return fail_request(format, &request, error);
        }
        if let Err(error) = admit_collection_element(&request, changed_capacity) {
            return fail_request(format, &request, error);
        }
        if let Err(error) = request.push_vec(&mut changed, &mut changed_capacity, shown) {
            return fail_request(format, &request, error);
        }
    }

    let output = match (|| {
        let mut output = compiler::Output::new(&request)?;
        if json {
            #[derive(serde::Serialize)]
            struct Report<'fixed> {
                applied: bool,
                fixed: &'fixed [String],
            }
            output.stdout().push_json_pretty(&Report {
                applied: !check_only,
                fixed: &changed,
            })?;
            output.stdout().push_str("\n")?;
        } else {
            for path in &changed {
                output.stdout().push_format(format_args!("{path}\n"))?;
            }
            if check_only && !changed.is_empty() {
                output.stderr().push_format(format_args!(
                    "{} file{} would be fixed\n",
                    changed.len(),
                    if changed.len() == 1 { "" } else { "s" }
                ))?;
            } else if !check_only {
                output.stdout().push_format(format_args!(
                    "fixed {} file{}\n",
                    changed.len(),
                    if changed.len() == 1 { "" } else { "s" }
                ))?;
            }
        }
        output.finish()
    })() {
        Ok(output) => output,
        Err(error) => return fail_request(format, &request, error),
    };
    if let Err(error) = request.try_publish() {
        return fail(format, error);
    }
    if !check_only && let Err(error) = commit_changes(&changes) {
        return fail(format, error);
    }

    output.print();
    if check_only && !changed.is_empty() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn settle_machine_fixes(
    request: &CompilerRequest,
    db: &wizc::RootDatabase,
    session: &mut Session,
) -> Result<(), Failure> {
    let mut settled = false;
    for _ in 0..FIX_ROUNDS {
        let mut pending = Vec::new();
        let mut pending_capacity = 0;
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
                    retire_pending_fixes(request, &pending, pending_capacity)?;
                    return Err(failure);
                }
            };
            // A partly-fixed file may not format yet: the errors still in it
            // are what the next round repairs, or are the ones no *machine
            // applicable* fix-it covers, and the formatter refuses anything it
            // cannot lex or parse. So it is written unformatted and formatted
            // once it parses.
            //
            // What that must not hide is a fix-it that breaks a file which was
            // fine: the fallback would write the wreckage and report success.
            // The test is whether this patch made things worse, not whether the
            // result is perfect.
            let patched = match wizc::fmt::format_file_with_request(
                request,
                db,
                &module.path,
                &patched,
            ) {
                Ok(formatted) => {
                    charge_owned_text_retirement_walk(request, &patched)?;
                    formatted
                }
                Err(wizc::fmt::FormatError::Compiler(error)) => return Err(error.into()),
                Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                    wizc::diagnostics::charge_retirement_walk_with_request(request, &diagnostics)?;
                    drop(diagnostics);
                    match wizc::fmt::format_file_with_request(
                        request,
                        db,
                        &module.path,
                        &module.source,
                    ) {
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
                            retire_pending_fixes(request, &pending, pending_capacity)?;
                            return Err(failure);
                        }
                        Err(wizc::fmt::FormatError::Compiler(error)) => return Err(error.into()),
                        Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                            wizc::diagnostics::charge_retirement_walk_with_request(
                                request,
                                &diagnostics,
                            )?;
                            drop(diagnostics);
                            patched
                        }
                    }
                }
            };
            if request.text_eq(&patched, &module.source)? {
                charge_owned_text_retirement_walk(request, &patched)?;
                continue;
            }
            let path = request.copy_temporary_text(&module.path)?;
            admit_collection_element(request, pending_capacity)?;
            request.push_vec(&mut pending, &mut pending_capacity, (path, patched))?;
        }
        if pending.is_empty() {
            settled = true;
            break;
        }
        charge_scalar_collection_retirement_walk(request, pending_capacity, pending.len())?;
        for (path, source) in pending {
            let edited = edit_candidate(request, session, &path, &source);
            if request.poll().is_ok() {
                charge_owned_text_retirement_walk(request, &path)?;
                charge_owned_text_retirement_walk(request, &source)?;
            }
            drop((path, source));
            edited?;
        }
    }
    if !settled {
        return Err(failure_with_request(
            request,
            "fixes-do-not-settle",
            format_args!(
                "still finding fixes after {FIX_ROUNDS} rounds: two of them may be \
                 undoing each other. Nothing was written."
            ),
        )?);
    }
    Ok(())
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
        project::charge_module_data_retirement_walk(request, &modules[index])?;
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
        let name = request.copy_temporary_text(stem.unwrap_or(&module.name))?;
        let source = request.copy_temporary_text(&module.source)?;
        project::admit_module_data_owner(request)?;
        let next =
            project::analyze_source_with_request(request, db, &name, &rename.new_file, source)?;
        charge_owned_text_retirement_walk(request, &name)?;
        drop(name);
        project::charge_module_data_retirement_walk(request, &modules[index])?;
        modules[index] = next;
    }
    Ok(())
}

fn edit_candidate(
    request: &CompilerRequest,
    session: &mut Session,
    path: &str,
    source: &str,
) -> Result<(), Failure> {
    let prepared = session
        .prepare_edit_with_request(request, path, source)?
        .ok_or(CompilerError::Invalidated)?;
    prepared.commit();
    Ok(())
}

fn retire_pending_fixes(
    request: &CompilerRequest,
    pending: &[(String, String)],
    capacity: u64,
) -> Result<(), CompilerError> {
    charge_scalar_collection_retirement_walk(request, capacity, pending.len())?;
    for (path, source) in pending {
        charge_owned_text_retirement_walk(request, path)?;
        charge_owned_text_retirement_walk(request, source)?;
    }
    request.poll()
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
