//! The `resource` contract: linear, non-copyable, must be consumed.
//!
//! Everything here is a compile-time property except the last block, which
//! checks that the implicit cleanup a non-local exit owes actually runs — and
//! runs the same on both backends.

use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::vm;

const LEDGER: &str = "resource Ledger {\n    name: String\n}\n\nfn close(l: Ledger) uses io {\n    match l {\n        Ledger(name: n) => print(\"closed {n}\")\n    }\n}\n\nfn open(name: String) -> Result<Ledger, String> {\n    if name.len() == 0 {\n        Err(\"empty\")\n    } else {\n        Ok(Ledger(name: name))\n    }\n}\n\nfn label(l: inout Ledger) -> String {\n    l.name\n}\n\n";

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

/// The diagnostics a program produces, as `code: message` lines.
fn diagnostics(body: &str) -> Vec<String> {
    let source = format!("{LEDGER}{body}");
    let modules = project::with_prelude(vec![project::analyze_source("main", "main.wzi", source)]);
    let syntax = modules[0].syntax_diagnostics();
    assert!(syntax.is_empty(), "{syntax:?}");
    let checked = project::check_modules(&modules, 0);
    checked.module_tables[0]
        .diagnostics
        .iter()
        .map(|d| format!("{}: {}", d.code, d.message))
        .collect()
}

fn codes(body: &str) -> Vec<String> {
    diagnostics(body)
        .into_iter()
        .map(|d| d.split(':').next().unwrap_or_default().to_string())
        .collect()
}

fn clean(body: &str) {
    let found = diagnostics(body);
    assert!(found.is_empty(), "{found:?}");
}

/// Runs a program on both backends and returns what they printed, having
/// checked they agree.
fn output(body: &str) -> String {
    let source = format!("{LEDGER}{body}");
    let modules = project::with_prelude(vec![project::analyze_source("main", "main.wzi", source)]);
    let checked = project::check_modules(&modules, 0);
    assert!(
        checked.module_tables[0].diagnostics.is_empty(),
        "{:?}",
        checked.module_tables[0].diagnostics
    );
    let units = units(&modules);
    let mut walked = Vec::new();
    let walk_panic = interp::run_main(
        &checked,
        &units,
        vec!["main.wzi".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut walked,
    )
    .err()
    .unwrap_or_default();
    let mut compiled = Vec::new();
    let vm_panic = vm::run_main(
        &checked,
        &units,
        vec!["main.wzi".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut compiled,
    )
    .err()
    .unwrap_or_default();
    let walked = String::from_utf8(walked).expect("utf-8");
    let compiled = String::from_utf8(compiled).expect("utf-8");
    assert_eq!(walked, compiled, "the backends disagreed");
    assert_eq!(walk_panic, vm_panic, "the backends disagreed on the panic");
    assert!(walk_panic.is_empty(), "{walk_panic}");
    walked
}

#[test]
fn a_resource_moves_on_use() {
    assert_eq!(
        codes(
            "fn main() uses io {\n    let l = Ledger(name: \"a\")\n    close(l)\n    close(l)\n}\n"
        ),
        vec!["use-after-move".to_string()]
    );
}

#[test]
fn a_scope_may_not_end_with_one_live() {
    assert_eq!(
        codes("fn main() uses io {\n    let l = Ledger(name: \"a\")\n}\n"),
        vec!["resource-not-consumed".to_string()]
    );
}

#[test]
fn consuming_on_one_branch_only_is_an_error() {
    assert_eq!(
        codes(
            "fn main() uses io {\n    let l = Ledger(name: \"a\")\n    if l.name.len() > 0 {\n        close(l)\n    }\n}\n"
        ),
        vec!["resource-not-consumed".to_string()]
    );
}

#[test]
fn consuming_on_every_branch_is_fine() {
    clean(
        "fn main() uses io {\n    let l = Ledger(name: \"a\")\n    if l.name.len() > 0 {\n        close(l)\n    } else {\n        close(l)\n    }\n}\n",
    );
}

#[test]
fn inout_borrows_without_consuming() {
    clean(
        "fn main() uses io {\n    var l = Ledger(name: \"a\")\n    print(label(&l))\n    close(l)\n}\n",
    );
}

#[test]
fn a_field_read_borrows_without_consuming() {
    clean(
        "fn main() uses io {\n    let l = Ledger(name: \"a\")\n    print(l.name)\n    close(l)\n}\n",
    );
}

#[test]
fn a_resource_may_not_be_moved_in_a_loop() {
    assert_eq!(
        codes(
            "fn main() uses io {\n    let l = Ledger(name: \"a\")\n    for _ in 0..3 {\n        close(l)\n    }\n}\n"
        ),
        vec!["resource-moved-in-loop".to_string()]
    );
}

#[test]
fn a_resource_may_not_be_captured() {
    assert!(
        codes("fn main() uses io {\n    let l = Ledger(name: \"a\")\n    let f = fn() { close(l) }\n}\n")
            .contains(&"resource-captured".to_string())
    );
}

#[test]
fn a_resource_may_not_sit_inside_another_type() {
    for body in [
        "fn main() uses io {\n    let xs = [Ledger(name: \"a\")]\n}\n",
        "fn main() uses io {\n    let m = [1: Ledger(name: \"a\")]\n}\n",
        "fn main() uses io {\n    let t = (1, Ledger(name: \"a\"))\n}\n",
    ] {
        assert!(
            codes(body).contains(&"resource-inside".to_string()),
            "{body}"
        );
    }
}

#[test]
fn option_and_result_may_carry_one() {
    clean(
        "fn main() uses io {\n    match open(\"a\") {\n        Ok(l) => close(l)\n        Err(e) => print(e)\n    }\n}\n",
    );
}

#[test]
fn a_wrapped_resource_left_live_at_an_exit_is_an_error() {
    assert!(
        codes("fn go() -> Result<Int, String> uses io {\n    let first = open(\"a\")\n    let second = try open(\"b\")\n    close(second)\n    Ok(0)\n}\nfn main() uses io {\n    print(\"{go()}\")\n}\n")
            .contains(&"resource-not-consumed".to_string())
    );
}

#[test]
fn a_resource_has_none_of_the_derived_traits() {
    for body in [
        "fn main() uses io {\n    let l = Ledger(name: \"a\")\n    print(\"{l}\")\n}\n",
        "fn main() uses io {\n    let l = Ledger(name: \"a\")\n    let m = Ledger(name: \"b\")\n    print(\"{l == m}\")\n}\n",
    ] {
        assert!(!diagnostics(body).is_empty(), "{body}");
    }
}

#[test]
fn every_resource_needs_a_close() {
    let modules = project::with_prelude(vec![project::analyze_source(
        "main",
        "main.wzi",
        "resource Token {\n    id: Int\n}\nfn main() {\n}\n".to_string(),
    )]);
    let checked = project::check_modules(&modules, 0);
    let codes: Vec<&str> = checked.module_tables[0]
        .diagnostics
        .iter()
        .map(|d| d.code)
        .collect();
    assert_eq!(codes, vec!["resource-without-close"]);
}

#[test]
fn a_close_must_consume_its_own_argument() {
    let modules = project::with_prelude(vec![project::analyze_source(
        "main",
        "main.wzi",
        "resource Token {\n    id: Int\n}\nfn close(t: Token) -> Int {\n    return 0\n}\nfn main() {\n}\n"
            .to_string(),
    )]);
    let checked = project::check_modules(&modules, 0);
    let codes: Vec<&str> = checked.module_tables[0]
        .diagnostics
        .iter()
        .map(|d| d.code)
        .collect();
    assert!(codes.contains(&"resource-close-escape"), "{codes:?}");
}

#[test]
fn a_return_closes_what_it_leaves_behind() {
    let out = output(
        "fn go() -> Int uses io {\n    let l = Ledger(name: \"a\")\n    return 7\n}\nfn main() uses io {\n    print(\"{go()}\")\n}\n",
    );
    assert_eq!(out, "closed a\n7\n");
}

#[test]
fn a_failing_try_closes_what_it_leaves_behind() {
    let out = output(
        "fn go(second: String) -> Result<String, String> uses io {\n    var a = try open(\"a\")\n    var b = try open(second)\n    let both = \"{label(&a)}{label(&b)}\"\n    close(b)\n    close(a)\n    Ok(both)\n}\nfn main() uses io {\n    print(\"{go(\"b\")}\")\n    print(\"{go(\"\")}\")\n}\n",
    );
    assert_eq!(
        out,
        "closed b\nclosed a\nOk(\"ab\")\nclosed a\nErr(\"empty\")\n"
    );
}

#[test]
fn a_break_closes_what_it_leaves_behind() {
    let out = output(
        "fn main() uses io {\n    for i in 0..3 {\n        let l = Ledger(name: \"{i}\")\n        if i == 1 {\n            break\n        }\n        close(l)\n    }\n    print(\"done\")\n}\n",
    );
    assert_eq!(out, "closed 0\nclosed 1\ndone\n");
}

#[test]
fn cleanup_runs_newest_first() {
    let out = output(
        "fn go() -> Int uses io {\n    let a = Ledger(name: \"a\")\n    let b = Ledger(name: \"b\")\n    let c = Ledger(name: \"c\")\n    return 0\n}\nfn main() uses io {\n    print(\"{go()}\")\n}\n",
    );
    assert_eq!(out, "closed c\nclosed b\nclosed a\n0\n");
}

#[test]
fn an_implicit_close_carries_its_effects() {
    // `go` never prints, but the `close` its `return` runs does — and a `uses`
    // clause tells the whole truth or it is not a proof.
    assert!(
        codes("fn go() -> Int {\n    let l = Ledger(name: \"a\")\n    return 7\n}\nfn main() uses io {\n    print(\"{go()}\")\n}\n")
            .contains(&"missing-effect".to_string())
    );
}

/// Every way an adversarial audit found to use a resource twice, or lose one,
/// without a compile error. None of them may come back.
#[test]
fn audited_soundness_holes_stay_closed() {
    let cases = [
        (
            "an `inout` resource cannot be moved out",
            "resource-moved-out-of-borrow",
            "fn zap(l: inout Ledger) uses io {\n    close(l)\n}\nfn main() uses io {\n    var a = Ledger(name: \"a\")\n    zap(&a)\n    close(a)\n}\n",
        ),
        (
            "an `inout` resource cannot be returned either",
            "resource-moved-out-of-borrow",
            "fn steal(l: inout Ledger) -> Ledger {\n    l\n}\nfn main() uses io {\n    var a = Ledger(name: \"a\")\n    let b = steal(&a)\n    close(b)\n    close(a)\n}\n",
        ),
        (
            "`let _ =` cannot throw a resource away",
            "resource-discarded",
            "fn main() uses io {\n    let _ = Ledger(name: \"a\")\n}\n",
        ),
        (
            "a `_` arm cannot throw away what it matched",
            "resource-discarded",
            "fn main() uses io {\n    match open(\"a\") {\n        Ok(_) => print(\"got one\")\n        Err(e) => print(e)\n    }\n}\n",
        ),
        (
            "a guard cannot move: it runs on arms that are not taken",
            "resource-moved-in-guard",
            "fn eat(l: Ledger, r: Bool) -> Bool uses io {\n    close(l)\n    r\n}\nfn main() uses io {\n    let l = Ledger(name: \"a\")\n    let n = 2\n    match n {\n        _ if eat(l, false) => print(\"guard arm\")\n        _ => close(l)\n    }\n}\n",
        ),
        (
            "a generic parameter accepts any type, so not a resource",
            "resource-as-any",
            "fn sink<T>(x: T) -> Int {\n    0\n}\nfn main() uses io {\n    let l = Ledger(name: \"a\")\n    print(\"{sink(l)}\")\n}\n",
        ),
        (
            "nor through a generic with an inout out-parameter",
            "resource-as-any",
            "fn twin<T>(x: T, a: inout Option<T>) {\n    a = Some(x)\n}\nfn main() uses io {\n    let l = Ledger(name: \"a\")\n    var p: Option<Ledger> = None\n    twin(l, &p)\n    match p {\n        Some(x) => close(x)\n        None => print(\"none\")\n    }\n}\n",
        ),
        (
            "the right side of `&&` may never run",
            "resource-not-consumed",
            "fn eat(l: Ledger, r: Bool) -> Bool uses io {\n    close(l)\n    r\n}\nfn main() uses io {\n    let a = Ledger(name: \"a\")\n    if false && eat(a, true) {\n        print(\"x\")\n    }\n}\n",
        ),
        (
            "nor the right side of `??`",
            "resource-not-consumed",
            "fn eat(l: Ledger) -> Int uses io {\n    close(l)\n    1\n}\nfn main() uses io {\n    let c = Ledger(name: \"c\")\n    let o: Option<Int> = Some(5)\n    print(\"{o ?? eat(c)}\")\n}\n",
        ),
        (
            "nor an assert message, which only a failure builds",
            "resource-not-consumed",
            "fn eat(l: Ledger) -> Int uses io {\n    close(l)\n    1\n}\nfn main() uses io {\n    let e = Ledger(name: \"e\")\n    assert 1 == 1, \"{eat(e)}\"\n}\n",
        ),
        (
            "a module-level binding cannot hold a resource",
            "resource-inside",
            "let G = Ledger(name: \"g\")\nfn main() uses io {\n    close(G)\n    close(G)\n}\n",
        ),
        (
            "a spawned task cannot take one with it",
            "resource-captured",
            "fn main() uses io {\n    scope {\n        let a = Ledger(name: \"a\")\n        let t = spawn close(a)\n    }\n}\n",
        ),
        (
            "a closure's slots mean nothing to the body around it",
            "resource-not-consumed",
            "fn run(f: fn(Int) -> Result<Int, String>) -> Result<Int, String> {\n    f(0)\n}\nfn main() uses io {\n    let pad = 0\n    let r = run(fn(n) {\n        let o = open(\"inner\")\n        let v = try open(\"\")\n        close(v)\n        match o {\n            Ok(l) => close(l)\n            Err(e) => print(e)\n        }\n        Ok(n)\n    })\n    print(\"{r} {pad}\")\n}\n",
        ),
    ];
    for (label, code, body) in cases {
        let found = codes(body);
        assert!(
            found.contains(&code.to_string()),
            "{label}: expected {code}, found {found:?}"
        );
    }
}

#[test]
fn a_jump_out_of_a_loop_closes_only_what_the_loop_held() {
    // `continue` leaves the loop, not the function: a resource declared above
    // it is still live afterwards, and closing it there would close it twice.
    let out = output(
        "fn main() uses io {\n    let outer = Ledger(name: \"outer\")\n    for i in 0..3 {\n        if i < 2 {\n            continue\n        }\n    }\n    close(outer)\n}\n",
    );
    assert_eq!(out, "closed outer\n");
}

#[test]
fn a_break_still_closes_what_the_body_made() {
    let out = output(
        "fn main() uses io {\n    let outer = Ledger(name: \"outer\")\n    for i in 0..3 {\n        let inner = Ledger(name: \"inner\")\n        if i == 0 {\n            break\n        }\n        close(inner)\n    }\n    print(\"after loop\")\n    close(outer)\n}\n",
    );
    assert_eq!(out, "closed inner\nafter loop\nclosed outer\n");
}

#[test]
fn a_close_may_hold_another_resource_of_its_own() {
    // The recursion guard is about the close's *own* argument; anything else
    // it holds is abandoned like any other value.
    clean(
        "fn wrap(name: String) -> Result<String, String> uses io {\n    let inner = try open(name)\n    close(inner)\n    Ok(\"done\")\n}\nfn main() uses io {\n    print(\"{wrap(\"a\")}\")\n}\n",
    );
}

#[test]
fn a_pub_resource_needs_a_pub_close() {
    let modules = project::with_prelude(vec![project::analyze_source(
        "main",
        "main.wzi",
        "pub resource Token {\n    id: Int\n}\nfn close(t: Token) -> Int {\n    match t {\n        Token(id: n) => n\n    }\n}\nfn main() {\n}\n"
            .to_string(),
    )]);
    let checked = project::check_modules(&modules, 0);
    let codes: Vec<&str> = checked.module_tables[0]
        .diagnostics
        .iter()
        .map(|d| d.code)
        .collect();
    assert!(codes.contains(&"resource-close-private"), "{codes:?}");
}

#[test]
fn a_resource_needs_a_close_that_takes_it() {
    let modules = project::with_prelude(vec![project::analyze_source(
        "main",
        "main.wzi",
        "resource A {\n    x: Int\n}\nresource B {\n    y: Int\n}\nfn close(a: A) -> Int {\n    match a {\n        A(x: n) => n\n    }\n}\nfn main() {\n}\n"
            .to_string(),
    )]);
    let checked = project::check_modules(&modules, 0);
    let about = checked.module_tables[0]
        .diagnostics
        .iter()
        .find(|d| d.code == "resource-without-close")
        .map(|d| d.message.clone())
        .expect("a diagnostic");
    // Two resources in one module is fine now — each needs its own `close`,
    // and this module wrote only one ([ADR-0037] §2).
    assert!(
        about.contains("no `close` in this module takes a `B`"),
        "{about}"
    );
}

#[test]
fn one_mistake_is_one_error() {
    // A conditional move used afterwards is a `use-after-move`, and only that:
    // the end of the scope must not say the same thing a second way.
    let found = codes(
        "fn main() uses io {\n    let l = Ledger(name: \"a\")\n    let n = 2\n    match n {\n        1 => close(l)\n        _ => print(\"no\")\n    }\n    close(l)\n}\n",
    );
    assert_eq!(found, vec!["use-after-move".to_string()], "{found:?}");
}
