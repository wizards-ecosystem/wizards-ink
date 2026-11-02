//! Structural linearity and deterministic cleanup on both backends.

#[path = "support/backends.rs"]
mod backends;

use wizc::interp;
use wizc::project;
use wizc::vm;

use backends::{modules, units};

const LEDGER: &str = include_str!("fixtures/embedded/programs/resources/module-01.wzi");

const DICTIONARY_AFTER_RESOURCE: &str = "a 2\nb 3\na 1003\nb 12\na 4\nb 6\nclosed o\na 1\n\
     b Err(Wrapped(\"w\"))\nclosed p\na 1\nb 3\nclosed q\na 1\nb    8\na 1\nb 5 7\na held\nb 3\n\
     closed held\na 3\nb 3\na 1\nb <Pair(a: 1, b: 2)> 3 [9]\n";

/// The tree walker, the VM and the native tier each print `expected` and end with a panic starting `panic`, or none.
fn everywhere(body: &str, expected: &str, panic: Option<&str>) {
    for (backend, launched) in backends::launch_everywhere(&format!("{LEDGER}{body}")) {
        assert_eq!(launched.stdout, expected, "{backend}");
        match panic {
            Some(panic) => assert!(
                launched
                    .failure
                    .as_deref()
                    .is_some_and(|failure| failure.starts_with(panic)),
                "{backend}: {:?}",
                launched.failure
            ),
            None => assert_eq!(launched.failure, None, "{backend}"),
        }
    }
}

/// The diagnostics a program produces, as `code: message` lines.
fn diagnostics(body: &str) -> Vec<String> {
    let source = format!("{LEDGER}{body}");
    let modules = modules(source);
    let syntax = modules[0].syntax_diagnostics();
    assert!(syntax.is_empty(), "{syntax:?}");
    let checked = project::check_modules(&modules, 0).unwrap();
    checked.module_tables()[0]
        .diagnostics
        .iter()
        .map(|diagnostic| format!("{}: {}", diagnostic.code, diagnostic.message))
        .collect()
}

/// Each diagnostic's code and the trimmed source line it starts on.
fn sites(body: &str) -> Vec<(&'static str, String)> {
    let source = format!("{LEDGER}{body}");
    let modules = modules(source.clone());
    let checked = project::check_modules(&modules, 0).unwrap();
    checked.module_tables()[0]
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let start = diagnostic.span.start as usize;
            let line = source[..start].rfind('\n').map_or(0, |at| at + 1);
            let end = source[start..]
                .find('\n')
                .map_or(source.len(), |at| start + at);
            (diagnostic.code, source[line..end].trim().to_string())
        })
        .collect()
}

fn codes(body: &str) -> Vec<String> {
    diagnostics(body)
        .into_iter()
        .map(|diagnostic| diagnostic.split(':').next().unwrap_or_default().to_string())
        .collect()
}

fn clean(body: &str) {
    let found = diagnostics(body);
    assert!(found.is_empty(), "{found:?}");
}

/// What both backends printed, having checked they agree.
fn both_outputs(body: &str) -> (String, String) {
    both_outputs_with_profile(body, None)
}

fn both_outputs_with_profile(
    body: &str,
    profile: Option<wizc::execution::ExecutionProfile>,
) -> (String, String) {
    let source = format!("{LEDGER}{body}");
    let modules = modules(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked.module_tables()[0].diagnostics.is_empty(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units = units(&modules);
    let execute = |use_vm: bool, output: &mut Vec<u8>| {
        let Some(profile) = profile else {
            return if use_vm {
                vm::run_main(
                    &checked,
                    &units,
                    vec!["main.wzi".to_string()],
                    interp::eval::TEST_SEED,
                    output,
                )
            } else {
                interp::run_main(
                    &checked,
                    &units,
                    vec!["main.wzi".to_string()],
                    interp::eval::TEST_SEED,
                    output,
                )
            }
            .err()
            .unwrap_or_default();
        };
        let mut stderr = Vec::new();
        let launch = wizc::authority::Launch::unflagged(&checked);
        let outcome = {
            let mut driver = wizc::runtime::ProductionDriver::new(
                vec!["main.wzi".to_string()],
                interp::eval::TEST_SEED,
                output,
                &mut stderr,
            );
            if use_vm {
                vm::run_main_with_profile(&checked, &units, &launch, &mut driver, profile)
            } else {
                interp::run_main_with_profile(&checked, &units, &launch, &mut driver, profile)
            }
        };
        assert!(stderr.is_empty());
        assert!(outcome.entry_error.is_none() && outcome.configuration_error.is_none());
        let failure = outcome
            .failure_detail
            .expect("the recorded depth case refuses a call");
        let wizc::execution::FailureCause::ResourceLimit(limit) = failure.cause else {
            panic!("unexpected failure: {failure:?}");
        };
        assert_eq!(
            (limit.limit, limit.attempted),
            (
                profile.max_call_depth(),
                u64::from(profile.max_call_depth()) + 1,
            ),
        );
        outcome.failure.expect("rendered resource limit")
    };
    let mut walked = Vec::new();
    let walk_panic = execute(false, &mut walked);
    let mut compiled = Vec::new();
    let vm_panic = execute(true, &mut compiled);
    let walked = String::from_utf8(walked).expect("utf-8");
    let compiled = String::from_utf8(compiled).expect("utf-8");
    assert_eq!(walked, compiled, "the backends disagreed");
    assert_eq!(walk_panic, vm_panic, "the backends disagreed on the panic");
    (walked, walk_panic)
}

fn output(body: &str) -> String {
    let (output, panic) = both_outputs(body);
    assert!(panic.is_empty(), "{panic}");
    output
}

fn vm_output(body: &str) -> (String, String) {
    let source = format!("{LEDGER}{body}");
    let modules = modules(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked.module_tables()[0].diagnostics.is_empty(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let mut output = Vec::new();
    let panic = vm::run_main(
        &checked,
        &units(&modules),
        vec!["main.wzi".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut output,
    )
    .err()
    .unwrap_or_default();
    (String::from_utf8(output).expect("utf-8"), panic)
}

fn ends_everywhere(
    body: &str,
    profile: wizc::execution::ExecutionProfile,
    expected: &str,
    ending: (u8, Option<&str>),
) {
    let found = diagnostics(body);
    assert!(found.is_empty(), "{found:?}");
    runs_everywhere(body, profile, expected, ending);
}

fn runs_everywhere(
    body: &str,
    profile: wizc::execution::ExecutionProfile,
    expected: &str,
    (status, failure): (u8, Option<&str>),
) {
    for (backend, launched) in backends::launch_everywhere_with(&format!("{LEDGER}{body}"), profile)
    {
        assert_eq!(
            launched.stdout, expected,
            "{backend}: {:?}",
            launched.failure
        );
        assert_eq!(launched.code, status, "{backend}");
        match (failure, launched.failure) {
            (None, None) => {}
            (Some(wanted), Some(found)) => assert!(found.starts_with(wanted), "{backend}: {found}"),
            (wanted, found) => panic!("{backend}: wanted {wanted:?}, found {found:?}"),
        }
    }
}

/// How many calls enter a Copy body once a program is checked and compiled.
fn copy_calls(body: &str) -> usize {
    let source = format!("{LEDGER}{body}");
    let modules = modules(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    let program = vm::compile(&checked, &units(&modules)).unwrap();
    program
        .bodies()
        .iter()
        .map(|body| body.copy_calls.len())
        .sum()
}

fn counted(source: &str, use_vm: bool) -> (String, wizc::memory::RuntimeCounters) {
    let modules = modules(source.to_string());
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units = units(&modules);
    let mut output = Vec::new();
    wizc::memory::reset_runtime_counters();
    let result = if use_vm {
        vm::run_main(
            &checked,
            &units,
            vec!["main.wzi".to_string()],
            interp::eval::TEST_SEED,
            &mut output,
        )
    } else {
        interp::run_main(
            &checked,
            &units,
            vec!["main.wzi".to_string()],
            interp::eval::TEST_SEED,
            &mut output,
        )
    };
    let counters = wizc::memory::runtime_counters();
    wizc::memory::stop_runtime_counters();
    result.expect("the cost probe runs");
    (String::from_utf8(output).expect("utf-8"), counters)
}

/// Every run printed `expected` and ended with status `code` and a report starting `failure`.
fn ended_as(
    runs: Vec<(&'static str, backends::Launched)>,
    expected: &str,
    code: u8,
    failure: &str,
) {
    for (backend, launched) in runs {
        assert_eq!(
            launched.stdout, expected,
            "{backend}: {:?}",
            launched.failure
        );
        assert_eq!(launched.code, code, "{backend} status");
        let rendered = launched.failure.unwrap_or_default();
        assert!(rendered.starts_with(failure), "{backend}: {rendered}");
    }
}

fn vm_and_native(
    runs: Vec<(&'static str, backends::Launched)>,
) -> Vec<(&'static str, backends::Launched)> {
    runs.into_iter()
        .filter(|(backend, _)| *backend != "tree")
        .collect()
}

fn depth(max_call_depth: u32) -> wizc::execution::ExecutionProfile {
    wizc::execution::ExecutionOptions { max_call_depth }
        .validate()
        .expect("a supported call depth")
}

/// Spec 12: a guard runs before its arm takes the scrutinee, so any exit closes the whole scrutinee once.
#[test]
fn a_guard_exit_closes_the_untaken_scrutinee_once() {
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_guard_exit_closes_the_untaken_scrutinee_once-01.wzi"
        ),
        "closed returned\n7\nclosed tried\nErr(\"bad\")\nclosed b\nclosed a\nclosed keep\n8\n\
         closed wild\n9\nclosed loop1\nclosed loop2\nclosed turn1\nclosed turn2\nclosed turn3\nend\n",
        None,
    );
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_guard_exit_closes_the_untaken_scrutinee_once-02.wzi"
        ),
        "closed b\nclosed a\nclosed keep\n",
        Some("panic: guard failed on a\n"),
    );
}

#[test]
fn generic_builtin_masks_preserve_unconstrained_and_fixed_resource_leaves() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/generic_builtin_masks_preserve_unconstrained_and_fixed_resource_leaves-01.wzi"
    ));
    assert!(panic.is_empty(), "{panic}");
    assert_eq!(
        output,
        "closed b\nclosed a\nsize 2\nclosed d\nclosed c\nmixed 2\n"
    );
}

/// When the pattern binds: in a match arm, guarded or not, a `let`, a parameter, a loop binder and a closure parameter.
#[test]
fn a_rest_pattern_abandons_the_resources_it_omits() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/a_rest_pattern_abandons_the_resources_it_omits-01.wzi"
        )),
        "closed match\nann matched\nclosed variant\nbob guarded\nclosed let\ncy bound\n\
         closed param\nin owner_of\ndee\nclosed second\nclosed first\neve bound twice\n\
         closed loop\nfay iterated\nclosed closure\ngus\n"
    );
}

/// Spec 12: at every binding site, before the arm or body runs; a later panic closes only what is still live.
#[test]
fn a_wildcard_abandons_what_it_discards_when_it_binds() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/a_wildcard_abandons_what_it_discards_when_it_binds-01.wzi"
        )),
        "closed match\nann matched\nclosed variant\nbob guarded\nclosed whole\nwhole arm\n\
         closed let\ncy bound\nclosed param\nin owner_of\ndee\nclosed loop\nfay iterated\n\
         closed closure\ngus\n"
    );
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/a_wildcard_abandons_what_it_discards_when_it_binds-02.wzi"
    ));
    assert_eq!(output, "closed early\nann in arm\nheld\nclosed held\n");
    assert!(panic.starts_with("panic: stop"), "{panic}");
}

/// Each trigger pair (a consumption in a hole, then a dictionary call) and non-trigger pair runs in its own function.
#[test]
fn a_dictionary_reuses_a_resource_argument_register() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/a_dictionary_reuses_a_resource_argument_register-01.wzi"
    ));
    assert!(panic.is_empty(), "{panic}");
    assert_eq!(output, DICTIONARY_AFTER_RESOURCE);
}

/// Range bounds read from a value, and a branch diverging into a register a resource temporary used.
#[test]
fn a_reused_register_declares_its_own_class() {
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_reused_register_declares_its_own_class-01.wzi"
        ),
        "closed a\n0\n1\n2\nclosed b\n1\n2\n",
        None,
    );
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_reused_register_declares_its_own_class-02.wzi"
        ),
        "closed a\nclosed b\nclosed c\n1\n",
        None,
    );
}

/// In a call, a nested field and a dot-call ([ADR-0164]).
#[test]
fn a_read_loan_leaves_its_sibling_free() {
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_read_loan_leaves_its_sibling_free-01.wzi"
        ),
        "peek a1\nclosed b1\npeek a3\nclosed c3\npeek a4\nclosed b4\nclosed a4\nclosed b3\n\
         closed a3\nclosed b2+a2\nclosed a2\nclosed a1\n",
        None,
    );
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_read_loan_leaves_its_sibling_free-02.wzi"
        ),
        "holding b\nclosed b\nclosed a\n",
        Some("panic: stop at a\n"),
    );
}

/// Spec 02: a call takes its `inout` places after every argument, so a later move of the root is a use after the move.
#[test]
fn an_inout_field_whose_root_a_later_argument_moves_is_refused() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/an_inout_field_whose_root_a_later_argument_moves_is_refused-01.wzi"
        )),
        ["use-after-move"]
    );
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/an_inout_field_whose_root_a_later_argument_moves_is_refused-02.wzi"
        )),
        ["use-after-move", "use-after-move", "resource-not-consumed"]
    );
}

/// Spec 12: at the root, through a field and as a tuple target; a part still live is `resource-overwritten`.
#[test]
fn a_value_whose_linear_parts_moved_can_be_replaced() {
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_value_whose_linear_parts_moved_can_be_replaced-01.wzi"
        ),
        "closed b1\nbox b2 2\nclosed i1\ninner i2 2\nclosed t1\ntuple t2 3 4\nclosed t2\n\
         closed k\nclosed i2\nclosed b2\n",
        None,
    );
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_value_whose_linear_parts_moved_can_be_replaced-02.wzi"
        ),
        "closed i1\nclosed k\n",
        Some("panic: no ledger for stop\n"),
    );
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/a_value_whose_linear_parts_moved_can_be_replaced-03.wzi"
        )),
        ["resource-overwritten", "resource-overwritten"]
    );
}

/// Spec 12: an indexed element is passed in place like `&ls[0]`, while a by-value receiver would copy it out.
#[test]
fn an_inout_receiver_on_an_element_is_its_place() {
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/an_inout_receiver_on_an_element_is_its_place-01.wzi"
        ),
        "closed b\nclosed a!\nclosed y!\nclosed x!\n",
        None,
    );
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/an_inout_receiver_on_an_element_is_its_place-02.wzi"
        ),
        "closed b+\nclosed a\n",
        Some("panic: in mark\n"),
    );
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/an_inout_receiver_on_an_element_is_its_place-03.wzi"
        )),
        ["linear-element-copy"]
    );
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
        .contains(&"missing-effect".to_string())
    );
    clean(include_str!(
        "fixtures/embedded/templates/parameter_patterns/closure_resource-01.wzi"
    ));
    let signature_codes = codes(include_str!(
        "fixtures/embedded/templates/parameter_patterns/illegal_signature_resources-01.wzi"
    ));
    assert_eq!(
        signature_codes
            .iter()
            .filter(|code| code.as_str() == "missing-effect")
            .count(),
        1
    );
}

#[test]
fn desc_is_structural_like_every_other_enum() {
    clean(include_str!(
        "fixtures/embedded/programs/resources/desc_is_structural_like_every_other_enum-01.wzi"
    ));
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
fn a_diverging_arm_leaves_the_bound_resource_linear() {
    let normal = wizc::execution::ExecutionProfile::default();
    ends_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_diverging_arm_leaves_the_bound_resource_linear-01.wzi"
        ),
        normal,
        "consume b\nclosed b\nconsume a\nclosed a\n",
        (0, None),
    );
    ends_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_diverging_arm_leaves_the_bound_resource_linear-02.wzi"
        ),
        normal,
        "consume a\nclosed a\ntaken\nnot ready\n",
        (0, None),
    );
    ends_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_diverging_arm_leaves_the_bound_resource_linear-03.wzi"
        ),
        normal,
        "consume a\nclosed a\n",
        (1, Some("panic: not ready\n")),
    );
}

/// The arms that reach the join decide what stays live; a leaving arm closes what it left once.
#[test]
fn a_never_typed_arm_never_reaches_the_join() {
    let normal = wizc::execution::ExecutionProfile::default();
    let both = "closed kept 0\nclosed older 0\nclosed kept 1\nclosed older 1\n";
    ends_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_never_typed_arm_never_reaches_the_join-01.wzi"
        ),
        normal,
        both,
        (1, Some("panic: inner 1\n")),
    );
    ends_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_never_typed_arm_never_reaches_the_join-02.wzi"
        ),
        normal,
        both,
        (1, Some("panic: inner 1\n")),
    );
    ends_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_never_typed_arm_never_reaches_the_join-03.wzi"
        ),
        normal,
        both,
        (3, None),
    );
    ends_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_never_typed_arm_never_reaches_the_join-04.wzi"
        ),
        normal,
        "closed kept 0\nclosed older 0\nnoting 1\nclosed kept 1\nclosed older 1\n",
        (1, Some("panic: inner 1\n")),
    );
    ends_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_never_typed_arm_never_reaches_the_join-05.wzi"
        ),
        normal,
        "closed held 0\nafter 0\nclosed held 1\n",
        (1, Some("panic: spun 1\n")),
    );
    let shallow = wizc::execution::ExecutionOptions { max_call_depth: 4 }
        .validate()
        .expect("a supported call-depth budget");
    ends_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_never_typed_arm_never_reaches_the_join-06.wzi"
        ),
        shallow,
        "closed kept 0\nclosed kept 3\nclosed kept 2\nclosed kept 1\n",
        (
            1,
            Some("resource limit reached: guest-call-depth (limit 4, attempted 5)\n"),
        ),
    );
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/a_never_typed_arm_never_reaches_the_join-07.wzi"
        )),
        ["resource-not-consumed"]
    );
}

#[test]
fn a_never_typed_value_arm_runs_on_every_backend() {
    let normal = wizc::execution::ExecutionProfile::default();
    ends_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_never_typed_value_arm_runs_on_every_backend-01.wzi"
        ),
        normal,
        "0\n",
        (1, Some("panic: outer 1\n")),
    );
    let closed = "closed mine 0\n0\nclosed mine 1\n";
    ends_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_never_typed_value_arm_runs_on_every_backend-02.wzi"
        ),
        normal,
        closed,
        (1, Some("panic: outer 1\n")),
    );
    ends_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_never_typed_value_arm_runs_on_every_backend-03.wzi"
        ),
        normal,
        closed,
        (1, Some("panic: outer 1\n")),
    );
    ends_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_never_typed_value_arm_runs_on_every_backend-04.wzi"
        ),
        normal,
        "closed kept 0\nclosed older 0\nclosed kept 1\nclosed older 1\n",
        (1, Some("panic: inner 1\n")),
    );
}

#[test]
fn a_continue_path_carries_its_moves_to_the_back_edge() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/resources/a_continue_path_carries_its_moves_to_the_back_edge-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_continue_path_carries_its_moves_to_the_back_edge-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_continue_path_carries_its_moves_to_the_back_edge-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_continue_path_carries_its_moves_to_the_back_edge-04.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_continue_path_carries_its_moves_to_the_back_edge-05.wzi"
        ),
    ] {
        assert!(
            codes(source).contains(&"resource-moved-in-loop".to_string()),
            "{source}"
        );
    }
    ends_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_continue_path_carries_its_moves_to_the_back_edge-06.wzi"
        ),
        wizc::execution::ExecutionProfile::default(),
        "pass 0\nclosed t 0\nclosed t 1\npass 2\nclosed t 2\nclosed r\n",
        (0, None),
    );
}

#[test]
fn loop_back_edges_restore_the_entry_ownership() {
    for (source, code) in [
        (
            include_str!(
                "fixtures/embedded/programs/resources/loop_back_edges_restore_the_entry_ownership-01.wzi"
            ),
            "resource-moved-in-loop",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/loop_back_edges_restore_the_entry_ownership-02.wzi"
            ),
            "resource-moved-in-loop",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/loop_back_edges_restore_the_entry_ownership-03.wzi"
            ),
            "resource-overwritten",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/loop_back_edges_restore_the_entry_ownership-04.wzi"
            ),
            "resource-overwritten",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/loop_back_edges_restore_the_entry_ownership-05.wzi"
            ),
            "resource-overwritten",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/loop_back_edges_restore_the_entry_ownership-06.wzi"
            ),
            "resource-overwritten",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/loop_back_edges_restore_the_entry_ownership-07.wzi"
            ),
            "resource-overwritten",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/loop_back_edges_restore_the_entry_ownership-08.wzi"
            ),
            "resource-overwritten",
        ),
    ] {
        assert_eq!(codes(source), [code], "{source}");
    }
    for source in [
        include_str!(
            "fixtures/embedded/programs/resources/loop_back_edges_restore_the_entry_ownership-09.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/loop_back_edges_restore_the_entry_ownership-10.wzi"
        ),
    ] {
        assert_eq!(
            sites(source),
            [(
                "resource-overwritten",
                "r = Ledger(name: \"r{i}\")".to_string()
            )],
            "{source}"
        );
    }
    assert_eq!(
        sites(include_str!(
            "fixtures/embedded/programs/resources/loop_back_edges_restore_the_entry_ownership-11.wzi"
        )),
        [
            (
                "resource-overwritten",
                "a = Ledger(name: \"a{j}\")".to_string()
            ),
            (
                "resource-overwritten",
                "b = Ledger(name: \"b{i}\")".to_string()
            ),
        ]
    );
}

#[test]
fn divergence_reaches_no_join() {
    let normal = wizc::execution::ExecutionProfile::default();
    for (source, expected) in [
        (
            include_str!("fixtures/embedded/programs/resources/divergence_reaches_no_join-01.wzi"),
            "closed r\nend\n",
        ),
        (
            include_str!("fixtures/embedded/programs/resources/divergence_reaches_no_join-02.wzi"),
            "turn 1 a=b b=a\nturn 2 a=a b=b\nclosed b\nend\nclosed a\n",
        ),
        (
            include_str!("fixtures/embedded/programs/resources/divergence_reaches_no_join-03.wzi"),
            "closed r\n5\n",
        ),
        (
            include_str!("fixtures/embedded/programs/resources/divergence_reaches_no_join-04.wzi"),
            "closed r\nend\n",
        ),
        (
            include_str!("fixtures/embedded/programs/resources/divergence_reaches_no_join-05.wzi"),
            "closed r\nend\n",
        ),
        (
            include_str!("fixtures/embedded/programs/resources/divergence_reaches_no_join-07.wzi"),
            "closed r\n5\nclosed r\n0\n",
        ),
        (
            include_str!("fixtures/embedded/programs/resources/divergence_reaches_no_join-08.wzi"),
            "closed r\n5\nclosed r\n0\n",
        ),
    ] {
        ends_everywhere(source, normal, expected, (0, None));
    }
    ends_everywhere(
        include_str!("fixtures/embedded/programs/resources/divergence_reaches_no_join-06.wzi"),
        normal,
        "closed k 0\nclosed a 0\nclosed a 1\nclosed k 1\n",
        (1, Some("panic: p 1\n")),
    );
}

#[test]
fn an_operand_that_never_yields_ends_its_expression() {
    let normal = wizc::execution::ExecutionProfile::default();
    for (source, expected, ending) in [
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-01.wzi"
            ),
            "main runs\n",
            (0, None),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-02.wzi"
            ),
            "start\n",
            (1, Some("panic: p\n")),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-03.wzi"
            ),
            "7\n",
            (0, None),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-04.wzi"
            ),
            "1\n",
            (0, None),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-05.wzi"
            ),
            "",
            (1, Some("panic: reached a hole")),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-06.wzi"
            ),
            "fine\n",
            (0, None),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-07.wzi"
            ),
            "start\n",
            (1, Some("panic: reached a hole")),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-08.wzi"
            ),
            "fine\n",
            (0, None),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-09.wzi"
            ),
            "1 true 1.5 7\n2.0 3.0 4 0\nunit\n9\n",
            (0, None),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-10.wzi"
            ),
            "closed p\nclosed q\n",
            (1, Some("panic: no\n")),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-11.wzi"
            ),
            "start\nclosed r\n",
            (1, Some("panic: callee\n")),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-12.wzi"
            ),
            "start\nclosed r\n",
            (1, Some("panic: made\n")),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-13.wzi"
            ),
            "start\n",
            (0, None),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-14.wzi"
            ),
            "start\n",
            (1, Some("panic: stop\n")),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/an_operand_that_never_yields_ends_its_expression-15.wzi"
            ),
            "start\nclosed r\n",
            (1, Some("panic: x\n")),
        ),
    ] {
        runs_everywhere(source, normal, expected, ending);
    }
}

#[test]
fn natural_scope_end_closes_live_resources() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/natural_scope_end_closes_live_resources-01.wzi"
        )),
        "closed a\n"
    );
}

/// [ADR-0136], [ADR-0082]: the body closes it or leaves it to scope end; a `continue` closes what the pass held.
#[test]
fn a_refutable_resource_pattern_moves_into_its_body() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/a_refutable_resource_pattern_moves_into_its_body-01.wzi"
        )),
        "closed a\nfailed: empty\nmoved b\nclosed b\nholding c\nclosed c\n\
         closed z\nclosed y\nclosed x\ndrained 0\n"
    );
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/a_refutable_resource_pattern_moves_into_its_body-02.wzi"
        )),
        ["use-after-move"]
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
fn a_read_query_leaves_its_receiver_open() {
    let output = output(include_str!(
        "fixtures/embedded/programs/resources/a_read_query_leaves_its_receiver_open-01.wzi"
    ));
    assert_eq!(
        output,
        "lights 2\nspare true false\nopened true false\nqueue 1\nshelf 1 true [\"a\"]\n\
         using key\nclosed key\nusing fill\nclosed fill\nclosed camera\ndone\n\
         closed shelved\nclosed queued\nclosed log\nclosed spare\n"
    );
}

#[test]
fn a_read_parameter_borrows_and_a_by_value_one_consumes() {
    let output = output(include_str!(
        "fixtures/embedded/programs/resources/a_read_parameter_borrows_and_a_by_value_one_consumes-01.wzi"
    ));
    assert_eq!(
        output,
        "names 0 1 \ncount 2 3\ntally 1 through 3\nfirst single\n\
         closed fresh b\nclosed fresh a\nfresh 2\nclosed second\nclosed first\nconsumed 2\n\
         closed wrapped\nwrapped 1\ndone\nclosed single\nclosed shelved\n"
    );
}

#[test]
fn a_panic_under_a_read_call_closes_the_caller_value_once() {
    for (source, expected, primary) in [
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_panic_under_a_read_call_closes_the_caller_value_once-01.wzi"
            ),
            "inspecting\nclosed second\nclosed first\n",
            "panic: inspect failed\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_panic_under_a_read_call_closes_the_caller_value_once-02.wzi"
            ),
            "closed second\nclosed first\n",
            "panic: argument failed\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_panic_under_a_read_call_closes_the_caller_value_once-03.wzi"
            ),
            "closed temporary b\nclosed temporary a\nclosed held\n",
            "panic: argument failed\n",
        ),
    ] {
        let (output, panic) = both_outputs(source);
        assert_eq!(output, expected);
        assert!(panic.starts_with(primary), "{panic}");
    }
}

#[test]
fn a_call_depth_panic_leaves_read_arguments_to_their_owner() {
    let profile = wizc::execution::ExecutionOptions {
        max_call_depth: 4_000,
    }
    .validate()
    .expect("the original regression budget is supported");
    let (output, panic) = both_outputs_with_profile(
        include_str!(
            "fixtures/embedded/programs/resources/a_call_depth_panic_leaves_read_arguments_to_their_owner-01.wzi"
        ),
        Some(profile),
    );
    assert_eq!(output, "closed right\nclosed left\n");
    assert!(
        panic.contains("resource limit reached: guest-call-depth (limit 4000, attempted 4001)"),
        "{panic}"
    );
}

#[test]
fn cancellation_closes_what_a_parked_read_call_borrowed() {
    let (output, panic) = vm_output(include_str!(
        "fixtures/embedded/programs/resources/cancellation_closes_what_a_parked_read_call_borrowed-01.wzi"
    ));
    assert_eq!(output, "closed held second\nclosed held first\n");
    assert!(panic.starts_with("panic: child failed\n"), "{panic}");
}

#[test]
fn a_read_default_stays_owned_by_the_call() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/a_read_default_stays_owned_by_the_call-01.wzi"
        )),
        "supplied 1\nclosed default second\nclosed default first\ndefault 2\ndone\nclosed supplied\n"
    );
    for (source, expected, primary) in [
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_read_default_stays_owned_by_the_call-02.wzi"
            ),
            "inspecting 2\nclosed default second\nclosed default first\nclosed held\n",
            "callee failed",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_read_default_stays_owned_by_the_call-03.wzi"
            ),
            "closed default second\nclosed default first\nclosed held\n",
            "division by zero",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_read_default_stays_owned_by_the_call-04.wzi"
            ),
            "inspecting 2 with 1 default and 1 supplied\nclosing default second\nclosing default first\nclosed earlier default\nclosed supplied temporary\nclosed returned\nclosed held\n",
            "default cleanup failed",
        ),
    ] {
        let (output, panic) = both_outputs(source);
        assert_eq!(output, expected);
        assert!(panic.contains(primary), "{panic}");
        if primary == "default cleanup failed" {
            assert!(
                panic.starts_with("panic: default cleanup failed\n"),
                "{panic}"
            );
            assert_eq!(
                panic
                    .matches("suppressed panic: default cleanup failed")
                    .count(),
                1,
                "{panic}",
            );
        }
    }
    let profile = wizc::execution::ExecutionOptions { max_call_depth: 1 }
        .validate()
        .expect("one admitted guest frame");
    let (printed, panic) = both_outputs_with_profile(
        include_str!(
            "fixtures/embedded/programs/resources/a_read_default_stays_owned_by_the_call-02.wzi"
        ),
        Some(profile),
    );
    assert_eq!(
        printed,
        "closed default second\nclosed default first\nclosed held\n",
    );
    assert!(
        panic.contains("resource limit reached: guest-call-depth (limit 1, attempted 2)"),
        "{panic}",
    );
    let recursive = include_str!(
        "fixtures/embedded/programs/resources/a_read_default_stays_owned_by_the_call-05.wzi"
    );
    assert_eq!(
        output(recursive),
        "closed default second\nclosed default first\ncount 2\nclosed held\n",
    );
    let profile = wizc::execution::ExecutionOptions { max_call_depth: 3 }
        .validate()
        .expect("the default-backed call and its first recursive helper enter");
    let (output, panic) = both_outputs_with_profile(recursive, Some(profile));
    assert_eq!(
        output,
        "closed default second\nclosed default first\nclosed held\n",
    );
    assert!(
        panic.contains("resource limit reached: guest-call-depth (limit 3, attempted 4)"),
        "{panic}",
    );
}

#[test]
fn cancellation_closes_a_parked_read_default() {
    let (output, panic) = vm_output(include_str!(
        "fixtures/embedded/programs/resources/cancellation_closes_a_parked_read_default-01.wzi"
    ));
    assert_eq!(output, "closed default second\nclosed default first\n");
    assert!(panic.starts_with("panic: child failed\n"), "{panic}");
}

#[test]
fn a_read_default_requires_its_cleanup_authority() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/a_read_default_requires_its_cleanup_authority-01.wzi"
        )),
        ["missing-effect"]
    );
}

#[test]
fn a_read_parameter_cannot_be_given_away() {
    let found = codes(include_str!(
        "fixtures/embedded/programs/resources/a_read_parameter_cannot_be_given_away-01.wzi"
    ));
    assert_eq!(found, ["read-param-moved"; 4], "{found:?}");
    let found = codes(include_str!(
        "fixtures/embedded/programs/resources/a_read_parameter_cannot_be_given_away-02.wzi"
    ));
    assert_eq!(
        found,
        [
            "immutable",
            "read-fn-value",
            "ref-not-inout",
            "unused-binding"
        ],
        "{found:?}"
    );
    let found = diagnostics(include_str!(
        "fixtures/embedded/programs/resources/a_read_parameter_cannot_be_given_away-03.wzi"
    ));
    assert!(
        found
            .iter()
            .any(|diagnostic| diagnostic.starts_with("requirement-mismatch")
                && diagnostic.contains("`read` in only one of them")),
        "{found:?}"
    );
    let found = codes(include_str!(
        "fixtures/embedded/programs/resources/a_read_parameter_cannot_be_given_away-04.wzi"
    ));
    assert_eq!(found, ["resource-borrow-conflict"; 2], "{found:?}");
    let found = codes(include_str!(
        "fixtures/embedded/programs/resources/a_read_parameter_cannot_be_given_away-05.wzi"
    ));
    assert_eq!(found, ["read-pattern"], "{found:?}");
}

#[test]
fn mutating_iteration_borrows_each_resource_element() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/mutating_iteration_borrows_each_resource_element-01.wzi"
        )),
        "a\nb\nclosed b\nclosed a\n"
    );
}

#[test]
fn mutating_iteration_unwinds_a_taken_resource_without_writeback() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/mutating_iteration_unwinds_a_taken_resource_without_writeback-01.wzi"
    ));
    assert_eq!(output, "a\nclosed a\nclosed b\n");
    assert!(panic.starts_with("panic: stop"), "{panic}");
}

#[test]
fn mutating_iteration_commits_through_a_slice_window() {
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/mutating_iteration_commits_through_a_slice_window-01.wzi"
        ),
        "[1, 0, 0, 4]\n[9, 2, 3, 4]\n",
        None,
    );
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/mutating_iteration_commits_through_a_slice_window-02.wzi"
        ),
        "renamed\nclosed renamed\nclosed renamed\nclosed a\n",
        Some("panic: stop"),
    );
}

#[test]
fn mutating_iteration_writes_resource_elements_back_on_function_exits() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/mutating_iteration_writes_resource_elements_back_on_function_exits-01.wzi"
        )),
        concat!(
            "return-a\n",
            "try-a\n",
            "Err(\"stop\")\n",
            "closed try-b\n",
            "closed try-a\n",
            "closed return-b\n",
            "closed return-a\n",
        )
    );
}

#[test]
fn mutating_iteration_commits_a_local_before_return_cleanup() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/mutating_iteration_commits_a_local_before_return_cleanup-01.wzi"
        )),
        "closed b\nclosed a\n"
    );
}

#[test]
fn mutating_iteration_commits_locals_before_try_cleanup() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/mutating_iteration_commits_locals_before_try_cleanup-01.wzi"
        )),
        "closed b\nclosed a\nErr(\"stop\")\n"
    );
}

#[test]
fn nested_mutating_iterations_commit_before_return_cleanup() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/nested_mutating_iterations_commit_before_return_cleanup-01.wzi"
        )),
        "closed d\nclosed c\nclosed b\nclosed a\n"
    );
}

#[test]
fn a_callee_return_does_not_commit_its_callers_iteration() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/a_callee_return_does_not_commit_its_callers_iteration-01.wzi"
        )),
        "closed renamed\n"
    );
}

#[test]
fn a_resource_made_inside_an_assignment_target_is_closed() {
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_resource_made_inside_an_assignment_target_is_closed-01.wzi"
        ),
        "closed direct\nclosed closure\nclosed tuple\n5 6\n",
        None,
    );
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_resource_made_inside_an_assignment_target_is_closed-02.wzi"
        ),
        "closed direct\n",
        Some("panic: index 9"),
    );
}

#[test]
fn an_assignment_walks_its_target_before_its_value_as_the_backends_do() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/an_assignment_walks_its_target_before_its_value_as_the_backends_do-01.wzi"
        )),
        vec!["use-after-move".to_string()]
    );
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/an_assignment_walks_its_target_before_its_value_as_the_backends_do-02.wzi"
        ),
        "closed r\n7\n",
        None,
    );
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/an_assignment_walks_its_target_before_its_value_as_the_backends_do-03.wzi"
        ),
        "closed r\n",
        Some("panic: boom"),
    );
}

#[test]
fn a_field_read_borrows_without_consuming() {
    clean(include_str!(
        "fixtures/embedded/programs/resources/a_field_read_borrows_without_consuming-01.wzi"
    ));
}

#[test]
fn a_declared_resource_is_one_linear_leaf() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/a_declared_resource_is_one_linear_leaf-01.wzi"
        )),
        vec!["resource-field".to_string()]
    );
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
fn structural_aggregates_may_contain_resources() {
    for body in [
        include_str!(
            "fixtures/embedded/programs/resources/structural_aggregates_may_contain_resources-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/structural_aggregates_may_contain_resources-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/structural_aggregates_may_contain_resources-03.wzi"
        ),
    ] {
        assert_eq!(output(body), "closed a\n", "{body}");
    }
    clean(include_str!(
        "fixtures/embedded/programs/resources/structural_aggregates_may_contain_resources-04.wzi"
    ));
}

#[test]
fn every_structural_container_cleans_in_reverse_order() {
    let output = output(include_str!(
        "fixtures/embedded/programs/resources/every_structural_container_cleans_in_reverse_order-01.wzi"
    ));
    assert_eq!(
        output,
        concat!(
            "closed map-b\nclosed map-a\n",
            "closed deque-b\nclosed deque-a\n",
            "closed list-b\nclosed list-a\n",
            "closed optional\n",
            "closed tuple-b\nclosed tuple-a\n"
        )
    );
}

#[test]
fn partial_moves_skip_only_the_moved_path_and_can_be_reassembled() {
    let output = output(include_str!(
        "fixtures/embedded/programs/resources/partial_moves_skip_only_the_moved_path_and_can_be_reassembled-01.wzi"
    ));
    assert_eq!(output, "closed second\nclosed replacement\nclosed first\n");
}

#[test]
fn duplicate_map_keys_close_displaced_linear_values() {
    let output = output(include_str!(
        "fixtures/embedded/programs/resources/duplicate_map_keys_close_displaced_linear_values-01.wzi"
    ));
    assert_eq!(output, "closed second\nclosed first\nclosed third\n");
}

#[test]
fn duplicate_map_key_cleanup_waits_for_every_operand() {
    let output = output(include_str!(
        "fixtures/embedded/programs/resources/duplicate_map_key_cleanup_waits_for_every_operand-01.wzi"
    ));
    assert_eq!(
        output,
        "evaluated third\nclosed first\nclosed third\nclosed second\n"
    );
}

#[test]
fn a_partial_map_literal_closes_every_linear_operand() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/a_partial_map_literal_closes_every_linear_operand-01.wzi"
    ));
    assert_eq!(output, "closed second\nclosed first\n");
    assert!(panic.starts_with("panic: stop"), "{panic}");
}

#[test]
fn a_failed_close_on_an_early_exit_ends_the_exit_with_its_panic() {
    let panic = Some("panic: close failed k");
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_failed_close_on_an_early_exit_ends_the_exit_with_its_panic-01.wzi"
        ),
        "closing k\n",
        panic,
    );
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_failed_close_on_an_early_exit_ends_the_exit_with_its_panic-02.wzi"
        ),
        "closing k\nclosed outer\n",
        panic,
    );
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_failed_close_on_an_early_exit_ends_the_exit_with_its_panic-03.wzi"
        ),
        "0\nclosing k\nclosed outer\n",
        panic,
    );
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_failed_close_on_an_early_exit_ends_the_exit_with_its_panic-04.wzi"
        ),
        "closing k\nclosed first\nclosed item\n",
        panic,
    );
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_failed_close_on_an_early_exit_ends_the_exit_with_its_panic-05.wzi"
        ),
        "closing k\nclosed item\n",
        panic,
    );
    everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_failed_close_on_an_early_exit_ends_the_exit_with_its_panic-06.wzi"
        ),
        "closing k\nclosed returned\n",
        panic,
    );
}

#[test]
fn duplicate_map_key_cleanup_preserves_pending_values() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/duplicate_map_key_cleanup_preserves_pending_values-01.wzi"
    ));
    assert_eq!(output, "closing second\nclosing first\nclosing third\n");
    assert!(panic.starts_with("panic: close failed second"), "{panic}");
    assert!(
        panic.contains("suppressed panic: close failed first"),
        "{panic}"
    );
    assert!(
        panic.contains("suppressed panic: close failed third"),
        "{panic}"
    );
}

#[test]
fn duplicate_map_key_cleanup_requires_its_effect() {
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/duplicate_map_key_cleanup_requires_its_effect-01.wzi"
        ))
        .contains(&"missing-effect".to_string())
    );
}

#[test]
fn a_partial_move_cannot_hide_a_live_sibling_overwrite() {
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/a_partial_move_cannot_hide_a_live_sibling_overwrite-01.wzi"
        ))
        .contains(&"resource-overwritten".to_string())
    );
}

#[test]
fn map_assignment_cannot_discard_a_linear_value() {
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/map_assignment_cannot_discard_a_linear_value-01.wzi"
        ))
        .contains(&"linear-element-overwritten".to_string())
    );
}

#[test]
fn tuple_assignment_preserves_linear_ownership() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/tuple_assignment_preserves_linear_ownership-01.wzi"
        )),
        concat!(
            "closed old-first\n",
            "closed old-second\n",
            "closed new-second\n",
            "closed new-first\n",
        )
    );
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/tuple_assignment_preserves_linear_ownership-02.wzi"
        )),
        concat!(
            "closed old-first\n",
            "closed old-second\n",
            "closed new-second\n",
            "closed new-first\n",
        )
    );
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/tuple_assignment_preserves_linear_ownership-03.wzi"
        )),
        vec!["resource-overwritten", "resource-overwritten"]
    );

    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/tuple_assignment_preserves_linear_ownership-04.wzi"
    ));
    assert_eq!(
        output,
        concat!(
            "closed old-first\n",
            "closed old-second\n",
            "closed new-second\n",
            "closed new-first\n",
        )
    );
    assert!(
        panic.contains("index 4 is out of bounds (length 1)"),
        "{panic}"
    );
}

#[test]
fn unbounded_generics_move_once_and_copy_is_an_explicit_bound() {
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/unbounded_generics_move_once_and_copy_is_an_explicit_bound-01.wzi"
        )),
        vec!["use-after-move"]
    );
    clean(include_str!(
        "fixtures/embedded/programs/resources/unbounded_generics_move_once_and_copy_is_an_explicit_bound-02.wzi"
    ));
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/unbounded_generics_move_once_and_copy_is_an_explicit_bound-03.wzi"
        )),
        "closed generic\n"
    );
}

#[test]
fn linear_collection_queries_require_consuming_operations() {
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/linear_collection_queries_require_consuming_operations-01.wzi"
        ))
        .contains(&"linear-element-copy".to_string())
    );
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/linear_collection_queries_require_consuming_operations-02.wzi"
        )),
        "closed a\n"
    );
}

#[test]
fn consuming_iteration_owns_and_cleans_unvisited_elements() {
    let body = include_str!(
        "fixtures/embedded/programs/resources/consuming_iteration_owns_and_cleans_unvisited_elements-01.wzi"
    );
    assert_eq!(output(body), "closed first\nclosed third\nclosed second\n");
}

#[test]
fn a_completed_consuming_iteration_consumes_each_element_once() {
    let body = include_str!(
        "fixtures/embedded/programs/resources/a_completed_consuming_iteration_consumes_each_element_once-01.wzi"
    );
    assert_eq!(
        output(body),
        "visited first\nvisited second\nvisited third\n"
    );
}

#[test]
fn panic_cleanup_keeps_the_primary_and_suppresses_close_failures() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/panic_cleanup_keeps_the_primary_and_suppresses_close_failures-01.wzi"
    ));
    assert_eq!(output, "closing second\nclosing first\n");
    assert!(panic.starts_with("panic: boom\n"), "{panic}");
    assert!(panic.contains("suppressed panic: close failed"), "{panic}");
}

#[test]
fn cancellation_runs_shielded_cleanup_that_may_suspend() {
    let (output, panic) = vm_output(include_str!(
        "fixtures/embedded/programs/resources/cancellation_runs_shielded_cleanup_that_may_suspend-01.wzi"
    ));
    assert_eq!(output, "closed sibling\n");
    assert!(panic.starts_with("panic: boom\n"), "{panic}");
}

#[test]
fn function_signatures_may_carry_structural_linear_types() {
    clean(include_str!(
        "fixtures/embedded/programs/resources/function_signatures_may_carry_structural_linear_types-01.wzi"
    ));
}

#[test]
fn option_and_result_may_carry_one() {
    clean(include_str!(
        "fixtures/embedded/programs/resources/option_and_result_may_carry_one-01.wzi"
    ));
}

#[test]
fn a_wrapped_resource_is_cleaned_at_an_exit() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/a_wrapped_resource_is_cleaned_at_an_exit-01.wzi"
        )),
        "closed b\nclosed a\nOk(0)\n"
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
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!(
                "fixtures/embedded/programs/resources/every_resource_needs_a_close-01.wzi"
            )
            .to_string(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let codes: Vec<&str> = checked.module_tables()[0]
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect();
    assert_eq!(codes, vec!["resource-without-close"]);
}

#[test]
fn a_close_must_consume_its_own_argument() {
    let modules =
        project::with_prelude(vec![project::analyze_source(
        "main",
        "main.wzi",
        include_str!(
            "fixtures/embedded/programs/resources/a_close_must_consume_its_own_argument-01.wzi"
        )
        .to_string(),
    ).unwrap()])
        .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let codes: Vec<&str> = checked.module_tables()[0]
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect();
    assert!(codes.contains(&"resource-close-escape"), "{codes:?}");
}

#[test]
fn a_return_closes_what_it_leaves_behind() {
    let output = output(include_str!(
        "fixtures/embedded/programs/resources/a_return_closes_what_it_leaves_behind-01.wzi"
    ));
    assert_eq!(output, "closed a\n7\n");
}

#[test]
fn a_failing_try_closes_what_it_leaves_behind() {
    let output = output(include_str!(
        "fixtures/embedded/programs/resources/a_failing_try_closes_what_it_leaves_behind-01.wzi"
    ));
    assert_eq!(
        output,
        "closed b\nclosed a\nOk(\"ab\")\nclosed a\nErr(\"empty\")\n"
    );
}

#[test]
fn owned_expression_temporaries_are_cleaned() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/owned_expression_temporaries_are_cleaned-01.wzi"
        )),
        "closed a\ndone\n"
    );

    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/owned_expression_temporaries_are_cleaned-02.wzi"
        )),
        concat!(
            "closed list\n",
            "closed tuple\n",
            "closed constructor\n",
            "closed map\n",
            "closed call\n",
            "done\n",
        )
    );

    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/owned_expression_temporaries_are_cleaned-04.wzi"
        )),
        concat!(
            "closed second\n",
            "closed first\n",
            "closed immediate\n",
            "after discard\n",
            "closed field\n",
            "field field\n",
            "closed generic\n",
            "done\n",
        )
    );
}

#[test]
fn temporary_cleanup_uses_the_normal_suppression_and_ordering_rules() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/owned_expression_temporaries_are_cleaned-03.wzi"
    ));
    assert_eq!(output, "closing second\nclosed first\n");
    assert!(panic.starts_with("panic: boom\n"), "{panic}");
    assert!(panic.contains("suppressed panic: close failed"), "{panic}");
}

#[test]
fn cancellation_cleans_an_owned_temporary_held_by_an_evaluation_context() {
    let (output, panic) = vm_output(include_str!(
        "fixtures/embedded/programs/resources/cancellation_cleans_an_owned_temporary_held_by_an_evaluation_context-01.wzi"
    ));
    assert_eq!(output, "closed waiting operand\n");
    assert!(panic.starts_with("panic: boom\n"), "{panic}");
}

#[test]
fn a_break_closes_what_it_leaves_behind() {
    let output = output(include_str!(
        "fixtures/embedded/programs/resources/a_break_closes_what_it_leaves_behind-01.wzi"
    ));
    assert_eq!(output, "closed 0\nclosed 1\ndone\n");
}

#[test]
fn cleanup_runs_newest_first() {
    let output = output(include_str!(
        "fixtures/embedded/programs/resources/cleanup_runs_newest_first-01.wzi"
    ));
    assert_eq!(output, "closed c\nclosed b\nclosed a\n0\n");
}

#[test]
fn an_implicit_close_carries_its_effects() {
    // `go` never prints, but the `close` its `return` runs does, and its `uses` clause has to say so.
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/an_implicit_close_carries_its_effects-01.wzi"
        ))
        .contains(&"missing-effect".to_string())
    );
}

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
            "a guard cannot move: it runs on arms that are not taken",
            "resource-moved-in-guard",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-05.wzi"
            ),
        ),
        (
            "an inout generic cannot overwrite a possibly live linear value",
            "resource-overwritten",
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
            "the right side of `??` may never run",
            "resource-not-consumed",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-09.wzi"
            ),
        ),
        (
            "an assert message may never be built",
            "resource-not-consumed",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-10.wzi"
            ),
        ),
        (
            "a module-level binding cannot hold a resource",
            "linear-constant",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-11.wzi"
            ),
        ),
        (
            "a spawned task cannot take a task-bound one with it",
            "resource-captured",
            include_str!(
                "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-12.wzi"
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
fn deliberate_abandonment_and_generic_transfer_cleanup() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-03.wzi"
        )),
        "closed a\n"
    );
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-04.wzi"
        )),
        "closed a\ngot one\n"
    );
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-06.wzi"
        )),
        "closed a\n0\n"
    );
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/audited_soundness_holes_stay_closed-13.wzi"
        )),
        "closed inner\nErr(\"empty\") 0\n"
    );
}

#[test]
fn a_jump_out_of_a_loop_closes_only_what_the_loop_held() {
    // `continue` leaves the loop, not the function: a resource declared above it is still live afterwards.
    let output = output(include_str!(
        "fixtures/embedded/programs/resources/a_jump_out_of_a_loop_closes_only_what_the_loop_held-01.wzi"
    ));
    assert_eq!(output, "closed outer\n");
}

#[test]
fn a_break_still_closes_what_the_body_made() {
    let output = output(include_str!(
        "fixtures/embedded/programs/resources/a_break_still_closes_what_the_body_made-01.wzi"
    ));
    assert_eq!(output, "closed inner\nafter loop\nclosed outer\n");
}

#[test]
fn a_close_may_hold_another_resource_of_its_own() {
    // The recursion guard is about the close's own argument; anything else it holds is abandoned.
    clean(include_str!(
        "fixtures/embedded/programs/resources/a_close_may_hold_another_resource_of_its_own-01.wzi"
    ));
}

#[test]
fn a_pub_resource_needs_a_pub_close() {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!(
                "fixtures/embedded/programs/resources/a_pub_resource_needs_a_pub_close-01.wzi"
            )
            .to_string(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let codes: Vec<&str> = checked.module_tables()[0]
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect();
    assert!(codes.contains(&"resource-close-private"), "{codes:?}");
}

#[test]
fn a_resource_needs_a_close_that_takes_it() {
    let modules =
        project::with_prelude(vec![project::analyze_source(
        "main",
        "main.wzi",
        include_str!(
            "fixtures/embedded/programs/resources/a_resource_needs_a_close_that_takes_it-01.wzi"
        )
        .to_string(),
    ).unwrap()])
        .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let about = checked.module_tables()[0]
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "resource-without-close")
        .map(|diagnostic| diagnostic.message.clone())
        .expect("a diagnostic");
    // Each resource needs its own `close`, and this module wrote only one ([ADR-0037] §2).
    assert!(
        about.contains("no `close` in this module takes a `B`"),
        "{about}"
    );
}

#[test]
fn one_mistake_is_one_error() {
    // A conditional move used afterwards is a `use-after-move`, and the end of the scope does not repeat it.
    let found = codes(include_str!(
        "fixtures/embedded/programs/resources/one_mistake_is_one_error-01.wzi"
    ));
    assert_eq!(found, vec!["use-after-move".to_string()], "{found:?}");
}

/// The VM names the raise by the statement and the tree walker by the place it was writing, so the checker plans both.
#[test]
fn a_failed_assertion_closes_what_it_leaves() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/a_failed_assertion_closes_what_it_leaves-01.wzi"
    ));
    assert_eq!(output, "closed held\n");
    assert!(panic.contains("assertion failed: 1 == 2"), "{panic}");
}

/// A frame that panics never writes an `inout` back, so it owns what it took ([R-CALL] step 6 of the Core relation).
#[test]
fn a_panic_closes_what_it_borrowed() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/a_panic_closes_what_it_borrowed-03.wzi"
    ));
    assert_eq!(output, "closed held\n");
    assert!(panic.contains("panic before mutation"), "{panic}");

    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/a_panic_closes_what_it_borrowed-01.wzi"
    ));
    assert_eq!(output, "closed renamed\n");
    assert!(panic.contains("assertion failed: 1 == 2"), "{panic}");

    // The inner frame took it, so the outer frame's hole stays empty on the way out.
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/a_panic_closes_what_it_borrowed-02.wzi"
    ));
    assert_eq!(output, "closed renamed\n");
    assert!(panic.contains("assertion failed: 1 == 2"), "{panic}");
}

#[test]
fn inout_unwind_owns_structural_values_and_nested_paths() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/inout_unwind_owns_structural_values_and_nested_paths-01.wzi"
    ));
    assert_eq!(output, "closed second\nclosed renamed\n");
    assert!(panic.starts_with("panic: stop\n"), "{panic}");

    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/inout_unwind_owns_structural_values_and_nested_paths-02.wzi"
    ));
    assert_eq!(output, "closed renamed\nclosed sibling\n");
    assert!(panic.starts_with("panic: stop\n"), "{panic}");
}

#[test]
fn ordinary_inout_returns_always_write_back() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/resources/ordinary_inout_returns_always_write_back-01.wzi"
        )),
        concat!(
            "7\n",
            "Err(\"ordinary\")\n",
            "closed err-return\n",
            "closed early-return\n",
        )
    );
}

#[test]
fn a_panic_after_a_partial_move_closes_each_owner_once() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/a_panic_after_a_partial_move_closes_each_owner_once-01.wzi"
    ));
    assert_eq!(output, "closed second\nclosed first\n");
    assert!(panic.starts_with("panic: stop\n"), "{panic}");
}

#[test]
fn failing_inout_cleanup_does_not_skip_caller_cleanup() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/failing_inout_cleanup_does_not_skip_caller_cleanup-01.wzi"
    ));
    assert_eq!(output, "closing borrowed\nclosing guard\n");
    assert!(panic.starts_with("panic: primary\n"), "{panic}");
    assert!(
        panic.contains("suppressed panic: close failed borrowed"),
        "{panic}"
    );
}

#[test]
fn a_failing_close_unwinds_its_own_locals_before_later_owners() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/a_failing_close_unwinds_its_own_locals_before_later_owners-01.wzi"
    ));
    assert_eq!(
        output,
        "closing fragile\nclosed cleanup-local\nclosed guard\n"
    );
    assert!(panic.starts_with("panic: primary\n"), "{panic}");
    assert!(
        panic.contains("suppressed panic: close failed fragile"),
        "{panic}"
    );
}

#[test]
fn a_failing_close_under_an_unwind_keeps_its_sibling_closes() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/a_failing_close_under_an_unwind_keeps_its_sibling_closes-01.wzi"
    ));
    assert_eq!(
        output,
        "closing pair\nclosing third\nclosing second\nclosed first\nclosed guard\n"
    );
    assert!(panic.starts_with("panic: primary\n"), "{panic}");
    for name in ["third", "second"] {
        assert!(
            panic.contains(&format!("suppressed panic: close failed {name}")),
            "{panic}"
        );
    }
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/a_failing_close_under_an_unwind_keeps_its_sibling_closes-02.wzi"
    ));
    assert_eq!(output, "closing held\nclosed kept held\nclosed guard\n");
    assert!(panic.starts_with("panic: primary\n"), "{panic}");
    assert!(
        panic.contains("suppressed panic: close failed held"),
        "{panic}"
    );
}

#[test]
fn arithmetic_statement_traps_close_live_resources() {
    for body in [
        include_str!(
            "fixtures/embedded/programs/resources/arithmetic_statement_traps_close_live_resources-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/arithmetic_statement_traps_close_live_resources-02.wzi"
        ),
    ] {
        let (output, panic) = both_outputs(body);
        assert_eq!(output, "closed held\n");
        assert!(
            panic.contains("overflow") || panic.contains("division by zero"),
            "{panic}"
        );
    }
}

#[test]
fn cancellation_closes_an_inflight_inout_resource() {
    let (output, panic) = vm_output(include_str!(
        "fixtures/embedded/programs/resources/cancellation_closes_an_inflight_inout_resource-01.wzi"
    ));
    assert_eq!(output, "closed renamed\n");
    assert!(panic.starts_with("panic: child failed\n"), "{panic}");
}

#[test]
fn cancellation_closes_an_inflight_mutating_iteration_element() {
    let (output, panic) = vm_output(include_str!(
        "fixtures/embedded/programs/resources/cancellation_closes_an_inflight_mutating_iteration_element-01.wzi"
    ));
    assert_eq!(output, "closed renamed\nclosed second\n");
    assert!(panic.starts_with("panic: child failed\n"), "{panic}");
}

#[test]
fn a_call_depth_panic_closes_transferred_arguments() {
    let profile = wizc::execution::ExecutionOptions {
        max_call_depth: 4_000,
    }
    .validate()
    .expect("the original regression budget is supported");
    let (output, panic) = both_outputs_with_profile(
        include_str!(
            "fixtures/embedded/programs/resources/a_call_depth_panic_closes_transferred_arguments-01.wzi"
        ),
        Some(profile),
    );
    assert_eq!(output, "closed right\nclosed left\n");
    assert!(
        panic.contains("resource limit reached: guest-call-depth (limit 4000, attempted 4001)"),
        "{panic}"
    );

    let (output, panic) = both_outputs_with_profile(
        include_str!(
            "fixtures/embedded/programs/resources/a_call_depth_panic_closes_transferred_arguments-02.wzi"
        ),
        Some(profile),
    );
    assert_eq!(output, "closed closure\n");
    assert!(
        panic.contains("resource limit reached: guest-call-depth (limit 4000, attempted 4001)"),
        "{panic}"
    );

    let (output, panic) = both_outputs_with_profile(
        include_str!(
            "fixtures/embedded/programs/resources/a_call_depth_panic_closes_transferred_arguments-03.wzi"
        ),
        Some(profile),
    );
    assert_eq!(output, "closing right\nclosing left\n");
    assert!(
        panic
            .starts_with("resource limit reached: guest-call-depth (limit 4000, attempted 4001)\n"),
        "{panic}"
    );
    assert!(panic.contains("suppressed panic: close failed"), "{panic}");
}

/// The resource its caller held is closed, and the trace shows the codec at the declaration it derives from.
#[test]
fn a_json_codec_at_the_call_depth_limit_closes_what_its_caller_held() {
    let profile = wizc::execution::ExecutionOptions {
        max_call_depth: 4_000,
    }
    .validate()
    .expect("a supported call-depth budget");
    let (output, panic) = both_outputs_with_profile(
        include_str!(
            "fixtures/embedded/programs/resources/a_json_codec_at_the_call_depth_limit_closes_what_its_caller_held-01.wzi"
        ),
        Some(profile),
    );
    assert_eq!(output, "closed held\n");
    assert!(
        panic
            .starts_with("resource limit reached: guest-call-depth (limit 4000, attempted 4001)\n"),
        "{panic}"
    );
    let declaration = format!("main.wzi:{}:8", LEDGER.lines().count() + 3);
    assert!(panic.contains(&declaration), "{declaration} in {panic}");
}

#[test]
fn a_trapping_store_closes_what_it_leaves() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/a_trapping_store_closes_what_it_leaves-01.wzi"
    ));
    assert_eq!(output, "closed held\n");
    assert!(panic.contains("index 9 is out of bounds"), "{panic}");
}

#[test]
fn a_trapping_inout_builtin_closes_what_it_took() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/a_trapping_inout_builtin_closes_what_it_took-01.wzi"
    ));
    assert_eq!(output, "closed second\nclosed first\nclosed guard\n");
    assert!(panic.contains("swap(0, 9) is out of bounds"), "{panic}");
}

#[test]
fn a_trapping_value_builtin_closes_linear_arguments() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/a_trapping_value_builtin_closes_linear_arguments-01.wzi"
    ));
    assert_eq!(output, "closed direct\n");
    assert!(panic.contains("unwrap on Err"), "{panic}");
}

#[test]
fn a_value_builtin_closes_only_what_it_does_not_return() {
    for (source, expected) in [
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_value_builtin_closes_only_what_it_does_not_return-01.wzi"
            ),
            "closed predicate\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_value_builtin_closes_only_what_it_does_not_return-02.wzi"
            ),
            "closed fallback\nclosed chosen\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_value_builtin_closes_only_what_it_does_not_return-03.wzi"
            ),
            "closed error\nclosed fallback\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_value_builtin_closes_only_what_it_does_not_return-04.wzi"
            ),
            "2\nclosed second\nclosed first\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_value_builtin_closes_only_what_it_does_not_return-05.wzi"
            ),
            "2\nclosed second\nclosed first\n",
        ),
    ] {
        assert_eq!(output(source), expected);
    }
}

#[test]
fn value_builtin_cleanup_requires_its_effect() {
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/value_builtin_cleanup_requires_its_effect-01.wzi"
        ))
        .contains(&"missing-effect".to_string())
    );
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/value_builtin_cleanup_requires_its_effect-02.wzi"
        ))
        .contains(&"effect-polymorphic-value".to_string())
    );
    assert!(
        codes(include_str!(
            "fixtures/embedded/programs/resources/value_builtin_cleanup_requires_its_effect-03.wzi"
        ))
        .contains(&"missing-effect".to_string())
    );
}

#[test]
fn value_builtin_cleanup_preserves_primary_and_pending_result() {
    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/value_builtin_cleanup_preserves_primary_and_pending_result-01.wzi"
    ));
    assert_eq!(output, "closing error\n");
    assert!(panic.starts_with("panic: unwrap on Err"), "{panic}");
    assert!(panic.contains("suppressed panic: close failed"), "{panic}");

    let (output, panic) = both_outputs(include_str!(
        "fixtures/embedded/programs/resources/value_builtin_cleanup_preserves_primary_and_pending_result-02.wzi"
    ));
    assert_eq!(output, "closing fallback\nclosing chosen\n");
    assert!(panic.starts_with("panic: close failed fallback"), "{panic}");
    assert!(
        panic.contains("suppressed panic: close failed chosen"),
        "{panic}"
    );
}

#[test]
fn a_closure_cannot_capture_an_inout_resource() {
    let source = include_str!(
        "fixtures/embedded/programs/resources/a_closure_cannot_capture_an_inout_resource-01.wzi"
    );
    let module = project::analyze_source("main", "main.wzi", source.to_owned()).unwrap();
    assert!(module.syntax_diagnostics().is_empty());
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert_eq!(
        checked.module_tables()[0]
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "resource-captured")
            .count(),
        1,
    );
}

#[test]
fn generic_calls_close_resource_lists_once() {
    let ordinary = include_str!(
        "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-01.wzi"
    );
    assert!(copy_calls(ordinary) > 0);
    assert_eq!(
        output(ordinary),
        "names 3 3 b\nclosed second\nclosed first\nledgers 2\nrelayed 1\nclosed right\n\
         closed left\nwindow 1\nclosed wrapped\nclosure 1\nclosed middle\nclosed relayed\n"
    );
    let closures_and_defaults = include_str!(
        "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-06.wzi"
    );
    assert!(copy_calls(closures_and_defaults) > 0);
    assert_eq!(
        output(closures_and_defaults),
        "names 1 2 3\nclosed second\nclosed first\nledgers 1\nclosed extra\nclosed kept\n\
         padded 2\nclosed alone\ndefaulted 1\n"
    );
    for (source, expected) in [
        (
            include_str!(
                "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-02.wzi"
            ),
            "names 2\nclosed second\nclosed first\nclosed held\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-03.wzi"
            ),
            "closed held\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-07.wzi"
            ),
            "names 1\nclosed held\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-08.wzi"
            ),
            "names 1\nclosed second\nclosed first\nclosed held\n",
        ),
    ] {
        assert!(copy_calls(source) > 0);
        let (output, panic) = both_outputs(source);
        assert_eq!(output, expected);
        assert!(panic.starts_with("panic: too many"), "{panic}");
    }
    let profile = wizc::execution::ExecutionOptions {
        max_call_depth: 4_000,
    }
    .validate()
    .expect("the recursion budget is supported");
    for (source, expected) in [
        (
            include_str!(
                "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-04.wzi"
            ),
            "names 1\nclosed deep\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-05.wzi"
            ),
            "closed held\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-09.wzi"
            ),
            "names 1\nclosed deep\nclosed held\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-10.wzi"
            ),
            "closed held\n",
        ),
    ] {
        assert!(copy_calls(source) > 0);
        let (output, panic) = both_outputs_with_profile(source, Some(profile));
        assert_eq!(output, expected);
        assert!(
            panic.contains("resource limit reached: guest-call-depth (limit 4000, attempted 4001)"),
            "{panic}"
        );
    }
}

#[test]
fn cancellation_closes_resources_around_a_copy_frame() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/resources/cancellation_closes_resources_around_a_copy_frame-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/cancellation_closes_resources_around_a_copy_frame-02.wzi"
        ),
    ] {
        assert!(copy_calls(source) > 0);
        let (output, panic) = vm_output(source);
        assert_eq!(output, "closed held second\nclosed held first\n");
        assert!(panic.starts_with("panic: child failed\n"), "{panic}");
    }
}

/// A shared `List<String>` through an unbounded generic function and prelude `slice`, on both backends.
#[test]
fn copy_instantiations_share_their_list_through_generic_calls() {
    let template = include_str!(
        "fixtures/embedded/templates/resources/copy_instantiations_share_their_list_through_generic_calls-01.wzi"
    );
    for use_vm in [true, false] {
        let counters = [64u64, 128, 256].map(|count| {
            let (output, counters) =
                counted(&template.replace("COUNT", &count.to_string()), use_vm);
            assert_eq!(output, format!("{}\n", count * count + count));
            assert_eq!(counters.cow_clones, 0, "{counters:?}");
            assert_eq!(counters.live, 0, "{counters:?}");
            counters
        });
        for (name, read) in [
            (
                "allocations",
                (|counters| counters.allocations) as fn(&wizc::memory::RuntimeCounters) -> u64,
            ),
            ("retains", |counters| counters.retains),
            ("releases", |counters| counters.releases),
        ] {
            let [small, medium, large] = counters.each_ref().map(read);
            assert_eq!(
                large - medium,
                2 * (medium - small),
                "{name} on the {} grows linearly: {counters:?}",
                if use_vm { "VM" } else { "tree walker" }
            );
        }
    }
}

/// Spec 12: any other move hands the argument back to the same `close` through implicit cleanup.
#[test]
fn a_close_takes_its_argument_apart_only_with_its_constructor() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-04.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-05.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-06.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-07.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-08.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-09.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-10.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-11.wzi"
        ),
    ] {
        assert_eq!(codes(source), ["resource-close-escape"], "{source}");
    }
    backends::assert_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-12.wzi"
        ),
        "skipping kept\nclosed vault kept\nclosing pair p\nclosed vault inner\nclosed vault a\n\
         closed token 1\n",
        None,
    );
    backends::assert_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-13.wzi"
        ),
        "special\nclosed c\nspecial\n",
        None,
    );
}

/// Spec 12: its entry was the guaranteed part, its fields close instead, and the rest of cleanup still runs.
#[test]
fn a_failing_close_never_closes_its_own_argument_again() {
    let closed = "closing fragile\nclosed log a\n";
    ended_as(
        backends::launch_everywhere(include_str!(
            "fixtures/embedded/programs/resources/a_failing_close_never_closes_its_own_argument_again-01.wzi"
        )),
        closed,
        1,
        "panic: close failed\n",
    );
    let suppressed = backends::launch_everywhere(include_str!(
        "fixtures/embedded/programs/resources/a_failing_close_never_closes_its_own_argument_again-02.wzi"
    ));
    for (backend, launched) in &suppressed {
        let failure = launched.failure.as_deref().unwrap_or_default();
        assert!(
            failure.contains("suppressed panic: close failed"),
            "{backend}: {failure}"
        );
    }
    ended_as(suppressed, closed, 1, "panic: primary\n");
    ended_as(
        backends::launch_everywhere(include_str!(
            "fixtures/embedded/programs/resources/a_failing_close_never_closes_its_own_argument_again-03.wzi"
        )),
        closed,
        3,
        "suppressed panic: close failed\n",
    );
    ended_as(
        backends::launch_everywhere_with(
            include_str!(
                "fixtures/embedded/programs/resources/a_failing_close_never_closes_its_own_argument_again-04.wzi"
            ),
            depth(16),
        ),
        "closing deep\nclosed log a\n",
        1,
        "resource limit reached: guest-call-depth (limit 16, attempted 17)\n",
    );
    ended_as(
        vm_and_native(backends::launch_everywhere(include_str!(
            "fixtures/embedded/programs/resources/a_failing_close_never_closes_its_own_argument_again-05.wzi"
        ))),
        "closing held\n",
        1,
        "panic: sibling failed\n",
    );
    backends::traps_everywhere(
        include_str!(
            "fixtures/embedded/programs/resources/a_failing_close_never_closes_its_own_argument_again-06.wzi"
        ),
        "close failed",
        6,
    );
    for (source, expected, failure) in [
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_failing_close_never_closes_its_own_argument_again-07.wzi"
            ),
            "closing o\nclosed inner 1\n",
            "panic: before\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_failing_close_never_closes_its_own_argument_again-08.wzi"
            ),
            "closing box\nclosed inner 2\n",
            "panic: box failed\n",
        ),
    ] {
        ended_as(backends::launch_everywhere(source), expected, 1, failure);
    }
}

/// Temporaries included, not what the body would have left.
#[test]
fn the_tree_walker_refuses_a_scope_with_what_was_live_before_it() {
    for (source, walked, compiled) in [
        (
            include_str!(
                "fixtures/embedded/programs/resources/the_tree_walker_refuses_a_scope_with_what_was_live_before_it-01.wzi"
            ),
            "closed a\n",
            "closed a\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/the_tree_walker_refuses_a_scope_with_what_was_live_before_it-02.wzi"
            ),
            "closed t\nclosed a\n",
            "closed a\nclosed t\n1\n",
        ),
    ] {
        let (tree, others): (Vec<_>, Vec<_>) = backends::launch_everywhere(source)
            .into_iter()
            .partition(|(backend, _)| *backend == "tree");
        ended_as(
            tree,
            walked,
            1,
            &format!("panic: {}\n", wizc::interp::VM_ONLY),
        );
        for (backend, launched) in others {
            assert_eq!(launched.failure, None, "{backend}");
            assert_eq!(launched.stdout, compiled, "{backend}");
        }
    }
}

/// Spec 11: on any exit, after the scope's own locals and before the owners live when it opened.
/// A child its task cannot wait for passes to the scope above, whose owner waits for it and reports its failure.
#[test]
fn a_scope_retires_its_children_before_older_owners() {
    let order = "closed local\nclosed captured\nclosed a\n";
    ended_as(
        vm_and_native(backends::launch_everywhere(include_str!(
            "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-01.wzi"
        ))),
        order,
        1,
        "panic: parent\n",
    );
    ended_as(
        vm_and_native(backends::launch_everywhere(include_str!(
            "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-02.wzi"
        ))),
        order,
        4,
        "",
    );
    for (source, expected) in [
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-03.wzi"
            ),
            "closed local\nclosed captured\nclosed a\n5\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-04.wzi"
            ),
            "closed local\nclosed captured\nclosed b\nafter\nclosed a\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-11.wzi"
            ),
            "closed local\nclosed captured\nclosed b0\nclosed local\nclosed captured\nclosed b1\nafter\nclosed a\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-12.wzi"
            ),
            "closed local\nclosed captured\nclosed a\nfailed: refused\n",
        ),
    ] {
        for (backend, launched) in vm_and_native(backends::launch_everywhere(source)) {
            assert_eq!(launched.failure, None, "{backend}");
            assert_eq!(launched.stdout, expected, "{backend}");
        }
    }
    ended_as(
        vm_and_native(backends::launch_everywhere_with(
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-05.wzi"
            ),
            depth(16),
        )),
        order,
        1,
        "resource limit reached: guest-call-depth (limit 16, attempted 17)\n",
    );
    ended_as(
        vm_and_native(backends::launch_everywhere(include_str!(
            "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-06.wzi"
        ))),
        "closed local\nclosed result\nclosed a\n",
        1,
        "panic: sibling\n",
    );
    ended_as(
        vm_and_native(backends::launch_everywhere(include_str!(
            "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-13.wzi"
        ))),
        "closed local\nclosed result\nclosed a\n",
        1,
        "panic: sibling\n",
    );
    for (source, expected, suppressed) in [
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-07.wzi"
            ),
            "closing a\n",
            "suppressed panic: child of close\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-08.wzi"
            ),
            "waiting\nclosed result\n",
            "suppressed panic: every task is blocked",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-09.wzi"
            ),
            "waiting\nclosed local\nclosed result\nclosed a\n",
            "suppressed panic: every task is blocked",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-10.wzi"
            ),
            "waiting\nclosed local\nsending\nreceived\nclosed late\n",
            "suppressed panic: every task is blocked",
        ),
    ] {
        let runs = vm_and_native(backends::launch_everywhere(source));
        for (backend, launched) in &runs {
            let failure = launched.failure.as_deref().unwrap_or_default();
            assert_eq!(
                failure.matches(suppressed).count(),
                1,
                "{backend}: {failure}"
            );
        }
        ended_as(runs, expected, 1, "panic: parent\n");
    }
    for (source, profile, expected, failure) in [
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-14.wzi"
            ),
            wizc::execution::ExecutionProfile::default(),
            "waiting\nclosed local\nsending\n",
            "panic: every task is blocked: the program cannot make progress\n  --> main.wzi:62:5\n  in main at main.wzi:59:1\nsuppressed panic: mid\n  --> main.wzi:55:9\nsuppressed panic: late\n  --> main.wzi:29:13\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-15.wzi"
            ),
            wizc::execution::ExecutionProfile::default(),
            "waiting\nclosed local\nsending\nclosed boxed\nreceived\n",
            "panic: every task is blocked: the program cannot make progress\n  --> main.wzi:74:5\n  in main at main.wzi:69:1\nsuppressed panic: mid\n  --> main.wzi:65:9\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-16.wzi"
            ),
            wizc::execution::ExecutionProfile::default(),
            "waiting\n",
            "panic: every task is blocked: the program cannot make progress\n  --> main.wzi:41:9\n  in main at main.wzi:34:1\nsuppressed panic: child\n  --> main.wzi:24:5\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-17.wzi"
            ),
            wizc::execution::ExecutionProfile::default(),
            "waiting\nclosed child\nclosed outer\n",
            "panic: every task is blocked: the program cannot make progress\n  --> main.wzi:25:5\n  in main at main.wzi:22:1\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-18.wzi"
            ),
            wizc::execution::ExecutionProfile::default(),
            "waiting free\nwaiting stuck\nsending\nreceived free\n",
            "panic: every task is blocked: the program cannot make progress\n  --> main.wzi:58:5\n  in main at main.wzi:55:1\nsuppressed panic: boom\n  --> main.wzi:52:5\nsuppressed panic: sent\n  --> main.wzi:25:13\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-19.wzi"
            ),
            depth(16),
            "waiting\nclosed local\nsending\n",
            "panic: every task is blocked: the program cannot make progress\n  --> main.wzi:66:5\n  in main at main.wzi:63:1\nsuppressed resource limit reached: guest-call-depth (limit 16, attempted 17)\n  --> main.wzi:49:28\nsuppressed panic: late\n  --> main.wzi:29:13\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-20.wzi"
            ),
            wizc::execution::ExecutionProfile::default(),
            "closed local\nclosed child\nclosed outer\n",
            "panic: every task is blocked: the program cannot make progress\n  --> main.wzi:28:22\n  in main at main.wzi:22:1\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-21.wzi"
            ),
            wizc::execution::ExecutionProfile::default(),
            "closed local\nclosed child\nclosed outer\n",
            "panic: every task is blocked: the program cannot make progress\n  --> main.wzi:29:17\n  in main at main.wzi:22:1\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-22.wzi"
            ),
            wizc::execution::ExecutionProfile::default(),
            "waiting\nblocking\n",
            "panic: every task is blocked: the program cannot make progress\n  --> main.wzi:38:5\n  in main at main.wzi:34:1\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-23.wzi"
            ),
            wizc::execution::ExecutionProfile::default(),
            "waiting\nclosed a\n",
            "panic: root\n  --> main.wzi:61:13\n  in main at main.wzi:51:1\nsuppressed panic: every task is blocked: the program cannot make progress\n  --> main.wzi:61:13\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-24.wzi"
            ),
            wizc::execution::ExecutionProfile::default(),
            "z waiting\nw waiting\nclosed local\nreleasing\nz received\nclosed x-note\n",
            "panic: root\n  --> main.wzi:93:9\n  in main at main.wzi:85:1\nsuppressed panic: every task is blocked: the program cannot make progress\n  --> main.wzi:93:9\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-25.wzi"
            ),
            wizc::execution::ExecutionProfile::default(),
            "waiting\nclosed local\nsending\nreceived\nclosed result\n",
            "panic: every task is blocked: the program cannot make progress\n  --> main.wzi:72:5\n  in main at main.wzi:69:1\nsuppressed panic: mid\n  --> main.wzi:65:9\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-26.wzi"
            ),
            wizc::execution::ExecutionProfile::default(),
            "waiting\nclosed local\nsending\nreturned\n",
            "panic: every task is blocked: the program cannot make progress\n  --> main.wzi:67:5\n  in main at main.wzi:63:1\nsuppressed panic: mid\n  --> main.wzi:59:9\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-27.wzi"
            ),
            wizc::execution::ExecutionProfile::default(),
            "sending\n",
            "panic: root\n  --> main.wzi:54:5\n  in main at main.wzi:50:1\nsuppressed panic: x\n  --> main.wzi:35:17\n",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-28.wzi"
            ),
            wizc::execution::ExecutionProfile::default(),
            "closed released\n",
            "panic: root\n  --> main.wzi:56:5\n  in main at main.wzi:54:1\nsuppressed panic: x\n  --> main.wzi:37:17\nsuppressed panic: every task is blocked: the program cannot make progress\n  --> main.wzi:37:17\n",
        ),
    ] {
        for (backend, launched) in vm_and_native(backends::launch_everywhere_with(source, profile))
        {
            assert_eq!(
                launched.stdout, expected,
                "{backend}: {:?}",
                launched.failure
            );
            assert_eq!(launched.code, 1, "{backend} status");
            assert_eq!(launched.failure.as_deref(), Some(failure), "{backend}");
        }
    }
}
