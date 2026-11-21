use std::path::Path;
use std::process::ExitCode;

use super::run::{warn_unconfined_child, warn_unconfined_native};
use super::{ExecutionArgs, Format, allowance_error, audit, fail, stdio};

pub(super) fn repl(
    allow: &[String],
    deny_all: bool,
    execution: &ExecutionArgs,
    audit: Option<&Path>,
) -> ExitCode {
    let profile = match execution.profile() {
        Ok(profile) => profile,
        Err(error) => return fail(Format::Human, error),
    };
    let opened = wizc::repl::Repl::with_grants_and_profile(allow, deny_all, profile)
        .and_then(|repl| repl.permits("process").map(|process| (repl, process)));
    match opened {
        Ok((repl, process)) => {
            warn_unconfined_child(repl.allowance().mode(), process);
            warn_unconfined_native(repl.allowance().natives());
            let mut repl = if audit.is_some() {
                repl.audited()
            } else {
                repl
            };
            let code = stdio(|mut input, output| wizc::repl::run(&mut repl, &mut input, output));
            match audit {
                Some(path) => finish_audit(&mut repl, path, code),
                None => code,
            }
        }
        Err(wizc::repl::ReplError::Allowance(error)) => {
            eprintln!("error: {}", allowance_error(&error));
            ExitCode::FAILURE
        }
        Err(wizc::repl::ReplError::Compiler(error)) => fail(Format::Human, error),
        Err(wizc::repl::ReplError::Rejected(error)) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn finish_audit(repl: &mut wizc::repl::Repl, path: &Path, code: ExitCode) -> ExitCode {
    let written = repl
        .audit_report()
        .map_err(super::Failure::from)
        .and_then(|report| report.map_or(Ok(()), |report| audit::write(path, &report)));
    match written {
        Ok(()) => code,
        Err(failure) => {
            eprintln!("error: audit report: {}", super::FailureMessage(&failure));
            ExitCode::FAILURE
        }
    }
}
