//! Dial-3 effects: a `uses` clause is exactly what the body does, in both
//! directions, and nobody writes one by hand.

use wizc::check::Checked;
use wizc::project;

fn check(source: &str) -> (Checked, String) {
    let modules = vec![project::analyze_source(
        "main",
        "main.wzi",
        source.to_string(),
    )];
    for module in &modules {
        let diagnostics = module.syntax_diagnostics();
        assert!(diagnostics.is_empty(), "syntax: {diagnostics:?}");
    }
    let checked = project::check_modules(&modules, 0);
    (checked, source.to_string())
}

fn codes(source: &str) -> Vec<&'static str> {
    let (checked, _) = check(source);
    checked
        .module_tables
        .iter()
        .flat_map(|t| t.diagnostics.iter().map(|d| d.code))
        .collect()
}

fn clean(source: &str) {
    let (checked, _) = check(source);
    let diagnostics: Vec<_> = checked
        .module_tables
        .iter()
        .flat_map(|t| t.diagnostics.iter())
        .collect();
    assert!(
        diagnostics.is_empty(),
        "expected clean, got {diagnostics:?}"
    );
}

/// Applies the machine-applicable fixes, the way `wzi fix` does.
fn fixed(source: &str) -> String {
    let (checked, _) = check(source);
    let mut edits: Vec<wizc::diagnostics::TextEdit> = checked.module_tables[0]
        .diagnostics
        .iter()
        .flat_map(|d| &d.fixits)
        .filter(|f| f.applicability == wizc::diagnostics::Applicability::MachineApplicable)
        .flat_map(|f| f.edits.iter().cloned())
        .collect();
    edits.sort_by_key(|e| (e.span.start, e.span.end));
    let mut out = source.to_string();
    for edit in edits.iter().rev() {
        out.replace_range(
            edit.span.start as usize..edit.span.end as usize,
            &edit.replacement,
        );
    }
    out
}

// ---- the contract ----

#[test]
fn a_bare_signature_is_a_proof_of_purity() {
    clean("fn score(a: Int, b: Int) -> Int {\n    a + b * 10\n}\n");
}

#[test]
fn an_undeclared_effect_is_an_error_with_a_one_keystroke_fix() {
    assert!(codes("fn f() {\n    print(\"x\")\n}\n").contains(&"missing-effect"));
    assert_eq!(
        fixed("fn f() {\n    print(\"x\")\n}\n"),
        "fn f() uses io {\n    print(\"x\")\n}\n"
    );
}

#[test]
fn a_dead_permission_is_an_error_too() {
    assert!(codes("fn f(a: Int) -> Int uses io {\n    a\n}\n").contains(&"dead-effect"));
    assert_eq!(
        fixed("fn f(a: Int) -> Int uses io {\n    a\n}\n"),
        "fn f(a: Int) -> Int {\n    a\n}\n"
    );
}

#[test]
fn a_wrong_clause_names_both_directions() {
    let source = "import std.fs\n\nfn f() uses fs.write {\n    print(\"x\")\n}\n";
    assert!(codes(source).contains(&"wrong-effects"));
    assert_eq!(
        fixed(source),
        "import std.fs\n\nfn f() uses io {\n    print(\"x\")\n}\n"
    );
}

#[test]
fn effects_are_transitive() {
    clean(
        "fn inner() uses io {\n    print(\"x\")\n}\nfn middle() uses io {\n    inner()\n}\nfn main() uses io {\n    middle()\n}\n",
    );
    assert!(
        codes("fn inner() uses io {\n    print(\"x\")\n}\nfn middle() {\n    inner()\n}\n")
            .contains(&"missing-effect")
    );
}

#[test]
fn a_full_namespace_rolls_up() {
    let source = "import std.fs\n\nfn f() -> Bool {\n    let _ = fs.read_text(\"a\")\n    let _ = fs.write_text(\"a\", \"b\")\n    fs.exists(\"a\")\n}\n";
    assert_eq!(
        fixed(source),
        "import std.fs\n\nfn f() -> Bool uses fs {\n    let _ = fs.read_text(\"a\")\n    let _ = fs.write_text(\"a\", \"b\")\n    fs.exists(\"a\")\n}\n"
    );
    clean(&fixed(source));
}

#[test]
fn a_partial_namespace_does_not_roll_up() {
    let source = "import std.fs\n\nfn f() -> Bool {\n    fs.exists(\"a\")\n}\n";
    assert_eq!(
        fixed(source),
        "import std.fs\n\nfn f() -> Bool uses fs.read {\n    fs.exists(\"a\")\n}\n"
    );
}

#[test]
fn a_namespace_clause_covers_its_children() {
    clean(
        "import std.fs\n\nfn f() -> Bool uses fs {\n    let _ = fs.read_text(\"a\")\n    let _ = fs.write_text(\"a\", \"b\")\n    fs.exists(\"a\")\n}\n",
    );
}

// ---- higher-order functions are effect-polymorphic, silently ----

#[test]
fn a_higher_order_caller_absorbs_its_callbacks_effects() {
    // `map` says nothing about effects; the caller pays for the closure it passes.
    assert!(
        codes("fn f(xs: List<Int>) -> List<Int> {\n    xs.map(fn(n) {\n        print(\"{n}\")\n        n\n    })\n}\n")
            .contains(&"missing-effect")
    );
    clean(
        "fn f(xs: List<Int>) -> List<Int> uses io {\n    xs.map(fn(n) {\n        print(\"{n}\")\n        n\n    })\n}\n",
    );
}

#[test]
fn a_pure_callback_costs_nothing() {
    clean("fn f(xs: List<Int>) -> List<Int> {\n    xs.map(fn(n) { n * 2 })\n}\n");
}

#[test]
fn a_user_written_higher_order_function_stays_polymorphic() {
    // `run` has a bare signature but is NOT pure — it is polymorphic, and the
    // effect lands on whoever supplies the function.
    let source = "fn run(f: fn() -> Int) -> Int {\n    f()\n}\n\nfn pure_use() -> Int {\n    run(fn() { 1 })\n}\n\nfn loud_use() -> Int uses io {\n    run(fn() {\n        print(\"x\")\n        1\n    })\n}\n";
    clean(source);
}

#[test]
fn a_polymorphic_functions_own_effects_still_show() {
    let source = "fn retry(f: fn() -> Int) -> Int uses io {\n    print(\"trying\")\n    f()\n}\n";
    clean(source);
    assert!(
        codes("fn retry(f: fn() -> Int) -> Int {\n    print(\"trying\")\n    f()\n}\n")
            .contains(&"missing-effect")
    );
}

#[test]
fn effects_flow_through_two_levels_of_forwarding() {
    let source = "fn inner(f: fn() -> Int) -> Int {\n    f()\n}\n\nfn outer(g: fn() -> Int) -> Int {\n    inner(g)\n}\n\nfn use_it() -> Int uses io {\n    outer(fn() {\n        print(\"x\")\n        1\n    })\n}\n";
    clean(source);
}

// ---- the rank-1 boundary ----

#[test]
fn an_effectful_function_value_may_not_escape() {
    assert!(
        codes(
            "fn make() -> fn() -> Int {\n    fn() {\n        print(\"x\")\n        1\n    }\n}\n"
        )
        .contains(&"escaping-effectful-fn")
    );
    assert!(
        codes("struct Handler {\n    run: fn() -> Int\n}\n\nfn f() -> Handler {\n    Handler(run: fn() {\n        print(\"x\")\n        1\n    })\n}\n")
            .contains(&"escaping-effectful-fn")
    );
}

#[test]
fn a_pure_function_value_escapes_freely() {
    clean("fn make() -> fn(Int) -> Int {\n    fn(n: Int) -> Int { n + 1 }\n}\n");
}

#[test]
fn a_local_closure_carries_its_effects_to_its_call_site() {
    clean("fn f() uses io {\n    let shout = fn() { print(\"x\") }\n    shout()\n}\n");
    assert!(
        codes("fn f() {\n    let shout = fn() { print(\"x\") }\n    shout()\n}\n")
            .contains(&"missing-effect")
    );
}

#[test]
fn an_effect_row_in_a_type_is_refused_with_its_arrival_named() {
    assert!(
        codes("fn f(g: fn() -> Int uses io) -> Int {\n    g()\n}\n").contains(&"effect-in-type")
    );
}

// ---- declaring effects ----

#[test]
fn a_module_may_declare_its_own_effect() {
    // The compiler has no built-in effect list; `ai` is as real as `io`.
    let source = "effect ai\n\nfn ask(prompt: String) -> String uses ai {\n    prompt\n}\n\nfn main() uses ai {\n    let _ = ask(\"hi\")\n}\n";
    // `ask` does not actually reach an `ai` primitive, so the clause is dead —
    // declaring an effect does not conjure a primitive that carries it.
    assert!(codes(source).contains(&"dead-effect"));
}

#[test]
fn an_undeclared_effect_name_is_an_error() {
    assert!(codes("fn f() uses telepathy {\n    let _ = 1\n}\n").contains(&"unknown-effect"));
}

// ---- recursion, consts, and tests ----

#[test]
fn recursion_reaches_a_fixpoint() {
    clean(
        "fn down(n: Int) uses io {\n    if n > 0 {\n        print(\"{n}\")\n        down(n - 1)\n    }\n}\n",
    );
    assert!(
        codes("fn down(n: Int) {\n    if n > 0 {\n        print(\"{n}\")\n        down(n - 1)\n    }\n}\n")
            .contains(&"missing-effect")
    );
}

#[test]
fn mutual_recursion_reaches_a_fixpoint() {
    clean(
        "fn even(n: Int) -> Bool uses io {\n    print(\"{n}\")\n    if n == 0 { true } else { odd(n - 1) }\n}\n\nfn odd(n: Int) -> Bool uses io {\n    if n == 0 { false } else { even(n - 1) }\n}\n",
    );
}

/// A top-level `let` cannot reach an effect at all: it is barred from calling
/// functions long before effects are computed, so there is no initialisation
/// order and nothing to sequence.
#[test]
fn a_top_level_let_cannot_reach_an_effect() {
    assert!(
        codes("fn shout() -> Int uses io {\n    print(\"x\")\n    1\n}\nlet N = shout()\n")
            .contains(&"const-expr")
    );
}

#[test]
fn test_blocks_need_no_clause() {
    clean("test \"prints\" {\n    print(\"x\")\n    assert 1 == 1\n}\n");
}

// ---- the corpus stays honest ----

#[test]
fn the_v01_corpus_is_effect_honest() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/v0.1");
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .expect("corpus directory")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "wzi"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty());
    for path in paths {
        let source = std::fs::read_to_string(&path).expect("readable example");
        assert_eq!(
            fixed(&source),
            source,
            "{} has a clause `wzi fix` would rewrite",
            path.display()
        );
    }
}

#[test]
fn the_v02_corpus_is_effect_honest() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/v0.2");
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .expect("corpus directory")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "wzi"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty());
    for path in paths {
        let source = std::fs::read_to_string(&path).expect("readable example");
        assert_eq!(
            fixed(&source),
            source,
            "{} has a clause `wzi fix` would rewrite",
            path.display()
        );
    }
}
