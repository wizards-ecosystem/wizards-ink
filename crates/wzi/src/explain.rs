use std::path::Path;
use std::process::ExitCode;

use super::{Failure, Format, fail, open_session, report_diagnostics};

pub(super) fn explain_memory(file: Option<&Path>, json: bool) -> ExitCode {
    let session = match open_session(file, Format::of(json)) {
        Ok(session) => session,
        Err(code) => return code,
    };
    // What the engine decided is only meaningful for a program that checks:
    // there is no compiled code to read decisions out of otherwise.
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
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&explained).expect("decisions serialize")
        );
    } else {
        print!("{}", wizc::memory::render(&explained));
    }
    ExitCode::SUCCESS
}

pub(super) fn explain(code: Option<&str>, list: bool, json: bool) -> ExitCode {
    if list {
        let codes = match wizc::explain::explained() {
            Ok(codes) => codes,
            Err(error) => return fail(Format::of(json), error),
        };
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&codes).expect("codes serialize")
            );
        } else {
            for code in codes {
                println!("{code}");
            }
        }
        return ExitCode::SUCCESS;
    }
    let Some(code) = code else {
        eprintln!("error: which code? `wzi explain --list` shows the ones with a long-form answer");
        return ExitCode::FAILURE;
    };
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "code": code,
                "explanation": wizc::explain::explain(code),
            }))
            .expect("explanation serializes")
        );
        return if wizc::explain::explain(code).is_some() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    match wizc::explain::explain(code) {
        Some(text) => {
            println!("{code}\n\n{text}");
            ExitCode::SUCCESS
        }
        None => {
            eprintln!(
                "error: no long-form explanation for `{code}` yet: `wzi explain --list` shows the codes that have one"
            );
            ExitCode::FAILURE
        }
    }
}
