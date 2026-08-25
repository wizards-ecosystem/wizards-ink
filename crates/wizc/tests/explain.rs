//! `wzi explain` promises a long-form answer for a code the compiler emits.
//! A code that no longer exists would be an answer to a question nobody can
//! ask, so the two lists are checked against each other.

use std::path::Path;

fn compiler_sources() -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("readable directory") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                sources.push(std::fs::read_to_string(&path).expect("readable source"));
            }
        }
    }
    sources
}

#[test]
fn every_explained_code_is_one_the_compiler_emits() {
    let sources = compiler_sources();
    let missing: Vec<&str> = wizc::explain::explained()
        .into_iter()
        .filter(|code| {
            let quoted = format!("\"{code}\"");
            !sources.iter().any(|source| source.contains(&quoted))
        })
        .collect();
    assert!(
        missing.is_empty(),
        "explained codes no diagnostic uses: {missing:?}"
    );
}

#[test]
fn the_codes_that_matter_most_are_explained() {
    // Wizzy's distinctive decisions are the ones a newcomer trips over, so
    // those carry the burden of explaining themselves.
    for code in [
        "missing-effect",
        "dead-effect",
        "use-after-move",
        "resource-not-consumed",
        "spawn-outside-scope",
        "no-string-plus",
        "one-loop",
        "non-exhaustive",
        "inout-needs-ref",
        "hole",
    ] {
        assert!(
            wizc::explain::explain(code).is_some(),
            "`{code}` has no long-form explanation"
        );
    }
}

/// The other direction, which is the one that drifted.
///
/// [every_explained_code_is_one_the_compiler_emits] catches an explanation for
/// a code that no longer exists. Nothing caught a code with no explanation, and
/// fifteen accumulated — including `hole`, which is one of the language's
/// distinctive features.
///
/// A code reaches this by being *emitted*: the programs below are the ones that
/// draw it. A code with neither an entry here nor an explanation is still
/// missed, which is what the list above is for — but a code that any of these
/// programs produces cannot slip through.
#[test]
fn nothing_these_programs_report_is_left_unexplained() {
    let mut seen: Vec<&'static str> = Vec::new();
    for source in PROGRAMS {
        for code in codes(source) {
            if !seen.contains(&code) {
                seen.push(code);
            }
        }
    }
    assert!(seen.len() > 25, "only {} codes drawn: {seen:?}", seen.len());
    let unexplained: Vec<&str> = seen
        .into_iter()
        .filter(|code| wizc::explain::explain(code).is_none())
        .collect();
    assert!(
        unexplained.is_empty(),
        "`wzi explain` has nothing to say about: {unexplained:?}"
    );
}

/// Every diagnostic one program draws, lexical and syntactic ones included.
fn codes(source: &str) -> Vec<&'static str> {
    use wizc::syntax::{lexer, parser};
    let lexed = lexer::lex(source);
    let parsed = parser::parse(source, &lexed);
    let lowered = wizc::lower::lower(source, &lexed, &parsed.tree);
    let checked = wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0);
    lexed
        .diagnostics
        .iter()
        .chain(&parsed.diagnostics)
        .chain(&lowered.diagnostics)
        .map(|d| d.code)
        .chain(
            checked
                .module_tables
                .iter()
                .flat_map(|t| t.diagnostics.iter().map(|d| d.code)),
        )
        .collect()
}

/// One mistake each, chosen to reach every code a person actually hits.
const PROGRAMS: &[&str] = &[
    "fn f() {\n    let x = 1\n    x = 2\n}\n",
    "fn f() {\n    let x = 1\n    let x = 2\n}\n",
    "fn f() -> Int {\n    ???\n}\n",
    "fn f(a: String, b: String) -> String {\n    a + b\n}\n",
    "fn f() {\n    let x = 1 + 2.0\n}\n",
    "fn f(xs: List<Int>) {\n    xs.len()\n}\n",
    "fn f() {\n    break\n}\n",
    "fn f(n: Int) {\n    while n < 3 {\n        let _ = n\n    }\n}\n",
    "fn f() {\n    var n = 0\n    n++\n}\n",
    "fn f() {\n    var n = 0\n    n--\n}\n",
    "fn f() {\n    let x = 1;\n}\n",
    "fn f() {\n    /* note */\n    let _ = 1\n}\n",
    "fn f() -> Int {\n    let r = 1..5\n    0\n}\n",
    "fn f(n: Int) -> String {\n    \"{n:.1%}\"\n}\n",
    "fn f(n: Int) -> String {\n    \"{n:zz}\"\n}\n",
    "fn f(n: Int) -> String {\n    \"{n:,x}\"\n}\n",
    "struct P {\n    a: Int\n}\nfn f(p: P) -> Int {\n    p.b\n}\n",
    "fn g(a: Int, b: Int) -> Int {\n    a\n}\nfn f() {\n    let _ = g(1)\n}\n",
    "fn g(a: Int, b: Int) -> Int {\n    a\n}\nfn f() {\n    let _ = g(z: 1, b: 2)\n}\n",
    "fn g(a: Int, b: Int) -> Int {\n    a\n}\nfn f() {\n    let _ = g(1, a: 2)\n}\n",
    "enum E {\n    A\n}\nfn f(e: E) -> Int {\n    match e {\n    }\n}\n",
    "fn f(m: Map<String, Int>) -> Option<Int> {\n    m[0..1]\n}\n",
    "struct P {\n    a: Int\n}\nfn f(o: Option<P>) {\n    o?.a = 1\n}\n",
    "fn f(n: Int) -> Int {\n    match n {\n        5..1 => 1\n        _ => 0\n    }\n}\n",
    "fn f(n: Int) -> Int {\n    match n {\n        _(x) => x\n    }\n}\n",
    "fn f() {\n    let n = null\n    let _ = n\n}\n",
    "fn bump(x: inout Int) {\n    x += 1\n}\nfn f() {\n    var n = 0\n    bump(n)\n}\n",
    "fn f(n: Int) -> Int {\n    if n < 1 < 2 {\n        1\n    } else {\n        0\n    }\n}\n",
    "fn f() -> Int {\n    zzz\n}\n",
    "fn main() -> Int {\n    1\n}\n",
    "fn f(n: Int) -> Int {\n    n(1)\n}\n",
    "fn f(n: Int) {\n    for x in n {\n        let _ = x\n    }\n}\n",
    "fn f() {\n    let _ = [1].zzz()\n}\n",
    "struct Int {\n    a: Int\n}\n",
    "struct P {\n    a: Int\n    a: Int\n}\n",
    "fn f(a: Int, a: Int) -> Int {\n    a\n}\n",
    "enum E {\n    A\n    A\n}\n",
    "fn f() {\n    let t = (1,)\n    let _ = t\n}\n",
    "fn now() -> Int {\n    7\n}\nfn f(t: Int = now()) -> Int {\n    t\n}\n",
    "fn f(n: Int, m: Int = n) -> Int {\n    m\n}\n",
];
