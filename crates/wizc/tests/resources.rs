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
    let modules = vec![project::analyze_source("main", "main.wzi", source)];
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
    let modules = vec![project::analyze_source("main", "main.wzi", source)];
    let checked = project::check_modules(&modules, 0);
    assert!(
        checked.module_tables[0].diagnostics.is_empty(),
        "{:?}",
        checked.module_tables[0].diagnostics
    );
    let units = units(&modules);
    let mut walked = Vec::new();
    let walk_panic = interp::run_main(&checked, &units, vec!["main.wzi".to_string()], &mut walked)
        .err()
        .unwrap_or_default();
    let mut compiled = Vec::new();
    let vm_panic = vm::run_main(
        &checked,
        &units,
        vec!["main.wzi".to_string()],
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
            "fn main() uses io {\n    let l = Ledger(name: \"a\")\n    for i in 0..3 {\n        close(l)\n    }\n}\n"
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
    let modules = vec![project::analyze_source(
        "main",
        "main.wzi",
        "resource Token {\n    id: Int\n}\nfn main() {\n}\n".to_string(),
    )];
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
    let modules = vec![project::analyze_source(
        "main",
        "main.wzi",
        "resource Token {\n    id: Int\n}\nfn close(t: Token) -> Int {\n    return 0\n}\nfn main() {\n}\n"
            .to_string(),
    )];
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
