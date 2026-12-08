//! `triage program TARGET CRASH OUT` writes the program a choice target's crash generates and prints the first line
//! of how it fails; `triage judge TARGET HEADLINE FILE` exits 0 while FILE still fails with that line, as the
//! interestingness test `wzi reduce` runs.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["program", target, crash, out] => program(target, crash, out),
        ["judge", target, headline, file] => judge(target, headline, file),
        _ => {
            eprintln!("usage: triage program TARGET CRASH OUT | triage judge TARGET HEADLINE FILE");
            ExitCode::from(2)
        }
    }
}

fn program(target: &str, crash: &str, out: &str) -> ExitCode {
    let data = match std::fs::read(crash) {
        Ok(data) => data,
        Err(error) => return refuse(&format!("{crash}: {error}")),
    };
    let Some(source) = wizards_ink_fuzz::generated_program(target, &data) else {
        return refuse(&format!("{target} does not generate programs"));
    };
    if let Err(error) = std::fs::write(out, &source) {
        return refuse(&format!("{out}: {error}"));
    }
    let Some(headline) = failure(target, &source) else {
        eprintln!("{out} holds: the crash does not reproduce from its program");
        return ExitCode::FAILURE;
    };
    println!("{headline}");
    ExitCode::SUCCESS
}

fn judge(target: &str, headline: &str, file: &str) -> ExitCode {
    match std::fs::read_to_string(file) {
        Ok(source) if failure(target, &source).as_deref() == Some(headline) => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(error) => refuse(&format!("{file}: {error}")),
    }
}

/// The first line of how `source` breaks the target's invariant: its report, or the message of a panic on the way.
fn failure(target: &str, source: &str) -> Option<String> {
    let check = wizards_ink_fuzz::source_check(target)?;
    let report = match catch_unwind(AssertUnwindSafe(|| check(source))) {
        Ok(Ok(())) => return None,
        Ok(Err(report)) => report,
        Err(payload) => payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| {
                payload
                    .downcast_ref::<&str>()
                    .map(|text| (*text).to_owned())
            })
            .unwrap_or_else(|| "a panic without a message".to_owned()),
    };
    Some(report.lines().next().unwrap_or_default().to_owned())
}

fn refuse(message: &str) -> ExitCode {
    eprintln!("error: {message}");
    ExitCode::from(2)
}
