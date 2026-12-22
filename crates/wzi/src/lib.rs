#![warn(clippy::unwrap_used)]
#![deny(clippy::print_stdout, clippy::print_stderr)]
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

mod audit;
mod authority;
mod check;
mod compiler;
mod console;
mod doc;
mod edit;
mod explain;
mod fix;
mod fmt;
mod host;
mod interface;
mod lsp;
mod mcp;
mod merge;
mod observations;
mod package;
mod query;
mod reduce;
mod repl;
mod run;
mod scaffold;
mod serve;
mod skill;
mod testing;
pub mod transaction;
mod wire;

pub use host::host;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use wizc::api::{RetireWithRequest, Session};
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::project;
use wizexec::execution::{ConfigurationError, ExecutionOptions, ExecutionProfile};

use authority::{authority_transition, capabilities, effects};
use check::{Analyzed, analyze, check, render_diagnostics_into_with_request, units};
use compiler::CompilerArgs;
use console::{WriteFailure, outln};
use doc::doc;
use edit::{CommitChange, commit_changes};
use explain::{explain, explain_memory};
use fix::fix;
use fmt::fmt;
use interface::{def_hash, diff_certificate, interface, interface_diff};
use merge::merge;
use repl::repl;
use run::{Emit, RunSettings, allowance_error, build, locked_sources, run};
use scaffold::new_project;
use testing::{TestRun, test};

#[cfg(not(feature = "rehearsal-level"))]
const VERSION: &str = env!("CARGO_PKG_VERSION");
// A build that reads the test-only level says so wherever its version is shown.
#[cfg(feature = "rehearsal-level")]
const VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (rehearsal-level: test-only, never shipped)"
);

#[derive(Parser)]
#[command(name = "wzi", version = VERSION, about = "The Wizzy language toolchain")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

const OFFLINE: &str =
    "Never reach a registry: a dependency that is not in `.wzi/cache` is `not-cached`";

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Format {
    Human,
    Json,
    /// SARIF 2.1.0, for GitHub code scanning and CI interop
    Sarif,
}

impl Format {
    fn of(json: bool) -> Self {
        if json { Self::Json } else { Self::Human }
    }
}

/// Why the tool could not do the job, as data ([docs/design/tooling.md] rule 1).
enum Failure {
    Message { code: &'static str, message: String },
    Compiler(CompilerError),
    Output(WriteFailure),
}

impl Failure {
    fn code(&self) -> &'static str {
        match self {
            Self::Message { code, .. } => code,
            Self::Compiler(error) => error.code(),
            Self::Output(_) => "output-failed",
        }
    }

    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        match self {
            Self::Message { message, .. } => message.retire_with_request(request),
            Self::Compiler(CompilerError::Load(error)) => match request.poll() {
                Ok(()) => error.retire_with_request(request),
                Err(sticky) => {
                    drop(error);
                    Err(sticky)
                }
            },
            Self::Compiler(error) => {
                drop(error);
                match request.poll() {
                    Err(sticky) => Err(sticky),
                    Ok(()) => Err(request.fail(CompilerError::Invalidated)),
                }
            }
            Self::Output(_) => request.poll(),
        }
    }
}

impl From<CompilerError> for Failure {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl From<WriteFailure> for Failure {
    fn from(failure: WriteFailure) -> Self {
        Self::Output(failure)
    }
}

impl From<project::LoadError> for Failure {
    fn from(error: project::LoadError) -> Self {
        Self::Message {
            code: error.code,
            message: error.message,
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

struct FailureData<'failure>(&'failure Failure);

impl serde::Serialize for FailureData<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct as _;

        match self.0 {
            Failure::Message { code, message } => {
                let mut failure = serializer.serialize_struct("Failure", 2)?;
                failure.serialize_field("code", code)?;
                failure.serialize_field("message", message)?;
                failure.end()
            }
            Failure::Compiler(CompilerError::Load(error)) => {
                let mut failure = serializer.serialize_struct("Failure", 2)?;
                failure.serialize_field("code", error.code)?;
                failure.serialize_field("message", &error.message)?;
                failure.end()
            }
            Failure::Compiler(error) => error.serialize(serializer),
            Failure::Output(output) => {
                let mut failure = serializer.serialize_struct("Failure", 2)?;
                failure.serialize_field("code", self.0.code())?;
                failure.serialize_field("message", &output.to_string())?;
                failure.end()
            }
        }
    }
}

struct FailureMessage<'failure>(&'failure Failure);

impl std::fmt::Display for FailureMessage<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Failure::Message { message, .. } => formatter.write_str(message),
            Failure::Compiler(error) => error.fmt(formatter),
            Failure::Output(failure) => failure.fmt(formatter),
        }
    }
}

#[derive(serde::Serialize)]
struct FailureReport<'error> {
    error: FailureData<'error>,
}

enum PreparedFailure {
    Output(compiler::PreparedOutput),
    Sarif(String),
}

impl PreparedFailure {
    fn print(self) -> Result<(), WriteFailure> {
        match self {
            Self::Output(output) => output.print(),
            Self::Sarif(output) => outln!("{output}"),
        }
    }
}

#[derive(clap::Args)]
struct ExecutionArgs {
    /// Maximum simultaneous guest calls per task
    #[arg(long, default_value_t = ExecutionOptions::DEFAULT_MAX_CALL_DEPTH, value_parser = parse_call_depth)]
    max_call_depth: u32,
    /// Maximum guest memory in bytes
    #[arg(long, default_value_t = ExecutionOptions::DEFAULT_MAX_MEMORY, value_parser = parse_max_memory)]
    max_memory: u64,
}

impl ExecutionArgs {
    fn profile(&self) -> Result<ExecutionProfile, ConfigurationError> {
        ExecutionOptions {
            max_call_depth: self.max_call_depth,
            max_memory: self.max_memory,
        }
        .validate()
    }
}

#[derive(Subcommand)]
enum Command {
    /// Check a file and its imports: lexical, syntax, and type checks
    Check {
        #[command(flatten)]
        compiler: CompilerArgs,
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        /// How to render the diagnostics
        #[arg(long, value_enum, default_value = "human")]
        format: Format,
        /// Fail on warnings too: a `???` left in the code is not done
        #[arg(long)]
        deny_warnings: bool,
        #[arg(long, help = OFFLINE)]
        offline: bool,
        /// Check the toolchain's standard library itself, every body included
        #[arg(long, conflicts_with = "file")]
        std: bool,
    },
    /// Show what a program is allowed to do, computed from its effects
    Capabilities {
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        /// Emit the report as JSON
        #[arg(long)]
        json: bool,
        /// Print what each evidence class checks instead of reporting a program
        #[arg(long, conflicts_with_all = ["file", "json"])]
        explain_evidence: bool,
        #[arg(long, help = OFFLINE)]
        offline: bool,
    },
    /// Run a program's `fn main()`
    Run {
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        /// Seed every `std.random` draw
        #[arg(long)]
        seed: Option<u64>,
        /// Write source-linked runtime observations and a human latency summary
        #[arg(long)]
        observations: Option<PathBuf>,
        #[command(flatten)]
        execution: ExecutionArgs,
        /// Shrink what the program may do: `--allow io --allow fs.read`.
        /// A grant is a namespace, so `--allow fs` covers both halves of it.
        #[arg(long)]
        allow: Vec<String>,
        /// Grant nothing at all
        #[arg(long)]
        deny_all: bool,
        /// Write a run report of the authority the program used to this new file
        #[arg(long)]
        audit: Option<PathBuf>,
        /// Program arguments, after `--` (read via std.env)
        #[arg(last = true)]
        args: Vec<String>,
        #[arg(long, help = OFFLINE)]
        offline: bool,
    },
    /// Build a native executable, portable bytecode image or core WebAssembly module
    Build {
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        /// New output path; an existing destination is never replaced
        #[arg(long, short)]
        output: PathBuf,
        /// What to write
        #[arg(long, value_enum, default_value = "exe")]
        emit: Emit,
        /// Maximum simultaneous guest calls per task in the executable
        #[arg(long, value_parser = parse_call_depth)]
        max_call_depth: Option<u32>,
        /// Shrink what the executable may do, as for `run`
        #[arg(long)]
        allow: Vec<String>,
        /// Grant the executable nothing at all
        #[arg(long)]
        deny_all: bool,
        #[arg(long, help = OFFLINE)]
        offline: bool,
    },
    /// Run test blocks: of one file, or of the whole project
    Test {
        #[command(flatten)]
        run: TestRun,
    },
    /// Scaffold a new Wizzy project
    New { name: String },
    /// The agent skill for writing Wizzy, as this toolchain carries it
    Skill {
        #[command(subcommand)]
        command: skill::Command,
    },
    #[command(flatten)]
    Package(package::Package),
    /// Apply the compiler's machine-applicable fixes: above all, `uses` clauses
    Fix {
        #[command(flatten)]
        compiler: CompilerArgs,
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        /// Report what would change instead of rewriting
        #[arg(long)]
        check: bool,
        /// Move the project to this language level, its manifest and modules in one commit
        #[arg(long, value_name = "LEVEL")]
        to: Option<String>,
        /// Emit the fixed and withheld files as JSON
        #[arg(long)]
        json: bool,
        #[arg(long, help = OFFLINE)]
        offline: bool,
    },
    /// Show the effect tree of a program: what every function can do
    Effects {
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        /// Emit the effect tree and the diagnostics as JSON
        #[arg(long)]
        json: bool,
        #[arg(long, help = OFFLINE)]
        offline: bool,
    },
    /// Compare declaration authority with a replacement source that is never published
    AuthorityTransition {
        #[command(flatten)]
        transition: authority::Transition,
    },
    /// Show every public item with its signature, `uses` ceiling, inferred `fip` clause and hash
    Interface {
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        /// Emit the public items as JSON
        #[arg(long)]
        json: bool,
        #[arg(long, help = OFFLINE)]
        offline: bool,
    },
    /// Compare two programs' public interfaces: one verdict and which clause moved
    #[command(name = "interface-diff")]
    InterfaceDiff {
        /// Entry file of the earlier program
        base: PathBuf,
        /// Entry file of the later program
        file: PathBuf,
        /// Emit the verdict and each moved clause as JSON
        #[arg(long)]
        json: bool,
        #[arg(long, help = OFFLINE)]
        offline: bool,
    },
    /// Bound what a change between two programs can do
    #[command(name = "diff-certificate")]
    DiffCertificate {
        /// Entry file of the earlier program
        base: PathBuf,
        /// Entry file of the later program
        file: PathBuf,
        /// Emit the certificate as JSON
        #[arg(long)]
        json: bool,
        #[arg(long, help = OFFLINE)]
        offline: bool,
    },
    /// Show the content hash of every declaration
    #[command(name = "def-hash")]
    DefHash {
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        /// Emit the hashes as JSON
        #[arg(long)]
        json: bool,
        #[arg(long, help = OFFLINE)]
        offline: bool,
    },
    /// Render `///` documentation to one self-contained HTML page
    Doc {
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        /// Where to write it; prints to stdout when omitted
        #[arg(long, short)]
        out: Option<PathBuf>,
        /// Include what a module keeps to itself
        #[arg(long)]
        private: bool,
        /// Emit what the page renders, as JSON
        #[arg(long)]
        json: bool,
        #[arg(long, help = OFFLINE)]
        offline: bool,
    },
    /// Show what the memory engine decided: what is moved rather than copied
    #[command(name = "explain-memory")]
    ExplainMemory {
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        /// Emit the decisions as JSON
        #[arg(long)]
        json: bool,
        #[arg(long, help = OFFLINE)]
        offline: bool,
    },
    /// Resolve a merge conflict that is only about `uses` clauses
    ///
    /// Install it with:
    ///   git config merge.wzi.driver "wzi merge %O %A %B %A"
    ///   echo "*.wzi merge=wzi" >> .gitattributes
    Merge {
        /// The common ancestor
        base: PathBuf,
        /// This side, and where the result is written unless `out` says otherwise
        ours: PathBuf,
        /// The other side
        theirs: PathBuf,
        /// Where to write the merged file
        out: Option<PathBuf>,
    },
    /// Show the language levels this toolchain reads, the current one first
    Levels {
        /// Emit `current`, `previous` and `supported` as JSON
        #[arg(long)]
        json: bool,
    },
    /// Explain a diagnostic code at length
    Explain {
        /// A diagnostic code, such as `missing-effect`
        code: Option<String>,
        /// List every code that has a long-form explanation
        #[arg(long)]
        list: bool,
        /// Emit the explanation, or the list, as JSON
        #[arg(long)]
        json: bool,
    },
    /// An interactive session on the bytecode VM
    Repl {
        #[command(flatten)]
        execution: ExecutionArgs,
        /// Shrink what the session may do, exactly as for `run`: an entry
        /// that would need more than the grant is refused before it runs
        #[arg(long)]
        allow: Vec<String>,
        /// Grant nothing at all
        #[arg(long)]
        deny_all: bool,
        /// Write a run report of the authority the session used to this new file at its end
        #[arg(long)]
        audit: Option<PathBuf>,
    },
    /// Answer compiler queries over stdio: one JSON object per line
    Serve {
        #[command(flatten)]
        compiler: CompilerArgs,
    },
    /// Ask the compiler about types, members, definitions or typed holes
    #[command(
        long_about = "Ask about saved Wizzy source and print the compiler's answer as JSON.\n\n\
        Use `wzi query holes` in a project, or `wzi query hover --file main.wzi --line 3 --column 5`. \
        Positions use the numbers shown by `wzi check`. Queries read local files and cached packages."
    )]
    Query(query::Args),
    /// Speak the Language Server Protocol over stdio
    Lsp {
        #[command(flatten)]
        compiler: CompilerArgs,
    },
    /// Speak the Model Context Protocol over stdio, for agents
    Mcp {
        #[command(flatten)]
        compiler: CompilerArgs,
        /// Answer only about files under this directory; a path outside it
        /// is refused rather than read
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
    /// Format source files in the one canonical style
    Fmt {
        #[command(flatten)]
        compiler: CompilerArgs,
        /// Files or directories; defaults to `src/` and `tests/` of this project
        paths: Vec<PathBuf>,
        /// Report which files would change instead of rewriting them
        #[arg(long)]
        check: bool,
        /// Emit the files that changed, or would change, as JSON
        #[arg(long)]
        json: bool,
    },
    /// Shrink a program to the smallest one a test still finds interesting
    Reduce {
        #[command(flatten)]
        reduce: reduce::Reduction,
    },
}

#[expect(clippy::too_many_lines, reason = "one arm for each command")]
pub fn cli() -> ExitCode {
    match Cli::parse().command {
        Command::Check {
            compiler,
            file,
            format,
            deny_warnings,
            offline,
            std,
        } => check(
            compiler.profile(),
            if std {
                check::Target::Standard
            } else {
                check::Target::Project {
                    file: file.as_deref(),
                    offline,
                }
            },
            format,
            deny_warnings,
        ),
        Command::Run {
            file,
            seed,
            allow,
            deny_all,
            args,
            execution,
            observations,
            audit,
            offline,
        } => run(
            file.as_deref(),
            args,
            &allow,
            deny_all,
            RunSettings {
                seed,
                execution,
                observation_directory: observations.as_deref(),
                audit: audit.as_deref(),
                offline,
            },
        ),
        Command::Build {
            file,
            output,
            emit,
            max_call_depth,
            allow,
            deny_all,
            offline,
        } => build(
            file.as_deref(),
            &output,
            emit,
            &allow,
            deny_all,
            max_call_depth,
            offline,
        ),
        Command::Capabilities {
            explain_evidence: true,
            ..
        } => console::exit(
            outln!("{}", wizc::foreign::evidence::explain()),
            ExitCode::SUCCESS,
        ),
        Command::Capabilities {
            file,
            json,
            offline,
            ..
        } => capabilities(file.as_deref(), json, offline),
        Command::Test { run } => test(&run),
        Command::New { name } => new_project(&name),
        Command::Skill { command } => command.run(),
        Command::Package(command) => command.run(),
        Command::Fmt {
            compiler,
            paths,
            check,
            json,
        } => fmt(compiler.profile(), &paths, check, json),
        Command::Fix {
            compiler,
            file,
            check,
            to,
            json,
            offline,
        } => fix(
            compiler.profile(),
            file.as_deref(),
            check,
            to.as_deref(),
            Format::of(json),
            offline,
        ),
        Command::Effects {
            file,
            json,
            offline,
        } => effects(file.as_deref(), json, offline),
        Command::AuthorityTransition { transition } => authority_transition(&transition),
        Command::Interface {
            file,
            json,
            offline,
        } => interface(file.as_deref(), json, offline),
        Command::InterfaceDiff {
            base,
            file,
            json,
            offline,
        } => interface_diff(&base, &file, json, offline),
        Command::DiffCertificate {
            base,
            file,
            json,
            offline,
        } => diff_certificate(&base, &file, json, offline),
        Command::DefHash {
            file,
            json,
            offline,
        } => def_hash(file.as_deref(), json, offline),
        Command::Doc {
            file,
            out,
            private,
            json,
            offline,
        } => doc(
            file.as_deref(),
            out.as_deref(),
            private,
            Format::of(json),
            offline,
        ),
        Command::ExplainMemory {
            file,
            json,
            offline,
        } => explain_memory(file.as_deref(), json, offline),
        Command::Merge {
            base,
            ours,
            theirs,
            out,
        } => merge(&base, &ours, &theirs, out.as_deref()),
        Command::Explain { code, list, json } => explain(code.as_deref(), list, json),
        Command::Levels { json } => levels(json),
        Command::Repl {
            allow,
            deny_all,
            execution,
            audit,
        } => repl(&allow, deny_all, &execution, audit.as_deref()),
        Command::Serve { compiler } => stdio(|mut input, output| {
            serve::run_with_profile(compiler.profile(), &mut input, output)
        }),
        Command::Query(args) => args.run(),
        Command::Lsp { compiler } => {
            stdio(|input, output| lsp::run_with_profile(compiler.profile(), input, output))
        }
        Command::Mcp { compiler, root } => stdio(|mut input, output| {
            mcp::run_with_profile(compiler.profile(), &root, &mut input, output)
        }),
        Command::Reduce { reduce } => reduce::reduce(&reduce),
    }
}

fn levels(json: bool) -> ExitCode {
    use wizc::level::Level;
    let written = if json {
        outln!(
            "{}",
            serde_json::json!({
                "current": Level::CURRENT,
                "previous": Level::CURRENT.previous(),
                "supported": Level::SUPPORTED,
            })
        )
    } else {
        outln!("{} (current)", Level::CURRENT).and_then(|()| {
            Level::SUPPORTED
                .iter()
                .filter(|level| **level != Level::CURRENT)
                .try_for_each(|level| outln!("{level}"))
        })
    };
    console::exit(written, ExitCode::SUCCESS)
}

fn toolchain_root() -> Result<PathBuf, String> {
    let wzi = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|error| format!("cannot locate this wzi: {}", wizexec::io::io_reason(&error)))?;
    wzi.parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| format!("{} is not inside a toolchain", wzi.display()))
}

fn parse_call_depth(text: &str) -> Result<u32, String> {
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

// A failure renders under the default limits; one too large for them is answered by the limit it hit, in the same format.
fn fail(format: Format, failure: impl Into<Failure>) -> ExitCode {
    let failure = failure.into();
    if let Failure::Output(failure) = failure {
        return failure.exit_code();
    }
    let prepared = prepare_request_failure(&default_request(), format, &failure).or_else(|limit| {
        prepare_request_failure(&default_request(), format, &Failure::Compiler(limit))
    });
    let written = match prepared {
        Ok(prepared) => prepared.print(),
        Err(_) => console::eoutln!("error: {}", failure.code()),
    };
    console::exit(written, ExitCode::FAILURE)
}

fn default_request() -> CompilerRequest {
    CompilerRequest::new(CompilerProfile::default())
}

/// The language level of the package a file belongs to.
fn package_level(file: &Path) -> Result<wizc::level::Level, CompilerError> {
    let request = default_request();
    let root = project::project_root(&request, file)?;
    let level = wizc::package::level_at(&request, &root)?;
    request.try_publish()?;
    Ok(level)
}

// The input is handed over whole, so a frontend may read it from a thread of its own.
fn stdio(
    run: impl FnOnce(std::io::BufReader<std::io::Stdin>, &mut dyn std::io::Write) -> std::io::Result<()>,
) -> ExitCode {
    let input = std::io::BufReader::new(std::io::stdin());
    let stdout = std::io::stdout();
    let mut output = stdout.lock();
    match run(input, &mut output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => console::session_failed(&error),
    }
}

fn open_session(file: Option<&Path>, format: Format, offline: bool) -> Result<Session, ExitCode> {
    let request = default_request();
    let session = open_session_with_request(&request, file, offline)
        .map_err(|error| fail_request(format, &request, error))?;
    request.try_publish().map_err(|error| fail(format, error))?;
    Ok(session)
}

/// A session with no error diagnostic, and what it found; an error is reported and fails the command.
fn open_clean_session(
    file: Option<&Path>,
    format: Format,
    offline: bool,
) -> Result<(Session, Vec<wizc::api::FileDiagnostic>), ExitCode> {
    let session = open_session(file, format, offline)?;
    let found = session.diagnostics().map_err(|error| fail(format, error))?;
    let refused = found
        .iter()
        .any(|entry| entry.diagnostic.severity == wizc::diagnostics::Severity::Error);
    if refused || format == Format::Human {
        report_diagnostics(&session, &found, format).map_err(|error| fail(format, error))?;
    }
    if refused {
        return Err(ExitCode::FAILURE);
    }
    Ok((session, found))
}

#[derive(serde::Serialize)]
struct Diagnostics<'found> {
    diagnostics: &'found [wizc::api::FileDiagnostic],
}

fn report_diagnostics(
    session: &Session,
    found: &[wizc::api::FileDiagnostic],
    format: Format,
) -> Result<(), Failure> {
    let request = default_request();
    let mut output = compiler::Output::new(&request)?;
    if format == Format::Human {
        // These commands produce a page or a tree on stdout, so diagnostics go to stderr.
        render_diagnostics_into_with_request(&request, session, found, output.stderr())?;
    } else {
        output
            .stdout()
            .push_json_pretty(&Diagnostics { diagnostics: found })?;
        output.stdout().push_str(
            "
",
        )?;
    }
    let output = output.finish()?;
    request.try_publish()?;
    Ok(output.print()?)
}

fn fail_request(
    format: Format,
    request: &CompilerRequest,
    failure: impl Into<Failure>,
) -> ExitCode {
    let failure = failure.into();
    if let Failure::Output(failure) = failure {
        return failure.exit_code();
    }
    match publish_request_failure(request, format, failure) {
        Ok(prepared) => console::exit(prepared.print(), ExitCode::FAILURE),
        Err(error) => fail(format, error),
    }
}

fn open_session_with_request(
    request: &CompilerRequest,
    file: Option<&Path>,
    offline: bool,
) -> Result<Session, CompilerError> {
    package::prepare(request, file, offline)?;
    match file {
        Some(path) if project::path_is_directory_with_request(request, path)? => {
            Session::open_project_with_request(request, path)
        }
        Some(path) => Session::open_with_request(request, path),
        None => Session::open_project_with_request(request, Path::new(".")),
    }
}

fn publish_request_failure(
    request: &CompilerRequest,
    format: Format,
    failure: impl Into<Failure>,
) -> Result<PreparedFailure, CompilerError> {
    let failure = failure.into();
    let prepared = prepare_request_failure(request, format, &failure);
    failure.retire_with_request(request)?;
    let prepared = prepared?;
    request.try_publish()?;
    Ok(prepared)
}

fn prepare_request_failure(
    request: &CompilerRequest,
    format: Format,
    failure: &Failure,
) -> Result<PreparedFailure, CompilerError> {
    match format {
        Format::Human => {
            let mut output = compiler::Output::new(request)?;
            let label = match failure {
                Failure::Compiler(CompilerError::Load(error))
                    if error.message.starts_with("error[") =>
                {
                    ""
                }
                _ => "error: ",
            };
            output
                .stderr()
                .push_format(format_args!("{label}{}\n", FailureMessage(failure)))?;
            output.finish().map(PreparedFailure::Output)
        }
        Format::Json => {
            let mut output = compiler::Output::new(request)?;
            output.stdout().push_json_pretty(&FailureReport {
                error: FailureData(failure),
            })?;
            output.stdout().push_str("\n")?;
            output.finish().map(PreparedFailure::Output)
        }
        Format::Sarif => {
            let message =
                request.format_temporary_text(format_args!("{}", FailureMessage(failure)))?;
            let prepared = wizc::api::sarif_failure_with_request(request, failure.code(), &message);
            message.retire_with_request(request)?;
            prepared.map(PreparedFailure::Sarif)
        }
    }
}

fn exit_code(succeeded: bool) -> ExitCode {
    if succeeded {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}
