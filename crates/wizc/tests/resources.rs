//! The `resource` contract: linear, non-copyable, must be consumed.
//!
//! Everything here is a compile-time property except the last block, which
//! checks that the implicit cleanup a non-local exit owes actually runs — and
//! runs the same on both backends.

use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::vm;

const LEDGER: &str = include_str!("fixtures/embedded/programs/resources/module-01.wzi");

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

#[test]
fn parameter_patterns_transfer_resource_ownership_to_their_bindings() {
    clean(include_str!(
        "fixtures/embedded/templates/parameter_patterns/resources-01.wzi"
    ));
    assert!(
        codes(include_str!(
            "fixtures/embedded/templates/parameter_patterns/resource_wildcard-01.wzi"
        ))
        .contains(&"resource-discarded".to_string())
    );
    let closure_codes = codes(include_str!(
        "fixtures/embedded/templates/parameter_patterns/closure_resource-01.wzi"
    ));
    assert_eq!(closure_codes, vec!["resource-inside"]);
    let signature_codes = codes(include_str!(
        "fixtures/embedded/templates/parameter_patterns/illegal_signature_resources-01.wzi"
    ));
    assert_eq!(
        signature_codes
            .iter()
            .filter(|code| code.as_str() == "resource-inside")
            .count(),
        4
    );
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
        codes(include_str!(
            "fixtures/embedded/programs/resources/a_resource_moves_on_use-01.wzi"
        )),
        vec!["use-after-move".to_string()]
    );
}

#[test]
fn a_scope_may_not_end_with_one_live() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/a_scope_may_not_end_with_one_live-01.wzi"
        )),
        vec!["resource-not-consumed".to_string()]
    );
}

#[test]
fn consuming_on_one_branch_only_is_an_error() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/consuming_on_one_branch_only_is_an_error-01.wzi"
        )),
        vec!["resource-not-consumed".to_string()]
    );
}

#[test]
fn consuming_on_every_branch_is_fine() {
    clean(include_str!(
        "fixtures/embedded/programs/resources/consuming_on_every_branch_is_fine-01.wzi"
    ));
}

#[test]
fn inout_borrows_without_consuming() {
    clean(include_str!(
        "fixtures/embedded/programs/resources/inout_borrows_without_consuming-01.wzi"
    ));
}

#[test]
fn a_field_read_borrows_without_consuming() {
    clean(include_str!(
        "fixtures/embedded/programs/resources/a_field_read_borrows_without_consuming-01.wzi"
    ));
}

#[test]
fn a_callable_field_borrows_its_resource() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/a_callable_field_borrows_its_resource-01.wzi"
        )),
        "4\nclosed\n"
    );
}

#[test]
fn a_resource_may_not_be_moved_in_a_loop() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/a_resource_may_not_be_moved_in_a_loop-01.wzi"
        )),
        vec!["resource-moved-in-loop".to_string()]
    );
}

#[test]
fn a_resource_may_not_be_captured() {
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/a_resource_may_not_be_captured-01.wzi"
        ))
        .contains(&"resource-captured".to_string())
    );
}

#[test]
fn a_resource_may_not_sit_inside_another_type() {
    for body in [
        include_str!(
            "fixtures/embedded/programs/resources/a_resource_may_not_sit_inside_another_type-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_resource_may_not_sit_inside_another_type-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_resource_may_not_sit_inside_another_type-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_transformed_recursive_argument_cannot_hide_a_resource-01.wzi"
        ),
    ] {
        assert!(
            codes(body).contains(&"resource-inside".to_string()),
            "{body}"
        );
    }
}

#[test]
fn closure_arguments_cannot_hide_illegal_resource_shapes() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/closure_arguments_cannot_hide_illegal_resource_shapes-01.wzi"
        )),
        vec!["resource-inside", "resource-inside"]
    );
}

#[test]
fn option_and_result_may_carry_one() {
    clean(include_str!(
        "fixtures/embedded/programs/resources/option_and_result_may_carry_one-01.wzi"
    ));
}

#[test]
fn a_wrapped_resource_left_live_at_an_exit_is_an_error() {
    assert!(
        codes(include_str!("fixtures/embedded/programs/resources/a_wrapped_resource_left_live_at_an_exit_is_an_error-01.wzi"))
            .contains(&"resource-not-consumed".to_string())
    );
}

#[test]
fn a_resource_has_none_of_the_derived_traits() {
    for body in [
        include_str!(
            "fixtures/embedded/programs/resources/a_resource_has_none_of_the_derived_traits-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_resource_has_none_of_the_derived_traits-02.wzi"
        ),
    ] {
        assert!(!diagnostics(body).is_empty(), "{body}");
    }
}

#[test]
fn every_resource_needs_a_close() {
    let modules = project::with_prelude(vec![project::analyze_source(
        "main",
        "main.wzi",
        include_str!("fixtures/embedded/programs/resources/every_resource_needs_a_close-01.wzi")
            .to_string(),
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
        include_str!(
            "fixtures/embedded/programs/resources/a_close_must_consume_its_own_argument-01.wzi"
        )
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
    let out = output(include_str!(
        "fixtures/embedded/programs/resources/a_return_closes_what_it_leaves_behind-01.wzi"
    ));
    assert_eq!(out, "closed a\n7\n");
}

#[test]
fn a_failing_try_closes_what_it_leaves_behind() {
    let out = output(include_str!(
        "fixtures/embedded/programs/resources/a_failing_try_closes_what_it_leaves_behind-01.wzi"
    ));
    assert_eq!(
        out,
        "closed b\nclosed a\nOk(\"ab\")\nclosed a\nErr(\"empty\")\n"
    );
}

#[test]
fn a_break_closes_what_it_leaves_behind() {
    let out = output(include_str!(
        "fixtures/embedded/programs/resources/a_break_closes_what_it_leaves_behind-01.wzi"
    ));
    assert_eq!(out, "closed 0\nclosed 1\ndone\n");
}

#[test]
fn cleanup_runs_newest_first() {
    let out = output(include_str!(
        "fixtures/embedded/programs/resources/cleanup_runs_newest_first-01.wzi"
    ));
    assert_eq!(out, "closed c\nclosed b\nclosed a\n0\n");
}

#[test]
fn an_implicit_close_carries_its_effects() {
    // `go` never prints, but the `close` its `return` runs does — and a `uses`
    // clause tells the whole truth or it is not a proof.
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/an_implicit_close_carries_its_effects-01.wzi"
        ))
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
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-01.wzi"
            ),
        ),
        (
            "an `inout` resource cannot be returned either",
            "resource-moved-out-of-borrow",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-02.wzi"
            ),
        ),
        (
            "`let _ =` cannot throw a resource away",
            "resource-discarded",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-03.wzi"
            ),
        ),
        (
            "a `_` arm cannot throw away what it matched",
            "resource-discarded",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-04.wzi"
            ),
        ),
        (
            "a guard cannot move: it runs on arms that are not taken",
            "resource-moved-in-guard",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-05.wzi"
            ),
        ),
        (
            "a generic parameter accepts any type, so not a resource",
            "resource-as-any",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-06.wzi"
            ),
        ),
        (
            "nor through a generic with an inout out-parameter",
            "resource-as-any",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-07.wzi"
            ),
        ),
        (
            "the right side of `&&` may never run",
            "resource-not-consumed",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-08.wzi"
            ),
        ),
        (
            "nor the right side of `??`",
            "resource-not-consumed",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-09.wzi"
            ),
        ),
        (
            "nor an assert message, which only a failure builds",
            "resource-not-consumed",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-10.wzi"
            ),
        ),
        (
            "a module-level binding cannot hold a resource",
            "resource-inside",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-11.wzi"
            ),
        ),
        (
            "a spawned task cannot take one with it",
            "resource-captured",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-12.wzi"
            ),
        ),
        (
            "a closure's slots mean nothing to the body around it",
            "resource-not-consumed",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-13.wzi"
            ),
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
    let out = output(include_str!(
        "fixtures/embedded/programs/resources/a_jump_out_of_a_loop_closes_only_what_the_loop_held-01.wzi"
    ));
    assert_eq!(out, "closed outer\n");
}

#[test]
fn a_break_still_closes_what_the_body_made() {
    let out = output(include_str!(
        "fixtures/embedded/programs/resources/a_break_still_closes_what_the_body_made-01.wzi"
    ));
    assert_eq!(out, "closed inner\nafter loop\nclosed outer\n");
}

#[test]
fn a_close_may_hold_another_resource_of_its_own() {
    // The recursion guard is about the close's *own* argument; anything else
    // it holds is abandoned like any other value.
    clean(include_str!(
        "fixtures/embedded/programs/resources/a_close_may_hold_another_resource_of_its_own-01.wzi"
    ));
}

#[test]
fn a_pub_resource_needs_a_pub_close() {
    let modules = project::with_prelude(vec![project::analyze_source(
        "main",
        "main.wzi",
        include_str!(
            "fixtures/embedded/programs/resources/a_pub_resource_needs_a_pub_close-01.wzi"
        )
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
        include_str!(
            "fixtures/embedded/programs/resources/a_resource_needs_a_close_that_takes_it-01.wzi"
        )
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
    let found = codes(include_str!(
        "fixtures/embedded/programs/resources/one_mistake_is_one_error-01.wzi"
    ));
    assert_eq!(found, vec!["use-after-move".to_string()], "{found:?}");
}
