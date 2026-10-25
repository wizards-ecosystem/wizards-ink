//! Dial-3 effects: private clauses are exact and public clauses are authority
//! ceilings, with canonical spelling maintained by tooling.

use wizc::api::Session;
use wizc::check::Checked;
use wizc::compiler_control::{CompilerProfile, CompilerRequest};
use wizc::project;

fn check(source: &str) -> (Checked, String) {
    let modules = vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
    for module in &modules {
        let diagnostics = module.syntax_diagnostics();
        assert!(diagnostics.is_empty(), "syntax: {diagnostics:?}");
    }
    let checked = project::check_modules(&modules, 0).unwrap();
    (checked, source.to_string())
}

fn codes(source: &str) -> Vec<&'static str> {
    let (checked, _) = check(source);
    checked
        .module_tables()
        .iter()
        .flat_map(|t| t.diagnostics.iter().map(|d| d.code))
        .collect()
}

fn clean(source: &str) {
    let (checked, _) = check(source);
    let diagnostics: Vec<_> = checked
        .module_tables()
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
    let mut edits: Vec<wizc::diagnostics::TextEdit> = checked.module_tables()[0]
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

#[test]
fn the_full_capture_summary_keeps_behavior_unknown_and_provenance() {
    let source = include_str!(
        "fixtures/embedded/programs/effects/the_full_capture_summary_keeps_behavior_unknown_and_provenance-01.wzi"
    );
    let modules = vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
    let session = Session::from_modules(modules, 0).unwrap();
    let rows = session.effects().unwrap();
    let wait = rows.iter().find(|row| row.function == "wait").unwrap();
    assert!(wait.inferred.is_empty());
    assert_eq!(wait.behavior, ["state", "suspend"]);
    assert!(!wait.unknown);
    let stop = rows.iter().find(|row| row.function == "stop").unwrap();
    assert_eq!(stop.behavior, ["terminate"]);
    assert_eq!(stop.origins.len(), 1);
    assert_eq!(stop.origins[0].module, "std");
    assert_eq!(stop.origins[0].effect, "proc");
    assert_eq!(stop.origins[0].provenance, "ambient");
    let main = rows.iter().find(|row| row.function == "main").unwrap();
    assert!(
        main.origins
            .iter()
            .any(|origin| origin.effect == "io" && origin.provenance == "captured")
    );

    let marked = Session::from_modules(
        vec![
            project::analyze_source(
                "main",
                "main.wzi",
                "fn unfinished() -> Int { ??? }".to_string(),
            )
            .unwrap(),
        ],
        0,
    )
    .unwrap();
    let rows = marked.effects().unwrap();
    assert!(rows[0].unknown);
    assert!(rows[0].inferred.is_empty());
    let shown = serde_json::to_value(&rows[0]).unwrap();
    assert_eq!(shown["inferred"], serde_json::json!([]));
    assert_eq!(shown["unknown"], true);
    assert!(shown.get("effects").is_none());
}

// ---- the contract ----

#[test]
fn a_bare_signature_proves_authority_freedom() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/a_bare_signature_proves_authority_freedom-01.wzi"
    ));
}

#[test]
fn an_undeclared_effect_is_an_error_with_a_one_keystroke_fix() {
    assert!(codes(include_str!("fixtures/embedded/programs/effects/an_undeclared_effect_is_an_error_with_a_one_keystroke_fix-01.wzi")).contains(&"missing-effect"));
    assert_eq!(
        fixed(include_str!(
            "fixtures/embedded/programs/effects/an_undeclared_effect_is_an_error_with_a_one_keystroke_fix-01.wzi"
        )),
        include_str!(
            "fixtures/embedded/programs/effects/an_undeclared_effect_is_an_error_with_a_one_keystroke_fix-03.wzi"
        )
    );
}

#[test]
fn a_dead_permission_is_an_error_too() {
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/effects/a_dead_permission_is_an_error_too-01.wzi"
        ))
        .contains(&"dead-effect")
    );
    assert_eq!(
        fixed(include_str!(
            "fixtures/embedded/programs/effects/a_dead_permission_is_an_error_too-01.wzi"
        )),
        include_str!("fixtures/embedded/programs/effects/a_dead_permission_is_an_error_too-03.wzi")
    );
}

#[test]
fn a_wrong_clause_names_both_directions() {
    let source = include_str!(
        "fixtures/embedded/programs/effects/a_wrong_clause_names_both_directions-01.wzi"
    );
    assert!(codes(source).contains(&"wrong-effects"));
    assert_eq!(
        fixed(source),
        include_str!(
            "fixtures/embedded/programs/effects/a_wrong_clause_names_both_directions-02.wzi"
        )
    );
}

#[test]
fn effects_are_transitive() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/effects_are_transitive-01.wzi"
    ));
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/effects/effects_are_transitive-02.wzi"
        ))
        .contains(&"missing-effect")
    );
}

#[test]
fn a_full_namespace_rolls_up() {
    let source =
        include_str!("fixtures/embedded/programs/effects/a_full_namespace_rolls_up-01.wzi");
    assert_eq!(
        fixed(source),
        include_str!("fixtures/embedded/programs/effects/a_full_namespace_rolls_up-02.wzi")
    );
    clean(&fixed(source));
}

#[test]
fn a_partial_namespace_does_not_roll_up() {
    let source = include_str!(
        "fixtures/embedded/programs/effects/a_partial_namespace_does_not_roll_up-01.wzi"
    );
    assert_eq!(
        fixed(source),
        include_str!(
            "fixtures/embedded/programs/effects/a_partial_namespace_does_not_roll_up-02.wzi"
        )
    );
}

#[test]
fn a_public_namespace_ceiling_may_reserve_unreached_children() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/a_public_namespace_ceiling_may_reserve_unreached_children-01.wzi"
    ));
}

#[test]
fn widening_a_public_ceiling_preserves_existing_headroom() {
    let source = include_str!(
        "fixtures/embedded/programs/effects/widening_a_public_ceiling_preserves_existing_headroom-01.wzi"
    );
    assert_eq!(codes(source), ["missing-effect"]);
    assert_eq!(
        fixed(source),
        include_str!(
            "fixtures/embedded/programs/effects/widening_a_public_ceiling_preserves_existing_headroom-02.wzi"
        )
    );
}

#[test]
fn a_public_ceiling_may_reserve_an_effect_without_a_primitive() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/a_public_ceiling_may_reserve_an_effect_without_a_primitive-01.wzi"
    ));
}

#[test]
fn public_authority_transitions_separate_ceilings_from_exercise() {
    use wizc::api::FnEffects;

    const BASE: &str =
        include_str!("fixtures/embedded/programs/effects/public_authority_transition_base.wzi");
    const UNCHANGED: &str = include_str!(
        "fixtures/embedded/programs/effects/public_authority_transition_unchanged.wzi"
    );
    const INCREASE: &str =
        include_str!("fixtures/embedded/programs/effects/public_authority_transition_increase.wzi");
    const CEILING: &str =
        include_str!("fixtures/embedded/programs/effects/public_authority_transition_ceiling.wzi");

    fn answer(session: &Session) -> FnEffects {
        assert!(session.diagnostics().unwrap().is_empty());
        session
            .effects()
            .unwrap()
            .into_iter()
            .find(|row| row.function == "answer")
            .unwrap()
    }

    let modules = vec![project::analyze_source("main", "main.wzi", BASE.into()).unwrap()];
    let mut session = Session::from_modules(modules, 0).unwrap();
    let base = answer(&session);
    assert!(base.inferred.is_empty());
    assert_eq!(base.declared, Some(vec!["io".to_string()]));
    assert_eq!(base.reserved, ["io"]);

    for (source, inferred, declared, reserved) in [
        (UNCHANGED, vec![], vec!["io"], vec!["io"]),
        (INCREASE, vec!["io"], vec!["io"], vec![]),
        (BASE, vec![], vec!["io"], vec!["io"]),
        (CEILING, vec![], vec!["audit", "io"], vec!["audit", "io"]),
    ] {
        session.edit("main.wzi", source.to_string()).unwrap();
        let row = answer(&session);
        assert!(row.is_pub);
        assert!(!row.unknown);
        assert_eq!(row.inferred, inferred);
        assert_eq!(row.declared.unwrap(), declared);
        assert_eq!(row.reserved, reserved);
        let fresh = Session::from_modules(
            vec![project::analyze_source("main", "main.wzi", source.into()).unwrap()],
            0,
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(session.effects().unwrap()).unwrap(),
            serde_json::to_value(fresh.effects().unwrap()).unwrap()
        );
    }
}

// ---- higher-order functions are effect-polymorphic, silently ----

#[test]
fn a_higher_order_caller_absorbs_its_callbacks_effects() {
    // `map` says nothing about effects; the caller pays for the closure it passes.
    assert!(
        codes(include_str!("fixtures/embedded/programs/effects/a_higher_order_caller_absorbs_its_callbacks_effects-01.wzi"))
            .contains(&"missing-effect")
    );
    clean(include_str!(
        "fixtures/embedded/programs/effects/a_higher_order_caller_absorbs_its_callbacks_effects-02.wzi"
    ));
}

#[test]
fn an_authority_free_callback_costs_nothing() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/an_authority_free_callback_costs_nothing-01.wzi"
    ));
}

#[test]
fn a_user_written_higher_order_function_stays_polymorphic() {
    // `run` has a bare signature but is NOT pure: it is polymorphic, and the
    // effect lands on whoever supplies the function.
    let source = include_str!(
        "fixtures/embedded/programs/effects/a_user_written_higher_order_function_stays_polymorphic-01.wzi"
    );
    clean(source);
}

#[test]
fn a_polymorphic_functions_own_effects_still_show() {
    let source = include_str!(
        "fixtures/embedded/programs/effects/a_polymorphic_functions_own_effects_still_show-01.wzi"
    );
    clean(source);
    assert!(
        codes(include_str!("fixtures/embedded/programs/effects/a_polymorphic_functions_own_effects_still_show-02.wzi"))
            .contains(&"missing-effect")
    );
}

#[test]
fn effects_flow_through_two_levels_of_forwarding() {
    let source = include_str!(
        "fixtures/embedded/programs/effects/effects_flow_through_two_levels_of_forwarding-01.wzi"
    );
    clean(source);
}

// ---- the rank-1 boundary ----

#[test]
fn an_effectful_function_value_may_not_escape() {
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/effects/an_effectful_function_value_may_not_escape-01.wzi"
        ))
        .contains(&"escaping-effectful-fn")
    );
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/effects/an_effectful_function_value_may_not_escape-02.wzi"
        ))
        .contains(&"escaping-effectful-fn")
    );
}

#[test]
fn an_authority_free_function_value_escapes_freely() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/an_authority_free_function_value_escapes_freely-01.wzi"
    ));
}

#[test]
fn a_cleanup_polymorphic_builtin_value_is_rejected_without_panicking() {
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/effects/a_cleanup_polymorphic_builtin_value_is_rejected_without_panicking-01.wzi"
        ))
        .contains(&"effect-polymorphic-value")
    );
}

#[test]
fn a_local_closure_carries_its_effects_to_its_call_site() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/a_local_closure_carries_its_effects_to_its_call_site-01.wzi"
    ));
    assert!(
        codes(include_str!("fixtures/embedded/programs/effects/a_local_closure_carries_its_effects_to_its_call_site-02.wzi"))
            .contains(&"missing-effect")
    );
}

// ---- rows in function types ----

const HANDLERS: &str = include_str!("fixtures/embedded/programs/effects/handlers-01.wzi");

/// `main` with the named modules beside it, checked.
fn check_group(main: &str, modules: &[(&str, &str)]) -> Checked {
    let mut loaded = vec![project::analyze_source("main", "main.wzi", main.to_string()).unwrap()];
    for (name, source) in modules {
        loaded.push(
            project::analyze_source(name, &format!("{name}.wzi"), source.to_string()).unwrap(),
        );
    }
    project::check_modules(&loaded, 0).unwrap()
}

/// The diagnostics `main` draws with the named modules beside it, as code and
/// message.
fn refusals(main: &str, modules: &[(&str, &str)]) -> Vec<(&'static str, String)> {
    check_group(main, modules)
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter())
        .map(|diagnostic| (diagnostic.code, diagnostic.message.clone()))
        .collect()
}

/// Runs `main` on the tree walker, the VM, and the VM with its native tier,
/// requires one answer from all three, and returns it.
fn run_everywhere(main: &str, modules: &[(&str, &str)]) -> String {
    let main = main.to_string();
    let modules: Vec<(String, String)> = modules
        .iter()
        .map(|(name, source)| (name.to_string(), source.to_string()))
        .collect();
    std::thread::spawn(move || {
        let mut loaded = vec![project::analyze_source("main", "main.wzi", main).unwrap()];
        for (name, source) in &modules {
            loaded.push(
                project::analyze_source(name, &format!("{name}.wzi"), source.clone()).unwrap(),
            );
        }
        let loaded = project::with_prelude(loaded).unwrap();
        let checked = project::check_modules(&loaded, 0).unwrap();
        for table in checked.module_tables() {
            assert!(table.diagnostics.is_empty(), "{:?}", table.diagnostics);
        }
        let units: Vec<_> = loaded.iter().map(|module| module.unit()).collect();
        let mut walked = Vec::new();
        wizc::interp::run_main(
            &checked,
            &units,
            vec!["main".into()],
            wizc::interp::eval::TEST_SEED,
            &mut walked,
        )
        .expect("the tree walker runs it");
        let mut compiled = Vec::new();
        wizc::vm::run_main(
            &checked,
            &units,
            vec!["main".into()],
            wizc::interp::eval::TEST_SEED,
            &mut compiled,
        )
        .expect("the VM runs it");
        assert_eq!(walked, compiled, "the tree walker and the VM agree");
        let program = wizc::vm::compile(&checked, &units).expect("the program compiles");
        let native = wizc::native::NativeProgram::compile(&program).expect("it lowers natively");
        let launch = wizc::authority::Launch::unflagged(&checked);
        let mut driver = wizc::runtime::SimulationDriver::new(wizc::interp::eval::TEST_SEED);
        driver.strategy = wizc::runtime::ScheduleStrategy::Fifo;
        let outcome = wizc::vm::run_main_on(
            &checked,
            &units,
            &launch,
            &mut driver,
            wizc::execution::ExecutionProfile::default(),
            Some(wizc::vm::NativeTier {
                program: &program,
                native: &native,
            }),
        );
        assert_eq!((outcome.code, outcome.failure), (0, None));
        let walked = String::from_utf8(walked).expect("utf-8");
        assert_eq!(driver.stdout, walked, "the native tier agrees");
        walked
    })
    .join()
    .expect("no panic")
}

/// The paired programs of G-047. A handler that prints is kept in two layers
/// of generic storage across a module boundary, through an alias, after a
/// function returned it as a closure, and called where the table is served:
/// the row on the stored type admits it, and no function of the generic
/// module names any authority. Without that row the same handler is refused
/// where it enters the table; a bare result type refuses the closure that
/// prints; and the function that calls through the stored handler exercises
/// its row. The function that returns the closure exercises nothing and
/// retains the closure's authority.
#[test]
fn stored_function_types_carry_their_rows() {
    let safe = include_str!(
        "fixtures/embedded/programs/effects/stored_function_types_carry_their_rows-01.wzi"
    );
    assert_eq!(
        run_everywhere(safe, &[("handlers", HANDLERS)]),
        "visit /log\nlogged /log\n/echo\nno route for /missing\n"
    );
    let mut modules = vec![project::analyze_source("main", "main.wzi", safe.to_string()).unwrap()];
    modules
        .push(project::analyze_source("handlers", "handlers.wzi", HANDLERS.to_string()).unwrap());
    let session = Session::from_modules(modules, 0).unwrap();
    let rows = session.effects().unwrap();
    for function in ["empty", "add", "find"] {
        let row = rows.iter().find(|row| row.function == function).unwrap();
        assert!(row.inferred.is_empty(), "{function}");
        assert_eq!(row.declared, None, "{function}");
    }
    let logger = rows.iter().find(|row| row.function == "logger").unwrap();
    assert!(logger.inferred.is_empty());
    assert!(
        logger
            .origins
            .iter()
            .any(|origin| origin.effect == "io" && origin.provenance == "retained"),
        "{:?}",
        logger
            .origins
            .iter()
            .map(|origin| &origin.provenance)
            .collect::<Vec<_>>()
    );

    let unrowed = refusals(
        include_str!(
            "fixtures/embedded/programs/effects/stored_function_types_carry_their_rows-02.wzi"
        ),
        &[("handlers", HANDLERS)],
    );
    assert_eq!(
        unrowed[0],
        (
            "escaping-effectful-fn",
            "this function value uses io, but the function type it flows into is \
             authority-free: write `uses io` into that type"
                .to_string()
        )
    );
    let bare_result = refusals(
        include_str!(
            "fixtures/embedded/programs/effects/stored_function_types_carry_their_rows-03.wzi"
        ),
        &[("handlers", HANDLERS)],
    );
    assert_eq!(
        bare_result
            .iter()
            .map(|(code, _)| *code)
            .collect::<Vec<_>>(),
        ["escaping-effectful-fn"]
    );
    let unclaimed = refusals(
        include_str!(
            "fixtures/embedded/programs/effects/stored_function_types_carry_their_rows-04.wzi"
        ),
        &[("handlers", HANDLERS)],
    );
    assert_eq!(
        unclaimed.iter().map(|(code, _)| *code).collect::<Vec<_>>(),
        ["missing-effect"]
    );
    assert!(
        unclaimed[0].1.starts_with("`serve` uses io"),
        "{unclaimed:?}"
    );
}

/// A smaller row flows where a larger is expected: the empty row into any,
/// a member into its namespace, covariantly in a result and contravariantly
/// in a parameter; a larger row does not, and a row is written in its one
/// spelling.
#[test]
fn rows_are_ordered_by_inclusion() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/rows_are_ordered_by_inclusion-01.wzi"
    ));
    let larger = refusals(
        include_str!("fixtures/embedded/programs/effects/rows_are_ordered_by_inclusion-02.wzi"),
        &[],
    );
    assert_eq!(
        larger,
        [(
            "escaping-effectful-fn",
            "this function value uses fs.write, but the function type it flows into allows \
             only fs.read: widen that type's row to include fs.write"
                .to_string()
        )]
    );
    let variance = refusals(
        include_str!("fixtures/embedded/programs/effects/rows_are_ordered_by_inclusion-03.wzi"),
        &[],
    );
    assert_eq!(
        variance.iter().map(|(code, _)| *code).collect::<Vec<_>>(),
        ["row-exceeded", "row-exceeded"]
    );
    assert!(
        variance[0]
            .1
            .starts_with("a function this value returns may exercise io")
    );
    assert!(
        variance[1]
            .1
            .starts_with("the expected type passes this value functions that may exercise io")
    );
    assert_eq!(
        refusals(
            include_str!("fixtures/embedded/programs/effects/rows_are_ordered_by_inclusion-04.wzi"),
            &[],
        ),
        [(
            "uncanonical-effects",
            "a row has one spelling, sorted and rolled up: write `uses fs`".to_string()
        )]
    );
}

/// A parameter with a written row is bounded by it and may be kept; a bare
/// parameter forwards what it is passed and may not.
#[test]
fn a_kept_parameter_writes_its_row() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/a_kept_parameter_writes_its_row-01.wzi"
    ));
    let bare = refusals(
        include_str!("fixtures/embedded/programs/effects/a_kept_parameter_writes_its_row-02.wzi"),
        &[],
    );
    assert_eq!(bare.len(), 1, "{bare:?}");
    assert_eq!(bare[0].0, "escaping-effectful-fn");
    assert!(
        bare[0].1.contains("forwards a parameter's effects"),
        "{bare:?}"
    );
}

/// A row written nowhere, on a binding or a list, takes every function that
/// reaches it, and a call through it exercises them all; where the list then
/// flows into a written row, each function is held to that row.
#[test]
fn a_row_left_to_inference_holds_what_reaches_it() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/a_row_left_to_inference_holds_what_reaches_it-01.wzi"
    ));
    let found = refusals(
        include_str!(
            "fixtures/embedded/programs/effects/a_row_left_to_inference_holds_what_reaches_it-02.wzi"
        ),
        &[],
    );
    assert_eq!(
        found.iter().map(|(code, _)| *code).collect::<Vec<_>>(),
        ["escaping-effectful-fn"]
    );
}

/// Alternative callables from `if` and `match` arms join their rows: a
/// written row holds the join when it holds every arm, a binding without one
/// takes the join and a call through it exercises that, and a bare stored
/// type refuses the arm that would give it authority.
#[test]
fn alternative_callables_join_their_rows() {
    let safe = include_str!(
        "fixtures/embedded/programs/effects/alternative_callables_join_their_rows-01.wzi"
    );
    assert_eq!(
        run_everywhere(safe, &[]),
        "a\nshout b\nb\nunread missing.txt\nshout c\nc\nd\nshout e\ne\n"
    );
    let modules = vec![project::analyze_source("main", "main.wzi", safe.to_string()).unwrap()];
    let session = Session::from_modules(modules, 0).unwrap();
    let rows = session.effects().unwrap();
    let inferred = |function: &str| {
        rows.iter()
            .find(|row| row.function == function)
            .unwrap()
            .inferred
            .clone()
    };
    assert!(inferred("pick").is_empty());
    assert!(inferred("hook").is_empty());
    assert_eq!(inferred("either"), ["io"]);

    let found = refusals(
        include_str!(
            "fixtures/embedded/programs/effects/alternative_callables_join_their_rows-02.wzi"
        ),
        &[],
    );
    assert_eq!(
        found,
        [
            (
                "escaping-effectful-fn",
                "this function value uses io, but the function type it flows into is \
                 authority-free: write `uses io` into that type"
                    .to_string()
            ),
            (
                "escaping-effectful-fn",
                "this function value uses io, but the function type it flows into allows \
                 only fs.read: widen that type's row to include io"
                    .to_string()
            ),
            (
                "missing-effect",
                "`either` uses io but its signature does not say so".to_string()
            ),
        ]
    );
}

/// A function value whose summary is unknown fits no row, and the refusal
/// names where the unknown comes from.
#[test]
fn an_unknown_function_value_fits_no_row() {
    let found = refusals(
        include_str!(
            "fixtures/embedded/programs/effects/an_unknown_function_value_fits_no_row-01.wzi"
        ),
        &[],
    );
    let unknown: Vec<_> = found
        .iter()
        .filter(|(code, _)| *code == "unknown-authority")
        .map(|(_, message)| message.as_str())
        .collect();
    assert_eq!(
        unknown,
        [
            "this function value's authority is not known, because it comes from a `???` hole, \
             so it cannot flow where a function that uses at most io is required",
            "this function value's authority is not known, because it comes from a closure \
             whose body reaches a `???` hole or a call nothing resolves, so it cannot flow where \
             a function that uses at most io is required",
        ]
    );
}

/// A function value, rowed or not, is never data: no channel carries it and
/// it has no text form.
#[test]
fn a_function_value_is_never_serialized() {
    let found = codes(include_str!(
        "fixtures/embedded/programs/effects/a_function_value_is_never_serialized-01.wzi"
    ));
    assert_eq!(found, ["missing-bound", "not-displayable", "missing-bound"]);
}

/// A public function is kept under its declared ceiling, not its current
/// body's authority: a later version may grow into the ceiling.
#[test]
fn a_public_function_is_kept_under_its_ceiling() {
    let found = refusals(
        include_str!(
            "fixtures/embedded/programs/effects/a_public_function_is_kept_under_its_ceiling-01.wzi"
        ),
        &[],
    );
    assert_eq!(
        found.iter().map(|(code, _)| *code).collect::<Vec<_>>(),
        ["escaping-effectful-fn"]
    );
}

// ---- declaring effects ----

#[test]
fn a_module_may_declare_its_own_effect() {
    // The compiler has no built-in effect list; `ai` is as real as `io`.
    let source = include_str!(
        "fixtures/embedded/programs/effects/a_module_may_declare_its_own_effect-01.wzi"
    );
    // Declaring an effect does not conjure a primitive that carries it, and
    // that is not the same defect as a clause this body happens not to reach:
    // *no* body can reach `ai`, so "claims it but never uses it" describes a
    // mistake the author did not make and the fix (drop the clause) is the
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
    let source = include_str!(
        "fixtures/embedded/programs/effects/an_unperformable_clause_is_not_machine_applicable-01.wzi"
    );
    let (checked, _) = check(source);
    let applicability = checked
        .module_tables()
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
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/effects/an_undeclared_effect_name_is_an_error-01.wzi"
        ))
        .contains(&"unknown-effect")
    );
}

// ---- recursion, consts, and tests ----

#[test]
fn recursion_reaches_a_fixpoint() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/recursion_reaches_a_fixpoint-01.wzi"
    ));
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/effects/recursion_reaches_a_fixpoint-02.wzi"
        ))
        .contains(&"missing-effect")
    );
}

#[test]
fn mutual_recursion_reaches_a_fixpoint() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/mutual_recursion_reaches_a_fixpoint-01.wzi"
    ));
}

/// A top-level `let` cannot reach an effect at all: it is barred from calling
/// functions long before effects are computed, so there is no initialisation
/// order and nothing to sequence.
#[test]
fn a_top_level_let_cannot_reach_an_effect() {
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/effects/a_top_level_let_cannot_reach_an_effect-01.wzi"
        ))
        .contains(&"const-expr")
    );
}

#[test]
fn test_blocks_need_no_clause() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/test_blocks_need_no_clause-01.wzi"
    ));
}

// ---- the corpus stays honest ----

#[test]
fn the_v01_corpus_is_effect_honest() {
    corpus_is_effect_honest("v0.1");
}

#[test]
fn the_v02_corpus_is_effect_honest() {
    corpus_is_effect_honest("v0.2");
}

#[test]
fn the_v03_corpus_is_effect_honest() {
    corpus_is_effect_honest("v0.3");
}

fn corpus_is_effect_honest(version: &str) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(version);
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
fn a_slot_assigned_later_in_a_loop_is_not_authority_free() {
    let source = include_str!(
        "fixtures/embedded/programs/effects/a_slot_assigned_later_in_a_loop_is_not_authority_free-01.wzi"
    );
    assert!(
        codes(source).contains(&"missing-effect"),
        "{:?}",
        codes(source)
    );
    assert_eq!(
        fixed(source),
        include_str!(
            "fixtures/embedded/programs/effects/a_slot_assigned_later_in_a_loop_is_not_authority_free-02.wzi"
        )
    );
    // The same, through every loop form and one level of indirection.
    for body in [
        "for x in [1, 2] {\n        f()\n        f = fn() { print(\"x\") }\n    }",
        include_str!(
            "fixtures/embedded/templates/effects/a_slot_assigned_later_in_a_loop_is_not_authority_free-03.wzi"
        ),
        "for i in 0..2 {\n        let g = fn() { f() }\n        g()\n        f = fn() { print(\"x\") }\n    }",
    ] {
        let source = format!(
            include_str!(
                "fixtures/embedded/templates/effects/a_slot_assigned_later_in_a_loop_is_not_authority_free-04.wzi"
            ),
            body = body
        );
        assert!(
            codes(&source).contains(&"missing-effect"),
            "not caught:\n{source}"
        );
    }
}

/// And the lie must not launder itself up the call graph.
#[test]
fn a_late_assignment_propagates_to_every_caller() {
    let source = include_str!(
        "fixtures/embedded/programs/effects/a_late_assignment_propagates_to_every_caller-01.wzi"
    );
    let found = codes(source);
    assert_eq!(
        found.iter().filter(|c| **c == "missing-effect").count(),
        3,
        "every level must be told: {found:?}"
    );
}

/// Equal text does not let a module's nominal effect stand in for std
/// authority.
#[test]
fn a_sub_effect_cannot_impersonate_its_parent() {
    let source = include_str!(
        "fixtures/embedded/programs/effects/a_sub_effect_cannot_impersonate_its_parent-01.wzi"
    );
    let found = codes(source);
    assert!(
        found.contains(&"wrong-effects"),
        "local `io.extra` must stay distinct from std `io`: {found:?}"
    );
    assert!(!found.contains(&"duplicate-effect"), "{found:?}");
}

/// An effect belongs to the module that declared it.
#[test]
fn effect_visibility_is_module_scoped() {
    let private = wizc::project::analyze_source(
        "lib",
        "lib.wzi",
        include_str!(
            "fixtures/embedded/programs/effects/effect_visibility_is_module_scoped-01.wzi"
        )
        .to_string(),
    )
    .unwrap();
    let user = wizc::project::analyze_source(
        "main",
        "main.wzi",
        include_str!(
            "fixtures/embedded/programs/effects/effect_visibility_is_module_scoped-02.wzi"
        )
        .to_string(),
    )
    .unwrap();
    let checked = wizc::project::check_modules(&[private, user], 1).unwrap();
    let found: Vec<&str> = checked
        .module_tables()
        .iter()
        .flat_map(|t| t.diagnostics.iter().map(|d| d.code))
        .collect();
    assert!(found.contains(&"private-effect"), "{found:?}");
}

#[test]
fn imported_effect_namespaces_expose_exactly_their_public_members() {
    let library = wizc::project::analyze_source(
        "lib",
        "lib.wzi",
        include_str!(
            "fixtures/embedded/programs/effects/imported_effect_namespaces_expose_exactly_their_public_members-01.wzi"
        )
        .to_string(),
    ).unwrap();
    let user = wizc::project::analyze_source(
        "main",
        "main.wzi",
        include_str!(
            "fixtures/embedded/programs/effects/imported_effect_namespaces_expose_exactly_their_public_members-02.wzi"
        )
        .to_string(),
    ).unwrap();
    let checked = wizc::project::check_modules(&[library, user], 1).unwrap();
    let found: Vec<&str> = checked
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter().map(|diagnostic| diagnostic.code))
        .collect();
    assert!(found.contains(&"private-effect"), "{found:?}");

    let library = wizc::project::analyze_source(
        "lib",
        "lib.wzi",
        include_str!(
            "fixtures/embedded/programs/effects/imported_effect_namespaces_expose_exactly_their_public_members-03.wzi"
        )
        .to_string(),
    ).unwrap();
    let user = wizc::project::analyze_source(
        "main",
        "main.wzi",
        include_str!(
            "fixtures/embedded/programs/effects/imported_effect_namespaces_expose_exactly_their_public_members-02.wzi"
        )
        .to_string(),
    ).unwrap();
    let checked = wizc::project::check_modules(&[library, user], 1).unwrap();
    let found: Vec<&str> = checked
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter().map(|diagnostic| diagnostic.code))
        .collect();
    assert!(!found.contains(&"private-effect"), "{found:?}");
    assert!(!found.contains(&"unknown-effect"), "{found:?}");
}

#[test]
fn an_effect_may_only_be_declared_once() {
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/effects/an_effect_may_only_be_declared_once-01.wzi"
        ))
        .contains(&"duplicate-effect")
    );
    let local_std_spelling = codes(include_str!(
        "fixtures/embedded/programs/effects/an_effect_may_only_be_declared_once-02.wzi"
    ));
    assert!(!local_std_spelling.contains(&"duplicate-effect"));
}

#[test]
fn unrelated_modules_may_own_equal_effect_paths() {
    let first = wizc::project::analyze_source(
        "first",
        "first.wzi",
        include_str!(
            "fixtures/embedded/programs/effects/unrelated_modules_may_own_equal_effect_paths-01.wzi"
        )
        .to_string(),
    )
    .unwrap();
    let second = wizc::project::analyze_source(
        "second",
        "second.wzi",
        include_str!(
            "fixtures/embedded/programs/effects/unrelated_modules_may_own_equal_effect_paths-02.wzi"
        )
        .to_string(),
    )
    .unwrap();
    let checked = wizc::project::check_modules(&[first, second], 0).unwrap();
    let found: Vec<&str> = checked
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter().map(|diagnostic| diagnostic.code))
        .collect();
    assert!(!found.contains(&"duplicate-effect"), "{found:?}");
    let first_module = wizc::check::types::ModuleId(wizc::check::world::STD_MODULES as u32);
    let second_module = wizc::check::types::ModuleId(first_module.0 + 1);
    let first = checked
        .world()
        .effects
        .lookup_in(first_module, "cache.read")
        .unwrap();
    let second = checked
        .world()
        .effects
        .lookup_in(second_module, "cache.read")
        .unwrap();
    assert_ne!(first, second);
}

#[test]
fn standard_effects_resolve_through_import_aliases() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/standard_effects_resolve_through_import_aliases-01.wzi"
    ));
}

/// Reassigning a function-valued `var` is ordinary code, not an escape.
#[test]
fn assigning_a_function_valued_var_is_not_an_escape() {
    clean(include_str!(
        "fixtures/embedded/programs/effects/assigning_a_function_valued_var_is_not_an_escape-01.wzi"
    ));
}

/// `a.f(b)` is exactly `f(a, b)`, including for effect-polymorphic parameters.
#[test]
fn a_ufcs_receiver_can_be_effect_polymorphic() {
    let source = include_str!(
        "fixtures/embedded/programs/effects/a_ufcs_receiver_can_be_effect_polymorphic-01.wzi"
    );
    clean(source);
}

/// One effect set, one spelling: the long way round is corrected, so `wzi fmt`
/// and `wzi fix` can never disagree.
#[test]
fn a_clause_must_be_spelled_canonically() {
    let source = include_str!(
        "fixtures/embedded/programs/effects/a_clause_must_be_spelled_canonically-01.wzi"
    );
    assert!(
        codes(source).contains(&"uncanonical-effects"),
        "{:?}",
        codes(source)
    );
    assert_eq!(
        fixed(source),
        include_str!(
            "fixtures/embedded/programs/effects/a_clause_must_be_spelled_canonically-02.wzi"
        )
    );
    clean(&fixed(source));
}

/// A deep call chain settles in one pass over the graph, not one pass per level.
#[test]
fn the_fixpoint_is_not_quadratic_in_call_depth() {
    fn chain(levels: usize) -> String {
        let mut source = String::from(include_str!(
            "fixtures/embedded/templates/effects/the_fixpoint_is_not_quadratic_in_call_depth-01.wzi"
        ));
        for level in 1..levels {
            source.push_str(&format!(
                include_str!("fixtures/embedded/templates/effects/the_fixpoint_is_not_quadratic_in_call_depth-02.wzi"),
                level - 1,
                level = level
            ));
        }
        source
    }
    fn work(source: &str) -> u64 {
        let request = CompilerRequest::new(CompilerProfile::default());
        let session = Session::from_buffer_with_request(&request, "main.wzi", source).unwrap();
        assert!(session.diagnostics().unwrap().is_empty());
        request.usage().work
    }
    let base = work(&chain(1));
    let shallow = work(&chain(300));
    let deep = work(&chain(600));
    // Each stretch adds 300 levels: linear work adds the same amount twice, and
    // quadratic work adds three times as much the second time.
    assert!(
        deep - shallow < (shallow - base) * 2,
        "work at 1, 300 and 600 levels: {base}, {shallow}, {deep}"
    );
}

// ---- authority across the resolution paths that moved ----

fn check_project(modules: &[(&str, &str)]) -> Checked {
    let loaded: Vec<_> = modules
        .iter()
        .map(|(name, source)| {
            project::analyze_source(name, &format!("{name}.wzi"), (*source).to_string()).unwrap()
        })
        .collect();
    project::check_modules(&loaded, 0).unwrap()
}

fn project_codes(modules: &[(&str, &str)]) -> Vec<&'static str> {
    check_project(modules)
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter().map(|d| d.code))
        .collect()
}

/// ADR-0092 and ADR-0093 both move where a name resolves. A capture summary that
/// did not follow them would let authority arrive with no clause naming it.
#[test]
fn authority_follows_a_home_module_dot_call_and_an_imported_variant() {
    let modules = [
        (
            "sensor",
            include_str!(
                "fixtures/embedded/projects/effects/authority_follows_moved_resolution/sensor.wzi"
            ),
        ),
        (
            "main",
            include_str!(
                "fixtures/embedded/projects/effects/authority_follows_moved_resolution/main.wzi"
            ),
        ),
    ];
    assert_eq!(project_codes(&modules), Vec::<&str>::new());
}

/// The fixture writes no clause: authority arrives through a home-module
/// dot-call and an imported bare variant, and neither may launder it.
#[test]
fn authority_cannot_hide_behind_a_home_module_dot_call() {
    let modules = [
        (
            "sensor",
            include_str!(
                "fixtures/embedded/projects/effects/authority_cannot_hide_behind_moved_resolution/sensor.wzi"
            ),
        ),
        (
            "main",
            include_str!(
                "fixtures/embedded/projects/effects/authority_cannot_hide_behind_moved_resolution/main.wzi"
            ),
        ),
    ];
    // Reported everywhere it reaches, not only where it originates.
    assert_eq!(
        project_codes(&modules),
        vec!["missing-effect", "missing-effect"]
    );
}

/// [ADR-0120]: one name, two callees in one module, so inference follows the
/// fall-through rather than the name.
#[test]
fn authority_follows_a_shadowed_fall_through() {
    let modules = [
        (
            "store",
            include_str!(
                "fixtures/embedded/projects/effects/authority_follows_a_shadowed_fall_through/store.wzi"
            ),
        ),
        (
            "main",
            include_str!(
                "fixtures/embedded/projects/effects/authority_follows_a_shadowed_fall_through/main.wzi"
            ),
        ),
    ];
    assert_eq!(project_codes(&modules), Vec::<&str>::new());

    let loaded: Vec<_> = modules
        .iter()
        .map(|(name, source)| {
            project::analyze_source(name, &format!("{name}.wzi"), (*source).to_string()).unwrap()
        })
        .collect();
    let session = Session::from_modules(loaded, 1).unwrap();
    let effects_of = |module: &str, function: &str| {
        session
            .effects()
            .unwrap()
            .into_iter()
            .find(|row| row.module == module && row.function == function)
            .map(|row| row.inferred)
            .unwrap_or_else(|| panic!("{module}.{function} missing"))
    };
    // `s.save(2)` takes the local function, which does nothing.
    assert_eq!(effects_of("main", "quiet"), Vec::<String>::new());
    // `s.save()` falls past it to the home module's, which does.
    assert_eq!(effects_of("main", "loud"), vec!["io".to_string()]);
    assert_eq!(effects_of("store", "save"), vec!["io".to_string()]);
}

/// Whether the `--deny-all` launch refuses `checked` before its entry runs.
fn refused_under_deny_all(checked: &Checked) -> bool {
    let deny = wizc::authority::Allowance::parse(checked.world(), &[], true).unwrap();
    wizc::authority::Launch::authorize(checked, &deny).is_err()
}

fn inferred_of(main: &str, modules: &[(&str, &str)], function: &str) -> Vec<String> {
    let mut loaded = vec![project::analyze_source("main", "main.wzi", main.to_string()).unwrap()];
    for (name, source) in modules {
        loaded.push(
            project::analyze_source(name, &format!("{name}.wzi"), source.to_string()).unwrap(),
        );
    }
    Session::from_modules(loaded, 0)
        .unwrap()
        .effects()
        .unwrap()
        .into_iter()
        .find(|row| row.module == "main" && row.function == function)
        .unwrap_or_else(|| panic!("{function} missing"))
        .inferred
}

/// A call through a constant exercises its row however the constant is reached.
#[test]
fn a_constant_callable_exercises_its_row() {
    let source = include_str!(
        "fixtures/embedded/programs/effects/a_constant_callable_exercises_its_row-01.wzi"
    );
    assert_eq!(
        run_everywhere(source, &[]),
        "print\nlocal\nmap\nagain\ntyped\nlist\noption\nfield\nentry\ndefault\n"
    );
    for function in [
        "through_print",
        "through_local",
        "through_map",
        "through_again",
        "through_typed",
        "through_list",
        "through_option",
        "through_field",
        "through_entry",
        "through_default",
        "main",
    ] {
        assert_eq!(inferred_of(source, &[], function), ["io"], "{function}");
    }
    let checked = check_group(source, &[]);
    assert!(refused_under_deny_all(&checked));
    let io = checked.world().effects.lookup("io").unwrap();
    assert!(checked.effects().tests[0].ground.contains(io));

    let primitives = include_str!(
        "fixtures/embedded/programs/effects/a_constant_callable_exercises_its_row-02.wzi"
    );
    assert_eq!(
        refusals(primitives, &[]),
        [(
            "missing-effect",
            "`main` uses fs.write, io, proc but its signature does not say so".to_string()
        )]
    );
    assert_eq!(
        inferred_of(primitives, &[], "main"),
        ["fs.write", "io", "proc"]
    );
    assert!(refused_under_deny_all(&check_group(primitives, &[])));

    assert_eq!(
        refusals(
            include_str!(
                "fixtures/embedded/programs/effects/a_constant_callable_exercises_its_row-03.wzi"
            ),
            &[],
        ),
        [(
            "escaping-effectful-fn",
            "this function value uses io, but the function type it flows into is \
             authority-free: write `uses io` into that type"
                .to_string()
        )]
    );

    let nested = refusals(
        include_str!(
            "fixtures/embedded/programs/effects/a_constant_callable_exercises_its_row-04.wzi"
        ),
        &[],
    );
    assert!(
        nested
            .iter()
            .any(|(code, _)| *code == "effect-polymorphic-value"),
        "{nested:?}"
    );
}

/// A constant called by a cleanup, a `try` conversion or a task exercises its row there.
#[test]
fn a_constant_callable_runs_in_cleanup_conversion_and_tasks() {
    let source = include_str!(
        "fixtures/embedded/programs/effects/a_constant_callable_runs_in_cleanup_conversion_and_tasks-01.wzi"
    );
    assert_eq!(
        run_everywhere(source, &[]),
        "closed 1 while a try left early\n"
    );
    assert_eq!(inferred_of(source, &[], "close"), ["io"]);
    assert_eq!(inferred_of(source, &[], "high"), ["io"]);
    assert!(refused_under_deny_all(&check_group(source, &[])));

    // Tasks need the VM, so this one runs there alone.
    let task = include_str!(
        "fixtures/embedded/programs/effects/a_constant_callable_runs_in_cleanup_conversion_and_tasks-03.wzi"
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", task.into()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    for table in checked.module_tables() {
        assert!(table.diagnostics.is_empty(), "{:?}", table.diagnostics);
    }
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut printed = Vec::new();
    wizc::vm::run_main(
        &checked,
        &units,
        vec!["main".into()],
        wizc::interp::eval::TEST_SEED,
        &mut printed,
    )
    .expect("the VM runs it");
    assert_eq!(
        String::from_utf8(printed).unwrap(),
        "printed by a spawned task\n"
    );
    assert_eq!(inferred_of(task, &[], "task"), ["io"]);
    assert!(refused_under_deny_all(&checked));

    let unclaimed = refusals(
        include_str!(
            "fixtures/embedded/programs/effects/a_constant_callable_runs_in_cleanup_conversion_and_tasks-02.wzi"
        ),
        &[],
    );
    let mut codes: Vec<_> = unclaimed
        .iter()
        .map(|(code, message)| (*code, message.split(' ').next().unwrap()))
        .collect();
    codes.sort();
    assert_eq!(
        codes,
        [
            ("ceiling-exceeded", "`convert`"),
            ("missing-effect", "`close`"),
            ("missing-effect", "`convert`"),
            ("missing-effect", "`high`"),
            ("missing-effect", "`main`"),
            ("missing-effect", "`task`"),
        ]
    );
}

/// Constant initializers and defaults hold the function values they build to rows.
#[test]
fn a_constant_or_default_holds_its_values_to_their_rows() {
    let found = refusals(
        include_str!(
            "fixtures/embedded/programs/effects/a_constant_or_default_holds_its_values_to_their_rows-01.wzi"
        ),
        &[],
    );
    assert_eq!(
        found.iter().map(|(code, _)| *code).collect::<Vec<_>>(),
        ["escaping-effectful-fn"; 4],
        "{found:?}"
    );
    let held = include_str!("fixtures/embedded/programs/effects/held-01.wzi");
    let found = refusals(
        include_str!(
            "fixtures/embedded/programs/effects/a_constant_or_default_holds_its_values_to_their_rows-02.wzi"
        ),
        &[("held", held)],
    );
    assert_eq!(
        found.iter().map(|(code, _)| *code).collect::<Vec<_>>(),
        ["escaping-effectful-fn"],
        "{found:?}"
    );

    let kept = include_str!(
        "fixtures/embedded/programs/effects/a_constant_or_default_holds_its_values_to_their_rows-03.wzi"
    );
    assert_eq!(
        run_everywhere(kept, &[]),
        "through a constant\nthrough a default argument\n"
    );
    assert_eq!(inferred_of(kept, &[], "fire"), ["io"]);
    assert_eq!(inferred_of(kept, &[], "main"), ["io"]);
    assert!(refused_under_deny_all(&check_group(kept, &[])));
}

#[test]
fn a_default_from_another_module_is_charged_to_its_caller() {
    let unclaimed = include_str!(
        "fixtures/embedded/programs/effects/a_default_from_another_module_is_charged_to_its_caller-01.wzi"
    );
    let claimed = include_str!(
        "fixtures/embedded/programs/effects/a_default_from_another_module_is_charged_to_its_caller-04.wzi"
    );
    for (lib, printed) in [
        (
            include_str!(
                "fixtures/embedded/programs/effects/a_default_from_another_module_is_charged_to_its_caller-02.wzi"
            ),
            "printed through a constant default
",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/effects/a_default_from_another_module_is_charged_to_its_caller-03.wzi"
            ),
            "printed through a builtin default
",
        ),
    ] {
        let modules = [("lib", lib)];
        assert_eq!(
            refusals(unclaimed, &modules),
            [(
                "missing-effect",
                "`main` uses io but its signature does not say so".to_string()
            )]
        );
        assert_eq!(inferred_of(unclaimed, &modules, "main"), ["io"]);
        assert!(refused_under_deny_all(&check_group(unclaimed, &modules)));
        assert_eq!(run_everywhere(claimed, &modules), printed);
    }
}

const CALL_IN_CONSTANT: (&str, &str) = (
    "const-expr",
    "compile-time expressions can construct values but not call functions",
);

#[test]
fn an_initializer_cannot_exercise_authority() {
    let main = include_str!(
        "fixtures/embedded/programs/effects/an_initializer_cannot_exercise_authority-01.wzi"
    );
    let lib = include_str!(
        "fixtures/embedded/programs/effects/an_initializer_cannot_exercise_authority-02.wzi"
    );
    assert_eq!(
        refusals(main, &[("lib", lib)]),
        [CALL_IN_CONSTANT; 2].map(|(code, message)| (code, message.to_string()))
    );

    let direct = include_str!(
        "fixtures/embedded/programs/effects/an_initializer_cannot_exercise_authority-03.wzi"
    );
    assert_eq!(
        refusals(direct, &[]),
        [CALL_IN_CONSTANT].map(|(code, message)| (code, message.to_string()))
    );

    let held = include_str!(
        "fixtures/embedded/programs/effects/an_initializer_cannot_exercise_authority-04.wzi"
    );
    assert!(refusals(held, &[]).is_empty());
    assert_eq!(run_everywhere(held, &[]), "x\n");
}

#[test]
fn an_initializer_cannot_call_a_held_function() {
    let pure = include_str!(
        "fixtures/embedded/programs/effects/an_initializer_cannot_call_a_held_function-01.wzi"
    );
    assert_eq!(
        refusals(pure, &[]),
        [CALL_IN_CONSTANT; 2].map(|(code, message)| (code, message.to_string()))
    );

    let qualified = include_str!(
        "fixtures/embedded/programs/effects/an_initializer_cannot_call_a_held_function-02.wzi"
    );
    let lib = include_str!(
        "fixtures/embedded/programs/effects/an_initializer_cannot_call_a_held_function-03.wzi"
    );
    assert_eq!(
        refusals(qualified, &[("lib", lib)]),
        [CALL_IN_CONSTANT; 3].map(|(code, message)| (code, message.to_string()))
    );

    let constructed = include_str!(
        "fixtures/embedded/programs/effects/an_initializer_cannot_call_a_held_function-04.wzi"
    );
    let types = include_str!(
        "fixtures/embedded/programs/effects/an_initializer_cannot_call_a_held_function-05.wzi"
    );
    assert_eq!(
        run_everywhere(constructed, &[("lib", types)]),
        "1 2\ncircle 3\n"
    );
}

/// An `inout` function parameter has a fixed row (ADR-0169).
#[test]
fn an_inout_function_slot_keeps_its_row() {
    for (fixture, expected) in [
        (
            include_str!(
                "fixtures/embedded/programs/effects/an_inout_function_slot_keeps_its_row-01.wzi"
            ),
            vec!["escaping-effectful-fn"],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/effects/an_inout_function_slot_keeps_its_row-02.wzi"
            ),
            vec!["escaping-effectful-fn"],
        ),
    ] {
        let found: Vec<_> = refusals(fixture, &[])
            .into_iter()
            .map(|(code, _)| code)
            .filter(|code| *code != "missing-effect")
            .collect();
        assert_eq!(found, expected);
    }

    let kept = include_str!(
        "fixtures/embedded/programs/effects/an_inout_function_slot_keeps_its_row-03.wzi"
    );
    assert_eq!(
        run_everywhere(kept, &[]),
        "by reference\nby receiver\nset and called\n"
    );
    let modules = vec![project::analyze_source("main", "main.wzi", kept.to_string()).unwrap()];
    let rows = Session::from_modules(modules, 0)
        .unwrap()
        .effects()
        .unwrap();
    let row = |function: &str| rows.iter().find(|row| row.function == function).unwrap();
    assert!(row("set").inferred.is_empty());
    assert!(row("set").forwards.is_empty());
    assert_eq!(row("set_and_call").inferred, ["io"]);
    assert!(row("set_and_call").forwards.is_empty());
    assert_eq!(row("by_ref").inferred, ["io"]);
    assert_eq!(row("by_receiver").inferred, ["io"]);
    assert!(refused_under_deny_all(&check_group(kept, &[])));
}
