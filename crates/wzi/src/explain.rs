use std::path::Path;
use std::process::ExitCode;

use super::{Failure, Format, exit_code, fail};
use wizhost::console::{self, WriteFailure, eoutln, out, outln};

pub(super) fn explain_memory(file: Option<&Path>, json: bool, offline: bool) -> ExitCode {
    let (session, _) = match super::open_clean_session(file, Format::of(json), offline) {
        Ok(opened) => opened,
        Err(code) => return code,
    };
    let explained = match wizc::memory::explain(&session) {
        Ok(explained) => explained,
        Err(wizc::memory::ExplainError::Compiler(error)) => {
            return fail(Format::of(json), error);
        }
        Err(wizc::memory::ExplainError::Execution(error)) => {
            return fail(
                Format::of(json),
                Failure::Message {
                    code: "execution-preparation",
                    message: error.to_string(),
                },
            );
        }
    };
    let written = if json {
        outln!(
            "{}",
            serde_json::to_string_pretty(&explained).expect("memory report serializes")
        )
    } else {
        out!("{}", wizc::memory::render(&explained))
    };
    console::exit(written, ExitCode::SUCCESS)
}

pub(super) fn explain(code: Option<&str>, list: bool, json: bool) -> ExitCode {
    if list {
        let codes = match wizc::explain::explained() {
            Ok(codes) => codes,
            Err(error) => return fail(Format::of(json), error),
        };
        return console::exit(list_codes(&codes, json), ExitCode::SUCCESS);
    }
    let Some(code) = code else {
        return console::exit(
            eoutln!(
                "error: which code? `wzi explain --list` shows the ones with a long-form answer"
            ),
            ExitCode::FAILURE,
        );
    };
    if json {
        return console::exit(
            outln!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "code": code,
                    "explanation": wizc::explain::explain(code),
                }))
                .expect("explanation serializes")
            ),
            exit_code(wizc::explain::explain(code).is_some()),
        );
    }
    let Some(text) = wizc::explain::explain(code) else {
        return console::exit(
            eoutln!(
                "error: no long-form explanation for `{code}` yet: `wzi explain --list` shows the codes that have one"
            ),
            ExitCode::FAILURE,
        );
    };
    console::exit(outln!("{code}\n\n{text}"), ExitCode::SUCCESS)
}

fn list_codes(codes: &[&str], json: bool) -> Result<(), WriteFailure> {
    if json {
        return outln!(
            "{}",
            serde_json::to_string_pretty(&codes).expect("codes serialize")
        );
    }
    for code in codes {
        outln!("{code}")?;
    }
    Ok(())
}
