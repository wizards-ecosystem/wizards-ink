//! The hosts a Wizzy toolchain installs beside its compiler: they run, test, build and store what a
//! frontend hands them, and depend on no frontend.
#![deny(clippy::print_stdout, clippy::print_stderr)]
#![warn(clippy::unwrap_used)]

pub mod audit;
pub mod console;
pub mod fault_matrix;
pub mod launch;
mod observations;
pub mod plugin;
pub mod portable;
pub mod registry;
pub mod run;
pub mod testing;
pub mod transaction;
pub mod trees;

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use wizexec::execution::{ConfigurationError, ExecutionOptions, ExecutionProfile};

use console::WriteFailure;

#[cfg(not(feature = "rehearsal-level"))]
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
// A build that reads the test-only level says so wherever its version is shown.
#[cfg(feature = "rehearsal-level")]
pub const VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (rehearsal-level: test-only, never shipped)"
);

/// Why something a frontend asked about `path` was refused; `message` carries the code and the path.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct Refusal {
    pub code: &'static str,
    pub path: String,
    pub message: String,
}

impl Refusal {
    pub fn new(code: &'static str, path: &str, why: fmt::Arguments<'_>) -> Self {
        Self {
            code,
            path: path.to_string(),
            message: format!("{code}: {path}: {why}"),
        }
    }
}

/// The charge of a tree operation no compiler request accounts for.
pub fn unmetered(_: u64) -> Result<(), Refusal> {
    Ok(())
}

/// Why a host could not do its job.
#[derive(Debug)]
pub enum Failure {
    Message { code: &'static str, message: String },
    Output(WriteFailure),
}

impl Failure {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Message { code, .. } => code,
            Self::Output(_) => "output-failed",
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message { message, .. } => formatter.write_str(message),
            Self::Output(failure) => failure.fmt(formatter),
        }
    }
}

impl From<WriteFailure> for Failure {
    fn from(failure: WriteFailure) -> Self {
        Self::Output(failure)
    }
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        Self::Message {
            code: refusal.code,
            message: refusal.message,
        }
    }
}

impl From<transaction::Failure> for Failure {
    fn from(failure: transaction::Failure) -> Self {
        Self::Message {
            code: failure.code,
            message: failure.message,
        }
    }
}

impl From<ConfigurationError> for Failure {
    fn from(error: ConfigurationError) -> Self {
        Self::Message {
            code: "execution-configuration",
            message: error.to_string(),
        }
    }
}

pub fn fail(json: bool, failure: impl Into<Failure>) -> ExitCode {
    let written = match failure.into() {
        Failure::Output(failure) => return failure.exit_code(),
        Failure::Message { code, message } if json => {
            let report = serde_json::json!({"error": {"code": code, "message": message}});
            outln!("{report:#}")
        }
        Failure::Message { message, .. } => eoutln!("error: {message}"),
    };
    console::exit(written, ExitCode::FAILURE)
}

#[derive(Debug, clap::Args)]
pub struct ExecutionArgs {
    /// Maximum simultaneous guest calls per task
    #[arg(long, default_value_t = ExecutionOptions::DEFAULT_MAX_CALL_DEPTH, value_parser = parse_call_depth)]
    max_call_depth: u32,
    /// Maximum guest memory in bytes
    #[arg(long, default_value_t = ExecutionOptions::DEFAULT_MAX_MEMORY, value_parser = parse_max_memory)]
    max_memory: u64,
}

impl ExecutionArgs {
    pub fn profile(&self) -> Result<ExecutionProfile, Failure> {
        Ok(ExecutionOptions {
            max_call_depth: self.max_call_depth,
            max_memory: self.max_memory,
        }
        .validate()?)
    }
}

pub fn parse_call_depth(text: &str) -> Result<u32, String> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("max-call-depth must be a nonnegative decimal u32".to_string());
    }
    text.parse()
        .map_err(|_| "max-call-depth must be a nonnegative decimal u32".to_string())
}

fn parse_max_memory(text: &str) -> Result<u64, String> {
    let invalid = || {
        format!(
            "max-memory must be a nonnegative decimal u64 from 0 through {}",
            ExecutionOptions::MAX_SUPPORTED_MEMORY
        )
    };
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    let memory = text.parse().map_err(|_| invalid())?;
    if memory > ExecutionOptions::MAX_SUPPORTED_MEMORY {
        return Err(invalid());
    }
    Ok(memory)
}

/// The directory above the one that holds this executable.
pub fn toolchain_root() -> Result<PathBuf, String> {
    let wzi = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|error| format!("cannot locate this wzi: {}", wizexec::io::io_reason(&error)))?;
    wzi.parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| format!("{} is not inside a toolchain", wzi.display()))
}

pub fn exit_code(succeeded: bool) -> ExitCode {
    if succeeded {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

pub fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}
