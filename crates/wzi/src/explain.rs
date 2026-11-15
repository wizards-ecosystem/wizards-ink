use std::path::Path;
use std::process::ExitCode;

use super::{Failure, Format, exit_code, fail};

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
        return exit_code(wizc::explain::explain(code).is_some());
    }
    let Some(text) = wizc::explain::explain(code) else {
        eprintln!(
            "error: no long-form explanation for `{code}` yet: `wzi explain --list` shows the codes that have one"
        );
        return ExitCode::FAILURE;
    };
    println!("{code}\n\n{text}");
    ExitCode::SUCCESS
}
