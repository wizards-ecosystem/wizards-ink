use std::path::Path;
use std::process::ExitCode;

use wizc::api::{RetireWithRequest, Session};
use wizc::check::Checked;
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::interp::ModuleUnit;
use wizc::project::{self, FormatSource, ModuleData};

use super::{
    Failure, Format, compiler, console, exit_code, fail, fail_request, open_session,
    open_session_with_request,
};

pub(super) struct Analyzed {
    pub(super) modules: Vec<ModuleData>,
    pub(super) checked: std::sync::Arc<Checked>,
}

impl From<Session> for Analyzed {
    fn from(session: Session) -> Self {
        Self {
            modules: session.modules,
            checked: session.checked,
        }
    }
}

/// The session, and what `wzi capabilities` reports for it when an audit's `static` needs it ([ADR-0187]).
pub(super) fn analyze(
    file: Option<&Path>,
    format: Format,
    offline: bool,
    audited: bool,
) -> Result<(Session, Option<wizc::authority::Manifest>), ExitCode> {
    let session = open_session(file, format, offline)?;
    let manifest = audited
        .then(|| wizc::authority::manifest(&session))
        .transpose()
        .map_err(|error| fail(format, error))?;
    Ok((session, manifest))
}

pub(super) fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|module| module.unit()).collect()
}

#[derive(Clone, Copy)]
pub(super) enum Target<'input> {
    Standard,
    Project {
        file: Option<&'input Path>,
        offline: bool,
    },
}

fn open_standard(request: &CompilerRequest) -> Result<Session, Failure> {
    let session = Session::open_standard_with_request(request)?;
    let invalid = |message| Failure::Message {
        code: "invalid-toolchain",
        message,
    };
    let library = wizhost::toolchain_root()
        .map_err(invalid)?
        .join("lib/wizzy");
    if !library
        .try_exists()
        .map_err(|error| invalid(error.to_string()))?
    {
        return Ok(session);
    }
    let standard = library.join("std");
    let files =
        project::discover_format_sources_with_request(request, std::slice::from_ref(&standard))?;
    let files = FormatSource::transfer_collection_with_request(request, files)?;
    if files.len() != session.modules.len() {
        return Err(invalid(
            "the installed standard library has a different set of sources".into(),
        ));
    }
    for module in &session.modules {
        let name = module.name.strip_prefix("std.").unwrap_or("prelude");
        let expected = standard.join(format!("{name}.wzi"));
        let Some(file) = files.iter().find_map(|source| {
            source
                .file
                .as_ref()
                .ok()
                .filter(|file| file.target == expected)
        }) else {
            return Err(invalid(format!("cannot read {}", expected.display())));
        };
        if !request.text_eq(&file.text, &module.source)? {
            return Err(invalid(format!(
                "{} differs from the compiler's source",
                expected.display()
            )));
        }
    }
    for source in files {
        let (display, file) = source.into_parts_with_request(request)?;
        let (path, text) = file?.into_parts_with_request(request)?;
        display.retire_with_request(request)?;
        path.retire_with_request(request)?;
        text.retire_with_request(request)?;
    }
    Ok(session)
}

pub(super) fn check(
    profile: CompilerProfile,
    target: Target<'_>,
    format: Format,
    deny_warnings: bool,
) -> ExitCode {
    let request = CompilerRequest::new(profile);
    let (name, opened) = match target {
        Target::Standard => (Path::new("std"), open_standard(&request)),
        Target::Project { file, offline } => (
            file.unwrap_or(Path::new(".")),
            open_session_with_request(&request, file, offline).map_err(Failure::from),
        ),
    };
    let session = match opened {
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
                    output
                        .stdout()
                        .push_format(format_args!("{}: ok\n", name.display()))?;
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
    console::exit(output.print(), exit_code(clean))
}

// One prepared source per file: preparing one costs the length of the file, and diagnostics arrive grouped by file.
pub(super) fn render_diagnostics_into_with_request<'request, 'source>(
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
