use std::path::Path;
use std::process::ExitCode;

use wizc::api::Session;
use wizc::check::Checked;
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::interp::ModuleUnit;
use wizc::project::ModuleData;

use super::{
    Format, compiler, exit_code, fail, fail_request, open_session, open_session_with_request,
};

pub(super) struct Analyzed {
    pub(super) modules: Vec<ModuleData>,
    pub(super) checked: std::sync::Arc<Checked>,
}

impl Analyzed {
    pub(super) fn session_diagnostics(
        &self,
    ) -> Result<Vec<wizc::api::FileDiagnostic>, CompilerError> {
        wizc::api::diagnostics_of(&self.modules, &self.checked)
    }
}

pub(super) fn analyze(file: Option<&Path>, format: Format) -> Result<Analyzed, ExitCode> {
    let session = open_session(file, format)?;
    Ok(Analyzed {
        modules: session.modules,
        checked: session.checked,
    })
}

/// The analysis plus what `wzi capabilities` reports for it, for an audit's `static` ([ADR-0187]).
pub(super) fn analyze_with_manifest(
    file: Option<&Path>,
    format: Format,
) -> Result<(Analyzed, wizc::authority::Manifest), ExitCode> {
    let session = open_session(file, format)?;
    let manifest = wizc::authority::manifest(&session).map_err(|error| fail(format, error))?;
    Ok((
        Analyzed {
            modules: session.modules,
            checked: session.checked,
        },
        manifest,
    ))
}

pub(super) fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|module| module.unit()).collect()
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
                report.retire()?;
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
    exit_code(clean)
}

/// Whether the program is clean, after printing every diagnostic to stderr.
pub(super) fn report_clean(analyzed: &Analyzed) -> Result<bool, CompilerError> {
    let found = analyzed.session_diagnostics()?;
    // `run` and `build` produce output of their own, so diagnostics stay off stdout.
    eprint!("{}", rendered_diagnostics(&analyzed.modules, &found)?);
    Ok(found
        .iter()
        .all(|entry| entry.diagnostic.severity != wizc::diagnostics::Severity::Error))
}

// One prepared source per file: preparing one costs the length of the file, and diagnostics arrive grouped by file.
pub(super) fn rendered_diagnostics(
    modules: &[ModuleData],
    found: &[wizc::api::FileDiagnostic],
) -> Result<String, CompilerError> {
    let mut rendered = String::new();
    let mut current: Option<wizc::diagnostics::Source<'_>> = None;
    let mut current_file = "";
    for entry in found {
        if current.is_none() || current_file != entry.file {
            let source = modules
                .iter()
                .find(|module| module.path == entry.file)
                .map(|module| module.source.as_str())
                .unwrap_or_default();
            current = Some(wizc::diagnostics::Source::new(&entry.file, source)?);
            current_file = &entry.file;
        }
        let prepared = current.as_ref().expect("prepared just above");
        let diagnostic = prepared.render(&entry.diagnostic)?;
        let additional = diagnostic
            .len()
            .checked_add(2)
            .ok_or(CompilerError::AllocationFailed)?;
        rendered
            .try_reserve(additional)
            .map_err(|_| CompilerError::AllocationFailed)?;
        rendered.push_str(&diagnostic);
        rendered.push_str("\n\n");
    }
    Ok(rendered)
}

fn render_diagnostics_into_with_request<'request, 'source>(
    request: &'request CompilerRequest,
    session: &'source Session,
    found: &'source [wizc::api::FileDiagnostic],
    output: &mut wizc::compiler_control::CompilerAnswer<'request>,
) -> Result<(), CompilerError> {
    let mut current: Option<wizc::diagnostics::SourceWithRequest<'request, 'source>> = None;
    let mut current_file = "";
    for entry in found {
        request.work(1)?;
        let changed = current.is_none() || !request.text_eq(current_file, &entry.file)?;
        if changed {
            if let Some(prepared) = current.take() {
                prepared.retire()?;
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
        prepared.render_into(&entry.diagnostic, output)?;
        output.push_str("\n\n")?;
    }
    if let Some(prepared) = current {
        prepared.retire()?;
    }
    request.poll()
}
