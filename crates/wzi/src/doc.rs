use std::path::Path;
use std::process::ExitCode;

use super::{Format, fail, open_session, output, report_diagnostics};

pub(super) fn doc(file: Option<&Path>, out: Option<&Path>, private: bool, json: bool) -> ExitCode {
    let session = match open_session(file, Format::of(json)) {
        Ok(session) => session,
        Err(code) => return code,
    };
    let found = match session.diagnostics() {
        Ok(found) => found,
        Err(error) => return fail(Format::of(json), error),
    };
    if found
        .iter()
        .any(|entry| entry.diagnostic.severity == wizc::diagnostics::Severity::Error)
    {
        if let Err(error) = report_diagnostics(&session, &found, Format::of(json)) {
            return fail(Format::of(json), error);
        }
        return ExitCode::FAILURE;
    }
    if !json && let Err(error) = report_diagnostics(&session, &found, Format::Human) {
        return fail(Format::Human, error);
    }
    let visibility = if private {
        wizc::docgen::Visibility::IncludingPrivate
    } else {
        wizc::docgen::Visibility::PublicOnly
    };
    let page = if json {
        let modules = wizc::docgen::collect(&session, visibility);
        let mut text = serde_json::to_string_pretty(&serde_json::json!({
            "diagnostics": found,
            "modules": modules,
        }))
        .expect("documentation serializes");
        text.push('\n');
        text
    } else {
        wizc::docgen::render(&session, visibility)
    };
    let Some(path) = out else {
        print!("{page}");
        return ExitCode::SUCCESS;
    };
    match output::publish(path, page.as_bytes(), None) {
        Ok(publication) => {
            publication.report();
            println!("{}", path.display());
            ExitCode::SUCCESS
        }
        Err(failure) => fail(Format::of(json), failure),
    }
}
