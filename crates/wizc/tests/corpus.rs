use std::path::Path;

use wizc::syntax::lexer;

fn lex_dir(dir: &Path) -> Vec<String> {
    let mut failures = Vec::new();
    for entry in std::fs::read_dir(dir).expect("corpus directory exists") {
        let path = entry.expect("readable entry").path();
        if path.extension().is_none_or(|e| e != "wzi") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("readable example");
        let lexed = lexer::lex(&source);
        for d in &lexed.diagnostics {
            failures.push(format!("{}: [{}] {}", path.display(), d.code, d.message));
        }
    }
    failures
}

#[test]
fn v01_examples_lex_clean() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/v0.1");
    let failures = lex_dir(&dir);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn future_sketches_lex_clean() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/future");
    let failures = lex_dir(&dir);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
