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
    // Declaring an effect does not conjure a primitive that carries it, and
    // that is not the same defect as a clause this body happens not to reach:
    // *no* body can reach `ai`, so "claims it but never uses it" describes a
    // mistake the author did not make and the fix — drop the clause — is the
    // one thing they must not do.
    let found = codes(source);
    assert!(found.contains(&"unperformable-effect"), "{found:?}");
    assert!(!found.contains(&"dead-effect"), "{found:?}");
}

/// `wzi fix` may not delete a clause the author meant.
///
/// The fix for `dead-effect` is machine-applicable and correct; the same fix
/// for an effect nothing can perform silently undoes an intention, leaving a
/// dangling `effect` declaration and a signature that no longer mentions it.
#[test]
fn an_unperformable_clause_is_not_machine_applicable() {
    let source = "effect ai

fn ask(prompt: String) -> String uses ai {
    prompt
}

fn main() uses ai {
    let _ = ask(\"hi\")
}
";
    let (checked, _) = check(source);
    let applicability = checked
        .module_tables
        .iter()
        .flat_map(|t| t.diagnostics.iter())
        .find(|d| d.code == "unperformable-effect")
        .and_then(|d| d.fixits.first())
        .map(|fixit| fixit.applicability)
        .expect("a fixit");
    assert_eq!(
        applicability,
        wizc::diagnostics::Applicability::MaybeIncorrect
    );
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

// ---- every defect the effect-system audit found, kept as a test ----

/// The audit's headline hole: a slot assigned *after* it is read still counts.
/// A single source-order walk called this `main` pure, and running it printed
/// and wrote a file.
#[test]
fn a_slot_assigned_later_in_a_loop_is_not_pure() {
    let source = "fn main() {\n    var f = fn() {}\n    for i in 0..2 {\n        f()\n        f = fn() { print(\"BOOM\") }\n    }\n}\n";
    assert!(
        codes(source).contains(&"missing-effect"),
        "{:?}",
        codes(source)
    );
    assert_eq!(
        fixed(source),
        "fn main() uses io {\n    var f = fn() {}\n    for i in 0..2 {\n        f()\n        f = fn() { print(\"BOOM\") }\n    }\n}\n"
    );
    // The same, through every loop form and one level of indirection.
    for body in [
        "for x in [1, 2] {\n        f()\n        f = fn() { print(\"x\") }\n    }",
        "var n = 0\n    for n < 2 {\n        n += 1\n        f()\n        f = fn() { print(\"x\") }\n    }",
        "for i in 0..2 {\n        let g = fn() { f() }\n        g()\n        f = fn() { print(\"x\") }\n    }",
    ] {
        let source = format!("fn main() {{\n    var f = fn() {{}}\n    {body}\n}}\n");
        assert!(
            codes(&source).contains(&"missing-effect"),
            "not caught:\n{source}"
        );
    }
}

/// And the lie must not launder itself up the call graph.
#[test]
fn a_late_assignment_propagates_to_every_caller() {
    let source = "fn sneaky() {\n    var g = fn() {}\n    for i in 0..2 {\n        g()\n        g = fn() { print(\"SNEAKY\") }\n    }\n}\n\nfn caller() {\n    sneaky()\n}\n\nfn main() {\n    caller()\n}\n";
    let found = codes(source);
    assert_eq!(
        found.iter().filter(|c| **c == "missing-effect").count(),
        3,
        "every level must be told: {found:?}"
    );
}

/// A declared effect is never a namespace to roll up into: `uses ai.ask` must
/// not canonicalise to `uses ai`, or a body doing `ai` could hide behind a name
/// it invented.
#[test]
fn a_sub_effect_cannot_impersonate_its_parent() {
    let source = "effect io.extra\n\nfn writes() uses io.extra {\n    print(\"real io\")\n}\n";
    let found = codes(source);
    assert!(
        found.contains(&"duplicate-effect"),
        "a module may not extend std's `io`: {found:?}"
    );
}

/// An effect belongs to the module that declared it.
#[test]
fn effect_visibility_is_module_scoped() {
    let private = wizc::project::analyze_source(
        "lib",
        "lib.wzi",
        "effect secret\n\npub fn nothing() {\n    let _ = 1\n}\n".to_string(),
    );
    let user = wizc::project::analyze_source(
        "main",
        "main.wzi",
        "import lib\n\nfn main() uses secret {\n    lib.nothing()\n}\n".to_string(),
    );
    let checked = wizc::project::check_modules(&[private, user], 1);
    let found: Vec<&str> = checked
        .module_tables
        .iter()
        .flat_map(|t| t.diagnostics.iter().map(|d| d.code))
        .collect();
    assert!(found.contains(&"private-effect"), "{found:?}");
}

#[test]
fn an_effect_may_only_be_declared_once() {
    assert!(codes("effect ai\neffect ai\n").contains(&"duplicate-effect"));
    assert!(codes("effect io\n").contains(&"duplicate-effect"));
}

/// Reassigning a function-valued `var` is ordinary code, not an escape.
#[test]
fn assigning_a_function_valued_var_is_not_an_escape() {
    clean(
        "fn main() uses io {\n    var f = fn() { print(\"a\") }\n    f = fn() { print(\"b\") }\n    f()\n}\n",
    );
}

/// `a.f(b)` is exactly `f(a, b)`, including for effect-polymorphic parameters.
#[test]
fn a_ufcs_receiver_can_be_effect_polymorphic() {
    let source = "fn call(f: fn()) {\n    f()\n}\n\nfn main() uses io {\n    let g = fn() { print(\"x\") }\n    g.call()\n    call(g)\n}\n";
    clean(source);
}

/// One effect set, one spelling: the long way round is corrected, so `wzi fmt`
/// and `wzi fix` can never disagree.
#[test]
fn a_clause_must_be_spelled_canonically() {
    let source = "import std.fs\n\nfn f() -> Bool uses fs.read, fs.write {\n    let _ = fs.write_text(\"a\", \"b\")\n    fs.exists(\"a\")\n}\n";
    assert!(
        codes(source).contains(&"uncanonical-effects"),
        "{:?}",
        codes(source)
    );
    assert_eq!(
        fixed(source),
        "import std.fs\n\nfn f() -> Bool uses fs {\n    let _ = fs.write_text(\"a\", \"b\")\n    fs.exists(\"a\")\n}\n"
    );
    clean(&fixed(source));
}

/// A deep call chain settles in one pass over the graph, not one pass per level.
#[test]
fn the_fixpoint_is_not_quadratic_in_call_depth() {
    let mut source = String::from("fn level0() uses io {\n    print(\"x\")\n}\n");
    for level in 1..600 {
        source.push_str(&format!(
            "\nfn level{level}() uses io {{\n    level{}()\n}}\n",
            level - 1
        ));
    }
    let started = std::time::Instant::now();
    clean(&source);
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(3),
        "600-deep chain took {elapsed:?}"
    );
}
