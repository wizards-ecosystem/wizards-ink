use std::path::{Path, PathBuf};

use wizc::lower;
use wizc::syntax::{lexer, parser};

fn corpus(dir: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(dir);
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("corpus directory exists")
        .map(|entry| entry.expect("readable entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "wzi"))
        .collect();
    paths.sort();
    paths
}

fn lex_failures(paths: &[PathBuf]) -> Vec<String> {
    let mut failures = Vec::new();
    for path in paths {
        let source = std::fs::read_to_string(path).expect("readable example");
        let lexed = lexer::lex(&source);
        for d in &lexed.diagnostics {
            failures.push(format!("{}: [{}] {}", path.display(), d.code, d.message));
        }
    }
    failures
}

#[test]
fn v01_examples_lex_clean() {
    let failures = lex_failures(&corpus("v0.1"));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn future_sketches_lex_clean() {
    let failures = lex_failures(&corpus("future"));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn v01_examples_parse_clean_and_lossless() {
    let mut failures = Vec::new();
    for path in corpus("v0.1") {
        let source = std::fs::read_to_string(&path).expect("readable example");
        let lexed = lexer::lex(&source);
        let parsed = parser::parse(&source, &lexed);
        for d in &parsed.diagnostics {
            failures.push(format!("{}: [{}] {}", path.display(), d.code, d.message));
        }
        if parsed.tree.reconstruct(&lexed, &source) != source {
            failures.push(format!("{}: syntax tree is not lossless", path.display()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn v01_examples_check_clean() {
    let mut failures = Vec::new();
    for path in corpus("v0.1") {
        let source = std::fs::read_to_string(&path).expect("readable example");
        let lexed = lexer::lex(&source);
        let parsed = parser::parse(&source, &lexed);
        let lowered = lower::lower(&source, &lexed, &parsed.tree);
        let name = path.file_stem().unwrap().to_string_lossy().to_string();
        let checked = wizc::check::check_program(&[(name, &lowered.module)], 0);
        for tables in checked.module_tables() {
            for d in &tables.diagnostics {
                failures.push(format!("{}: [{}] {}", path.display(), d.code, d.message));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn v01_examples_lower_clean() {
    let mut failures = Vec::new();
    for path in corpus("v0.1") {
        let source = std::fs::read_to_string(&path).expect("readable example");
        let lexed = lexer::lex(&source);
        let parsed = parser::parse(&source, &lexed);
        let lowered = lower::lower(&source, &lexed, &parsed.tree);
        for d in &lowered.diagnostics {
            failures.push(format!("{}: [{}] {}", path.display(), d.code, d.message));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---- the v0.2 corpus ----

#[test]
fn v02_examples_lex_and_parse_clean() {
    let mut failures = Vec::new();
    for path in corpus("v0.2") {
        let source = std::fs::read_to_string(&path).expect("readable example");
        let lexed = lexer::lex(&source);
        let parsed = parser::parse(&source, &lexed);
        for d in lexed.diagnostics.iter().chain(&parsed.diagnostics) {
            failures.push(format!("{}: [{}] {}", path.display(), d.code, d.message));
        }
        if parsed.tree.reconstruct(&lexed, &source) != source {
            failures.push(format!("{}: syntax tree is not lossless", path.display()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn v02_examples_check_clean() {
    let mut failures = Vec::new();
    for path in corpus("v0.2") {
        let source = std::fs::read_to_string(&path).expect("readable example");
        let lexed = lexer::lex(&source);
        let parsed = parser::parse(&source, &lexed);
        let lowered = lower::lower(&source, &lexed, &parsed.tree);
        for d in &lowered.diagnostics {
            failures.push(format!("{}: [{}] {}", path.display(), d.code, d.message));
        }
        let name = path.file_stem().unwrap().to_string_lossy().to_string();
        let checked = wizc::check::check_program(&[(name, &lowered.module)], 0);
        for tables in checked.module_tables() {
            for d in &tables.diagnostics {
                failures.push(format!("{}: [{}] {}", path.display(), d.code, d.message));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---- the v0.3 corpus ----

#[test]
fn v03_examples_lex_and_parse_clean() {
    let mut failures = Vec::new();
    for path in corpus("v0.3") {
        let source = std::fs::read_to_string(&path).expect("readable example");
        let lexed = lexer::lex(&source);
        let parsed = parser::parse(&source, &lexed);
        for d in lexed.diagnostics.iter().chain(&parsed.diagnostics) {
            failures.push(format!("{}: [{}] {}", path.display(), d.code, d.message));
        }
        if parsed.tree.reconstruct(&lexed, &source) != source {
            failures.push(format!("{}: syntax tree is not lossless", path.display()));
        }
    }
    assert!(
        failures.is_empty(),
        "{}",
        failures.join(
            "
"
        )
    );
}

#[test]
fn v03_examples_check_clean() {
    let mut failures = Vec::new();
    for path in corpus("v0.3") {
        let source = std::fs::read_to_string(&path).expect("readable example");
        let lexed = lexer::lex(&source);
        let parsed = parser::parse(&source, &lexed);
        let lowered = lower::lower(&source, &lexed, &parsed.tree);
        for d in &lowered.diagnostics {
            failures.push(format!("{}: [{}] {}", path.display(), d.code, d.message));
        }
        let name = path.file_stem().unwrap().to_string_lossy().to_string();
        let checked = wizc::check::check_program(&[(name, &lowered.module)], 0);
        for tables in checked.module_tables() {
            for d in &tables.diagnostics {
                failures.push(format!("{}: [{}] {}", path.display(), d.code, d.message));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{}",
        failures.join(
            "
"
        )
    );
}

#[test]
fn the_prelude_holds_itself_to_the_corpus_standard() {
    // The prelude is Wizzy source like any other, so it checks clean, is
    // already in canonical format, and carries the effect clause inference
    // would write — a prelude that failed its own standards would be the one
    // place the language got an exemption.
    let mut modules = wizc::project::with_prelude(Vec::new());
    let module = modules.pop().expect("the compiler supplies its prelude");
    assert!(module.is_prelude());
    let source = module.source.clone();
    let syntax = module.syntax_diagnostics();
    assert!(syntax.is_empty(), "{syntax:?}");
    let session = wizc::api::Session::from_modules(vec![module], 0);
    let found = session.diagnostics();
    assert!(found.is_empty(), "{:?}", found);
    assert_eq!(
        wizc::fmt::format(&source).as_deref(),
        Ok(source.as_str()),
        "the prelude is not in canonical format"
    );
}

/// A sketch naming no accepted record is a proposal, and proposals go through the
/// decision process rather than into the corpus.
#[test]
fn every_future_sketch_names_what_delivers_it() {
    let mut failures = Vec::new();
    for path in corpus("future") {
        let source = std::fs::read_to_string(&path).expect("readable example");
        let named = source
            .lines()
            .take(4)
            .any(|line| line.starts_with("// Delivered by:") && line.contains("ADR-"));
        if !named {
            failures.push(format!(
                "{}: needs a `// Delivered by:` line naming an accepted record",
                path.display()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Exempt from the grammar, not from [ADR-0075]. `01-effects.wzi` was a module
/// filename the compiler itself rejects.
#[test]
fn every_future_sketch_has_a_canonical_module_filename() {
    let mut failures = Vec::new();
    for path in corpus("future") {
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .expect("named example");
        if !wizc::naming::is_canonical(stem, wizc::naming::NameClass::Snake) {
            failures.push(format!(
                "{}: not a canonical snake_case stem",
                path.display()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
