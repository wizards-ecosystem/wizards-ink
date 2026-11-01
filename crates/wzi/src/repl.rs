use std::process::ExitCode;

use super::{ExecutionArgs, Format, allowance_error, fail, stdio};

pub(super) fn repl(allow: &[String], deny_all: bool, execution: &ExecutionArgs) -> ExitCode {
    let profile = match execution.profile() {
        Ok(profile) => profile,
        Err(error) => return fail(Format::Human, error),
    };
    match wizc::repl::Repl::with_grants_and_profile(allow, deny_all, profile) {
        Ok(repl) => stdio(|mut input, output| wizc::repl::run(repl, &mut input, output)),
        Err(wizc::repl::ReplError::Allowance(error)) => {
            eprintln!("{}", allowance_error(&error));
            ExitCode::FAILURE
        }
        Err(wizc::repl::ReplError::Compiler(error)) => fail(Format::Human, error),
        Err(wizc::repl::ReplError::Rejected(error)) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
