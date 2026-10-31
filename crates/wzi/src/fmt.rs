use std::path::PathBuf;
use std::process::ExitCode;

use wizc::api::RetireWithRequest;
use wizc::compiler_control::{CompilerProfile, CompilerRequest};
use wizc::project;

use super::{
    CommitChange, Format, admit_collection_element, charge_owned_path_retirement_walk,
    charge_owned_text_retirement_walk, charge_scalar_collection_retirement_walk, commit_changes,
    compiler, fail, fail_request,
};

pub(super) fn fmt(
    profile: CompilerProfile,
    paths: &[PathBuf],
    check_only: bool,
    json: bool,
) -> ExitCode {
    let request = CompilerRequest::new(profile);
    let mut output = match compiler::Output::new(&request) {
        Ok(output) => output,
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    let files = match project::discover_format_sources_with_request(&request, paths) {
        Ok(files) => match project::FormatSource::transfer_collection_with_request(&request, files)
        {
            Ok(files) => files,
            Err(error) => return fail_request(Format::of(json), &request, error),
        },
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    let db = wizc::RootDatabase::default();
    let mut changed: Vec<String> = Vec::new();
    let mut changed_capacity = 0;
    let mut changes: Vec<CommitChange> = Vec::new();
    let mut changes_capacity = 0;
    #[derive(serde::Serialize)]
    #[serde(untagged)]
    enum Problem {
        Failure {
            code: &'static str,
            error: String,
            file: String,
        },
        Diagnostic {
            code: &'static str,
            file: String,
            fixits: Vec<wizc::diagnostics::FixIt>,
            labels: Vec<wizc::diagnostics::Label>,
            message: String,
            severity: wizc::diagnostics::Severity,
            span: wizc::span::Span,
        },
    }
    let mut problems: Vec<Problem> = Vec::new();
    let mut problems_capacity = 0;
    let mut checked = 0;
    let mut failed = false;
    for source in files {
        if let Err(error) = request.work(1) {
            return fail_request(Format::of(json), &request, error);
        }
        checked += 1;
        let (name, file) = match source.into_parts_with_request(&request) {
            Ok(parts) => parts,
            Err(error) => return fail_request(Format::of(json), &request, error),
        };
        let (target, source) = match file {
            Ok(file) => match file.into_parts_with_request(&request) {
                Ok(parts) => parts,
                Err(error) => return fail_request(Format::of(json), &request, error),
            },
            Err(error) => {
                failed = true;
                if !json
                    && let Err(error) = output
                        .stderr()
                        .push_format(format_args!("error: {}\n", error.message))
                {
                    return fail_request(Format::Human, &request, error);
                }
                let code = error.code;
                let message = match request.copy_temporary_text(&error.message) {
                    Ok(message) => message,
                    Err(error) => return fail_request(Format::of(json), &request, error),
                };
                if let Err(error) = error.retire_with_request(&request) {
                    return fail_request(Format::of(json), &request, error);
                }
                if let Err(error) = admit_collection_element(&request, problems_capacity) {
                    return fail_request(Format::of(json), &request, error);
                }
                if let Err(error) = request.push_vec(
                    &mut problems,
                    &mut problems_capacity,
                    Problem::Failure {
                        code,
                        error: message,
                        file: name,
                    },
                ) {
                    return fail_request(Format::of(json), &request, error);
                }
                continue;
            }
        };
        let target_name = match project::path_display_with_request(&request, &target) {
            Ok(name) => name,
            Err(error) => return fail_request(Format::of(json), &request, error),
        };
        let formatted = wizc::fmt::format_file_with_request(&request, &db, &target_name, &source);
        if request.poll().is_ok()
            && let Err(error) = charge_owned_text_retirement_walk(&request, &target_name)
        {
            return fail_request(Format::of(json), &request, error);
        }
        drop(target_name);
        match formatted {
            Ok(formatted)
                if match request.text_eq(&formatted, &source) {
                    Ok(same) => same,
                    Err(error) => return fail_request(Format::of(json), &request, error),
                } =>
            {
                for text in [&formatted, &source, &name] {
                    if let Err(error) = charge_owned_text_retirement_walk(&request, text) {
                        return fail_request(Format::of(json), &request, error);
                    }
                }
                if let Err(error) = charge_owned_path_retirement_walk(&request) {
                    return fail_request(Format::of(json), &request, error);
                }
                drop((formatted, source, name, target));
            }
            Ok(formatted) => {
                let old_path = match project::copy_path_with_request(&request, &target) {
                    Ok(path) => path,
                    Err(error) => return fail_request(Format::of(json), &request, error),
                };
                if let Err(error) = admit_collection_element(&request, changes_capacity) {
                    return fail_request(Format::of(json), &request, error);
                }
                if let Err(error) = request.push_vec(
                    &mut changes,
                    &mut changes_capacity,
                    CommitChange {
                        old_path,
                        new_path: target,
                        original: source,
                        source: formatted,
                    },
                ) {
                    return fail_request(Format::of(json), &request, error);
                }
                if let Err(error) = admit_collection_element(&request, changed_capacity) {
                    return fail_request(Format::of(json), &request, error);
                }
                if let Err(error) = request.push_vec(&mut changed, &mut changed_capacity, name) {
                    return fail_request(Format::of(json), &request, error);
                }
            }
            Err(wizc::fmt::FormatError::Compiler(error)) => {
                return fail_request(Format::of(json), &request, error);
            }
            Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                failed = true;
                let prepared =
                    match wizc::diagnostics::Source::new_with_request(&request, &name, &source) {
                        Ok(value) => value,
                        Err(error) => return fail_request(Format::of(json), &request, error),
                    };
                if let Err(error) = charge_scalar_collection_retirement_walk(
                    &request,
                    u64::from(!diagnostics.is_empty()),
                    diagnostics.len(),
                ) {
                    return fail_request(Format::of(json), &request, error);
                }
                for diagnostic in diagnostics {
                    if !json {
                        if let Err(error) =
                            prepared.render_into_with_request(&diagnostic, output.stdout())
                        {
                            return fail_request(Format::Human, &request, error);
                        }
                        if let Err(error) = output.stdout().push_str("\n\n") {
                            return fail_request(Format::Human, &request, error);
                        }
                    }
                    let wizc::diagnostics::Diagnostic {
                        code,
                        severity,
                        span,
                        message,
                        labels,
                        fixits,
                    } = diagnostic;
                    let file = match request.copy_temporary_text(&name) {
                        Ok(file) => file,
                        Err(error) => return fail_request(Format::of(json), &request, error),
                    };
                    if let Err(error) = admit_collection_element(&request, problems_capacity) {
                        return fail_request(Format::of(json), &request, error);
                    }
                    if let Err(error) = request.push_vec(
                        &mut problems,
                        &mut problems_capacity,
                        Problem::Diagnostic {
                            code,
                            file,
                            fixits,
                            labels,
                            message,
                            severity,
                            span,
                        },
                    ) {
                        return fail_request(Format::of(json), &request, error);
                    }
                }
                if let Err(error) = prepared.retire_with_request() {
                    return fail_request(Format::of(json), &request, error);
                }
                for text in [&source, &name] {
                    if let Err(error) = charge_owned_text_retirement_walk(&request, text) {
                        return fail_request(Format::of(json), &request, error);
                    }
                }
                if let Err(error) = charge_owned_path_retirement_walk(&request) {
                    return fail_request(Format::of(json), &request, error);
                }
                drop((source, name, target));
            }
        }
    }

    let prepared = if json {
        #[derive(serde::Serialize)]
        struct Report<'changed> {
            applied: bool,
            changed: &'changed [String],
            checked: usize,
            problems: &'changed [Problem],
        }
        if let Err(error) = output.stdout().push_json_pretty(&Report {
            applied: !check_only && !failed,
            changed: &changed,
            checked,
            problems: &problems,
        }) {
            return fail_request(Format::Json, &request, error);
        }
        if let Err(error) = output.stdout().push_str("\n") {
            return fail_request(Format::Json, &request, error);
        }
        output.finish()
    } else {
        if check_only || !failed {
            for path in &changed {
                if let Err(error) = output.stdout().push_format(format_args!("{path}\n")) {
                    return fail_request(Format::Human, &request, error);
                }
            }
        }
        if failed && !check_only {
            if let Err(error) = output.stderr().push_str("no files were changed\n") {
                return fail_request(Format::Human, &request, error);
            }
        } else if check_only && !changed.is_empty() {
            if let Err(error) = output.stderr().push_format(format_args!(
                "{} file{} would be reformatted\n",
                changed.len(),
                if changed.len() == 1 { "" } else { "s" }
            )) {
                return fail_request(Format::Human, &request, error);
            }
        } else if !check_only
            && let Err(error) = output.stdout().push_format(format_args!(
                "formatted {} of {} file{}\n",
                changed.len(),
                checked,
                if checked == 1 { "" } else { "s" }
            ))
        {
            return fail_request(Format::Human, &request, error);
        }
        output.finish()
    };
    let output = match prepared {
        Ok(output) => output,
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    if let Err(error) = request.try_publish() {
        return fail(Format::of(json), error);
    }
    if !check_only
        && !failed
        && let Err(error) = commit_changes(&changes)
    {
        return fail(Format::of(json), error);
    }
    output.print();
    if failed || (check_only && !changed.is_empty()) {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
