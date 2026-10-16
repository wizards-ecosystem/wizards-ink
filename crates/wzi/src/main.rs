mod compiler;
mod edit;
mod lsp;
mod mcp;
mod observations;
mod output;
mod queries;
mod scaffold;
mod serve;
mod testing;
mod wire;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use compiler::{CompilerArgs, admit_scalar_collection_owner, admit_scalar_owner};
use edit::{CommitChange, commit_changes};
use testing::{TestRun, test};
use wizc::api::{MachineFixSource, RetireWithRequest, Session};
use wizc::authority::Launch;
use wizc::check::Checked;
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::execution::{ConfigurationError, ExecutionOptions, ExecutionProfile};
use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};

const SUSPENSION_NOTE: &str = "Inferred suspension describes parking, where pending cancellation is also delivered. Fuel checks at call entries and loop back-edges can yield or deliver cancellation without it, and this summary does not bound synchronous host-callback duration.";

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
    fn of(json: bool) -> Format {
        if json { Format::Json } else { Format::Human }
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

struct FailureData<'a>(&'a Failure);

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

struct FailureMessage<'a>(&'a Failure);

impl std::fmt::Display for FailureMessage<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Failure::Message { message, .. } => formatter.write_str(message),
            Failure::Compiler(error) => error.fmt(formatter),
        }
    }
}

#[derive(serde::Serialize)]
struct FailureReport<'a> {
    error: FailureData<'a>,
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
    fn from(error: project::LoadError) -> Failure {
        Failure::Message {
            code: error.code,
            message: error.message,
        }
    }
}

impl From<ConfigurationError> for Failure {
    fn from(error: ConfigurationError) -> Failure {
        Failure::Message {
            code: "execution-configuration",
            message: error.to_string(),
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

fn explain_memory(file: Option<&Path>, json: bool) -> ExitCode {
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

/// An entry file, a project directory, or the project in the working
/// directory when there is neither.
fn open_session(file: Option<&Path>, format: Format) -> Result<Session, ExitCode> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = open_session_with_request(&request, file)
        .map_err(|error| fail_request(format, &request, error))?;
    request.try_publish().map_err(|error| fail(format, error))?;
    Ok(session)
}

fn open_session_with_request(
    request: &CompilerRequest,
    file: Option<&Path>,
) -> Result<Session, CompilerError> {
    open_session_classified_with_request(request, file).map(|(session, _)| session)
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

fn merge(base: &Path, ours: &Path, theirs: &Path, out: Option<&Path>) -> ExitCode {
    let read = |path: &Path| match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) => Err(format!("{}: {error}", path.display())),
    };
    let sides = read(base).and_then(|base| {
        read(ours).and_then(|ours| read(theirs).map(|theirs| (base, ours, theirs)))
    });
    let (base_text, ours_text, theirs_text) = match sides {
        Ok(sides) => sides,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    let target = out.unwrap_or(ours);
    let target_is_ours =
        same_path(target, ours) || same_file::is_same_file(target, ours).is_ok_and(|same| same);
    let expected = target_is_ours.then_some(ours_text.as_bytes());
    match wizc::merge::merge(&base_text, &ours_text, &theirs_text) {
        Ok(wizc::merge::Outcome::Merged(text)) => {
            if publish_merge(target, text.as_bytes(), expected) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        // Declining is not the same as doing nothing. Git marks the path
        // unmerged and then leaves whatever the driver wrote, so a driver
        // that writes nothing hands back a clean-looking file with the other
        // branch's work missing from it. A file the fallback resolves is a
        // success, so the reason for declining is said only when it is left.
        Ok(wizc::merge::Outcome::Conflict(why)) => {
            let (text, clean) = fallback_merge(base, ours, theirs, &ours_text, &theirs_text);
            if !publish_merge(target, &text, expected) {
                return ExitCode::FAILURE;
            }
            if clean {
                ExitCode::SUCCESS
            } else {
                eprintln!("wzi merge: {why}. Left for you to resolve");
                ExitCode::FAILURE
            }
        }
        Err(error) => fail(Format::Human, error),
    }
}

fn publish_merge(target: &Path, text: &[u8], expected: Option<&[u8]>) -> bool {
    match output::publish(target, text, expected) {
        Ok(publication) => {
            publication.report();
            true
        }
        Err(failure) => {
            eprintln!("error: {}", failure.message());
            false
        }
    }
}

fn fallback_merge(
    base: &Path,
    ours: &Path,
    theirs: &Path,
    ours_text: &str,
    theirs_text: &str,
) -> (Vec<u8>, bool) {
    let merged = std::process::Command::new("git")
        .arg("merge-file")
        .arg("--stdout")
        .arg("-L")
        .arg("ours")
        .arg("-L")
        .arg("base")
        .arg("-L")
        .arg("theirs")
        .arg(ours)
        .arg(base)
        .arg(theirs)
        .output();
    match merged {
        Ok(merged) if merged.status.success() => {
            if !merged.stderr.is_empty() {
                eprint!("{}", String::from_utf8_lossy(&merged.stderr));
            }
            (merged.stdout, true)
        }
        Ok(merged)
            if merged
                .status
                .code()
                .is_some_and(|code| (1..=127).contains(&code))
                && !merged.stdout.is_empty() =>
        {
            if !merged.stderr.is_empty() {
                eprint!("{}", String::from_utf8_lossy(&merged.stderr));
            }
            (merged.stdout, false)
        }
        Ok(merged) => {
            eprintln!(
                "wzi merge: git merge-file failed with {}: {}",
                merged.status,
                String::from_utf8_lossy(&merged.stderr).trim()
            );
            (whole_file_markers(ours_text, theirs_text), false)
        }
        Err(error) => {
            eprintln!("wzi merge: git merge-file is unavailable: {error}");
            (whole_file_markers(ours_text, theirs_text), false)
        }
    }
}

fn whole_file_markers(ours: &str, theirs: &str) -> Vec<u8> {
    format!(
        "<<<<<<< ours\n{}=======\n{}>>>>>>> theirs\n",
        ending(ours),
        ending(theirs),
    )
    .into_bytes()
}

/// Text with a trailing newline, so a conflict marker starts its own line.
fn ending(text: &str) -> String {
    if text.ends_with('\n') {
        text.to_string()
    } else {
        format!("{text}\n")
    }
}

fn explain(code: Option<&str>, list: bool, json: bool) -> ExitCode {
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

struct Analyzed {
    modules: Vec<ModuleData>,
    checked: std::sync::Arc<Checked>,
}

impl Analyzed {
    /// The same shape `Session::diagnostics()` returns, so the CLI's JSON and
    /// the query's are one answer rather than two.
    fn session_diagnostics(&self) -> Result<Vec<wizc::api::FileDiagnostic>, CompilerError> {
        wizc::api::diagnostics_of(&self.modules, &self.checked)
    }
}

/// An entry file, a project directory, or the project in the working
/// directory when there is neither.
fn analyze_at(entry: Option<&Path>, format: Format) -> Result<Analyzed, ExitCode> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = open_session_with_request(&request, entry)
        .map_err(|error| fail_request(format, &request, error))?;
    request.try_publish().map_err(|error| fail(format, error))?;
    Ok(Analyzed {
        modules: session.modules,
        checked: session.checked,
    })
}

/// Launch-time attenuation: `--allow` shrinks what the program may do before it
/// starts, and what it permits becomes the root capability `main` receives
/// ([docs/design/authority.md]).
fn permitted(analyzed: &Analyzed, allow: &[String], deny_all: bool) -> Result<Launch, String> {
    use wizc::authority::{Allowance, LaunchRefusal};
    let allowance = Allowance::parse(analyzed.checked.world(), allow, deny_all)
        .map_err(|error| allowance_error(&error))?;
    match Launch::authorize(&analyzed.checked, &allowance) {
        Ok(launch) => Ok(launch),
        Err(LaunchRefusal::Withheld(missing)) => Err(format!(
            "error: this program uses {}, which you did not allow\n  = help: add {}, or drop the flags to grant everything it declares",
            missing.join(", "),
            missing
                .iter()
                .map(|effect| format!("--allow {effect}"))
                .collect::<Vec<_>>()
                .join(" ")
        )),
    }
}

/// Every diagnostic, rendered.
///
/// The caller picks the stream, because the answer differs: a command whose
/// product *is* the report writes it to stdout, and one that produces something
/// else (a tree, a page) keeps diagnostics off it so the product can be
/// redirected. The rendering itself was written out three times.
///
/// One prepared source per file, not per diagnostic: preparing one is the
/// length of the file, and a file that does not compile is exactly the file
/// with many diagnostics in it. Diagnostics arrive grouped by file.
fn rendered_diagnostics(
    modules: &[ModuleData],
    found: &[wizc::api::FileDiagnostic],
) -> Result<String, CompilerError> {
    let mut out = String::new();
    let mut current: Option<wizc::diagnostics::Source<'_>> = None;
    let mut current_file = "";
    for entry in found {
        if current.is_none() || current_file != entry.file {
            let source = modules
                .iter()
                .find(|m| m.path == entry.file)
                .map(|m| m.source.as_str())
                .unwrap_or_default();
            current = Some(wizc::diagnostics::Source::new(&entry.file, source)?);
            current_file = &entry.file;
        }
        let prepared = current.as_ref().expect("prepared just above");
        let rendered = prepared.render(&entry.diagnostic)?;
        let additional = rendered
            .len()
            .checked_add(2)
            .ok_or(CompilerError::AllocationFailed)?;
        out.try_reserve(additional)
            .map_err(|_| CompilerError::AllocationFailed)?;
        out.push_str(&rendered);
        out.push_str("\n\n");
    }
    Ok(out)
}

fn render_diagnostics_into_with_request<'request, 'source>(
    request: &'request CompilerRequest,
    session: &'source Session,
    found: &'source [wizc::api::FileDiagnostic],
    out: &mut wizc::compiler_control::CompilerAnswer<'request>,
) -> Result<(), CompilerError> {
    let mut current: Option<wizc::diagnostics::SourceWithRequest<'request, 'source>> = None;
    let mut current_file = "";
    for entry in found {
        request.work(1)?;
        let changed = current.is_none() || !request.text_eq(current_file, &entry.file)?;
        if changed {
            if let Some(prepared) = current.take() {
                prepared.retire_with_request()?;
            }
            let source = session
                .source_with_request(request, &entry.file)?
                .unwrap_or_default();
            current = Some(wizc::diagnostics::Source::new_with_request(
                request,
                &entry.file,
                source,
            )?);
            current_file = &entry.file;
        }
        let prepared = current.as_ref().expect("prepared just above");
        prepared.render_into_with_request(&entry.diagnostic, out)?;
        out.push_str("\n\n")?;
    }
    if let Some(prepared) = current {
        prepared.retire_with_request()?;
    }
    request.poll()
}

/// Prints every diagnostic; returns whether the program is clean.
fn report(analyzed: &Analyzed, json: bool) -> Result<bool, CompilerError> {
    // One answer, rendered two ways. Building the human list separately is
    // exactly the drift tooling rule 1 forbids, and it had already happened:
    // the text half hid every type error in a file with one missing bracket
    // while the JSON half reported them.
    let found = analyzed.session_diagnostics()?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&found).expect("diagnostics serialize")
        );
    } else {
        // `check`'s product is the report, so it goes to stdout.
        print!("{}", rendered_diagnostics(&analyzed.modules, &found)?);
    }
    // A warning is worth printing and not worth stopping for.
    Ok(found
        .iter()
        .all(|entry| entry.diagnostic.severity != wizc::diagnostics::Severity::Error))
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|m| m.unit()).collect()
}

fn check(
    profile: CompilerProfile,
    file: Option<&Path>,
    format: Format,
    deny_warnings: bool,
) -> ExitCode {
    let request = CompilerRequest::new(profile);
    let session = match open_session_with_request(&request, file) {
        Ok(session) => session,
        Err(error) => return fail_request(format, &request, error),
    };
    let found = match session.diagnostics_with_request(&request) {
        Ok(found) => found,
        Err(error) => return fail_request(format, &request, error),
    };
    let clean = found.iter().all(|entry| {
        entry.diagnostic.severity != wizc::diagnostics::Severity::Error && !deny_warnings
    });
    let output = match (|| {
        let mut output = compiler::Output::new(&request)?;
        match format {
            Format::Sarif => {
                let report =
                    wizc::api::sarif_report_with_request(&request, &found, &session.modules)?;
                output.stdout().push_json_pretty(&report)?;
                report.retire_with_request()?;
                output.stdout().push_str("\n")?;
            }
            Format::Json => {
                output.stdout().push_json_pretty(&found)?;
                output.stdout().push_str("\n")?;
            }
            Format::Human => {
                render_diagnostics_into_with_request(&request, &session, &found, output.stdout())?;
                if clean {
                    output.stdout().push_format(format_args!(
                        "{}: ok\n",
                        file.unwrap_or(Path::new(".")).display()
                    ))?;
                }
            }
        }
        output.finish()
    })() {
        Ok(output) => output,
        Err(error) => return fail_request(format, &request, error),
    };
    if let Err(error) = request.try_publish() {
        return fail(format, error);
    }
    output.print();
    if clean {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn authority_transition(
    file: &Path,
    replacement: &Path,
    before: wizc::api::At,
    after: wizc::api::At,
    json: bool,
) -> ExitCode {
    let request = CompilerRequest::new(CompilerProfile::default());
    let format = Format::of(json);
    let result = (|| {
        let mut session = open_session_with_request(&request, Some(file))?;
        let file = project::module_path_text_with_request(&request, file)?;
        let revision = session
            .revision_with_request(&request, file)?
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        let source = project::read_source_with_request(&request, replacement)?;
        let transition = session.authority_transition_utf16_with_request(
            &request, file, &source, revision, before, after,
        )?;
        source.retire_with_request(&request)?;
        let mut output = compiler::Output::new(&request)?;
        if json {
            output.stdout().push_json_pretty(&transition)?;
            output.stdout().push_str("\n")?;
        } else {
            output.stdout().push_format(format_args!(
                "Authority transition for {} at base revision {} (candidate not published)\n",
                transition.source_pair.file, transition.source_pair.base_revision
            ))?;
            output.stdout().push_format(format_args!("Assessment: {:?}; public authority-bound compatibility: {:?}\nInferred authority exercise: {:?}; effective authority bound: {:?}\n",transition.overall,transition.public_compatibility,transition.exercise.change,transition.ceiling.change))?;
            output.stdout().push_format(format_args!(
                "Entry: {}; declaration byte offsets: {} -> {}; replacement: {} bytes\nProfile: accounting version {}; limits {:?}\n",
                transition.source_pair.entry, transition.source_pair.before_offset,
                transition.source_pair.after_offset, transition.source_pair.replacement.len(),
                transition.profile.accounting_version, transition.profile.limits
            ))?;
            for source in &transition.source_pair.context {
                request.work(1)?;
                output.stdout().push_format(format_args!(
                    "  Context {}: {}; revision {:?}; {} bytes\n",
                    source.module,
                    source.file,
                    source.revision,
                    source.source.len()
                ))?;
            }
            if let Some(reason) = transition.reason {
                output
                    .stdout()
                    .push_format(format_args!("Unassessed: {reason}\n"))?;
            }
            for (label, snapshot) in [
                ("Before", &transition.before),
                ("Candidate", &transition.after),
            ] {
                request.work(1)?;
                output.stdout().push_format(format_args!(
                    "{label}: {:?}; inference complete: {}\n",
                    snapshot.outcome, snapshot.inference_complete
                ))?;
                if let Some(declaration) = &snapshot.declaration {
                    output.stdout().push_format(format_args!(
                        "  {}.{} at {}:{}:{}\n",
                        declaration.module,
                        declaration.name,
                        declaration.declared_at.file,
                        declaration.declared_at.start.line + 1,
                        declaration.declared_at.start.column + 1
                    ))?;
                    render_manifest_row(
                        &request,
                        output.stdout(),
                        "Inferred authority",
                        &declaration.callable.inferred,
                    )?;
                    if let Some(declared) = &declaration.callable.declared {
                        render_manifest_row(
                            &request,
                            output.stdout(),
                            "Declared authority",
                            declared,
                        )?;
                    } else {
                        output.stdout().push_str(
                            "  Declared authority: absent (effective bound is inferred)\n",
                        )?;
                    }
                    render_manifest_row(
                        &request,
                        output.stdout(),
                        "Reserved headroom",
                        &declaration.callable.reserved,
                    )?;
                    render_transition_atoms(
                        &request,
                        output.stdout(),
                        "Ground nominal authority",
                        &declaration.ground,
                    )?;
                    render_transition_atoms(
                        &request,
                        output.stdout(),
                        "Effective nominal bound",
                        &declaration.effective_bound,
                    )?;
                    output.stdout().push_format(format_args!(
                        "  Unknown callable facts: {}; nonescaping fn parameter positions (zero-based): {:?}\n",
                        declaration.callable.unknown, declaration.nonescaping_positions
                    ))?;
                    render_manifest_row(
                        &request,
                        output.stdout(),
                        "Behavior",
                        &declaration.callable.behavior,
                    )?;
                    render_manifest_row(
                        &request,
                        output.stdout(),
                        "Forwarded parameters",
                        &declaration.callable.forwards,
                    )?;
                    render_manifest_row(
                        &request,
                        output.stdout(),
                        "Cleanup type parameters",
                        &declaration.callable.cleanup_forwards,
                    )?;
                    for origin in &declaration.callable.origins {
                        request.work(1)?;
                        output.stdout().push_format(format_args!(
                            "  Origin: {}.{}; {}\n",
                            origin.module, origin.effect, origin.provenance
                        ))?;
                    }
                }
                for diagnostic in &snapshot.diagnostics {
                    request.work(1)?;
                    output.stdout().push_format(format_args!(
                        "  {}:{}:{} {:?} [{}]: {}\n",
                        diagnostic.file,
                        diagnostic.start.line + 1,
                        diagnostic.start.column + 1,
                        diagnostic.diagnostic.severity,
                        diagnostic.diagnostic.code,
                        diagnostic.diagnostic.message
                    ))?;
                }
            }
            for (label, complete, added, removed) in [
                (
                    "Authority exercise",
                    transition.exercise.complete,
                    &transition.exercise.added,
                    &transition.exercise.removed,
                ),
                (
                    "Effective bound",
                    transition.ceiling.complete,
                    &transition.ceiling.added,
                    &transition.ceiling.removed,
                ),
            ] {
                output
                    .stdout()
                    .push_format(format_args!("{label} comparison complete: {complete}\n"))?;
                render_transition_atoms(&request, output.stdout(), "Added", added)?;
                render_transition_atoms(&request, output.stdout(), "Removed", removed)?;
            }
            for (label, delta) in [
                ("Callback forwarding", &transition.forwarding),
                ("Generic cleanup", &transition.cleanup),
                ("Nonescaping fn parameters", &transition.nonescaping),
            ] {
                output.stdout().push_format(format_args!(
                    "{label}: comparison complete {}; added {:?}; removed {:?} (zero-based positions)\n",
                    delta.complete, delta.added, delta.removed
                ))?;
            }
            output.stdout().push_format(format_args!(
                "Behavior comparison complete: {}\n",
                transition.behavior.complete
            ))?;
            render_manifest_row(
                &request,
                output.stdout(),
                "Added behavior",
                &transition.behavior.added,
            )?;
            render_manifest_row(
                &request,
                output.stdout(),
                "Removed behavior",
                &transition.behavior.removed,
            )?;
            output.stdout().push_format(format_args!(
                "Provenance comparison complete: {}\n",
                transition.provenance.complete
            ))?;
            for (label, origins) in [
                ("Added", &transition.provenance.added),
                ("Removed", &transition.provenance.removed),
            ] {
                for origin in origins {
                    request.work(1)?;
                    output.stdout().push_format(format_args!(
                        "  {label} origin: {}.{}; {}\n",
                        origin.module, origin.effect, origin.provenance
                    ))?;
                }
            }
            output.stdout().push_str("\n")?;
            output.stdout().push_str(SUSPENSION_NOTE)?;
            output.stdout().push_str("\nThis compares admitted authority and capture facts; it is not a signature, behavior or package certificate.\n")?;
        }
        transition.retire_with_request(&request)?;
        output.finish()
    })();
    let output = match result {
        Ok(output) => output,
        Err(error) => return fail_request(format, &request, error),
    };
    if let Err(error) = request.try_publish() {
        return fail(format, error);
    }
    output.print();
    ExitCode::SUCCESS
}

fn render_transition_atoms(
    request: &CompilerRequest,
    output: &mut wizc::compiler_control::CompilerAnswer<'_>,
    label: &str,
    atoms: &[wizc::api::NominalAuthority],
) -> Result<(), CompilerError> {
    if atoms.is_empty() {
        return output.push_format(format_args!("  {label}: none observed\n"));
    }
    output.push_format(format_args!("  {label}:\n"))?;
    for atom in atoms {
        request.work(1)?;
        output.push_format(format_args!(
            "    {}.{} ({})\n",
            atom.module,
            atom.effect,
            atom.file.as_deref().unwrap_or("builtin")
        ))?;
    }
    Ok(())
}

fn capabilities(file: Option<&Path>, json: bool) -> ExitCode {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = match open_session_with_request(&request, file) {
        Ok(session) => session,
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    let (output, incomplete) = match prepare_capabilities(&request, &session, json) {
        Ok(output) => output,
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    if let Err(error) = request.try_publish() {
        return fail(Format::of(json), error);
    }
    output.print();
    if incomplete {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn prepare_capabilities(
    request: &CompilerRequest,
    session: &Session,
    json: bool,
) -> Result<(compiler::PreparedOutput, bool), CompilerError> {
    let manifest = wizc::authority::manifest_with_request(session, request)?;
    let incomplete = manifest.unsound.is_some();
    let mut output = compiler::Output::new(request)?;
    if json {
        output.stdout().push_json_pretty(&manifest)?;
        output.stdout().push_str("\n")?;
    } else {
        if let Some(reason) = &manifest.unsound {
            output.stdout().push_format(format_args!(
                "this manifest may be incomplete: {reason}\n\n"
            ))?;
        }
        render_manifest_category(
            request,
            output.stdout(),
            "running it can:",
            &manifest.program,
        )?;
        output.stdout().push_str("\n")?;
        render_manifest_category(
            request,
            output.stdout(),
            "calling its public API can:",
            &manifest.package,
        )?;
        if !manifest.tests.declarations.is_empty() || !manifest.tests.inferred.is_empty() {
            output.stdout().push_str("\n")?;
            render_manifest_category(
                request,
                output.stdout(),
                "running its tests can:",
                &manifest.tests,
            )?;
        }
        output.stdout().push_str("\n")?;
        output.stdout().push_str(SUSPENSION_NOTE)?;
        output.stdout().push_str("\n")?;
    }
    manifest.retire_with_request(request)?;
    Ok((output.finish()?, incomplete))
}

fn render_manifest_row(
    request: &CompilerRequest,
    output: &mut wizc::compiler_control::CompilerAnswer<'_>,
    label: &str,
    values: &[String],
) -> Result<(), CompilerError> {
    output.push_format(format_args!("      {label}: "))?;
    if values.is_empty() {
        output.push_str("none")?;
    }
    for (index, value) in values.iter().enumerate() {
        request.work(1)?;
        if index > 0 {
            output.push_str(", ")?;
        }
        output.push_str(value)?;
    }
    output.push_str("\n")
}

fn render_manifest_category(
    request: &CompilerRequest,
    output: &mut wizc::compiler_control::CompilerAnswer<'_>,
    title: &str,
    category: &wizc::authority::ManifestCategory,
) -> Result<(), CompilerError> {
    output.push_format(format_args!("{title}\n  inferred requirements:\n"))?;
    if category.inferred.is_empty() {
        output.push_str("    nothing: no compiler-reported authority\n")?;
    }
    for row in &category.inferred {
        request.work(1)?;
        let flag = if row.full_authority {
            " (full-authority equivalent)"
        } else {
            ""
        };
        output.push_format(format_args!("    {}{flag}\n", row.effect))?;
        for name in &row.reached_by {
            request.work(1)?;
            output.push_format(format_args!("      via {name}\n"))?;
        }
    }
    output.push_str("  declarations:\n")?;
    if category.declarations.is_empty() {
        output.push_str("    none\n")?;
    }
    for row in &category.declarations {
        request.work(1)?;
        let at = &row.declared_at;
        output.push_format(format_args!(
            "    {}.{} at {}:{}:{} [{}..{}]\n",
            row.module,
            row.name,
            at.file,
            at.start.line + 1,
            at.start.column + 1,
            at.span.start,
            at.span.end
        ))?;
        let facts = &row.callable;
        if facts.unknown {
            output.push_str("      Callable facts incomplete; inferred authority and behavior are known lower bounds.\n")?;
        }
        render_manifest_row(request, output, "Inferred authority", &facts.inferred)?;
        match &facts.declared {
            Some(declared) => render_manifest_row(request, output, "Declared authority", declared)?,
            None => output.push_str("      Declared authority: not declared\n")?,
        }
        render_manifest_row(request, output, "Reserved headroom", &facts.reserved)?;
        render_manifest_row(request, output, "Behavior", &facts.behavior)?;
        for origin in &facts.origins {
            request.work(1)?;
            output.push_format(format_args!(
                "      Origin: {}.{} ({})\n",
                origin.module, origin.effect, origin.provenance
            ))?;
        }
        render_manifest_row(request, output, "Forwards", &facts.forwards)?;
        render_manifest_row(request, output, "Cleanup forwards", &facts.cleanup_forwards)?;
    }
    Ok(())
}

struct RunSettings<'a> {
    tree_walk: bool,
    seed: Option<u64>,
    execution: ExecutionArgs,
    observation_directory: Option<&'a Path>,
}

fn run(
    file: Option<&Path>,
    args: Vec<String>,
    allow: &[String],
    deny_all: bool,
    settings: RunSettings<'_>,
) -> ExitCode {
    let RunSettings {
        tree_walk,
        seed,
        execution,
        observation_directory,
    } = settings;
    let profile = match execution.profile() {
        Ok(profile) => profile,
        Err(error) => return fail(Format::Human, error),
    };
    // Every run has a seed. Picking one is how a failure is reproduced; not
    // picking one is how a fleet of runs explores
    // ([ADR-0030](../../../docs/decisions/0030-deterministic-simulation.md)).
    let seed = seed.unwrap_or_else(wizc::interp::eval::fresh_seed);
    let analyzed = match analyze_at(file, Format::Human) {
        Ok(a) => a,
        Err(code) => return code,
    };
    match report(&analyzed, false) {
        Ok(true) => {}
        Ok(false) => return ExitCode::FAILURE,
        Err(error) => return fail(Format::Human, error),
    }
    let launch = match permitted(&analyzed, allow, deny_all) {
        Ok(launch) => launch,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    // Nothing to run is a usage error, not a program that failed.
    let what = match file {
        Some(file) => file.display().to_string(),
        None => ".".to_string(),
    };
    if analyzed.checked.main_fn().is_none() {
        eprintln!("error: `{what}` has no `fn main()`: `wzi test` runs a file's test blocks");
        return ExitCode::FAILURE;
    }
    let mut program_args = vec![what];
    program_args.extend(args);
    let units = units(&analyzed.modules);
    let destination = match observation_directory
        .map(observations::Destination::prepare)
        .transpose()
    {
        Ok(destination) => destination,
        Err(error) => {
            eprintln!("error: observation destination: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut observation_error = None;
    let outcome = {
        let mut stdout = std::io::stdout();
        let mut stderr = std::io::stderr();
        let mut driver =
            wizc::runtime::ProductionDriver::new(program_args, seed, &mut stdout, &mut stderr);
        if let Some(destination) = &destination {
            use wizc::runtime::observations::{Backend, Collector, Limits, ObservedDriver, Timing};
            let collector = Collector::new(
                &units,
                if tree_walk {
                    Backend::TreeWalk
                } else {
                    Backend::Vm
                },
                seed,
                profile,
                Timing::Monotonic,
                Limits::default(),
            );
            let mut observed = ObservedDriver::new(&mut driver, collector);
            let outcome = if tree_walk {
                interp::run_main_with_profile(
                    &analyzed.checked,
                    &units,
                    &launch,
                    &mut observed,
                    profile,
                )
            } else {
                wizc::vm::run_main_with_profile(
                    &analyzed.checked,
                    &units,
                    &launch,
                    &mut observed,
                    profile,
                )
            };
            observed.collector.finish(&outcome);
            observation_error = destination.publish(&observed.collector).err();
            outcome
        } else if tree_walk {
            interp::run_main_with_profile(&analyzed.checked, &units, &launch, &mut driver, profile)
        } else {
            wizc::vm::run_main_with_profile(
                &analyzed.checked,
                &units,
                &launch,
                &mut driver,
                profile,
            )
        }
    };
    if let Some(error) = &outcome.entry_error {
        eprint!("{error}");
    }
    if let Some(failure) = &outcome.failure {
        eprint!("{failure}");
        // A failure you cannot reproduce is a failure you cannot fix.
        if uses_random(&analyzed) {
            eprintln!("  reproduce with --seed {seed}");
        }
    }
    if let Some(error) = &observation_error {
        eprintln!(
            "error: observation publication (guest exit {}): {error}",
            outcome.code
        );
    }
    ExitCode::from(if outcome.code == 0 && observation_error.is_some() {
        1
    } else {
        outcome.code
    })
}

fn build(file: Option<&Path>, output: &Path) -> ExitCode {
    let analyzed = match analyze_at(file, Format::Human) {
        Ok(analyzed) => analyzed,
        Err(code) => return code,
    };
    match report(&analyzed, false) {
        Ok(true) => {}
        Ok(false) => return ExitCode::FAILURE,
        Err(error) => return fail(Format::Human, error),
    }
    let units = units(&analyzed.modules);
    let bytes = match wizc::artifact::build(&analyzed.checked, &units) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
        }
    };
    let publication = match output::publish_new(output, &bytes) {
        Ok(publication) => publication,
        Err(failure) => {
            eprintln!("error: {}", failure.message());
            return ExitCode::FAILURE;
        }
    };
    publication.report();
    println!("wrote {} bytes to {}", bytes.len(), output.display());
    ExitCode::SUCCESS
}

#[cfg(unix)]
fn open_parent_directory(parent: &Path) -> std::io::Result<Option<std::fs::File>> {
    std::fs::File::open(parent).map(Some)
}

#[cfg(not(unix))]
fn open_parent_directory(_parent: &Path) -> std::io::Result<Option<std::fs::File>> {
    Ok(None)
}

/// Whether anything this program can reach draws from `std.random`.
///
/// The seed only matters to a program that uses it, and a line about seeds on
/// a program that does not is noise.
fn uses_random(analyzed: &Analyzed) -> bool {
    let world = analyzed.checked.world();
    let Some(random) = world.effects.lookup("random") else {
        return false;
    };
    analyzed.checked.main_fn().is_some_and(|id| {
        analyzed.checked.effects().fns[id.0 as usize]
            .ground
            .contains(random)
    })
}

/// Why a `--allow` flag could not be read, in the words every frontend uses.
fn allowance_error(error: &wizc::authority::AllowanceError) -> String {
    use wizc::authority::AllowanceError;
    match error {
        AllowanceError::Scoped(grant) => {
            // `effect:target`: splitting on `.` would offer `net:api` for `net:api.example.com`.
            let whole = grant.split(':').next().unwrap_or(grant.as_str());
            format!(
                "error: `--allow {grant}` narrows an effect to one target, and narrowing is an \
                 attenuation of the root capability rather than a flag: the root exists, but \
                 nothing narrows it yet. Grant the whole effect: `--allow {whole}`"
            )
        }
        AllowanceError::Unknown(grant) => format!(
            "error: no effect named `{grant}`: `wzi effects` lists what this program declares"
        ),
    }
}

/// How many in-memory rounds `wzi fix` allows before deciding it is not
/// converging.
const FIX_ROUNDS: usize = 8;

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

/// Applies every `MachineApplicable` fix-it, then re-formats what changed.
/// Anything less certain is left for a human: that is what applicability is for.
fn fix(profile: CompilerProfile, file: Option<&Path>, check_only: bool, json: bool) -> ExitCode {
    let format = Format::of(json);
    let request = CompilerRequest::new(profile);
    let db = wizc::RootDatabase::default();
    let (mut session, complete_project) = match open_session_classified_with_request(&request, file)
    {
        Ok(opened) => opened,
        Err(error) => return fail_request(format, &request, error),
    };
    let mut originals = Vec::new();
    let mut originals_capacity = 0;
    for module in &session.modules {
        if let Err(error) = request.work(1) {
            return fail_request(format, &request, error);
        }
        let original = if module.is_prelude() {
            None
        } else {
            Some((
                match request.copy_temporary_text(&module.path) {
                    Ok(path) => path,
                    Err(error) => return fail_request(format, &request, error),
                },
                match request.copy_temporary_text(&module.source) {
                    Ok(source) => source,
                    Err(error) => return fail_request(format, &request, error),
                },
            ))
        };
        if let Err(error) = admit_collection_element(&request, originals_capacity) {
            return fail_request(format, &request, error);
        }
        if let Err(error) = request.push_vec(&mut originals, &mut originals_capacity, original) {
            return fail_request(format, &request, error);
        }
    }
    if let Err(error) = settle_machine_fixes(&request, &db, &mut session) {
        return fail_request(format, &request, error);
    }
    let canonical = if complete_project {
        match session.canonical_name_change_with_request(&request) {
            Ok(change) => Some(change),
            Err(wizc::api::RenameError::Rejected(failure)) => {
                let (code, message) = match failure.into_parts_with_request(&request) {
                    Ok(parts) => parts,
                    Err(error) => return fail_request(format, &request, error),
                };
                return fail_request(format, &request, Failure::Message { code, message });
            }
            Err(wizc::api::RenameError::Compiler(error)) => {
                return fail_request(format, &request, error);
            }
        }
    } else {
        None
    };
    let (mut modules, entry) = match session.into_modules_with_request(&request) {
        Ok(parts) => parts,
        Err(error) => return fail_request(format, &request, error),
    };
    if let Some(change) = &canonical
        && let Err(error) = apply_workspace_change(&request, &db, &mut modules, change)
    {
        return fail_request(format, &request, error);
    }
    session = match Session::from_modules_with_request(&request, modules, entry) {
        Ok(session) => session,
        Err(error) => return fail_request(format, &request, error),
    };
    if let Err(error) = settle_machine_fixes(&request, &db, &mut session) {
        return fail_request(format, &request, error);
    }

    let mut formatted = Vec::new();
    let mut formatted_capacity = 0;
    for (index, module) in session.modules.iter().enumerate() {
        if let Err(error) = request.work(1) {
            return fail_request(format, &request, error);
        }
        let Some((old_path, old_source)) = &originals[index] else {
            continue;
        };
        let path_changed = match request.text_eq(&module.path, old_path) {
            Ok(same) => !same,
            Err(error) => return fail_request(format, &request, error),
        };
        let source_changed = match request.text_eq(&module.source, old_source) {
            Ok(same) => !same,
            Err(error) => return fail_request(format, &request, error),
        };
        if path_changed || source_changed {
            match wizc::fmt::format_file_with_request(&request, &db, &module.path, &module.source) {
                Ok(source) => {
                    let changed = match request.text_eq(&source, &module.source) {
                        Ok(same) => !same,
                        Err(error) => return fail_request(format, &request, error),
                    };
                    if changed {
                        let path = match request.copy_temporary_text(&module.path) {
                            Ok(path) => path,
                            Err(error) => return fail_request(format, &request, error),
                        };
                        if let Err(error) = admit_collection_element(&request, formatted_capacity) {
                            return fail_request(format, &request, error);
                        }
                        if let Err(error) = request.push_vec(
                            &mut formatted,
                            &mut formatted_capacity,
                            (path, source),
                        ) {
                            return fail_request(format, &request, error);
                        }
                    } else {
                        if let Err(error) = charge_owned_text_retirement_walk(&request, &source) {
                            return fail_request(format, &request, error);
                        }
                        drop(source);
                    }
                }
                Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                    if let Err(error) = wizc::diagnostics::charge_retirement_walk_with_request(
                        &request,
                        &diagnostics,
                    ) {
                        return fail_request(format, &request, error);
                    }
                    drop(diagnostics);
                }
                Err(wizc::fmt::FormatError::Compiler(error)) => {
                    return fail_request(format, &request, error);
                }
            }
        }
    }
    if let Err(error) =
        charge_scalar_collection_retirement_walk(&request, formatted_capacity, formatted.len())
    {
        return fail_request(format, &request, error);
    }
    for (path, source) in formatted {
        let edited = edit_candidate(&request, &mut session, &path, &source);
        if request.poll().is_ok() {
            for text in [&path, &source] {
                if let Err(error) = charge_owned_text_retirement_walk(&request, text) {
                    return fail_request(format, &request, error);
                }
            }
        }
        drop((path, source));
        if let Err(error) = edited {
            return fail_request(format, &request, error);
        }
    }

    let formatting_reintroduced_a_fix =
        match session
            .modules
            .iter()
            .enumerate()
            .try_fold(false, |found, (index, module)| {
                request.work(1)?;
                if found || module.is_prelude() {
                    Ok(found)
                } else {
                    session.has_machine_fix_with_request(&request, index)
                }
            }) {
            Ok(found) => found,
            Err(error) => return fail_request(format, &request, error),
        };
    if formatting_reintroduced_a_fix {
        let failure = match failure_with_request(
            &request,
            "fixes-do-not-settle",
            format_args!("formatting reintroduced a machine-applicable fix; nothing was written"),
        ) {
            Ok(failure) => failure,
            Err(error) => return fail_request(format, &request, error),
        };
        return fail_request(format, &request, failure);
    }

    let mut changes = Vec::new();
    let mut changes_capacity = 0;
    let mut changed = Vec::new();
    let mut changed_capacity = 0;
    for (index, module) in session.modules.iter().enumerate() {
        if let Err(error) = request.work(1) {
            return fail_request(format, &request, error);
        }
        let Some((old_path, old_source)) = originals[index].as_ref() else {
            continue;
        };
        let same_path = match request.text_eq(&module.path, old_path) {
            Ok(same) => same,
            Err(error) => return fail_request(format, &request, error),
        };
        let same_source = match request.text_eq(&module.source, old_source) {
            Ok(same) => same,
            Err(error) => return fail_request(format, &request, error),
        };
        if same_path && same_source {
            continue;
        }
        let old_path = match project::copy_path_with_request(&request, Path::new(old_path)) {
            Ok(path) => path,
            Err(error) => return fail_request(format, &request, error),
        };
        let new_path = match project::copy_path_with_request(&request, Path::new(&module.path)) {
            Ok(path) => path,
            Err(error) => return fail_request(format, &request, error),
        };
        let shown = match project::module_path_text_with_request(&request, &new_path)
            .and_then(|path| request.copy_temporary_text(path))
        {
            Ok(path) => path,
            Err(error) => return fail_request(format, &request, error),
        };
        let original = match request.copy_temporary_text(old_source) {
            Ok(source) => source,
            Err(error) => return fail_request(format, &request, error),
        };
        let source = match request.copy_temporary_text(&module.source) {
            Ok(source) => source,
            Err(error) => return fail_request(format, &request, error),
        };
        if let Err(error) = admit_collection_element(&request, changes_capacity) {
            return fail_request(format, &request, error);
        }
        if let Err(error) = request.push_vec(
            &mut changes,
            &mut changes_capacity,
            CommitChange {
                old_path,
                new_path,
                original,
                source,
            },
        ) {
            return fail_request(format, &request, error);
        }
        if let Err(error) = admit_collection_element(&request, changed_capacity) {
            return fail_request(format, &request, error);
        }
        if let Err(error) = request.push_vec(&mut changed, &mut changed_capacity, shown) {
            return fail_request(format, &request, error);
        }
    }

    let output = match (|| {
        let mut output = compiler::Output::new(&request)?;
        if json {
            #[derive(serde::Serialize)]
            struct Report<'a> {
                applied: bool,
                fixed: &'a [String],
            }
            output.stdout().push_json_pretty(&Report {
                applied: !check_only,
                fixed: &changed,
            })?;
            output.stdout().push_str("\n")?;
        } else {
            for path in &changed {
                output.stdout().push_format(format_args!("{path}\n"))?;
            }
            if check_only && !changed.is_empty() {
                output.stderr().push_format(format_args!(
                    "{} file{} would be fixed\n",
                    changed.len(),
                    if changed.len() == 1 { "" } else { "s" }
                ))?;
            } else if !check_only {
                output.stdout().push_format(format_args!(
                    "fixed {} file{}\n",
                    changed.len(),
                    if changed.len() == 1 { "" } else { "s" }
                ))?;
            }
        }
        output.finish()
    })() {
        Ok(output) => output,
        Err(error) => return fail_request(format, &request, error),
    };
    if let Err(error) = request.try_publish() {
        return fail(format, error);
    }
    if !check_only && let Err(error) = commit_changes(&changes) {
        return fail(format, error);
    }

    output.print();
    if check_only && !changed.is_empty() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn settle_machine_fixes(
    request: &CompilerRequest,
    db: &wizc::RootDatabase,
    session: &mut Session,
) -> Result<(), Failure> {
    let mut settled = false;
    for _ in 0..FIX_ROUNDS {
        let mut pending = Vec::new();
        let mut pending_capacity = 0;
        for (index, module) in session.modules.iter().enumerate() {
            request.work(1)?;
            if module.is_prelude() {
                continue;
            }
            let patched = match session.machine_fix_source_with_request(request, index)? {
                MachineFixSource::None => continue,
                MachineFixSource::Changed(source) => source,
                MachineFixSource::Overlapping => {
                    let failure = failure_with_request(
                        request,
                        "overlapping-fixes",
                        format_args!("overlapping fixes in {}", module.path),
                    )?;
                    retire_pending_fixes(request, &pending, pending_capacity)?;
                    return Err(failure);
                }
            };
            // A partly-fixed file may not format yet: the errors still in it
            // are what the next round repairs, or are the ones no *machine
            // applicable* fix-it covers, and the formatter refuses anything it
            // cannot lex or parse. So it is written unformatted and formatted
            // once it parses.
            //
            // What that must not hide is a fix-it that breaks a file which was
            // fine: the fallback would write the wreckage and report success.
            // The test is whether this patch made things worse, not whether the
            // result is perfect.
            let patched = match wizc::fmt::format_file_with_request(
                request,
                db,
                &module.path,
                &patched,
            ) {
                Ok(formatted) => {
                    charge_owned_text_retirement_walk(request, &patched)?;
                    formatted
                }
                Err(wizc::fmt::FormatError::Compiler(error)) => return Err(error.into()),
                Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                    wizc::diagnostics::charge_retirement_walk_with_request(request, &diagnostics)?;
                    drop(diagnostics);
                    match wizc::fmt::format_file_with_request(
                        request,
                        db,
                        &module.path,
                        &module.source,
                    ) {
                        Ok(formatted) => {
                            let failure = failure_with_request(
                                request,
                                "fix-broke-the-file",
                                format_args!(
                                    "a fix applied to {} left source `wzi fmt` refuses, and the file \
                                     parsed before it: the fix-it is wrong. Nothing was written.",
                                    module.path
                                ),
                            )?;
                            charge_owned_text_retirement_walk(request, &formatted)?;
                            drop(formatted);
                            charge_owned_text_retirement_walk(request, &patched)?;
                            retire_pending_fixes(request, &pending, pending_capacity)?;
                            return Err(failure);
                        }
                        Err(wizc::fmt::FormatError::Compiler(error)) => return Err(error.into()),
                        Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                            wizc::diagnostics::charge_retirement_walk_with_request(
                                request,
                                &diagnostics,
                            )?;
                            drop(diagnostics);
                            patched
                        }
                    }
                }
            };
            if request.text_eq(&patched, &module.source)? {
                charge_owned_text_retirement_walk(request, &patched)?;
                continue;
            }
            let path = request.copy_temporary_text(&module.path)?;
            admit_collection_element(request, pending_capacity)?;
            request.push_vec(&mut pending, &mut pending_capacity, (path, patched))?;
        }
        if pending.is_empty() {
            settled = true;
            break;
        }
        charge_scalar_collection_retirement_walk(request, pending_capacity, pending.len())?;
        for (path, source) in pending {
            let edited = edit_candidate(request, session, &path, &source);
            if request.poll().is_ok() {
                charge_owned_text_retirement_walk(request, &path)?;
                charge_owned_text_retirement_walk(request, &source)?;
            }
            drop((path, source));
            edited?;
        }
    }
    if !settled {
        return Err(failure_with_request(
            request,
            "fixes-do-not-settle",
            format_args!(
                "still finding fixes after {FIX_ROUNDS} rounds: two of them may be \
                 undoing each other. Nothing was written."
            ),
        )?);
    }
    Ok(())
}

fn retire_pending_fixes(
    request: &CompilerRequest,
    pending: &[(String, String)],
    capacity: u64,
) -> Result<(), CompilerError> {
    charge_scalar_collection_retirement_walk(request, capacity, pending.len())?;
    for (path, source) in pending {
        charge_owned_text_retirement_walk(request, path)?;
        charge_owned_text_retirement_walk(request, source)?;
    }
    request.poll()
}

fn edit_candidate(
    request: &CompilerRequest,
    session: &mut Session,
    path: &str,
    source: &str,
) -> Result<(), Failure> {
    let prepared = session
        .prepare_edit_with_request(request, path, source)?
        .ok_or(CompilerError::Invalidated)?;
    prepared.commit();
    Ok(())
}

fn apply_workspace_change(
    request: &CompilerRequest,
    db: &wizc::RootDatabase,
    modules: &mut [ModuleData],
    change: &wizc::api::WorkspaceChange,
) -> Result<(), Failure> {
    for file_edits in &change.edits {
        request.work(1)?;
        let Some(index) = module_index_with_request(request, modules, &file_edits.file)? else {
            return Err(failure_with_request(
                request,
                "unknown-file",
                format_args!("rename produced edits for unknown file {}", file_edits.file),
            )?);
        };
        let module = &modules[index];
        let Some(source) =
            wizc::diagnostics::apply_with_request(request, &module.source, &file_edits.edits)?
        else {
            return Err(failure_with_request(
                request,
                "overlapping-renames",
                format_args!("rename produced overlapping edits in {}", module.path),
            )?);
        };
        project::admit_module_data_owner(request)?;
        let next =
            project::analyze_source_with_request(request, db, &module.name, &module.path, source)?;
        project::charge_module_data_retirement_walk(request, &modules[index])?;
        modules[index] = next;
    }
    for rename in &change.renames {
        request.work(1)?;
        let Some(index) = module_index_with_request(request, modules, &rename.old_file)? else {
            return Err(failure_with_request(
                request,
                "unknown-file",
                format_args!("rename refers to unknown file {}", rename.old_file),
            )?);
        };
        let module = &modules[index];
        let stem = project::module_stem_text_with_request(request, Path::new(&rename.new_file))?;
        let name = request.copy_temporary_text(stem.unwrap_or(&module.name))?;
        let source = request.copy_temporary_text(&module.source)?;
        project::admit_module_data_owner(request)?;
        let next =
            project::analyze_source_with_request(request, db, &name, &rename.new_file, source)?;
        charge_owned_text_retirement_walk(request, &name)?;
        drop(name);
        project::charge_module_data_retirement_walk(request, &modules[index])?;
        modules[index] = next;
    }
    Ok(())
}

fn module_index_with_request(
    request: &CompilerRequest,
    modules: &[ModuleData],
    file: &str,
) -> Result<Option<usize>, CompilerError> {
    for (index, module) in modules.iter().enumerate() {
        request.work(1)?;
        if !module.is_prelude() && project::same_file_with_request(request, &module.path, file)? {
            return Ok(Some(index));
        }
    }
    request.poll()?;
    Ok(None)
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

/// Applies non-overlapping edits back-to-front. `None` if any two overlap.
/// The effect tree: what each function can do, straight from the analysis the
/// compiler already ran. Tools never re-derive what the compiler knows.
fn effects(file: Option<&Path>, json: bool) -> ExitCode {
    let session = match open_session(file, Format::of(json)) {
        Ok(session) => session,
        Err(code) => return code,
    };
    // Diagnostics are reported, but the tree still goes out: `missing-effect`
    // is exactly when someone wants to see what the compiler thinks a function
    // does.
    let found = match session.diagnostics() {
        Ok(found) => found,
        Err(error) => return fail(Format::of(json), error),
    };
    let clean = found
        .iter()
        .all(|entry| entry.diagnostic.severity != wizc::diagnostics::Severity::Error);

    let rows = match session.effects() {
        Ok(rows) => rows,
        Err(error) => return fail(Format::of(json), error),
    };
    if json {
        // Both halves in one object. They used to be the rendered diagnostics
        // printed to stdout and then the JSON after them, so the stream parsed
        // as neither.
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "diagnostics": found,
                "effects": rows,
            }))
            .expect("effects serialize")
        );
        return if clean {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    if let Err(error) = report_diagnostics(&session, &found, Format::Human) {
        return fail(Format::Human, error);
    }
    let mut current = String::new();
    for row in &rows {
        if row.module != current {
            current = row.module.clone();
            println!("{current}");
        }
        // An incomplete summary is a lower bound, never a proof of freedom.
        let mut shown = match (row.inferred.is_empty(), row.unknown) {
            (true, false) => "authority-free".to_string(),
            (true, true) => "nothing found yet".to_string(),
            (false, _) => row.inferred.join(", "),
        };
        if row.unknown {
            shown.push_str(" (incomplete: a hole or unresolved call may add more)");
        }
        if !row.forwards.is_empty() {
            shown.push_str(&format!(" + whatever {} does", row.forwards.join(", ")));
        }
        if !row.cleanup_forwards.is_empty() {
            shown.push_str(&format!(
                " + whatever cleanup of {} does",
                row.cleanup_forwards.join(", ")
            ));
        }
        if let Some(declared) = &row.declared {
            let ceiling = if declared.is_empty() {
                "authority-free".to_string()
            } else {
                declared.join(", ")
            };
            shown.push_str(&format!(" (declared ceiling: {ceiling})"));
        }
        if !row.reserved.is_empty() {
            shown.push_str(&format!(" (reserves {})", row.reserved.join(", ")));
        }
        println!("  {}: inferred: {shown}", row.function);
    }
    if rows.is_empty() {
        println!("no functions");
    }
    if clean {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn fmt(profile: CompilerProfile, paths: &[PathBuf], check_only: bool, json: bool) -> ExitCode {
    let request = CompilerRequest::new(profile);
    let mut output = match compiler::Output::new(&request) {
        Ok(output) => output,
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    let files = match project::discover_format_sources_with_request(&request, paths) {
        Ok(files) => match project::FormatSource::transfer_collection_with_request(&request, files)
        {
            Ok(files) => files,
            Err(error) => return fail_request(Format::of(json), &request, error),
        },
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    let db = wizc::RootDatabase::default();
    let mut changed: Vec<String> = Vec::new();
    let mut changed_capacity = 0;
    let mut changes: Vec<CommitChange> = Vec::new();
    let mut changes_capacity = 0;
    #[derive(serde::Serialize)]
    #[serde(untagged)]
    enum Problem {
        Failure {
            code: &'static str,
            error: String,
            file: String,
        },
        Diagnostic {
            code: &'static str,
            file: String,
            fixits: Vec<wizc::diagnostics::FixIt>,
            labels: Vec<wizc::diagnostics::Label>,
            message: String,
            severity: wizc::diagnostics::Severity,
            span: wizc::span::Span,
        },
    }
    let mut problems: Vec<Problem> = Vec::new();
    let mut problems_capacity = 0;
    let mut checked = 0;
    let mut failed = false;
    for source in files {
        if let Err(error) = request.work(1) {
            return fail_request(Format::of(json), &request, error);
        }
        checked += 1;
        let (name, file) = match source.into_parts_with_request(&request) {
            Ok(parts) => parts,
            Err(error) => return fail_request(Format::of(json), &request, error),
        };
        let (target, source) = match file {
            Ok(file) => match file.into_parts_with_request(&request) {
                Ok(parts) => parts,
                Err(error) => return fail_request(Format::of(json), &request, error),
            },
            Err(error) => {
                failed = true;
                if !json
                    && let Err(error) = output
                        .stderr()
                        .push_format(format_args!("error: {}\n", error.message))
                {
                    return fail_request(Format::Human, &request, error);
                }
                let code = error.code;
                let message = match request.copy_temporary_text(&error.message) {
                    Ok(message) => message,
                    Err(error) => return fail_request(Format::of(json), &request, error),
                };
                if let Err(error) = error.retire_with_request(&request) {
                    return fail_request(Format::of(json), &request, error);
                }
                if let Err(error) = admit_collection_element(&request, problems_capacity) {
                    return fail_request(Format::of(json), &request, error);
                }
                if let Err(error) = request.push_vec(
                    &mut problems,
                    &mut problems_capacity,
                    Problem::Failure {
                        code,
                        error: message,
                        file: name,
                    },
                ) {
                    return fail_request(Format::of(json), &request, error);
                }
                continue;
            }
        };
        let target_name = match project::path_display_with_request(&request, &target) {
            Ok(name) => name,
            Err(error) => return fail_request(Format::of(json), &request, error),
        };
        let formatted = wizc::fmt::format_file_with_request(&request, &db, &target_name, &source);
        if request.poll().is_ok()
            && let Err(error) = charge_owned_text_retirement_walk(&request, &target_name)
        {
            return fail_request(Format::of(json), &request, error);
        }
        drop(target_name);
        match formatted {
            Ok(formatted)
                if match request.text_eq(&formatted, &source) {
                    Ok(same) => same,
                    Err(error) => return fail_request(Format::of(json), &request, error),
                } =>
            {
                for text in [&formatted, &source, &name] {
                    if let Err(error) = charge_owned_text_retirement_walk(&request, text) {
                        return fail_request(Format::of(json), &request, error);
                    }
                }
                if let Err(error) = charge_owned_path_retirement_walk(&request) {
                    return fail_request(Format::of(json), &request, error);
                }
                drop((formatted, source, name, target));
            }
            Ok(formatted) => {
                let old_path = match project::copy_path_with_request(&request, &target) {
                    Ok(path) => path,
                    Err(error) => return fail_request(Format::of(json), &request, error),
                };
                if let Err(error) = admit_collection_element(&request, changes_capacity) {
                    return fail_request(Format::of(json), &request, error);
                }
                if let Err(error) = request.push_vec(
                    &mut changes,
                    &mut changes_capacity,
                    CommitChange {
                        old_path,
                        new_path: target,
                        original: source,
                        source: formatted,
                    },
                ) {
                    return fail_request(Format::of(json), &request, error);
                }
                if let Err(error) = admit_collection_element(&request, changed_capacity) {
                    return fail_request(Format::of(json), &request, error);
                }
                if let Err(error) = request.push_vec(&mut changed, &mut changed_capacity, name) {
                    return fail_request(Format::of(json), &request, error);
                }
            }
            Err(wizc::fmt::FormatError::Compiler(error)) => {
                return fail_request(Format::of(json), &request, error);
            }
            Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                failed = true;
                let prepared =
                    match wizc::diagnostics::Source::new_with_request(&request, &name, &source) {
                        Ok(value) => value,
                        Err(error) => return fail_request(Format::of(json), &request, error),
                    };
                if let Err(error) = charge_scalar_collection_retirement_walk(
                    &request,
                    u64::from(!diagnostics.is_empty()),
                    diagnostics.len(),
                ) {
                    return fail_request(Format::of(json), &request, error);
                }
                for diagnostic in diagnostics {
                    if !json {
                        if let Err(error) =
                            prepared.render_into_with_request(&diagnostic, output.stdout())
                        {
                            return fail_request(Format::Human, &request, error);
                        }
                        if let Err(error) = output.stdout().push_str("\n\n") {
                            return fail_request(Format::Human, &request, error);
                        }
                    }
                    let wizc::diagnostics::Diagnostic {
                        code,
                        severity,
                        span,
                        message,
                        labels,
                        fixits,
                    } = diagnostic;
                    let file = match request.copy_temporary_text(&name) {
                        Ok(file) => file,
                        Err(error) => return fail_request(Format::of(json), &request, error),
                    };
                    if let Err(error) = admit_collection_element(&request, problems_capacity) {
                        return fail_request(Format::of(json), &request, error);
                    }
                    if let Err(error) = request.push_vec(
                        &mut problems,
                        &mut problems_capacity,
                        Problem::Diagnostic {
                            code,
                            file,
                            fixits,
                            labels,
                            message,
                            severity,
                            span,
                        },
                    ) {
                        return fail_request(Format::of(json), &request, error);
                    }
                }
                if let Err(error) = prepared.retire_with_request() {
                    return fail_request(Format::of(json), &request, error);
                }
                for text in [&source, &name] {
                    if let Err(error) = charge_owned_text_retirement_walk(&request, text) {
                        return fail_request(Format::of(json), &request, error);
                    }
                }
                if let Err(error) = charge_owned_path_retirement_walk(&request) {
                    return fail_request(Format::of(json), &request, error);
                }
                drop((source, name, target));
            }
        }
    }

    let prepared = if json {
        #[derive(serde::Serialize)]
        struct Report<'a> {
            applied: bool,
            changed: &'a [String],
            checked: usize,
            problems: &'a [Problem],
        }
        if let Err(error) = output.stdout().push_json_pretty(&Report {
            applied: !check_only && !failed,
            changed: &changed,
            checked,
            problems: &problems,
        }) {
            return fail_request(Format::Json, &request, error);
        }
        if let Err(error) = output.stdout().push_str("\n") {
            return fail_request(Format::Json, &request, error);
        }
        output.finish()
    } else {
        if check_only || !failed {
            for path in &changed {
                if let Err(error) = output.stdout().push_format(format_args!("{path}\n")) {
                    return fail_request(Format::Human, &request, error);
                }
            }
        }
        if failed && !check_only {
            if let Err(error) = output.stderr().push_str("no files were changed\n") {
                return fail_request(Format::Human, &request, error);
            }
        } else if check_only && !changed.is_empty() {
            if let Err(error) = output.stderr().push_format(format_args!(
                "{} file{} would be reformatted\n",
                changed.len(),
                if changed.len() == 1 { "" } else { "s" }
            )) {
                return fail_request(Format::Human, &request, error);
            }
        } else if !check_only
            && let Err(error) = output.stdout().push_format(format_args!(
                "formatted {} of {} file{}\n",
                changed.len(),
                checked,
                if checked == 1 { "" } else { "s" }
            ))
        {
            return fail_request(Format::Human, &request, error);
        }
        output.finish()
    };
    let output = match prepared {
        Ok(output) => output,
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    if let Err(error) = request.try_publish() {
        return fail(Format::of(json), error);
    }
    if !check_only
        && !failed
        && let Err(error) = commit_changes(&changes)
    {
        return fail(Format::of(json), error);
    }
    output.print();
    if failed || (check_only && !changed.is_empty()) {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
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

#[cfg(test)]
mod tests {
    use super::*;
    use wizc::compiler_control::{CompilerLimits, CompilerUsage};

    fn missing_path() -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "wizzy-cli-request-boundary-{}-{nonce}/missing.wzi",
            std::process::id()
        ))
    }

    fn missing_error(request: &CompilerRequest, path: &Path) -> CompilerError {
        match open_session_with_request(request, Some(path)) {
            Ok(_) => panic!("missing source unexpectedly opened"),
            Err(error) => error,
        }
    }

    fn render_missing(
        request: &CompilerRequest,
        path: &Path,
    ) -> Result<(String, String), CompilerError> {
        let error = missing_error(request, path);
        match publish_request_failure(request, Format::Human, error)? {
            PreparedFailure::Output(output) => Ok(output.into_parts()),
            PreparedFailure::Sarif(_) => unreachable!("human failure produced SARIF"),
        }
    }

    fn limits_for(usage: CompilerUsage) -> CompilerLimits {
        CompilerLimits {
            operation_source_bytes: usage.operation_source_bytes,
            modules: usage.modules,
            import_edges: usage.import_edges,
            program_targets: usage.program_targets,
            work: usage.work,
            storage: usage.storage,
            diagnostics: usage.diagnostics,
            answer_bytes: usage.answer_bytes,
            ..CompilerLimits::V1
        }
    }

    #[test]
    fn controlled_failure_messages_are_retired_before_publication() {
        let request = CompilerRequest::new(CompilerProfile::default());
        let failure = failure_with_request(
            &request,
            "controlled-failure",
            format_args!("controlled failure"),
        )
        .unwrap();
        let prepared = publish_request_failure(&request, Format::Human, failure).unwrap();
        let PreparedFailure::Output(output) = prepared else {
            panic!("human failure produced SARIF")
        };
        assert_eq!(
            output.into_parts(),
            (String::new(), "error: controlled failure\n".to_string())
        );
        assert!(!request.cancel_handle().cancel());
        assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
    }

    #[test]
    fn missing_file_failure_has_exact_refusal_and_cancellation_boundaries() {
        let path = missing_path();
        assert!(!path.exists());

        let baseline = CompilerRequest::new(CompilerProfile::default());
        let (stdout, stderr) = render_missing(&baseline, &path).unwrap();
        let usage = baseline.usage();
        assert!(stdout.is_empty());
        assert!(stderr.starts_with("error: cannot read"), "{stderr}");
        assert!(stderr.contains("missing.wzi"), "{stderr}");
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        assert!(usage.answer_bytes > 0);
        assert!(!baseline.cancel_handle().cancel());

        let exact = CompilerRequest::new(limits_for(usage).validate().unwrap());
        assert_eq!(render_missing(&exact, &path).unwrap(), (stdout, stderr));
        assert_eq!(exact.usage(), usage);
        assert!(!exact.cancel_handle().cancel());

        for limits in [
            CompilerLimits {
                work: usage.work - 1,
                ..limits_for(usage)
            },
            CompilerLimits {
                storage: usage.storage - 1,
                ..limits_for(usage)
            },
            CompilerLimits {
                answer_bytes: usage.answer_bytes - 1,
                ..limits_for(usage)
            },
        ] {
            let refused = CompilerRequest::new(limits.validate().unwrap());
            let error = match render_missing(&refused, &path) {
                Ok(_) => panic!("one-under request published"),
                Err(error) => error,
            };
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(refused.try_publish(), Err(error));
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let error = missing_error(&cancelled, &path);
        assert!(matches!(error, CompilerError::Load(_)));
        let before = cancelled.usage();
        assert!(cancelled.cancel_handle().cancel());
        let error = match publish_request_failure(&cancelled, Format::Human, error) {
            Ok(_) => panic!("cancelled request published"),
            Err(error) => error,
        };
        assert_eq!(error, CompilerError::Cancelled);
        assert_eq!(cancelled.usage(), before);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    fn manifest_fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wizc/tests/fixtures/embedded/programs/authority")
            .join(name)
    }

    fn published_capabilities(
        request: &CompilerRequest,
        path: &Path,
        json: bool,
    ) -> Result<(String, String, bool), CompilerError> {
        let session = open_session_with_request(request, Some(path))?;
        let (output, incomplete) = prepare_capabilities(request, &session, json)?;
        request.try_publish()?;
        let (stdout, stderr) = output.into_parts();
        Ok((stdout, stderr, incomplete))
    }

    #[test]
    fn capabilities_loading_aggregation_retirement_and_output_share_exact_limits() {
        let path = manifest_fixture("g053_manifest_rich_facts.wzi");
        for json in [false, true] {
            let baseline = CompilerRequest::new(CompilerProfile::default());
            let expected = published_capabilities(&baseline, &path, json).unwrap();
            assert!(expected.1.is_empty());
            assert!(!expected.2);
            if json {
                let value: serde_json::Value = serde_json::from_str(&expected.0).unwrap();
                assert_eq!(value["program"]["inferred"], serde_json::json!([]));
                assert_eq!(value["program"]["declarations"][0]["name"], "main");
            } else {
                for text in [
                    "g053_manifest_rich_facts.answer at ",
                    "Declared authority: io",
                    "Reserved headroom: io",
                    "Cleanup forwards: T",
                    "<prelude>",
                    "g053_manifest_rich_facts.output at ",
                    super::SUSPENSION_NOTE,
                ] {
                    assert!(
                        expected.0.contains(text),
                        "missing {text:?}: {}",
                        expected.0
                    );
                }
            }
            let usage = baseline.usage();
            assert!(usage.operation_source_bytes > 0);
            assert!(usage.modules > 0);
            assert!(usage.work > 0 && usage.storage > 0 && usage.answer_bytes > 0);
            let exact = CompilerRequest::new(limits_for(usage).validate().unwrap());
            assert_eq!(
                published_capabilities(&exact, &path, json).unwrap(),
                expected
            );
            assert_eq!(exact.usage(), usage);
            for limits in [
                CompilerLimits {
                    work: usage.work - 1,
                    ..limits_for(usage)
                },
                CompilerLimits {
                    storage: usage.storage - 1,
                    ..limits_for(usage)
                },
                CompilerLimits {
                    answer_bytes: usage.answer_bytes - 1,
                    ..limits_for(usage)
                },
            ] {
                let refused = CompilerRequest::new(limits.validate().unwrap());
                let error = published_capabilities(&refused, &path, json)
                    .expect_err("one-under request published");
                assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
                let stopped = refused.usage();
                assert_eq!(
                    published_capabilities(&refused, &path, json).err(),
                    Some(error.clone())
                );
                assert_eq!(refused.usage(), stopped);
                assert_eq!(refused.try_publish(), Err(error));
            }
            let cancelled = CompilerRequest::new(CompilerProfile::default());
            assert!(cancelled.cancel_handle().cancel());
            assert_eq!(
                published_capabilities(&cancelled, &path, json),
                Err(CompilerError::Cancelled)
            );
            assert_eq!(cancelled.usage(), CompilerUsage::default());
            let interrupted = CompilerRequest::new(CompilerProfile::default());
            let session = open_session_with_request(&interrupted, Some(&path)).unwrap();
            let (output, incomplete) = prepare_capabilities(&interrupted, &session, json).unwrap();
            assert!(!incomplete);
            let before = interrupted.usage();
            assert!(interrupted.cancel_handle().cancel());
            assert_eq!(interrupted.try_publish(), Err(CompilerError::Cancelled));
            assert_eq!(interrupted.usage(), before);
            drop(output);
        }
    }

    #[test]
    fn capabilities_preserve_incomplete_lower_bounds_and_ordinary_load_failure() {
        let path = manifest_fixture("an_unresolved_call_says_the_manifest_may_understate-01.wzi");
        for json in [false, true] {
            let request = CompilerRequest::new(CompilerProfile::default());
            let (stdout, stderr, incomplete) =
                published_capabilities(&request, &path, json).unwrap();
            assert!(incomplete);
            assert!(stderr.is_empty());
            assert!(stdout.contains("could not resolve"), "{stdout}");
            if json {
                let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
                assert_eq!(
                    value["program"]["declarations"][0]["callable"]["unknown"],
                    true
                );
            } else {
                assert!(stdout.contains("lower bounds"));
            }
        }
        let request = CompilerRequest::new(CompilerProfile::default());
        let path = missing_path();
        assert!(matches!(
            published_capabilities(&request, &path, true),
            Err(CompilerError::Load(_))
        ));
        assert!(request.cancel_handle().cancel());
        assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
    }
}
