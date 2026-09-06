mod edit;
mod lsp;
mod mcp;
mod output;
mod queries;
mod scaffold;
mod serve;
mod wire;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use edit::{CommitChange, commit_changes};
use wizc::api::Session;
use wizc::authority::Launch;
use wizc::check::Checked;
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::execution::{ConfigurationError, ExecutionOptions, ExecutionProfile};
use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};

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

    fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Message { code, message } => {
                serde_json::json!({ "code": code, "message": message })
            }
            Self::Compiler(CompilerError::Load(error)) => {
                serde_json::json!({ "code": error.code, "message": error.message })
            }
            Self::Compiler(error) => {
                serde_json::to_value(error).expect("compiler failure serializes")
            }
        }
    }
}

impl From<CompilerError> for Failure {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl From<wizc::api::RenameError> for Failure {
    fn from(error: wizc::api::RenameError) -> Self {
        match error {
            wizc::api::RenameError::Rejected(error) => error.into(),
            wizc::api::RenameError::Compiler(error) => error.into(),
        }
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

impl From<wizc::api::RenameFailure> for Failure {
    fn from(error: wizc::api::RenameFailure) -> Failure {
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

fn unreadable(path: &Path, error: &std::io::Error) -> Failure {
    Failure::Message {
        code: "cannot-read",
        message: format!("cannot read {}: {error}", path.display()),
    }
}

fn fail(format: Format, failure: impl Into<Failure>) -> ExitCode {
    let failure = failure.into();
    let rendered = match format {
        Format::Human => {
            eprintln!("error: {}", failure.message());
            return ExitCode::FAILURE;
        }
        Format::Json => serde_json::json!({
            "error": failure.to_json(),
        }),
        Format::Sarif => wizc::api::sarif_failure(failure.code(), &failure.message()),
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&rendered).expect("failure serializes")
    );
    ExitCode::FAILURE
}

#[derive(Subcommand)]
enum Command {
    /// Check a file and its imports: lexical, syntax, and type checks
    Check {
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
        /// Seed every `std.random` draw
        #[arg(long)]
        seed: Option<u64>,
        #[command(flatten)]
        execution: ExecutionArgs,
        file: Option<PathBuf>,
        /// Shrink what the tests may do, exactly as for `run`: a test that
        /// needs more than the grant stops the run before any test starts
        #[arg(long)]
        allow: Vec<String>,
        /// Grant nothing at all
        #[arg(long)]
        deny_all: bool,
        #[arg(long)]
        tree_walk: bool,
        /// Run only the tests whose name contains this
        #[arg(long)]
        filter: Option<String>,
        /// Show what tests printed even when they pass
        #[arg(long)]
        nocapture: bool,
        #[arg(long)]
        json: bool,
    },
    /// Scaffold a new Wizzy project
    New { name: String },
    /// Apply the compiler's machine-applicable fixes: above all, `uses` clauses
    Fix {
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
    Serve,
    /// Speak the Language Server Protocol over stdio
    Lsp,
    /// Speak the Model Context Protocol over stdio, for agents
    Mcp {
        /// Answer only about files under this directory; a path outside it
        /// is refused rather than read
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
    /// Format source files in the one canonical style
    Fmt {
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
        } => run(
            file.as_deref(),
            args,
            tree_walk,
            &allow,
            deny_all,
            seed,
            execution,
        ),
        Command::Build { file, output } => build(file.as_deref(), &output),
        Command::Capabilities { file, json } => capabilities(file.as_deref(), json),
        Command::Test {
            file,
            seed,
            allow,
            deny_all,
            tree_walk,
            filter,
            nocapture,
            json,
            execution,
        } => test(
            file.as_deref(),
            &TestRun {
                tree_walk,
                filter,
                nocapture,
                json,
                seed,
                allow,
                deny_all,
                execution,
            },
        ),
        Command::New { name } => new_project(&name),
        Command::Fmt { paths, check, json } => fmt(&paths, check, json),
        Command::Fix { file, check, json } => fix(file.as_deref(), check, json),
        Command::Effects { file, json } => effects(file.as_deref(), json),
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
        Command::Serve => stdio(|mut input, out| serve::run(&mut input, out)),
        Command::Lsp => stdio(lsp::run),
        Command::Mcp { root } => stdio(|mut input, out| mcp::run(&root, &mut input, out)),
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
    let found = session.diagnostics();
    if found
        .iter()
        .any(|entry| entry.diagnostic.severity == wizc::diagnostics::Severity::Error)
    {
        report_diagnostics(&session, &found, Format::of(json));
        return ExitCode::FAILURE;
    }
    let explained = match wizc::memory::explain(&session) {
        Ok(explained) => explained,
        Err(error) => {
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
    let session = open_session_with_request(&request, file).map_err(|error| fail(format, error))?;
    request.try_publish().map_err(|error| fail(format, error))?;
    Ok(session)
}

fn open_session_with_request(
    request: &CompilerRequest,
    file: Option<&Path>,
) -> Result<Session, CompilerError> {
    match file {
        Some(path) if path.is_dir() => Session::open_project_with_request(request, path),
        Some(path) => Session::open_with_request(request, path),
        None => Session::open_project_with_request(request, Path::new(".")),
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
fn report_diagnostics(session: &Session, found: &[wizc::api::FileDiagnostic], format: Format) {
    if format != Format::Human {
        println!(
            "{}",
            serde_json::to_string_pretty(&found).expect("diagnostics serialize")
        );
        return;
    }
    // To stderr: these commands produce something else, and a page or a tree
    // should be redirectable without diagnostics landing in it.
    eprint!("{}", rendered_diagnostics(&session.modules, found));
}

fn doc(file: Option<&Path>, out: Option<&Path>, private: bool, json: bool) -> ExitCode {
    let session = match open_session(file, Format::of(json)) {
        Ok(session) => session,
        Err(code) => return code,
    };
    // Documentation is what the compiler knows, so a program that does not
    // check has nothing trustworthy to say about itself.
    let found = session.diagnostics();
    if !found.is_empty() {
        report_diagnostics(&session, &found, Format::of(json));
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
        let codes = wizc::explain::explained();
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
    fn session_diagnostics(&self) -> Vec<wizc::api::FileDiagnostic> {
        wizc::api::diagnostics_of(&self.modules, &self.checked)
    }
}

/// An entry file, a project directory, or the project in the working
/// directory when there is neither.
fn analyze_at(entry: Option<&Path>) -> Result<Analyzed, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = open_session_with_request(&request, entry)?;
    request.try_publish()?;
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
fn rendered_diagnostics(modules: &[ModuleData], found: &[wizc::api::FileDiagnostic]) -> String {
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
            current = Some(wizc::diagnostics::Source::new(&entry.file, source));
            current_file = &entry.file;
        }
        let prepared = current.as_ref().expect("prepared just above");
        out.push_str(&prepared.render(&entry.diagnostic));
        out.push_str("\n\n");
    }
    out
}

/// Prints every diagnostic; returns whether the program is clean.
fn report(analyzed: &Analyzed, json: bool) -> bool {
    // One answer, rendered two ways. Building the human list separately is
    // exactly the drift tooling rule 1 forbids, and it had already happened:
    // the text half hid every type error in a file with one missing bracket
    // while the JSON half reported them.
    let found = analyzed.session_diagnostics();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&found).expect("diagnostics serialize")
        );
    } else {
        // `check`'s product is the report, so it goes to stdout.
        print!("{}", rendered_diagnostics(&analyzed.modules, &found));
    }
    // A warning is worth printing and not worth stopping for.
    found
        .iter()
        .all(|entry| entry.diagnostic.severity != wizc::diagnostics::Severity::Error)
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|m| m.unit()).collect()
}

fn check(file: Option<&Path>, format: Format, deny_warnings: bool) -> ExitCode {
    if format == Format::Sarif {
        let session = match open_session(file, format) {
            Ok(session) => session,
            Err(code) => return code,
        };
        let found = session.diagnostics();
        let clean = found.iter().all(|entry| {
            entry.diagnostic.severity != wizc::diagnostics::Severity::Error
                && !(deny_warnings && !found.is_empty())
        });
        // A fix carries the edit it would make, and the edit is measured in
        // the file it applies to.
        let sources: Vec<(String, String)> = session
            .modules
            .iter()
            .map(|m| (m.path.clone(), m.source.clone()))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&wizc::api::sarif(&found, &sources))
                .expect("sarif serializes")
        );
        return if clean {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    let analyzed = match analyze_at(file) {
        Ok(a) => a,
        Err(error) => return fail(format, error),
    };
    let json = format == Format::Json;
    let clean = report(&analyzed, json);
    // A warning is worth printing and not worth stopping for, unless the
    // caller says otherwise, which is what CI says about a `???`.
    let clean = clean && !(deny_warnings && !analyzed.session_diagnostics().is_empty());
    if clean {
        if !json {
            let what = match file {
                Some(file) => file.display().to_string(),
                None => ".".to_string(),
            };
            println!("{what}: ok");
        }
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn capabilities(file: Option<&Path>, json: bool) -> ExitCode {
    let session = match open_session(file, Format::of(json)) {
        Ok(session) => session,
        Err(code) => return code,
    };
    // A wrong `uses` clause is not a reason to refuse: the manifest reads the
    // *inferred* effects, and the inference is what the clause disagrees with.
    // An unresolved call is a reason to warn, because its effects are unknown
    // ([ADR-0029](../../../docs/decisions/0029-marked-core.md)).
    let manifest = wizc::authority::manifest(&session);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&manifest).expect("manifest serializes")
        );
        return if manifest.unsound.is_some() {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        };
    }
    let show = |title: &str, requirements: &[wizc::authority::Requirement]| {
        println!("{title}");
        if requirements.is_empty() {
            println!("  nothing: no compiler-reported authority");
            return;
        }
        for requirement in requirements {
            let flag = if requirement.full_authority {
                "  ⚠ full-authority equivalent"
            } else {
                ""
            };
            println!("  {}{flag}", requirement.effect);
            for name in &requirement.reached_by {
                println!("      via {name}");
            }
        }
    };
    if let Some(why) = &manifest.unsound {
        println!(
            "⚠ this manifest may be incomplete: {why}
"
        );
    }
    show("running it can:", &manifest.program);
    println!();
    show("calling its public API can:", &manifest.package);
    if !manifest.tests.is_empty() {
        println!();
        show("running its tests can:", &manifest.tests);
    }
    // A manifest that might understate is not a manifest anyone should act on,
    // so the exit status says so even though the answer was printed.
    if manifest.unsound.is_some() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn run(
    file: Option<&Path>,
    args: Vec<String>,
    tree_walk: bool,
    allow: &[String],
    deny_all: bool,
    seed: Option<u64>,
    execution: ExecutionArgs,
) -> ExitCode {
    let profile = match execution.profile() {
        Ok(profile) => profile,
        Err(error) => return fail(Format::Human, error),
    };
    // Every run has a seed. Picking one is how a failure is reproduced; not
    // picking one is how a fleet of runs explores
    // ([ADR-0030](../../../docs/decisions/0030-deterministic-simulation.md)).
    let seed = seed.unwrap_or_else(wizc::interp::eval::fresh_seed);
    let analyzed = match analyze_at(file) {
        Ok(a) => a,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    if !report(&analyzed, false) {
        return ExitCode::FAILURE;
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
    let outcome = {
        let mut stdout = std::io::stdout();
        let mut stderr = std::io::stderr();
        let mut driver =
            wizc::runtime::ProductionDriver::new(program_args, seed, &mut stdout, &mut stderr);
        if tree_walk {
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
    ExitCode::from(outcome.code)
}

fn build(file: Option<&Path>, output: &Path) -> ExitCode {
    let analyzed = match analyze_at(file) {
        Ok(analyzed) => analyzed,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    if !report(&analyzed, false) {
        return ExitCode::FAILURE;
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

/// The attenuation `run` applies to `main`, applied to the union of the
/// selected test blocks' ground effects.
fn tests_permitted(
    analyzed: &Analyzed,
    selected: &[usize],
    allow: &[String],
    deny_all: bool,
) -> Result<(), Failure> {
    use wizc::authority::Allowance;
    let world = analyzed.checked.world();
    let allowance = Allowance::parse(world, allow, deny_all).map_err(|error| Failure::Message {
        code: "bad-allowance",
        message: allowance_error(&error)
            .trim_start_matches("error: ")
            .to_string(),
    })?;
    let mut needed = wizc::check::effects::EffectSet::new();
    for index in selected {
        needed.extend(&analyzed.checked.effects().tests[*index].ground);
    }
    let missing = allowance.missing(world, &needed);
    if missing.is_empty() {
        return Ok(());
    }
    Err(Failure::Message {
        code: "authority-withheld",
        message: format!(
            "these tests use {}, which you did not allow\n  = help: add {}, or drop the flags to grant everything the program declares",
            missing.join(", "),
            missing
                .iter()
                .map(|effect| format!("--allow {effect}"))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    })
}

/// How `wzi test` was asked to run: every flag it takes.
struct TestRun {
    tree_walk: bool,
    filter: Option<String>,
    nocapture: bool,
    json: bool,
    seed: Option<u64>,
    allow: Vec<String>,
    deny_all: bool,
    execution: ExecutionArgs,
}

fn test(file: Option<&Path>, run: &TestRun) -> ExitCode {
    let profile = match run.execution.profile() {
        Ok(profile) => profile,
        Err(error) => return fail(Format::of(run.json), error),
    };
    let TestRun {
        tree_walk,
        nocapture,
        json,
        deny_all,
        ..
    } = *run;
    let filter = run.filter.as_deref();
    let allow = run.allow.as_slice();
    let seed = run.seed.unwrap_or_else(wizc::interp::eval::fresh_seed);
    let analyzed = match analyze_at(file) {
        Ok(analyzed) => analyzed,
        Err(error) => return fail(Format::of(json), error),
    };
    // Under `--json` the answer is the results array, so the diagnostics are a
    // document of their own only when there will be no results: one JSON
    // document on stdout either way, never two.
    let found = analyzed.session_diagnostics();
    let refusing = found
        .iter()
        .any(|entry| entry.diagnostic.severity == wizc::diagnostics::Severity::Error);
    if refusing || !json {
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&found).expect("diagnostics serialize")
            );
        } else {
            print!("{}", rendered_diagnostics(&analyzed.modules, &found));
        }
    }
    if refusing {
        return ExitCode::FAILURE;
    }

    let units = units(&analyzed.modules);
    let total = analyzed.checked.world().tests.len();
    let selected = wizc::interp::selected(&analyzed.checked, filter);
    let running = selected.len();
    // A filter nothing matches would otherwise report a clean run of no tests,
    // a green result that proved nothing, which is the one answer a test
    // command must never give.
    if let Some(text) = filter
        && running == 0
    {
        return fail(
            Format::of(json),
            Failure::Message {
                code: "no-test-matches",
                message: format!(
                    "no test matches `{text}`: there {} {total} here",
                    if total == 1 { "is" } else { "are" }
                ),
            },
        );
    }
    if let Err(failure) = tests_permitted(&analyzed, &selected, allow, deny_all) {
        return fail(Format::of(json), failure);
    }
    if !json {
        println!(
            "running {running} test{}",
            if running == 1 { "" } else { "s" }
        );
    }
    let outcome = if tree_walk {
        interp::run_tests_with_profile(&analyzed.checked, &units, seed, filter, profile)
    } else {
        wizc::vm::run_tests_with_profile(&analyzed.checked, &units, seed, filter, profile)
    };
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            return fail(
                Format::of(json),
                Failure::Message {
                    code: "execution-preparation",
                    message: error.to_string(),
                },
            );
        }
    };
    let failed = outcome.failed();
    if json {
        let payload: Vec<serde_json::Value> = outcome
            .tests
            .iter()
            .map(|test| {
                serde_json::json!({
                    "test": test.name,
                    "passed": test.failure.is_none(),
                    "output": test.output,
                    "report": test.failure,
                    "failure_detail": test.failure_detail.as_ref().map(interp::Panic::to_json),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).expect("results serialize")
        );
        return if failed == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    // In the order they were written, not grouped by outcome: the results used
    // to be sorted passes-first while everything the tests printed arrived in
    // one earlier block, so the two orders disagreed and neither said which
    // test wrote which line.
    for test in &outcome.tests {
        let verdict = if test.failure.is_none() {
            "ok"
        } else {
            "FAILED"
        };
        println!("test {} ... {verdict}", test.name);
    }
    // What a failing test printed belongs with its failure, and a passing
    // test's output is noise between them. `--nocapture` is for wanting it
    // anyway.
    for test in outcome.tests.iter().filter(|t| t.failure.is_some()) {
        println!("\n---- {} ----", test.name);
        for line in test.output.lines() {
            println!("    {line}");
        }
        for line in test.failure.iter().flat_map(|f| f.lines()) {
            println!("    {line}");
        }
    }
    if nocapture {
        for test in outcome.tests.iter().filter(|t| t.failure.is_none()) {
            if test.output.is_empty() {
                continue;
            }
            println!("\n---- {} ----", test.name);
            for line in test.output.lines() {
                println!("    {line}");
            }
        }
    }
    println!(
        "\ntest result: {}. {} passed; {failed} failed{}",
        if failed == 0 { "ok" } else { "FAILED" },
        outcome.passed(),
        match filter {
            Some(_) => format!("; {} filtered out", total - running),
            None => String::new(),
        },
    );
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// How many in-memory rounds `wzi fix` allows before deciding it is not
/// converging.
const FIX_ROUNDS: usize = 8;

/// Applies every `MachineApplicable` fix-it, then re-formats what changed.
/// Anything less certain is left for a human: that is what applicability is for.
fn fix(file: Option<&Path>, check_only: bool, json: bool) -> ExitCode {
    let format = Format::of(json);
    let request = CompilerRequest::new(CompilerProfile::default());
    let db = wizc::RootDatabase::default();
    let complete_project = file.is_none_or(Path::is_dir);
    let mut session = match open_session_with_request(&request, file) {
        Ok(session) => session,
        Err(error) => return fail(format, error),
    };
    let entry = session.entry;
    let originals: Vec<Option<(String, String)>> = session
        .modules
        .iter()
        .map(|module| (!module.is_prelude()).then(|| (module.path.clone(), module.source.clone())))
        .collect();
    if let Err(error) = settle_machine_fixes(&request, &db, &mut session) {
        return fail(format, error);
    }
    let canonical = if complete_project {
        match session.canonical_name_change_with_request(&request) {
            Ok(change) => Some(change),
            Err(error) => return fail(format, error),
        }
    } else {
        None
    };
    let mut modules = session.modules;
    if let Some(change) = canonical
        && let Err(error) = apply_workspace_change(&request, &db, &mut modules, &change)
    {
        return fail(format, error);
    }
    session = match Session::from_modules_with_request(&request, modules, entry) {
        Ok(session) => session,
        Err(error) => return fail(format, error),
    };
    if let Err(error) = settle_machine_fixes(&request, &db, &mut session) {
        return fail(format, error);
    }

    let mut formatted = Vec::new();
    for (index, module) in session.modules.iter().enumerate() {
        let Some((old_path, old_source)) = &originals[index] else {
            continue;
        };
        if module.path != *old_path || module.source != *old_source {
            match wizc::fmt::format_file_with_request(&request, &db, &module.path, &module.source) {
                Ok(source) if source != module.source => {
                    formatted.push((module.path.clone(), source));
                }
                Ok(_) | Err(wizc::fmt::FormatError::Diagnostics(_)) => {}
                Err(wizc::fmt::FormatError::Compiler(error)) => return fail(format, error),
            }
        }
    }
    for (path, source) in formatted {
        if let Err(error) = edit_candidate(&request, &mut session, &path, source) {
            return fail(format, error);
        }
    }

    let formatting_reintroduced_a_fix =
        session.modules.iter().enumerate().any(|(index, module)| {
            if module.is_prelude() {
                return false;
            }
            let syntax = module.syntax_diagnostics();
            let diagnostics = if syntax.is_empty() {
                &session.checked.module_tables()[index].diagnostics
            } else {
                &syntax
            };
            diagnostics
                .iter()
                .flat_map(|diagnostic| &diagnostic.fixits)
                .any(|fix| fix.applicability == wizc::diagnostics::Applicability::MachineApplicable)
        });
    if formatting_reintroduced_a_fix {
        return fail(
            format,
            Failure::Message {
                code: "fixes-do-not-settle",
                message: "formatting reintroduced a machine-applicable fix; nothing was written"
                    .to_string(),
            },
        );
    }

    let changes: Vec<CommitChange> = session
        .modules
        .iter()
        .enumerate()
        .filter_map(|(index, module)| {
            let (old_path, old_source) = originals[index].as_ref()?;
            (module.path != *old_path || module.source != *old_source).then(|| CommitChange {
                old_path: PathBuf::from(old_path),
                new_path: PathBuf::from(&module.path),
                original: old_source.clone(),
                source: module.source.clone(),
            })
        })
        .collect();
    let changed: Vec<String> = changes
        .iter()
        .map(|change| change.new_path.display().to_string())
        .collect();

    if let Err(error) = request.try_publish() {
        return fail(format, error);
    }
    if !check_only && let Err(error) = commit_changes(&changes) {
        return fail(format, error);
    }

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "fixed": changed,
                "applied": !check_only,
            }))
            .expect("fixes serialize")
        );
        return if check_only && !changed.is_empty() {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        };
    }
    for path in &changed {
        println!("{path}");
    }
    if check_only && !changed.is_empty() {
        eprintln!(
            "{} file{} would be fixed",
            changed.len(),
            if changed.len() == 1 { "" } else { "s" }
        );
        return ExitCode::FAILURE;
    }
    if !check_only {
        println!(
            "fixed {} file{}",
            changed.len(),
            if changed.len() == 1 { "" } else { "s" }
        );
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
        for (index, module) in session.modules.iter().enumerate() {
            if module.is_prelude() {
                continue;
            }
            let syntax = module.syntax_diagnostics();
            let reported = if syntax.is_empty() {
                session.checked.module_tables()[index].diagnostics.clone()
            } else {
                syntax
            };
            let edits: Vec<wizc::diagnostics::TextEdit> = reported
                .iter()
                .flat_map(|d| &d.fixits)
                .filter(|f| f.applicability == wizc::diagnostics::Applicability::MachineApplicable)
                .flat_map(|f| f.edits.iter().cloned())
                .collect();
            if edits.is_empty() {
                continue;
            }
            let Some(patched) = wizc::diagnostics::apply(&module.source, &edits) else {
                return Err(Failure::Message {
                    code: "overlapping-fixes",
                    message: format!("overlapping fixes in {}", module.path),
                });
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
                Ok(formatted) => formatted,
                Err(wizc::fmt::FormatError::Compiler(error)) => return Err(error.into()),
                Err(wizc::fmt::FormatError::Diagnostics(_)) => {
                    match wizc::fmt::format_file_with_request(
                        request,
                        db,
                        &module.path,
                        &module.source,
                    ) {
                        Ok(_) => {
                            return Err(Failure::Message {
                                code: "fix-broke-the-file",
                                message: format!(
                                    "a fix applied to {} left source `wzi fmt` refuses, and the file \
                                     parsed before it: the fix-it is wrong. Nothing was written.",
                                    module.path
                                ),
                            });
                        }
                        Err(wizc::fmt::FormatError::Compiler(error)) => return Err(error.into()),
                        Err(wizc::fmt::FormatError::Diagnostics(_)) => patched,
                    }
                }
            };
            if patched == module.source {
                continue;
            }
            pending.push((module.path.clone(), patched));
        }
        if pending.is_empty() {
            settled = true;
            break;
        }
        for (path, source) in pending {
            edit_candidate(request, session, &path, source)?;
        }
    }
    if !settled {
        return Err(Failure::Message {
            code: "fixes-do-not-settle",
            message: format!(
                "still finding fixes after {FIX_ROUNDS} rounds: two of them may be \
                 undoing each other. Nothing was written."
            ),
        });
    }
    Ok(())
}

fn edit_candidate(
    request: &CompilerRequest,
    session: &mut Session,
    path: &str,
    source: String,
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
        let Some(index) = modules.iter().position(|module| {
            !module.is_prelude() && same_path(Path::new(&module.path), Path::new(&file_edits.file))
        }) else {
            return Err(Failure::Message {
                code: "unknown-file",
                message: format!("rename produced edits for unknown file {}", file_edits.file),
            });
        };
        let module = &modules[index];
        let Some(source) = wizc::diagnostics::apply(&module.source, &file_edits.edits) else {
            return Err(Failure::Message {
                code: "overlapping-renames",
                message: format!("rename produced overlapping edits in {}", module.path),
            });
        };
        modules[index] =
            project::analyze_source_with_request(request, db, &module.name, &module.path, source)?;
    }
    for rename in &change.renames {
        let Some(index) = modules.iter().position(|module| {
            !module.is_prelude() && same_path(Path::new(&module.path), Path::new(&rename.old_file))
        }) else {
            return Err(Failure::Message {
                code: "unknown-file",
                message: format!("rename refers to unknown file {}", rename.old_file),
            });
        };
        let module = &modules[index];
        let name = Path::new(&rename.new_file)
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_else(|| module.name.clone());
        modules[index] = project::analyze_source_with_request(
            request,
            db,
            &name,
            &rename.new_file,
            module.source.clone(),
        )?;
    }
    Ok(())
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
    let found = session.diagnostics();
    let clean = found
        .iter()
        .all(|entry| entry.diagnostic.severity != wizc::diagnostics::Severity::Error);

    let rows = session.effects();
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
    report_diagnostics(&session, &found, Format::Human);
    let mut current = String::new();
    for row in &rows {
        if row.module != current {
            current = row.module.clone();
            println!("{current}");
        }
        // An incomplete summary is a lower bound, never a proof of freedom.
        let mut shown = match (row.effects.is_empty(), row.unknown) {
            (true, false) => "authority-free".to_string(),
            (true, true) => "nothing found yet".to_string(),
            (false, _) => row.effects.join(", "),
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
        if !row.reserved.is_empty() {
            shown.push_str(&format!(" (reserves {})", row.reserved.join(", ")));
        }
        println!("  {}: {shown}", row.function);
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

/// Every `.wzi` file under `paths`, or under `src/` and `tests/` by default.
fn wzi_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, Failure> {
    let roots: Vec<PathBuf> = if paths.is_empty() {
        [PathBuf::from("src"), PathBuf::from("tests")]
            .into_iter()
            .filter(|p| p.is_dir())
            .collect()
    } else {
        paths.to_vec()
    };
    if roots.is_empty() {
        return Err(Failure::Message {
            code: "no-sources",
            message: "no .wzi source files found: pass files or directories to format".into(),
        });
    }
    let mut out = Vec::new();
    let mut stack: Vec<_> = roots.into_iter().map(|path| (path, true)).collect();
    let mut directories = std::collections::HashSet::new();
    while let Some((path, explicit)) = stack.pop() {
        let metadata = std::fs::symlink_metadata(&path).map_err(|e| unreadable(&path, &e))?;
        if metadata.file_type().is_symlink() && !explicit {
            continue;
        }
        let metadata = if metadata.file_type().is_symlink() {
            std::fs::metadata(&path).map_err(|e| unreadable(&path, &e))?
        } else {
            metadata
        };
        if metadata.is_dir() {
            let identity = std::fs::canonicalize(&path).map_err(|e| unreadable(&path, &e))?;
            if !directories.insert(identity) {
                continue;
            }
            let entries = std::fs::read_dir(&path).map_err(|e| unreadable(&path, &e))?;
            for entry in entries {
                stack.push((entry.map_err(|e| unreadable(&path, &e))?.path(), false));
            }
        } else if path.extension().is_some_and(|e| e == "wzi") {
            if !metadata.is_file() {
                return Err(Failure::Message {
                    code: "not-regular-file",
                    message: format!("{} is not a regular source file", path.display()),
                });
            }
            out.push(path);
        }
    }
    out.sort_by_cached_key(|path| project::file_key(&path.to_string_lossy()));
    out.dedup_by(|left, right| {
        project::same_file(&left.to_string_lossy(), &right.to_string_lossy())
    });
    if out.is_empty() {
        Err(Failure::Message {
            code: "no-sources",
            message: "no .wzi source files found: pass files or directories to format".into(),
        })
    } else {
        Ok(out)
    }
}

fn format_target(path: &Path) -> Result<PathBuf, Failure> {
    std::fs::canonicalize(path).map_err(|error| unreadable(path, &error))
}

fn fmt(paths: &[PathBuf], check_only: bool, json: bool) -> ExitCode {
    let request = CompilerRequest::new(CompilerProfile::default());
    let db = wizc::RootDatabase::default();
    let files = match wzi_files(paths) {
        Ok(files) => files,
        Err(failure) => return fail(Format::of(json), failure),
    };
    let mut changed: Vec<String> = Vec::new();
    let mut changes: Vec<CommitChange> = Vec::new();
    let mut problems: Vec<serde_json::Value> = Vec::new();
    let mut targets = std::collections::HashSet::new();
    let mut checked = 0;
    let mut failed = false;
    for path in &files {
        let name = path.display().to_string();
        let target = match format_target(path) {
            Ok(target) => target,
            Err(error) => {
                checked += 1;
                failed = true;
                let message = error.message();
                problems.push(
                    serde_json::json!({ "file": name, "code": error.code(), "error": message }),
                );
                if !json {
                    eprintln!("error: {message}");
                }
                continue;
            }
        };
        if !targets.insert(target.clone()) {
            continue;
        }
        checked += 1;
        let source = match std::fs::read_to_string(&target) {
            Ok(source) => source,
            Err(err) => {
                failed = true;
                problems.push(
                    serde_json::json!({ "file": name, "code": "cannot-read", "error": err.to_string() }),
                );
                if !json {
                    eprintln!("error: cannot read {name}: {err}");
                }
                continue;
            }
        };
        match wizc::fmt::format_file_with_request(&request, &db, &target.to_string_lossy(), &source)
        {
            Ok(formatted) if formatted == source => {}
            Ok(formatted) => {
                changed.push(name.clone());
                changes.push(CommitChange {
                    old_path: target.clone(),
                    new_path: target,
                    original: source,
                    source: formatted,
                });
            }
            Err(wizc::fmt::FormatError::Compiler(error)) => return fail(Format::of(json), error),
            Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                failed = true;
                let prepared = wizc::diagnostics::Source::new(&name, &source);
                for diagnostic in &diagnostics {
                    let mut value =
                        serde_json::to_value(diagnostic).expect("diagnostics serialize");
                    value["file"] = serde_json::Value::String(name.clone());
                    problems.push(value);
                    if !json {
                        println!("{}\n", prepared.render(diagnostic));
                    }
                }
            }
        }
    }

    if let Err(error) = request.try_publish() {
        return fail(Format::of(json), error);
    }
    if !check_only
        && !failed
        && let Err(error) = commit_changes(&changes)
    {
        return fail(Format::of(json), error);
    }

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "checked": checked,
                "changed": changed,
                "applied": !check_only && !failed,
                "problems": problems,
            }))
            .expect("fmt report serializes")
        );
    } else {
        if check_only || !failed {
            for path in &changed {
                println!("{path}");
            }
        }
        if failed && !check_only {
            eprintln!("no files were changed");
        } else if check_only && !changed.is_empty() {
            eprintln!(
                "{} file{} would be reformatted",
                changed.len(),
                if changed.len() == 1 { "" } else { "s" }
            );
        } else if !check_only {
            println!(
                "formatted {} of {} file{}",
                changed.len(),
                checked,
                if checked == 1 { "" } else { "s" }
            );
        }
    }

    if failed || (check_only && !changed.is_empty()) {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// A project name is a Wizzy identifier, and nothing else is one.
///
/// The name is three things at once: a directory, the `name` in `wzi.toml`,
/// and what the project is called. Anything that is not an identifier breaks at
/// least one of them: `wzi new ""` scaffolded into the working directory and
/// overwrote the `src/main.wzi` that was already there, `wzi new ../x` wrote
/// outside it, and a backslash in the name produced a `wzi.toml` that is not
/// TOML. Checking the shape once, before anything is written, answers all of
/// them.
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
