use std::path::Path;
use std::process::ExitCode;

use wizc::api::Session;
use wizc::check::Checked;
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::interp::ModuleUnit;
use wizc::project::ModuleData;

use super::{Format, compiler, fail, fail_request, open_session_with_request};

pub(super) struct Analyzed {
    pub(super) modules: Vec<ModuleData>,
    pub(super) checked: std::sync::Arc<Checked>,
}

impl Analyzed {
    /// The same shape `Session::diagnostics()` returns, so the CLI's JSON and
    /// the query's are one answer rather than two.
    pub(super) fn session_diagnostics(
        &self,
    ) -> Result<Vec<wizc::api::FileDiagnostic>, CompilerError> {
        wizc::api::diagnostics_of(&self.modules, &self.checked)
    }
}

/// An entry file, a project directory, or the project in the working
/// directory when there is neither.
pub(super) fn analyze_at(entry: Option<&Path>, format: Format) -> Result<Analyzed, ExitCode> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = open_session_with_request(&request, entry)
        .map_err(|error| fail_request(format, &request, error))?;
    request.try_publish().map_err(|error| fail(format, error))?;
    Ok(Analyzed {
        modules: session.modules,
        checked: session.checked,
    })
}

/// Every diagnostic, rendered.
///
/// The caller picks the stream, because the answer differs: a command whose
/// product *is* the report writes it to stdout, and one that produces something
/// else (a tree, a page) keeps diagnostics off it so the product can be
/// redirected. The rendering itself was written out three times.
///
/// One prepared source per file, not per diagnostic: preparing one is the
/// length of the file, and a file that does not compile is exactly the file
/// with many diagnostics in it. Diagnostics arrive grouped by file.
pub(super) fn rendered_diagnostics(
    modules: &[ModuleData],
    found: &[wizc::api::FileDiagnostic],
) -> Result<String, CompilerError> {
    let mut out = String::new();
    let mut current: Option<wizc::diagnostics::Source<'_>> = None;
    let mut current_file = "";
    for entry in found {
        if current.is_none() || current_file != entry.file {
            let source = modules
                .iter()
                .find(|m| m.path == entry.file)
                .map(|m| m.source.as_str())
                .unwrap_or_default();
            current = Some(wizc::diagnostics::Source::new(&entry.file, source)?);
            current_file = &entry.file;
        }
        let prepared = current.as_ref().expect("prepared just above");
        let rendered = prepared.render(&entry.diagnostic)?;
        let additional = rendered
            .len()
            .checked_add(2)
            .ok_or(CompilerError::AllocationFailed)?;
        out.try_reserve(additional)
            .map_err(|_| CompilerError::AllocationFailed)?;
        out.push_str(&rendered);
        out.push_str("\n\n");
    }
    Ok(out)
}

pub(super) fn render_diagnostics_into_with_request<'request, 'source>(
    request: &'request CompilerRequest,
    session: &'source Session,
    found: &'source [wizc::api::FileDiagnostic],
    out: &mut wizc::compiler_control::CompilerAnswer<'request>,
) -> Result<(), CompilerError> {
    let mut current: Option<wizc::diagnostics::SourceWithRequest<'request, 'source>> = None;
    let mut current_file = "";
    for entry in found {
        request.work(1)?;
        let changed = current.is_none() || !request.text_eq(current_file, &entry.file)?;
        if changed {
            if let Some(prepared) = current.take() {
                prepared.retire_with_request()?;
            }
            let source = session
                .source_with_request(request, &entry.file)?
                .unwrap_or_default();
            current = Some(wizc::diagnostics::Source::new_with_request(
                request,
                &entry.file,
                source,
            )?);
            current_file = &entry.file;
        }
        let prepared = current.as_ref().expect("prepared just above");
        prepared.render_into_with_request(&entry.diagnostic, out)?;
        out.push_str("\n\n")?;
    }
    if let Some(prepared) = current {
        prepared.retire_with_request()?;
    }
    request.poll()
}

/// Prints every diagnostic to stderr; returns whether the program is clean.
pub(super) fn report(analyzed: &Analyzed) -> Result<bool, CompilerError> {
    let found = analyzed.session_diagnostics()?;
    // `run` and `build` produce the program's output and an artifact, so a
    // warning must not land in either stream a caller redirects.
    eprint!("{}", rendered_diagnostics(&analyzed.modules, &found)?);
    // A warning is worth printing and not worth stopping for.
    Ok(found
        .iter()
        .all(|entry| entry.diagnostic.severity != wizc::diagnostics::Severity::Error))
}

pub(super) fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|m| m.unit()).collect()
}

pub(super) fn check(
    profile: CompilerProfile,
    file: Option<&Path>,
    format: Format,
    deny_warnings: bool,
) -> ExitCode {
    let request = CompilerRequest::new(profile);
    let session = match open_session_with_request(&request, file) {
        Ok(session) => session,
        Err(error) => return fail_request(format, &request, error),
    };
    let found = match session.diagnostics_with_request(&request) {
        Ok(found) => found,
        Err(error) => return fail_request(format, &request, error),
    };
    let clean = found.iter().all(|entry| {
        entry.diagnostic.severity != wizc::diagnostics::Severity::Error && !deny_warnings
    });
    let output = match (|| {
        let mut output = compiler::Output::new(&request)?;
        match format {
            Format::Sarif => {
                let report =
                    wizc::api::sarif_report_with_request(&request, &found, &session.modules)?;
                output.stdout().push_json_pretty(&report)?;
                report.retire_with_request()?;
                output.stdout().push_str("\n")?;
            }
            Format::Json => {
                output.stdout().push_json_pretty(&found)?;
                output.stdout().push_str("\n")?;
            }
            Format::Human => {
                render_diagnostics_into_with_request(&request, &session, &found, output.stdout())?;
                if clean {
                    output.stdout().push_format(format_args!(
                        "{}: ok\n",
                        file.unwrap_or(Path::new(".")).display()
                    ))?;
                }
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
    output.print();
    if clean {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
