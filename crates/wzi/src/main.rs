use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use wizc::check::Checked;
use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};

#[derive(Parser)]
#[command(name = "wzi", version, about = "The Wizzy language toolchain")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check a file and its imports: lexical, syntax, and type checks
    Check {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Run a program's `fn main()`
    Run {
        file: PathBuf,
        /// Program arguments, after `--` (read via std.env)
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Run test blocks — of one file, or of the whole project
    Test { file: Option<PathBuf> },
    /// Scaffold a new Wizzy project
    New { name: String },
    /// Format source files in the one canonical style
    Fmt {
        /// Files or directories; defaults to `src/` and `tests/` of this project
        paths: Vec<PathBuf>,
        /// Report which files would change instead of rewriting them
        #[arg(long)]
        check: bool,
    },
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Check { file, json } => check(&file, json),
        Command::Run { file, args } => on_big_stack(move || run(&file, args)),
        Command::Test { file } => on_big_stack(move || test(file.as_deref())),
        Command::New { name } => new_project(&name),
        Command::Fmt { paths, check } => fmt(&paths, check),
    }
}

/// Deep Wizzy recursion runs on the interpreter's own generous stack.
fn on_big_stack(f: impl FnOnce() -> ExitCode + Send + 'static) -> ExitCode {
    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(f)
        .expect("interpreter thread")
        .join()
        .expect("interpreter thread completes")
}

struct Analyzed {
    modules: Vec<ModuleData>,
    checked: Checked,
}

fn analyze(entry: &Path) -> Result<Analyzed, String> {
    let modules = project::load_program(entry)?;
    let checked = project::check_modules(&modules, 0);
    Ok(Analyzed { modules, checked })
}

/// Prints every diagnostic; returns whether the program is clean.
fn report(analyzed: &Analyzed, json: bool) -> bool {
    let mut all = Vec::new();
    for (i, module) in analyzed.modules.iter().enumerate() {
        let mut diagnostics = module.syntax_diagnostics();
        if diagnostics.is_empty() {
            diagnostics.extend(
                analyzed.checked.module_tables[i]
                    .diagnostics
                    .iter()
                    .cloned(),
            );
            diagnostics.sort_by_key(|d| (d.span.start, d.span.end));
        }
        for d in diagnostics {
            all.push((module.path.clone(), module.source.clone(), d));
        }
    }
    if json {
        let payload: Vec<serde_json::Value> = all
            .iter()
            .map(|(path, _, d)| {
                let mut value = serde_json::to_value(d).expect("diagnostics serialize");
                value["file"] = serde_json::Value::String(path.clone());
                value
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).expect("diagnostics serialize")
        );
    } else {
        for (path, source, d) in &all {
            println!("{}\n", wizc::diagnostics::render(d, path, source));
        }
    }
    all.is_empty()
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules
        .iter()
        .map(|m| ModuleUnit {
            name: m.name.clone(),
            path: m.path.clone(),
            source: &m.source,
            ast: &m.lowered.module,
        })
        .collect()
}

fn check(file: &Path, json: bool) -> ExitCode {
    let analyzed = match analyze(file) {
        Ok(a) => a,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    if report(&analyzed, json) {
        if !json {
            println!("{}: ok", file.display());
        }
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn run(file: &Path, args: Vec<String>) -> ExitCode {
    let analyzed = match analyze(file) {
        Ok(a) => a,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    if !report(&analyzed, false) {
        return ExitCode::FAILURE;
    }
    let mut program_args = vec![file.display().to_string()];
    program_args.extend(args);
    let units = units(&analyzed.modules);
    let mut stdout = std::io::stdout();
    match interp::run_main(&analyzed.checked, &units, program_args, &mut stdout) {
        Ok(()) => ExitCode::SUCCESS,
        Err(panic) => {
            eprint!("{panic}");
            ExitCode::from(101)
        }
    }
}

fn test(file: Option<&Path>) -> ExitCode {
    let (modules, entry) = match file {
        Some(file) => match project::load_program(file) {
            Ok(modules) => (modules, 0),
            Err(message) => {
                eprintln!("error: {message}");
                return ExitCode::FAILURE;
            }
        },
        None => match project::load_project(Path::new(".")) {
            Ok(loaded) => loaded,
            Err(message) => {
                eprintln!("error: {message}");
                return ExitCode::FAILURE;
            }
        },
    };
    let checked = project::check_modules(&modules, entry);
    let analyzed = Analyzed { modules, checked };
    if !report(&analyzed, false) {
        return ExitCode::FAILURE;
    }

    let units = units(&analyzed.modules);
    let mut stdout = std::io::stdout();
    let total = analyzed.checked.world.tests.len();
    println!("running {total} test{}", if total == 1 { "" } else { "s" });
    let outcome = interp::run_tests(&analyzed.checked, &units, &mut stdout);
    for name in &outcome.passed {
        println!("test {name} ... ok");
    }
    for (name, message) in &outcome.failed {
        println!("test {name} ... FAILED");
        for line in message.lines() {
            println!("    {line}");
        }
    }
    let failed = outcome.failed.len();
    println!(
        "\ntest result: {}. {} passed; {failed} failed",
        if failed == 0 { "ok" } else { "FAILED" },
        outcome.passed.len(),
    );
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Every `.wzi` file under `paths`, or under `src/` and `tests/` by default.
fn wzi_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let roots: Vec<PathBuf> = if paths.is_empty() {
        [PathBuf::from("src"), PathBuf::from("tests")]
            .into_iter()
            .filter(|p| p.is_dir())
            .collect()
    } else {
        paths.to_vec()
    };
    if roots.is_empty() {
        return Err("no src/ or tests/ here — pass files or directories to format".into());
    }
    let mut out = Vec::new();
    let mut stack = roots;
    while let Some(path) = stack.pop() {
        if path.is_dir() {
            let entries = std::fs::read_dir(&path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            for entry in entries {
                stack.push(entry.map_err(|e| e.to_string())?.path());
            }
        } else if path.extension().is_some_and(|e| e == "wzi") {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

fn fmt(paths: &[PathBuf], check_only: bool) -> ExitCode {
    let files = match wzi_files(paths) {
        Ok(files) => files,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    let mut changed = 0usize;
    let mut failed = false;
    for path in &files {
        let source = match std::fs::read_to_string(path) {
            Ok(source) => source,
            Err(err) => {
                eprintln!("error: cannot read {}: {err}", path.display());
                failed = true;
                continue;
            }
        };
        match wizc::fmt::format(&source) {
            Ok(formatted) if formatted == source => {}
            Ok(formatted) => {
                changed += 1;
                if check_only {
                    println!("{}", path.display());
                } else if let Err(err) = std::fs::write(path, formatted) {
                    eprintln!("error: cannot write {}: {err}", path.display());
                    failed = true;
                } else {
                    println!("{}", path.display());
                }
            }
            Err(diagnostics) => {
                failed = true;
                for diagnostic in &diagnostics {
                    println!(
                        "{}\n",
                        wizc::diagnostics::render(diagnostic, &path.display().to_string(), &source)
                    );
                }
            }
        }
    }
    if failed {
        return ExitCode::FAILURE;
    }
    if check_only && changed > 0 {
        eprintln!(
            "{changed} file{} would be reformatted",
            if changed == 1 { "" } else { "s" }
        );
        return ExitCode::FAILURE;
    }
    if !check_only {
        println!(
            "formatted {changed} of {} file{}",
            files.len(),
            if files.len() == 1 { "" } else { "s" }
        );
    }
    ExitCode::SUCCESS
}

fn new_project(name: &str) -> ExitCode {
    let root = PathBuf::from(name);
    if root.exists() {
        eprintln!("error: `{name}` already exists");
        return ExitCode::FAILURE;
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
            eprintln!("error: could not scaffold {name}: {err}");
            ExitCode::FAILURE
        }
    }
}
