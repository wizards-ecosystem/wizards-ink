#![warn(clippy::unwrap_used)]
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

mod audit;
mod authority;
mod check;
mod compiler;
mod doc;
mod edit;
mod explain;
mod fix;
mod fmt;
mod interface;
mod lsp;
mod mcp;
mod merge;
mod observations;
mod package;
mod queries;
mod repl;
mod run;
mod scaffold;
mod serve;
mod testing;
mod wire;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use wizc::api::{RetireWithRequest, Session};
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::execution::{ConfigurationError, ExecutionOptions, ExecutionProfile};
use wizc::project;

use authority::{authority_transition, capabilities, effects};
use check::{Analyzed, analyze, analyze_with_manifest, check, rendered_diagnostics, units};
use compiler::CompilerArgs;
use doc::doc;
use edit::{CommitChange, commit_changes};
use explain::{explain, explain_memory};
use fix::fix;
use fmt::fmt;
use interface::{def_hash, diff_certificate, interface, interface_diff};
use merge::merge;
use repl::repl;
use run::{RunSettings, allowance_error, build, locked_sources, run};
use scaffold::new_project;
use testing::{TestRun, test};

#[derive(Parser)]
#[command(name = "wzi", version, about = "The Wizzy language toolchain")]
struct Cli {
    /// Never reach a registry: a dependency that is not in `.wzi/cache` is `not-cached`
    #[arg(long, global = true)]
    offline: bool,
    #[command(subcommand)]
    command: Command,
}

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
}

impl Failure {
    fn code(&self) -> &'static str {
        match self {
            Self::Message { code, .. } => code,
            Self::Compiler(error) => error.code(),
        }
    }

    fn message(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Self::Message { message, .. } => message.as_str().into(),
            Self::Compiler(error) => error.to_string().into(),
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
        }
    }
}

impl From<CompilerError> for Failure {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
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
        }
    }
}

struct FailureMessage<'failure>(&'failure Failure);

impl std::fmt::Display for FailureMessage<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Failure::Message { message, .. } => formatter.write_str(message),
            Failure::Compiler(error) => error.fmt(formatter),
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
    fn print(self) {
        match self {
            Self::Output(output) => output.print(),
            Self::Sarif(output) => println!("{output}"),
        }
    }
}

#[derive(clap::Args)]
struct ExecutionArgs {
    /// Maximum simultaneous guest calls per task
    #[arg(long, default_value_t = ExecutionOptions::DEFAULT_MAX_CALL_DEPTH, value_parser = parse_call_depth)]
    max_call_depth: u32,
}

impl ExecutionArgs {
    fn profile(&self) -> Result<ExecutionProfile, ConfigurationError> {
        ExecutionOptions {
            max_call_depth: self.max_call_depth,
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
    },
    /// Show what a program is allowed to do, computed from its effects
    Capabilities {
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        #[arg(long)]
        json: bool,
        /// Print what each evidence class proves instead of reporting a program
        #[arg(long, conflicts_with_all = ["file", "json"])]
        explain_evidence: bool,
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
    },
    /// Compile a clean program to versioned portable bytecode
    Build {
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        /// New artifact path; an existing destination is never replaced
        #[arg(long, short)]
        output: PathBuf,
    },
    /// Run test blocks: of one file, or of the whole project
    Test {
        #[command(flatten)]
        run: TestRun,
    },
    /// Scaffold a new Wizzy project
    New { name: String },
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
        #[arg(long)]
        json: bool,
    },
    /// Show the effect tree of a program: what every function can do
    Effects {
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        #[arg(long)]
        json: bool,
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
        #[arg(long)]
        json: bool,
    },
    /// Compare two programs' public interfaces: one verdict and which clause moved
    #[command(name = "interface-diff")]
    InterfaceDiff {
        /// Entry file of the earlier program
        base: PathBuf,
        /// Entry file of the later program
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Bound what a change between two programs can do
    #[command(name = "diff-certificate")]
    DiffCertificate {
        /// Entry file of the earlier program
        base: PathBuf,
        /// Entry file of the later program
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Show the content hash of every declaration
    #[command(name = "def-hash")]
    DefHash {
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        #[arg(long)]
        json: bool,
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
    },
    /// Show what the memory engine decided: what is moved rather than copied
    #[command(name = "explain-memory")]
    ExplainMemory {
        /// Entry file, or a whole project when omitted
        file: Option<PathBuf>,
        /// Emit the decisions as JSON
        #[arg(long)]
        json: bool,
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
    /// Explain a diagnostic code at length
    Explain {
        /// A diagnostic code, such as `missing-effect`
        code: Option<String>,
        /// List every code that has a long-form explanation
        #[arg(long)]
        list: bool,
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
        #[arg(long)]
        json: bool,
    },
}

#[expect(clippy::too_many_lines, reason = "one arm for each command")]
fn main() -> ExitCode {
    let cli = Cli::parse();
    let offline = cli.offline;
    match cli.command {
        Command::Check {
            compiler,
            file,
            format,
            deny_warnings,
        } => check(
            compiler.profile(),
            file.as_deref(),
            format,
            deny_warnings,
            offline,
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
        Command::Build { file, output } => build(file.as_deref(), &output, offline),
        Command::Capabilities {
            explain_evidence: true,
            ..
        } => {
            println!("{}", wizc::foreign::evidence::explain());
            ExitCode::SUCCESS
        }
        Command::Capabilities { file, json, .. } => capabilities(file.as_deref(), json, offline),
        Command::Test { run } => test(&run, offline),
        Command::New { name } => new_project(&name),
        Command::Package(command) => command.run(offline),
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
            json,
        } => fix(
            compiler.profile(),
            file.as_deref(),
            check,
            Format::of(json),
            offline,
        ),
        Command::Effects { file, json } => effects(file.as_deref(), json, offline),
        Command::AuthorityTransition { transition } => authority_transition(&transition, offline),
        Command::Interface { file, json } => interface(file.as_deref(), json, offline),
        Command::InterfaceDiff { base, file, json } => interface_diff(&base, &file, json, offline),
        Command::DiffCertificate { base, file, json } => {
            diff_certificate(&base, &file, json, offline)
        }
        Command::DefHash { file, json } => def_hash(file.as_deref(), json, offline),
        Command::Doc {
            file,
            out,
            private,
            json,
        } => doc(
            file.as_deref(),
            out.as_deref(),
            private,
            Format::of(json),
            offline,
        ),
        Command::ExplainMemory { file, json } => explain_memory(file.as_deref(), json, offline),
        Command::Merge {
            base,
            ours,
            theirs,
            out,
        } => merge(&base, &ours, &theirs, out.as_deref()),
        Command::Explain { code, list, json } => explain(code.as_deref(), list, json),
        Command::Repl {
            allow,
            deny_all,
            execution,
            audit,
        } => repl(&allow, deny_all, &execution, audit.as_deref()),
        Command::Serve { compiler } => stdio(|mut input, output| {
            serve::run_with_profile(compiler.profile(), &mut input, output)
        }),
        Command::Lsp { compiler } => {
            stdio(|input, output| lsp::run_with_profile(compiler.profile(), input, output))
        }
        Command::Mcp { compiler, root } => stdio(|mut input, output| {
            mcp::run_with_profile(compiler.profile(), &root, &mut input, output)
        }),
    }
}

fn parse_call_depth(text: &str) -> Result<u32, String> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("max-call-depth must be a nonnegative decimal u32".to_string());
    }
    text.parse()
        .map_err(|_| "max-call-depth must be a nonnegative decimal u32".to_string())
}

fn fail(format: Format, failure: impl Into<Failure>) -> ExitCode {
    let failure = failure.into();
    match format {
        Format::Human => {
            eprintln!("error: {}", FailureMessage(&failure));
            return ExitCode::FAILURE;
        }
        Format::Json => {
            let rendered = FailureReport {
                error: FailureData(&failure),
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&rendered).expect("failure serializes")
            );
        }
        Format::Sarif => match wizc::api::sarif_failure(failure.code(), &failure.message()) {
            Ok(rendered) => println!("{rendered}"),
            Err(error) => eprintln!("error: {error}"),
        },
    }
    ExitCode::FAILURE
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
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn open_session(file: Option<&Path>, format: Format, offline: bool) -> Result<Session, ExitCode> {
    let request = CompilerRequest::new(CompilerProfile::default());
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

fn report_diagnostics(
    session: &Session,
    found: &[wizc::api::FileDiagnostic],
    format: Format,
) -> Result<(), CompilerError> {
    if format != Format::Human {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "diagnostics": found }))
                .expect("diagnostics serialize")
        );
        return Ok(());
    }
    // These commands produce a page or a tree on stdout, so diagnostics go to stderr.
    eprint!("{}", rendered_diagnostics(&session.modules, found)?);
    Ok(())
}

fn open_session_with_request(
    request: &CompilerRequest,
    file: Option<&Path>,
    offline: bool,
) -> Result<Session, CompilerError> {
    open_session_classified_with_request(request, file, offline).map(|(session, _)| session)
}

fn fail_request(
    format: Format,
    request: &CompilerRequest,
    failure: impl Into<Failure>,
) -> ExitCode {
    match publish_request_failure(request, format, failure) {
        Ok(prepared) => {
            prepared.print();
            ExitCode::FAILURE
        }
        Err(error) => fail(format, error),
    }
}

fn open_session_classified_with_request(
    request: &CompilerRequest,
    file: Option<&Path>,
    offline: bool,
) -> Result<(Session, bool), CompilerError> {
    package::prepare(request, file, offline)?;
    match file {
        Some(path) if project::path_is_directory_with_request(request, path)? => {
            Session::open_project_with_request(request, path).map(|session| (session, true))
        }
        Some(path) => Session::open_with_request(request, path).map(|session| (session, false)),
        None => Session::open_project_with_request(request, Path::new("."))
            .map(|session| (session, true)),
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
            output
                .stderr()
                .push_format(format_args!("error: {}\n", FailureMessage(failure)))?;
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

fn failure_with_request(
    request: &CompilerRequest,
    code: &'static str,
    arguments: std::fmt::Arguments<'_>,
) -> Result<Failure, CompilerError> {
    Ok(Failure::Message {
        code,
        message: request.format_temporary_text(arguments)?,
    })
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
