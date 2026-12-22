use std::path::Path;
use std::process::ExitCode;

use super::{Format, edit, fail, open_clean_session};
use wizhost::console::{self, out, outln};

pub(super) fn doc(
    file: Option<&Path>,
    out: Option<&Path>,
    private: bool,
    format: Format,
    offline: bool,
) -> ExitCode {
    let (session, found) = match open_clean_session(file, format, offline) {
        Ok(opened) => opened,
        Err(code) => return code,
    };
    let visibility = if private {
        wizc::docgen::Visibility::IncludingPrivate
    } else {
        wizc::docgen::Visibility::PublicOnly
    };
    let page = if matches!(format, Format::Json) {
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
        return console::exit(out!("{page}"), ExitCode::SUCCESS);
    };
    match edit::publish(path, page.as_bytes(), None) {
        Ok(()) => console::exit(outln!("{}", path.display()), ExitCode::SUCCESS),
        Err(failure) => fail(format, failure),
    }
}
