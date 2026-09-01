mod lsp;
mod mcp;
mod queries;
mod serve;
mod wire;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use wizc::api::Session;
use wizc::check::Checked;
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
struct Failure {
    code: &'static str,
    message: String,
}

impl From<project::LoadError> for Failure {
    fn from(error: project::LoadError) -> Failure {
        Failure {
            code: error.code,
            message: error.message,
        }
    }
}

impl From<wizc::api::RenameFailure> for Failure {
    fn from(error: wizc::api::RenameFailure) -> Failure {
        Failure {
            code: error.code,
            message: error.message,
        }
    }
}

fn unreadable(path: &Path, error: &std::io::Error) -> Failure {
    Failure {
        code: "cannot-read",
        message: format!("cannot read {}: {error}", path.display()),
    }
}

fn unwritable(path: &Path, error: &std::io::Error) -> Failure {
    Failure {
        code: "cannot-write",
        message: format!("cannot write {}: {error}", path.display()),
    }
}

fn fail(format: Format, failure: impl Into<Failure>) -> ExitCode {
    let failure = failure.into();
    let rendered = match format {
        Format::Human => {
            eprintln!("error: {}", failure.message);
            return ExitCode::FAILURE;
        }
        Format::Json => serde_json::json!({
            "error": { "code": failure.code, "message": failure.message },
        }),
        Format::Sarif => wizc::api::sarif_failure(failure.code, &failure.message),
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
        /// Fail on warnings too — a `???` left in the code is not done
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
    /// Run test blocks — of one file, or of the whole project
    Test {
        /// Seed every `std.random` draw
        #[arg(long)]
        seed: Option<u64>,
        file: Option<PathBuf>,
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
    /// Apply the compiler's machine-applicable fixes — above all, `uses` clauses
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
    Repl,
    /// Answer compiler queries over stdio: one JSON object per line
    Serve,
    /// Speak the Language Server Protocol over stdio
    Lsp,
    /// Speak the Model Context Protocol over stdio, for agents
    Mcp,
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
    // Every command walks user-shaped trees, so all of them run on the
    // interpreter's generous stack rather than the default one.
    wizc::on_big_stack(move || match Cli::parse().command {
        Command::Check {
            file,
            json,
            format,
            deny_warnings,
        } => {
            // `--json` is the twin every answering command has; `--format`
            // additionally names the SARIF emitter. An explicit `--format` is
            // what the caller actually asked for — which is why it has no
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
        } => run(file.as_deref(), args, tree_walk, &allow, deny_all, seed),
        Command::Build { file, output } => build(file.as_deref(), &output),
        Command::Capabilities { file, json } => capabilities(file.as_deref(), json),
        Command::Test {
            file,
            seed,
            tree_walk,
            filter,
            nocapture,
            json,
        } => test(
            file.as_deref(),
            tree_walk,
            filter.as_deref(),
            nocapture,
            json,
            seed,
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
        Command::Repl => stdio(wizc::repl::run),
        Command::Serve => stdio(serve::run),
        Command::Lsp => stdio(lsp::run),
        Command::Mcp => stdio(mcp::run),
    })
}

/// Runs one of the stdio frontends until its client hangs up.
fn stdio(
    run: fn(&mut dyn std::io::BufRead, &mut dyn std::io::Write) -> std::io::Result<()>,
) -> ExitCode {
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    match run(&mut input, &mut out) {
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
                Failure {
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
    let opened = match file {
        Some(path) if path.is_dir() => Session::open_project(path),
        Some(path) => Session::open(path),
        None => Session::open_project(Path::new(".")),
    };
    opened.map_err(|error| fail(format, error))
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
        Some(path) => match std::fs::write(path, page) {
            Ok(()) => {
                println!("{}", path.display());
                ExitCode::SUCCESS
            }
            Err(error) => fail(Format::of(json), unwritable(path, &error)),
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
    match wizc::merge::merge(&base_text, &ours_text, &theirs_text) {
        wizc::merge::Outcome::Merged(text) => {
            let target = out.unwrap_or(ours);
            match std::fs::write(target, text) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("error: {}: {error}", target.display());
                    ExitCode::FAILURE
                }
            }
        }
        // Declining is not the same as doing nothing. Git marks the path
        // unmerged and then leaves whatever the driver wrote — so a driver
        // that writes nothing hands back a clean-looking file with the other
        // branch's work missing from it.
        wizc::merge::Outcome::Conflict(why) => {
            eprintln!("wzi merge: {why}");
            let target = out.unwrap_or(ours);
            if let Err(error) = std::fs::write(target, &ours_text) {
                eprintln!("error: {}: {error}", target.display());
                return ExitCode::FAILURE;
            }
            // `git merge-file` is what git's own default driver runs, and git
            // is by definition present: it is what invoked this.
            let merged = std::process::Command::new("git")
                .arg("merge-file")
                .arg("-L")
                .arg("ours")
                .arg("-L")
                .arg("base")
                .arg("-L")
                .arg("theirs")
                .arg(target)
                .arg(base)
                .arg(theirs)
                .status();
            // A three-way merge that comes out clean is a merge: declining to
            // rewrite a clause is not a reason to make the user resolve a
            // conflict that is not there.
            if let Ok(status) = &merged
                && status.success()
            {
                return ExitCode::SUCCESS;
            }
            if merged.is_err() {
                // No git to fall back on: mark the whole file rather than lose
                // half of it.
                let markers = format!(
                    "<<<<<<< ours\n{}=======\n{}>>>>>>> theirs\n",
                    ending(&ours_text),
                    ending(&theirs_text),
                );
                if let Err(error) = std::fs::write(target, markers) {
                    eprintln!("error: {}: {error}", target.display());
                }
            }
            ExitCode::FAILURE
        }
    }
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
        eprintln!(
            "error: which code? — `wzi explain --list` shows the ones with a long-form answer"
        );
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
                "error: no long-form explanation for `{code}` yet — `wzi explain --list` shows the codes that have one"
            );
            ExitCode::FAILURE
        }
    }
}

struct Analyzed {
    modules: Vec<ModuleData>,
    checked: Checked,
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
fn analyze_at(entry: Option<&Path>) -> Result<Analyzed, project::LoadError> {
    let (modules, entry) = match entry {
        Some(path) if path.is_dir() => project::load_project(path)?,
        Some(path) => (project::load_program(path)?, 0),
        None => project::load_project(Path::new("."))?,
    };
    let checked = project::check_modules(&modules, entry);
    Ok(Analyzed { modules, checked })
}

/// Launch-time attenuation: `--allow` shrinks what the program may do before it
/// starts. The check is exhaustive because effects are *proved* — `main` takes
/// no parameters, so nothing it can reach is outside its ground set
/// ([docs/design/authority.md]).
fn permitted(analyzed: &Analyzed, allow: &[String], deny_all: bool) -> Result<(), String> {
    use wizc::authority::{Allowance, AllowanceError};
    let world = analyzed.checked.world();
    let allowance = match Allowance::parse(world, allow, deny_all) {
        Ok(allowance) => allowance,
        Err(AllowanceError::Scoped(grant)) => {
            // A scoped grant is `effect:target`, so the effect is what precedes
            // the colon. Splitting on `.` would have offered `--allow net:api`
            // for `net:api.example.com`.
            let whole = grant.split(':').next().unwrap_or(grant.as_str());
            return Err(format!(
                "error: `--allow {grant}` narrows an effect to one target, and narrowing is a \
                 capability value rather than a flag — the capability runtime that carries one \
                 arrives in v0.3. Grant the whole effect: `--allow {whole}`"
            ));
        }
        Err(AllowanceError::Unknown(grant)) => {
            return Err(format!(
                "error: no effect named `{grant}` — `wzi effects` lists what this program declares"
            ));
        }
    };
    let entry = analyzed.checked.entry();
    let Some(main) = world
        .module(entry)
        .values
        .get("main")
        .and_then(wizc::check::world::ValueDef::sole_fn)
    else {
        return Ok(());
    };
    let needed = &analyzed.checked.effects().fns[main.0 as usize].ground;
    let missing = allowance.missing(world, needed);
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "error: this program uses {}, which you did not allow\n  = help: add {}, or drop the flags to grant everything it declares",
        missing.join(", "),
        missing
            .iter()
            .map(|effect| format!("--allow {effect}"))
            .collect::<Vec<_>>()
            .join(" ")
    ))
}

/// Every diagnostic, rendered.
///
/// The caller picks the stream, because the answer differs: a command whose
/// product *is* the report writes it to stdout, and one that produces something
/// else — a tree, a page — keeps diagnostics off it so the product can be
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
    // A warning is worth printing and not worth stopping for — unless the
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
        return ExitCode::SUCCESS;
    }
    let show = |title: &str, requirements: &[wizc::authority::Requirement]| {
        println!("{title}");
        if requirements.is_empty() {
            println!("  nothing — this cannot touch the world");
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
) -> ExitCode {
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
    if let Err(message) = permitted(&analyzed, allow, deny_all) {
        eprintln!("{message}");
        return ExitCode::FAILURE;
    }
    // Nothing to run is a usage error, not a program that failed.
    let what = match file {
        Some(file) => file.display().to_string(),
        None => ".".to_string(),
    };
    if analyzed.checked.main_fn().is_none() {
        eprintln!("error: `{what}` has no `fn main()` — `wzi test` runs a file's test blocks");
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
            interp::run_main_with_driver(&analyzed.checked, &units, &mut driver)
        } else {
            wizc::vm::run_main_with_driver(&analyzed.checked, &units, &mut driver)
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
    let installation = match install_artifact(output, &bytes) {
        Ok(installation) => installation,
        Err(error) => {
            eprintln!("error: cannot write {}: {error}", output.display());
            return ExitCode::FAILURE;
        }
    };
    installation.report(output);
    println!("wrote {} bytes to {}", bytes.len(), output.display());
    ExitCode::SUCCESS
}

fn install_artifact(path: &Path, bytes: &[u8]) -> std::io::Result<ArtifactInstallation> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if path.file_name().is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "missing filename",
        ));
    }
    let parent_directory = open_parent_directory(parent)?;
    let mut stage = None;
    for _ in 0..64 {
        let nonce = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".wizbuild-{}-{nonce}", std::process::id()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                stage = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    let (stage_path, mut file) = stage.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "cannot reserve a staging filename",
        )
    })?;
    let mut cleanup = StagedArtifact(Some(stage_path));
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        return Err(cleanup.abandon(error));
    }
    if let Err(error) = std::fs::hard_link(cleanup.path(), path) {
        drop(file);
        return Err(cleanup.abandon(error));
    }
    let artifact_sync_error = file.sync_all().err();
    drop(file);
    let cleanup_error = cleanup.remove().err();
    let directory_sync_error = parent_directory.and_then(|directory| directory.sync_all().err());
    Ok(ArtifactInstallation {
        artifact_sync_error,
        cleanup_error,
        directory_sync_error,
    })
}

#[cfg(unix)]
fn open_parent_directory(parent: &Path) -> std::io::Result<Option<std::fs::File>> {
    std::fs::File::open(parent).map(Some)
}

#[cfg(not(unix))]
fn open_parent_directory(_parent: &Path) -> std::io::Result<Option<std::fs::File>> {
    Ok(None)
}

struct ArtifactInstallation {
    artifact_sync_error: Option<std::io::Error>,
    cleanup_error: Option<std::io::Error>,
    directory_sync_error: Option<std::io::Error>,
}

impl ArtifactInstallation {
    fn report(self, path: &Path) {
        if let Some(error) = self.artifact_sync_error {
            eprintln!(
                "warning: {} was installed, but its committed metadata could not be synchronized: {error}",
                path.display()
            );
        }
        if let Some(error) = self.cleanup_error {
            eprintln!(
                "warning: {} was installed, but its staging name could not be removed: {error}",
                path.display()
            );
        }
        if let Some(error) = self.directory_sync_error {
            eprintln!(
                "warning: {} was installed, but its directory could not be synchronized: {error}",
                path.display()
            );
        }
    }
}

struct StagedArtifact(Option<PathBuf>);

impl StagedArtifact {
    fn path(&self) -> &Path {
        self.0.as_deref().expect("a live stage has a path")
    }

    fn remove(&mut self) -> std::io::Result<()> {
        std::fs::remove_file(self.path())?;
        self.0 = None;
        Ok(())
    }

    fn abandon(&mut self, primary: std::io::Error) -> std::io::Error {
        match self.remove() {
            Ok(()) => primary,
            Err(cleanup) => std::io::Error::new(
                primary.kind(),
                format!(
                    "{primary}; cannot remove staging file {}: {cleanup}",
                    self.path().display()
                ),
            ),
        }
    }
}

impl Drop for StagedArtifact {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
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

fn test(
    file: Option<&Path>,
    tree_walk: bool,
    filter: Option<&str>,
    nocapture: bool,
    json: bool,
    seed: Option<u64>,
) -> ExitCode {
    let seed = seed.unwrap_or_else(wizc::interp::eval::fresh_seed);
    let analyzed = match analyze_at(file) {
        Ok(analyzed) => analyzed,
        Err(error) => return fail(Format::of(json), error),
    };
    // Under `--json` the answer is the results array, so the diagnostics are a
    // document of their own only when there will be no results — one JSON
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
    let running = wizc::interp::selected(&analyzed.checked, filter).len();
    // A filter nothing matches would otherwise report a clean run of no tests
    // — a green result that proved nothing, which is the one answer a test
    // command must never give.
    if let Some(text) = filter
        && running == 0
    {
        return fail(
            Format::of(json),
            Failure {
                code: "no-test-matches",
                message: format!(
                    "no test matches `{text}` — there {} {total} here",
                    if total == 1 { "is" } else { "are" }
                ),
            },
        );
    }
    if !json {
        println!(
            "running {running} test{}",
            if running == 1 { "" } else { "s" }
        );
    }
    let outcome = if tree_walk {
        interp::run_tests(&analyzed.checked, &units, seed, filter)
    } else {
        wizc::vm::run_tests(&analyzed.checked, &units, seed, filter)
    };
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            return fail(
                Format::of(json),
                Failure {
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
/// Anything less certain is left for a human — that is what applicability is for.
fn fix(file: Option<&Path>, check_only: bool, json: bool) -> ExitCode {
    let format = Format::of(json);
    let complete_project = file.is_none_or(Path::is_dir);
    let mut session = match open_session(file, format) {
        Ok(session) => session,
        Err(code) => return code,
    };
    let entry = session.entry;
    let originals: Vec<Option<(String, String)>> = session
        .modules
        .iter()
        .map(|module| (!module.is_prelude()).then(|| (module.path.clone(), module.source.clone())))
        .collect();
    if let Err(error) = settle_machine_fixes(&mut session.modules, entry) {
        return fail(format, error);
    }
    session.checked = project::check_modules(&session.modules, entry);
    let canonical = if complete_project {
        match session.canonical_name_change() {
            Ok(change) => Some(change),
            Err(error) => return fail(format, error),
        }
    } else {
        None
    };
    let mut modules = session.modules;
    if let Some(change) = canonical
        && let Err(error) = apply_workspace_change(&mut modules, &change)
    {
        return fail(format, error);
    }
    if let Err(error) = settle_machine_fixes(&mut modules, entry) {
        return fail(format, error);
    }

    for (index, module) in modules.iter_mut().enumerate() {
        let Some((old_path, old_source)) = &originals[index] else {
            continue;
        };
        if (module.path != *old_path || module.source != *old_source)
            && let Ok(formatted) = wizc::fmt::format(&module.source)
            && formatted != module.source
        {
            *module = project::analyze_source(&module.name, &module.path, formatted);
        }
    }

    let rechecked = project::check_modules(&modules, entry);
    let formatting_reintroduced_a_fix = modules.iter().enumerate().any(|(index, module)| {
        if module.is_prelude() {
            return false;
        }
        let syntax = module.syntax_diagnostics();
        let diagnostics = if syntax.is_empty() {
            &rechecked.module_tables()[index].diagnostics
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
            Failure {
                code: "fixes-do-not-settle",
                message: "formatting reintroduced a machine-applicable fix; nothing was written"
                    .to_string(),
            },
        );
    }

    let changes: Vec<CommitChange> = modules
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

fn settle_machine_fixes(modules: &mut [ModuleData], entry: usize) -> Result<(), Failure> {
    let mut settled = false;
    for _ in 0..FIX_ROUNDS {
        let checked = project::check_modules(modules, entry);
        let mut edited = false;
        for (index, module) in modules.iter_mut().enumerate() {
            if module.is_prelude() {
                continue;
            }
            let syntax = module.syntax_diagnostics();
            let reported = if syntax.is_empty() {
                checked.module_tables()[index].diagnostics.clone()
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
                return Err(Failure {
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
            // fine — the fallback would write the wreckage and report success.
            // The test is whether this patch made things worse, not whether the
            // result is perfect.
            let patched = match wizc::fmt::format(&patched) {
                Ok(formatted) => formatted,
                Err(_) if wizc::fmt::format(&module.source).is_ok() => {
                    return Err(Failure {
                        code: "fix-broke-the-file",
                        message: format!(
                            "a fix applied to {} left source `wzi fmt` refuses, and the file \
                             parsed before it — the fix-it is wrong. Nothing was written.",
                            module.path
                        ),
                    });
                }
                Err(_) => patched,
            };
            if patched == module.source {
                continue;
            }
            edited = true;
            *module = project::analyze_source(&module.name, &module.path, patched);
        }
        if !edited {
            settled = true;
            break;
        }
    }
    if !settled {
        return Err(Failure {
            code: "fixes-do-not-settle",
            message: format!(
                "still finding fixes after {FIX_ROUNDS} rounds — two of them may be \
                 undoing each other. Nothing was written."
            ),
        });
    }
    Ok(())
}

fn apply_workspace_change(
    modules: &mut [ModuleData],
    change: &wizc::api::WorkspaceChange,
) -> Result<(), Failure> {
    for file_edits in &change.edits {
        let Some(index) = modules.iter().position(|module| {
            !module.is_prelude() && same_path(Path::new(&module.path), Path::new(&file_edits.file))
        }) else {
            return Err(Failure {
                code: "unknown-file",
                message: format!("rename produced edits for unknown file {}", file_edits.file),
            });
        };
        let module = &modules[index];
        let Some(source) = wizc::diagnostics::apply(&module.source, &file_edits.edits) else {
            return Err(Failure {
                code: "overlapping-renames",
                message: format!("rename produced overlapping edits in {}", module.path),
            });
        };
        modules[index] = project::analyze_source(&module.name, &module.path, source);
    }
    for rename in &change.renames {
        let Some(index) = modules.iter().position(|module| {
            !module.is_prelude() && same_path(Path::new(&module.path), Path::new(&rename.old_file))
        }) else {
            return Err(Failure {
                code: "unknown-file",
                message: format!("rename refers to unknown file {}", rename.old_file),
            });
        };
        let module = &modules[index];
        let name = Path::new(&rename.new_file)
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_else(|| module.name.clone());
        modules[index] = project::analyze_source(&name, &rename.new_file, module.source.clone());
    }
    Ok(())
}

struct CommitChange {
    old_path: PathBuf,
    new_path: PathBuf,
    original: String,
    source: String,
}

struct StagedChange<'a> {
    change: &'a CommitChange,
    source: same_file::Handle,
    staged: PathBuf,
    removed: PathBuf,
    removed_claim: Option<std::fs::File>,
    staged_exists: bool,
    installed: bool,
    removed_exists: bool,
    source_removed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CommitPoint {
    BeforeSourceMove(usize),
    DestinationInstalled(usize),
}

fn commit_changes(changes: &[CommitChange]) -> Result<(), Failure> {
    commit_changes_with(changes, |_| {})
}

fn commit_changes_with(
    changes: &[CommitChange],
    mut at: impl FnMut(CommitPoint),
) -> Result<(), Failure> {
    use std::io::Write;

    let mut staged = Vec::with_capacity(changes.len());
    for change in changes {
        let metadata = match std::fs::symlink_metadata(&change.old_path) {
            Ok(metadata) => metadata,
            Err(error) => {
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&change.old_path, error, rollback));
            }
        };
        if metadata.file_type().is_symlink() {
            let rollback = rollback_changes(&mut staged);
            return Err(Failure {
                code: "source-symlink",
                message: format!(
                    "{} is a symbolic link; {}; no edits were committed",
                    change.old_path.display(),
                    rollback_summary(&rollback)
                ),
            });
        }
        if !metadata.is_file() {
            let rollback = rollback_changes(&mut staged);
            return Err(Failure {
                code: "source-not-regular",
                message: format!(
                    "{} is not a regular file; {}; no edits were committed",
                    change.old_path.display(),
                    rollback_summary(&rollback)
                ),
            });
        }
        let source = match same_file::Handle::from_path(&change.old_path) {
            Ok(source) => source,
            Err(error) => {
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&change.old_path, error, rollback));
            }
        };
        if staged
            .iter()
            .any(|item: &StagedChange<'_>| item.source == source)
        {
            let rollback = rollback_changes(&mut staged);
            return Err(Failure {
                code: "duplicate-source",
                message: format!(
                    "{} is named by more than one edit; {}; no edits were committed",
                    change.old_path.display(),
                    rollback_summary(&rollback)
                ),
            });
        }
        match source.as_file().try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                let rollback = rollback_changes(&mut staged);
                return Err(Failure {
                    code: "source-busy",
                    message: format!(
                        "{} is locked by another edit; {}; no edits were committed",
                        change.old_path.display(),
                        rollback_summary(&rollback)
                    ),
                });
            }
            Err(std::fs::TryLockError::Error(error)) => {
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&change.old_path, error, rollback));
            }
        }

        let permissions = match source.as_file().metadata() {
            Ok(metadata) => metadata.permissions(),
            Err(error) => {
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&change.old_path, error, rollback));
            }
        };
        if permissions.readonly() {
            let rollback = rollback_changes(&mut staged);
            return Err(Failure {
                code: "source-read-only",
                message: format!(
                    "{} is read-only; {}; no edits were committed",
                    change.old_path.display(),
                    rollback_summary(&rollback)
                ),
            });
        }
        let (staged_path, mut file) = match claim_sibling(&change.new_path, "stage") {
            Ok(claim) => claim,
            Err(error) => {
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&change.new_path, error, rollback));
            }
        };
        let prepared = file
            .write_all(change.source.as_bytes())
            .and_then(|()| std::fs::set_permissions(&staged_path, permissions))
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = prepared {
            let mut rollback = rollback_changes(&mut staged);
            remove_for_rollback(&staged_path, &mut rollback);
            return Err(commit_failure(&staged_path, error, rollback));
        }
        let (removed, removed_claim) = match claim_sibling(&change.old_path, "rollback") {
            Ok(claim) => claim,
            Err(error) => {
                let mut rollback = rollback_changes(&mut staged);
                remove_for_rollback(&staged_path, &mut rollback);
                return Err(commit_failure(&change.old_path, error, rollback));
            }
        };
        staged.push(StagedChange {
            change,
            source,
            staged: staged_path,
            removed,
            removed_claim: Some(removed_claim),
            staged_exists: true,
            installed: false,
            removed_exists: true,
            source_removed: false,
        });
    }

    for index in 0..staged.len() {
        if let Err(error) = staged[index].source.as_file().unlock() {
            let path = staged[index].change.old_path.clone();
            let rollback = rollback_changes(&mut staged);
            return Err(commit_failure(&path, error, rollback));
        }
        at(CommitPoint::BeforeSourceMove(index));
        let item = &mut staged[index];
        let claim = item
            .removed_claim
            .take()
            .expect("a source not yet moved has its rollback claim");
        let moved = std::fs::rename(&item.change.old_path, &item.removed);
        drop(claim);
        if let Err(error) = moved {
            let path = item.change.old_path.clone();
            let rollback = rollback_changes(&mut staged);
            return Err(commit_failure(&path, error, rollback));
        }
        item.source_removed = true;
        match item.source.as_file().try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                let path = item.change.old_path.clone();
                let rollback = rollback_changes(&mut staged);
                return Err(Failure {
                    code: "source-busy",
                    message: format!(
                        "{} changed lock ownership at the commit boundary; {}; no edits were committed",
                        path.display(),
                        rollback_summary(&rollback)
                    ),
                });
            }
            Err(std::fs::TryLockError::Error(error)) => {
                let path = item.change.old_path.clone();
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&path, error, rollback));
            }
        }
        match removed_matches(item) {
            Ok(true) => {}
            Ok(false) => {
                let path = item.change.old_path.clone();
                let rollback = rollback_changes(&mut staged);
                return Err(stale_source(&path, rollback));
            }
            Err(error) => {
                let path = item.removed.clone();
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&path, error, rollback));
            }
        }
    }
    for index in 0..staged.len() {
        let item = &mut staged[index];
        if let Err(error) = std::fs::hard_link(&item.staged, &item.change.new_path) {
            let path = item.change.new_path.clone();
            let rollback = rollback_changes(&mut staged);
            return Err(commit_failure(&path, error, rollback));
        }
        item.installed = true;
        at(CommitPoint::DestinationInstalled(index));
    }

    for index in 0..staged.len() {
        match removed_matches(&staged[index]) {
            Ok(true) => {}
            Ok(false) => {
                let path = staged[index].change.old_path.clone();
                let rollback = rollback_changes(&mut staged);
                return Err(stale_source(&path, rollback));
            }
            Err(error) => {
                let path = staged[index].removed.clone();
                let rollback = rollback_changes(&mut staged);
                return Err(commit_failure(&path, error, rollback));
            }
        }
    }

    let mut cleanup = Vec::new();
    for item in &mut staged {
        if item.staged_exists {
            match std::fs::remove_file(&item.staged) {
                Ok(()) => item.staged_exists = false,
                Err(error) => cleanup.push(format!("remove {}: {error}", item.staged.display())),
            }
        }
        if item.removed_exists {
            match std::fs::remove_file(&item.removed) {
                Ok(()) => {
                    item.removed_exists = false;
                    item.source_removed = false;
                }
                Err(error) => cleanup.push(format!("remove {}: {error}", item.removed.display())),
            }
        }
    }
    if cleanup.is_empty() {
        Ok(())
    } else {
        Err(Failure {
            code: "cannot-clean-transaction",
            message: format!(
                "edits were committed, but transaction files remain: {}",
                cleanup.join("; ")
            ),
        })
    }
}

fn rollback_changes(staged: &mut [StagedChange<'_>]) -> Vec<String> {
    let mut failures = Vec::new();
    for (index, item) in staged.iter_mut().enumerate().rev() {
        if item.installed {
            withdraw_install(item, index, &mut failures);
        }
    }
    for item in staged.iter_mut().rev() {
        if item.removed_exists && item.source_removed {
            match std::fs::hard_link(&item.removed, &item.change.old_path) {
                Ok(()) => {
                    item.source_removed = false;
                    remove_removed_copy(item, &mut failures);
                }
                Err(error) => match same_file::is_same_file(&item.removed, &item.change.old_path) {
                    Ok(true) => {
                        item.source_removed = false;
                        remove_removed_copy(item, &mut failures);
                    }
                    _ => failures.push(format!(
                        "restore {}: {error}; original retained at {}",
                        item.change.old_path.display(),
                        item.removed.display()
                    )),
                },
            }
        }
    }
    failures.extend(cleanup_staged(staged));
    failures
}

fn cleanup_staged(staged: &mut [StagedChange<'_>]) -> Vec<String> {
    let mut failures = Vec::new();
    for item in staged {
        item.removed_claim.take();
        if item.staged_exists {
            remove_staged(item, &mut failures);
        }
        if item.removed_exists && !item.source_removed {
            remove_removed_copy(item, &mut failures);
        }
    }
    failures
}

fn withdraw_install(item: &mut StagedChange<'_>, index: usize, failures: &mut Vec<String>) {
    let (displaced, claim) = match claim_sibling(&item.change.new_path, "withdraw") {
        Ok(claim) => claim,
        Err(error) => {
            failures.push(format!(
                "withdraw {}: {error}",
                item.change.new_path.display()
            ));
            return;
        }
    };
    let moved = std::fs::rename(&item.change.new_path, &displaced);
    drop(claim);
    if let Err(error) = moved {
        remove_for_rollback(&displaced, failures);
        if error.kind() == std::io::ErrorKind::NotFound {
            item.installed = false;
        }
        failures.push(format!(
            "withdraw {} at edit {index}: {error}",
            item.change.new_path.display()
        ));
        return;
    }
    item.installed = false;
    match same_file::is_same_file(&displaced, &item.staged) {
        Ok(true) => remove_for_rollback(&displaced, failures),
        identity => {
            let detail = match identity {
                Ok(false) => "destination changed after installation".to_string(),
                Err(error) => format!("cannot verify installed identity: {error}"),
                Ok(true) => unreachable!(),
            };
            match std::fs::hard_link(&displaced, &item.change.new_path) {
                Ok(()) => {
                    remove_for_rollback(&displaced, failures);
                    failures.push(format!(
                        "preserve {}: {detail}",
                        item.change.new_path.display()
                    ));
                }
                Err(error) => failures.push(format!(
                    "preserve {}: {detail}; concurrent file retained at {} after restore failed: {error}",
                    item.change.new_path.display(),
                    displaced.display()
                )),
            }
        }
    }
}

fn removed_matches(item: &StagedChange<'_>) -> std::io::Result<bool> {
    use std::io::{Read, Seek};

    if std::fs::symlink_metadata(&item.removed)?
        .file_type()
        .is_symlink()
    {
        return Ok(false);
    }
    let removed = same_file::Handle::from_path(&item.removed)?;
    if removed != item.source {
        return Ok(false);
    }
    let mut source = item.source.as_file();
    source.seek(std::io::SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    source.read_to_end(&mut bytes)?;
    source.seek(std::io::SeekFrom::Start(0))?;
    Ok(bytes == item.change.original.as_bytes())
}

fn remove_staged(item: &mut StagedChange<'_>, failures: &mut Vec<String>) {
    match std::fs::remove_file(&item.staged) {
        Ok(()) => item.staged_exists = false,
        Err(error) => failures.push(format!("remove {}: {error}", item.staged.display())),
    }
}

fn remove_removed_copy(item: &mut StagedChange<'_>, failures: &mut Vec<String>) {
    match std::fs::remove_file(&item.removed) {
        Ok(()) => item.removed_exists = false,
        Err(error) => failures.push(format!("remove {}: {error}", item.removed.display())),
    }
}

fn remove_for_rollback(path: &Path, failures: &mut Vec<String>) {
    if let Err(error) = std::fs::remove_file(path) {
        failures.push(format!("remove {}: {error}", path.display()));
    }
}

fn stale_source(path: &Path, rollback: Vec<String>) -> Failure {
    Failure {
        code: "stale-source",
        message: format!(
            "{} changed while edits were being prepared; {}; no edits were committed",
            path.display(),
            rollback_summary(&rollback)
        ),
    }
}

fn commit_failure(path: &Path, error: std::io::Error, rollback: Vec<String>) -> Failure {
    let rollback = rollback_summary(&rollback);
    Failure {
        code: "cannot-commit-edits",
        message: format!(
            "cannot commit edits at {}: {error}; {rollback}",
            path.display()
        ),
    }
}

fn rollback_summary(failures: &[String]) -> String {
    if failures.is_empty() {
        "original files were restored".to_string()
    } else {
        format!("rollback also failed: {}", failures.join("; "))
    }
}

fn claim_sibling(path: &Path, purpose: &str) -> std::io::Result<(PathBuf, std::fs::File)> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_SIBLING: AtomicU64 = AtomicU64::new(0);

    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let process = std::process::id();
    for _ in 0..64 {
        let nonce = NEXT_SIBLING.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".wzi-{purpose}-{process}-{nonce}"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "cannot reserve a transaction filename",
    ))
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
        let mut shown = if row.effects.is_empty() {
            "authority-free".to_string()
        } else {
            row.effects.join(", ")
        };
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
        println!("  {} — {shown}", row.function);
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
        return Err(Failure {
            code: "no-sources",
            message: "no .wzi source files found — pass files or directories to format".into(),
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
                return Err(Failure {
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
        Err(Failure {
            code: "no-sources",
            message: "no .wzi source files found — pass files or directories to format".into(),
        })
    } else {
        Ok(out)
    }
}

fn format_target(path: &Path) -> Result<PathBuf, Failure> {
    std::fs::canonicalize(path).map_err(|error| unreadable(path, &error))
}

fn fmt(paths: &[PathBuf], check_only: bool, json: bool) -> ExitCode {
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
                let message = error.message;
                problems.push(
                    serde_json::json!({ "file": name, "code": error.code, "error": message.clone() }),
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
        match wizc::fmt::format(&source) {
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
            Err(diagnostics) => {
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
/// least one of them — `wzi new ""` scaffolded into the working directory and
/// overwrote the `src/main.wzi` that was already there, `wzi new ../x` wrote
/// outside it, and a backslash in the name produced a `wzi.toml` that is not
/// TOML. Checking the shape once, before anything is written, answers all of
/// them.
fn project_name(name: &str) -> Result<(), Failure> {
    let refuse = |why: &str| {
        Err(Failure {
            code: "bad-project-name",
            message: format!(
                "`{name}` is not a project name — {why}. A project name is a Wizzy \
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
    if root.exists() {
        return fail(
            Format::Human,
            Failure {
                code: "already-exists",
                message: format!("`{name}` already exists"),
            },
        );
    }

    let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
    let main = "fn main() uses io {\n    print(\"Hello, Wizzy!\")\n}\n";
    let test = "test \"it works\" {\n    assert 2 + 2 == 4\n}\n";

    let result = std::fs::create_dir_all(root.join("src"))
        .and_then(|_| std::fs::create_dir_all(root.join("tests")))
        .and_then(|_| std::fs::write(root.join("wzi.toml"), manifest))
        .and_then(|_| std::fs::write(root.join("src/main.wzi"), main))
        .and_then(|_| std::fs::write(root.join("tests/main_test.wzi"), test));

    match result {
        Ok(()) => {
            println!("created {name}/");
            ExitCode::SUCCESS
        }
        Err(err) => {
            // Half a project is worse than none: it is the shape that makes the
            // next `wzi new` say the name is taken.
            let _ = std::fs::remove_dir_all(&root);
            fail(
                Format::Human,
                Failure {
                    code: "cannot-write",
                    message: format!("could not scaffold {name}: {err}"),
                },
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CommitChange, CommitPoint, StagedArtifact, commit_changes, commit_changes_with};

    #[test]
    fn a_primary_artifact_failure_reports_a_cleanup_failure_too() {
        let unique = format!(
            "wizzy-build-cleanup-error-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        let stage = root.join("stage-directory");
        std::fs::create_dir_all(&stage).expect("scratch");
        let mut staged = StagedArtifact(Some(stage.clone()));
        let error = staged.abandon(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "staged write failed",
        ));
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
        let message = error.to_string();
        assert!(message.contains("staged write failed"), "{message}");
        assert!(message.contains("cannot remove staging file"), "{message}");
        drop(staged);
        assert!(stage.is_dir());
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_failed_staged_fix_restores_every_original() {
        let unique = format!(
            "wizzy-fix-rollback-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let first = root.join("first.wzi");
        let second = root.join("second.wzi");
        let occupied = root.join("occupied.wzi");
        std::fs::write(&first, "first before").expect("first");
        std::fs::write(&second, "second before").expect("second");
        std::fs::write(&occupied, "occupied").expect("occupied");

        let changes = [
            CommitChange {
                old_path: first.clone(),
                new_path: first.clone(),
                original: "first before".to_string(),
                source: "first after".to_string(),
            },
            CommitChange {
                old_path: second.clone(),
                new_path: occupied.clone(),
                original: "second before".to_string(),
                source: "second after".to_string(),
            },
        ];
        assert!(commit_changes(&changes).is_err());
        assert_eq!(
            std::fs::read_to_string(&first).expect("first"),
            "first before"
        );
        assert_eq!(
            std::fs::read_to_string(&second).expect("second"),
            "second before"
        );
        assert_eq!(
            std::fs::read_to_string(&occupied).expect("occupied"),
            "occupied"
        );
        let mut names: Vec<_> = std::fs::read_dir(&root)
            .expect("directory")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["first.wzi", "occupied.wzi", "second.wzi"]);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_stale_source_is_restored_and_never_overwritten() {
        let unique = format!(
            "wizzy-fix-stale-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let path = root.join("main.wzi");
        std::fs::write(&path, "edited after analysis").expect("source");
        let error = commit_changes(&[CommitChange {
            old_path: path.clone(),
            new_path: path.clone(),
            original: "analyzed source".to_string(),
            source: "fixed source".to_string(),
        }])
        .expect_err("stale source must fail");
        assert_eq!(error.code, "stale-source");
        assert_eq!(
            std::fs::read_to_string(&path).expect("source"),
            "edited after analysis"
        );
        let names: Vec<_> = std::fs::read_dir(&root)
            .expect("directory")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(names, ["main.wzi"]);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_locked_source_refuses_a_competing_transaction() {
        let unique = format!(
            "wizzy-fix-source-lock-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let path = root.join("main.wzi");
        std::fs::write(&path, "original").expect("original");
        let held = std::fs::File::open(&path).expect("held source");
        held.try_lock().expect("source lock");

        let error = commit_changes(&[CommitChange {
            old_path: path.clone(),
            new_path: path.clone(),
            original: "original".to_string(),
            source: "fixed".to_string(),
        }])
        .expect_err("a competing edit must fail");
        assert_eq!(error.code, "source-busy");
        drop(held);
        assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_read_only_source_is_never_moved() {
        let unique = format!(
            "wizzy-fix-read-only-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let path = root.join("main.wzi");
        std::fs::write(&path, "original").expect("original");
        let original_permissions = std::fs::metadata(&path).expect("metadata").permissions();
        let mut read_only = original_permissions.clone();
        read_only.set_readonly(true);
        std::fs::set_permissions(&path, read_only).expect("read-only source");

        let error = commit_changes(&[CommitChange {
            old_path: path.clone(),
            new_path: path.clone(),
            original: "original".to_string(),
            source: "fixed".to_string(),
        }])
        .expect_err("a read-only source must fail");
        assert_eq!(error.code, "source-read-only");
        assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
        std::fs::set_permissions(&path, original_permissions).expect("restore permissions");
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[cfg(unix)]
    #[test]
    fn an_unresolved_source_symlink_is_never_replaced() {
        use std::os::unix::fs::symlink;

        let unique = format!(
            "wizzy-fix-source-symlink-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let target = root.join("target.wzi");
        let link = root.join("main.wzi");
        std::fs::write(&target, "original").expect("target");
        symlink(&target, &link).expect("source link");

        let error = commit_changes(&[CommitChange {
            old_path: link.clone(),
            new_path: link.clone(),
            original: "original".to_string(),
            source: "fixed".to_string(),
        }])
        .expect_err("an unresolved source link must fail");
        assert_eq!(error.code, "source-symlink");
        assert!(
            std::fs::symlink_metadata(&link)
                .expect("link metadata")
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_to_string(&target).expect("target"),
            "original"
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_introduced_at_the_commit_boundary_is_restored() {
        use std::os::unix::fs::symlink;

        let unique = format!(
            "wizzy-fix-source-symlink-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let path = root.join("main.wzi");
        let alias = root.join("original.wzi");
        std::fs::write(&path, "original").expect("source");
        std::fs::hard_link(&path, &alias).expect("source alias");

        let error = commit_changes_with(
            &[CommitChange {
                old_path: path.clone(),
                new_path: path.clone(),
                original: "original".to_string(),
                source: "fixed".to_string(),
            }],
            |point| {
                if point == CommitPoint::BeforeSourceMove(0) {
                    std::fs::remove_file(&path).expect("withdraw source name");
                    symlink(&alias, &path).expect("racing source link");
                }
            },
        )
        .expect_err("a racing source link must fail");
        assert_eq!(error.code, "stale-source");
        assert!(
            std::fs::symlink_metadata(&path)
                .expect("link metadata")
                .file_type()
                .is_symlink(),
            "{}",
            error.message
        );
        assert_eq!(std::fs::read_to_string(&path).expect("source"), "original");
        assert_eq!(std::fs::read_to_string(&alias).expect("alias"), "original");
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_source_replaced_at_the_commit_boundary_is_never_overwritten() {
        let unique = format!(
            "wizzy-fix-source-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let path = root.join("main.wzi");
        let replacement = root.join("replacement");
        std::fs::write(&path, "original").expect("original");
        let error = commit_changes_with(
            &[CommitChange {
                old_path: path.clone(),
                new_path: path.clone(),
                original: "original".to_string(),
                source: "fixed".to_string(),
            }],
            |point| {
                if point == CommitPoint::BeforeSourceMove(0) {
                    std::fs::write(&replacement, "newcomer").expect("replacement");
                    std::fs::rename(&replacement, &path).expect("race source");
                }
            },
        )
        .expect_err("a stale source must fail");
        assert_eq!(error.code, "stale-source");
        assert_eq!(std::fs::read_to_string(&path).expect("source"), "newcomer");
        let names: Vec<_> = std::fs::read_dir(&root)
            .expect("directory")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(names, ["main.wzi"]);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn rollback_preserves_a_destination_replaced_after_installation() {
        let unique = format!(
            "wizzy-fix-destination-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let first = root.join("first.wzi");
        let second = root.join("second.wzi");
        let occupied = root.join("occupied.wzi");
        let replacement = root.join("replacement");
        std::fs::write(&first, "first before").expect("first");
        std::fs::write(&second, "second before").expect("second");
        std::fs::write(&occupied, "occupied").expect("occupied");
        let changes = [
            CommitChange {
                old_path: first.clone(),
                new_path: first.clone(),
                original: "first before".to_string(),
                source: "first after".to_string(),
            },
            CommitChange {
                old_path: second.clone(),
                new_path: occupied.clone(),
                original: "second before".to_string(),
                source: "second after".to_string(),
            },
        ];

        let error = commit_changes_with(&changes, |point| {
            if point == CommitPoint::DestinationInstalled(0) {
                std::fs::write(&replacement, "newcomer").expect("replacement");
                std::fs::rename(&replacement, &first).expect("race destination");
            }
        })
        .expect_err("the occupied destination must fail");
        assert_eq!(error.code, "cannot-commit-edits");
        assert_eq!(
            std::fs::read_to_string(&first).expect("newcomer"),
            "newcomer",
            "{}",
            error.message
        );
        assert_eq!(
            std::fs::read_to_string(&second).expect("second"),
            "second before"
        );
        assert_eq!(
            std::fs::read_to_string(&occupied).expect("occupied"),
            "occupied"
        );
        let retained: Vec<_> = std::fs::read_dir(&root)
            .expect("directory")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(".wzi-rollback-"))
            })
            .collect();
        assert_eq!(retained.len(), 1, "{retained:?}");
        assert_eq!(
            std::fs::read_to_string(&retained[0]).expect("retained original"),
            "first before"
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn duplicate_source_aliases_are_rejected_before_any_move() {
        let unique = format!(
            "wizzy-fix-duplicate-source-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir(&root).expect("scratch");
        let old = root.join("main.wzi");
        let alias = root.join("alias.wzi");
        std::fs::write(&old, "original").expect("original");
        std::fs::hard_link(&old, &alias).expect("source alias");
        let changes = [
            CommitChange {
                old_path: old.clone(),
                new_path: old.clone(),
                original: "original".to_string(),
                source: "first".to_string(),
            },
            CommitChange {
                old_path: alias.clone(),
                new_path: alias.clone(),
                original: "original".to_string(),
                source: "second".to_string(),
            },
        ];

        let error = commit_changes(&changes).expect_err("aliases must be rejected");
        assert_eq!(error.code, "duplicate-source");
        assert_eq!(std::fs::read_to_string(&old).expect("source"), "original");
        assert_eq!(std::fs::read_to_string(&alias).expect("alias"), "original");
        std::fs::remove_dir_all(&root).expect("cleanup");
    }
}
