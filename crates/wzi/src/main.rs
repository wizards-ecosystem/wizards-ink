#![warn(clippy::unwrap_used)]

mod authority;
mod check;
mod compiler;
mod edit;
mod explain;
mod fix;
mod fmt;
mod lsp;
mod mcp;
mod merge;
mod observations;
mod output;
mod queries;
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
use check::{Analyzed, analyze_at, check, rendered_diagnostics, report, units};
use compiler::{CompilerArgs, admit_scalar_collection_owner, admit_scalar_owner};
use edit::{CommitChange, commit_changes};
use explain::{explain, explain_memory};
use fix::fix;
use fmt::fmt;
use merge::merge;
use run::{RunSettings, allowance_error, build, open_parent_directory, run};
use testing::{TestRun, test};

#[derive(Parser)]
#[command(name = "wzi", version, about = "The Wizzy language toolchain")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

/// How diagnostics leave the tool. The human text is a rendering of the data,
/// never the other way round ([docs/design/tooling.md]).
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

/// Why the tool could not do the job, as data.
///
/// A caller that passed `--json` and gets prose on stderr has to parse prose to
/// find out anything at all, which is the one thing the JSON twin exists to
/// prevent ([docs/design/tooling.md] rule 1). Failures leave through here so
/// that every command answers in the shape it was asked to.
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
        #[arg(long)]
        json: bool,
        /// How to render the diagnostics [default: human]
        #[arg(long, value_enum)]
        format: Option<Format>,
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
        /// Use the tree-walking interpreter instead of the bytecode VM. The
        /// two are gated to produce identical output; this selects the
        /// reference one.
        #[arg(long)]
        tree_walk: bool,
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
        file: PathBuf,
        replacement: PathBuf,
        /// One-based declaration-name line
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        before_line: u32,
        /// One-based UTF-16 declaration-name column
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        before_column: u32,
        /// One-based candidate declaration-name line
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        after_line: u32,
        /// One-based UTF-16 candidate declaration-name column
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        after_column: u32,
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

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Check {
            compiler,
            file,
            json,
            format,
            deny_warnings,
        } => {
            // `--json` is the twin every answering command has; `--format`
            // additionally names the SARIF emitter. An explicit `--format` is
            // what the caller actually asked for, which is why it has no
            // default: a defaulted `human` used to be indistinguishable from a
            // written one, so `--json --format human` gave JSON.
            check(
                compiler.profile(),
                file.as_deref(),
                format.unwrap_or(Format::of(json)),
                deny_warnings,
            )
        }
        Command::Run {
            file,
            seed,
            allow,
            deny_all,
            tree_walk,
            args,
            execution,
            observations,
        } => run(
            file.as_deref(),
            args,
            &allow,
            deny_all,
            RunSettings {
                tree_walk,
                seed,
                execution,
                observation_directory: observations.as_deref(),
            },
        ),
        Command::Build { file, output } => build(file.as_deref(), &output),
        Command::Capabilities { file, json } => capabilities(file.as_deref(), json),
        Command::Test { run } => test(&run),
        Command::New { name } => new_project(&name),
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
        } => fix(compiler.profile(), file.as_deref(), check, json),
        Command::Effects { file, json } => effects(file.as_deref(), json),
        Command::AuthorityTransition {
            file,
            replacement,
            before_line,
            before_column,
            after_line,
            after_column,
            json,
        } => authority_transition(
            &file,
            &replacement,
            wizc::api::At {
                line: before_line - 1,
                column: before_column - 1,
            },
            wizc::api::At {
                line: after_line - 1,
                column: after_column - 1,
            },
            json,
        ),
        Command::Doc {
            file,
            out,
            private,
            json,
        } => doc(file.as_deref(), out.as_deref(), private, json),
        Command::ExplainMemory { file, json } => explain_memory(file.as_deref(), json),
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
        } => {
            let profile = match execution.profile() {
                Ok(profile) => profile,
                Err(error) => return fail(Format::Human, error),
            };
            match wizc::repl::Repl::with_grants_and_profile(&allow, deny_all, profile) {
                Ok(repl) => stdio(|mut input, out| wizc::repl::run(repl, &mut input, out)),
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
        Command::Serve { compiler } => {
            stdio(|mut input, out| serve::run_with_profile(compiler.profile(), &mut input, out))
        }
        Command::Lsp { compiler } => {
            stdio(|input, out| lsp::run_with_profile(compiler.profile(), input, out))
        }
        Command::Mcp { compiler, root } => stdio(|mut input, out| {
            mcp::run_with_profile(compiler.profile(), &root, &mut input, out)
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

fn new_project(name: &str) -> ExitCode {
    if let Err(failure) = project_name(name) {
        return fail(Format::Human, failure);
    }
    let root = PathBuf::from(name);
    match scaffold::project(&root, name) {
        Ok(()) => {
            println!("created {name}/");
            ExitCode::SUCCESS
        }
        Err(failure) => fail(Format::Human, failure),
    }
}

fn doc(file: Option<&Path>, out: Option<&Path>, private: bool, json: bool) -> ExitCode {
    let session = match open_session(file, Format::of(json)) {
        Ok(session) => session,
        Err(code) => return code,
    };
    // Documentation is what the compiler knows, so a program that does not
    // check has nothing trustworthy to say about itself.
    let found = match session.diagnostics() {
        Ok(found) => found,
        Err(error) => return fail(Format::of(json), error),
    };
    if !found.is_empty() {
        if let Err(error) = report_diagnostics(&session, &found, Format::of(json)) {
            return fail(Format::of(json), error);
        }
        return ExitCode::FAILURE;
    }
    let page = if json {
        let modules = wizc::docgen::collect(&session, private);
        let mut text = serde_json::to_string_pretty(&modules).expect("documentation serializes");
        text.push('\n');
        text
    } else {
        wizc::docgen::render(&session, private)
    };
    match out {
        Some(path) => match output::publish(path, page.as_bytes(), None) {
            Ok(publication) => {
                publication.report();
                println!("{}", path.display());
                ExitCode::SUCCESS
            }
            Err(failure) => fail(Format::of(json), failure),
        },
        None => {
            print!("{page}");
            ExitCode::SUCCESS
        }
    }
}

/// Runs one of the stdio frontends until its client hangs up. The input is
/// handed over whole, so a frontend may read it from a thread of its own.
fn stdio(
    run: impl FnOnce(std::io::BufReader<std::io::Stdin>, &mut dyn std::io::Write) -> std::io::Result<()>,
) -> ExitCode {
    let input = std::io::BufReader::new(std::io::stdin());
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    match run(input, &mut out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// A project name is a Wizzy identifier, and nothing else is one.
///
/// The name is two things at once: a directory and what the project is called.
/// Anything that is not an identifier breaks at least one of them: `wzi new ""`
/// scaffolded into the working directory and overwrote the `src/main.wzi` that
/// was already there, and `wzi new ../x` wrote outside it. Checking the shape
/// once, before anything is written, answers both.
fn project_name(name: &str) -> Result<(), Failure> {
    let refuse = |why: &str| {
        Err(Failure::Message {
            code: "bad-project-name",
            message: format!(
                "`{name}` is not a project name: {why}. A project name is a Wizzy \
                 identifier: a letter, then letters, digits or `_`."
            ),
        })
    };
    let mut chars = name.chars();
    match chars.next() {
        None => refuse("it is empty"),
        Some(first) if !first.is_ascii_alphabetic() => refuse("it must start with a letter"),
        Some(_) if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') => {
            refuse("it may only contain letters, digits and `_`")
        }
        Some(_) if wizc::syntax::token::keyword(name).is_some() => refuse("it is a Wizzy keyword"),
        Some(_) => Ok(()),
    }
}

/// An entry file, a project directory, or the project in the working
/// directory when there is neither.
fn open_session(file: Option<&Path>, format: Format) -> Result<Session, ExitCode> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = open_session_with_request(&request, file)
        .map_err(|error| fail_request(format, &request, error))?;
    request.try_publish().map_err(|error| fail(format, error))?;
    Ok(session)
}

/// Reports why a command could not do its job, in the shape it was asked for.
///
/// A caller that passed `--json` and gets prose has to parse prose to find out
/// anything at all, which is the one thing the JSON twin exists to prevent
/// ([docs/design/tooling.md] rule 1). `effects --json` used to print the
/// rendered diagnostics to stdout and then the JSON after it, so the whole
/// stream parsed as neither; `test`, `doc` and `explain-memory` printed prose
/// and no JSON at all.
fn report_diagnostics(
    session: &Session,
    found: &[wizc::api::FileDiagnostic],
    format: Format,
) -> Result<(), CompilerError> {
    if format != Format::Human {
        println!(
            "{}",
            serde_json::to_string_pretty(&found).expect("diagnostics serialize")
        );
        return Ok(());
    }
    // To stderr: these commands produce something else, and a page or a tree
    // should be redirectable without diagnostics landing in it.
    eprint!("{}", rendered_diagnostics(&session.modules, found)?);
    Ok(())
}

fn open_session_with_request(
    request: &CompilerRequest,
    file: Option<&Path>,
) -> Result<Session, CompilerError> {
    open_session_classified_with_request(request, file).map(|(session, _)| session)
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
) -> Result<(Session, bool), CompilerError> {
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

fn admit_collection_element(request: &CompilerRequest, capacity: u64) -> Result<(), CompilerError> {
    if capacity == 0 {
        admit_scalar_collection_owner(request)?;
    }
    admit_scalar_owner(request)
}

fn charge_scalar_collection_retirement_walk(
    request: &CompilerRequest,
    capacity: u64,
    length: usize,
) -> Result<(), CompilerError> {
    if capacity == 0 {
        return Ok(());
    }
    request.work(1)?;
    for _ in 0..length {
        request.work(1)?;
    }
    request.poll()
}

fn charge_owned_text_retirement_walk(
    request: &CompilerRequest,
    text: &str,
) -> Result<(), CompilerError> {
    if text.is_empty() {
        Ok(())
    } else {
        request.work(1)
    }
}

fn charge_owned_path_retirement_walk(request: &CompilerRequest) -> Result<(), CompilerError> {
    request.work(1)
}

fn same_path(left: &Path, right: &Path) -> bool {
    let left = left.to_string_lossy().replace('\\', "/");
    let right = right.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        left.eq_ignore_ascii_case(&right)
    } else {
        left == right
    }
}

#[cfg(test)]
mod tests;
