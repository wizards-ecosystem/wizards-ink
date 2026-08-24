use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use wizc::{RootDatabase, SourceFile};

#[derive(Parser)]
#[command(name = "wzi", version, about = "The Wizzy language toolchain")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check a file (phase 1: lexical + syntax checks)
    Check {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Scaffold a new Wizzy project
    New { name: String },
    /// Run a program (arrives with the interpreter, phase 2)
    Run { file: PathBuf },
    /// Run test blocks (arrives with the interpreter, phase 2)
    Test,
    /// Format source files (arrives in phase 3)
    Fmt,
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Check { file, json } => check(&file, json),
        Command::New { name } => new_project(&name),
        Command::Run { .. } => not_yet("run", 2),
        Command::Test => not_yet("test", 2),
        Command::Fmt => not_yet("fmt", 3),
    }
}

fn check(file: &PathBuf, json: bool) -> ExitCode {
    let path = file.display().to_string();
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(err) => {
            eprintln!("error: cannot read {path}: {err}");
            return ExitCode::FAILURE;
        }
    };

    let db = RootDatabase::default();
    let source = SourceFile::new(&db, path.clone(), text.clone());
    let lexed = wizc::lex(&db, source);
    let parsed = wizc::parse(&db, source);

    let mut diagnostics = lexed.diagnostics.clone();
    diagnostics.extend(parsed.diagnostics.iter().cloned());
    if diagnostics.is_empty() {
        let lowered = wizc::lower::lower(&text, lexed, &parsed.tree);
        diagnostics.extend(lowered.diagnostics);
    }
    diagnostics.sort_by_key(|d| (d.span.start, d.span.end));

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&diagnostics).expect("diagnostics serialize")
        );
    } else {
        for diagnostic in &diagnostics {
            println!("{}\n", wizc::diagnostics::render(diagnostic, &path, &text));
        }
    }

    if diagnostics.is_empty() {
        if !json {
            println!("{path}: ok (lexical + syntax checks — phase 1)");
        }
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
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

fn not_yet(command: &str, phase: u8) -> ExitCode {
    eprintln!("`wzi {command}` arrives in phase {phase} of v0.1 (see ROADMAP.md)");
    ExitCode::from(2)
}
