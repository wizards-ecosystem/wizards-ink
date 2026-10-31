//! Process termination is structured unwind, returned as data by both runtimes.

use wizc::authority::Launch;
use wizc::interp::{self, ModuleUnit, RunOutcome};
use wizc::project::{self, ModuleData};
use wizc::runtime::{RuntimeDriver, SimulationDriver};

#[derive(PartialEq, Eq, Debug)]
struct Observation {
    outcome: RunOutcome,
    stdout: String,
    stderr: String,
    exits: Vec<u8>,
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|module| module.unit()).collect()
}

fn checked(source: &str) -> (Vec<ModuleData>, wizc::check::Checked) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    assert!(
        modules[0].syntax_diagnostics().is_empty(),
        "{:?}",
        modules[0].syntax_diagnostics()
    );
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    (modules, checked)
}

fn observed(driver: SimulationDriver, outcome: RunOutcome) -> Observation {
    let exits = driver.requested_exits().to_vec();
    Observation {
        outcome,
        stdout: driver.stdout,
        stderr: driver.stderr,
        exits,
    }
}

fn both(source: &str) -> (Observation, Observation) {
    let (modules, checked) = checked(source);
    let units = units(&modules);
    let mut tree_driver = SimulationDriver::new(7);
    let tree_outcome = interp::run_main_with_driver(
        &checked,
        &units,
        &Launch::unflagged(&checked),
        &mut tree_driver,
    );
    let mut vm_driver = SimulationDriver::new(7);
    let vm_outcome = wizc::vm::run_main_with_driver(
        &checked,
        &units,
        &Launch::unflagged(&checked),
        &mut vm_driver,
    );
    (
        observed(tree_driver, tree_outcome),
        observed(vm_driver, vm_outcome),
    )
}

fn same(source: &str) -> Observation {
    let (tree, vm) = both(source);
    assert_eq!(tree, vm);
    tree
}

#[test]
fn exit_codes_are_exact_and_out_of_range_values_panic() {
    for (code, source) in [
        (
            0,
            include_str!(
                "fixtures/embedded/programs/termination/exit_codes_are_exact_and_out_of_range_values_panic-01.wzi"
            ),
        ),
        (
            1,
            include_str!(
                "fixtures/embedded/programs/termination/exit_codes_are_exact_and_out_of_range_values_panic-02.wzi"
            ),
        ),
        (
            255,
            include_str!(
                "fixtures/embedded/programs/termination/exit_codes_are_exact_and_out_of_range_values_panic-03.wzi"
            ),
        ),
    ] {
        let observed = same(source);
        assert_eq!(observed.outcome.code, code as u8);
        assert!(observed.outcome.failure.is_none());
        assert_eq!(observed.exits, [code as u8]);
    }

    for (code, source) in [
        (
            -1,
            include_str!(
                "fixtures/embedded/programs/termination/exit_codes_are_exact_and_out_of_range_values_panic-04.wzi"
            ),
        ),
        (
            256,
            include_str!(
                "fixtures/embedded/programs/termination/exit_codes_are_exact_and_out_of_range_values_panic-05.wzi"
            ),
        ),
    ] {
        let observed = same(source);
        assert_eq!(observed.outcome.code, 1);
        assert!(
            observed
                .outcome
                .failure
                .as_deref()
                .is_some_and(|failure| failure.contains(&format!("invalid exit code {code}")))
        );
        assert!(observed.exits.is_empty());
    }
}

#[test]
fn entry_results_are_host_outcomes() {
    let ok = same(include_str!(
        "fixtures/embedded/programs/termination/a_main_result_maps_to_the_process_protocol-01.wzi"
    ));
    assert_eq!(ok.outcome.code, 0);
    assert!(ok.stderr.is_empty());
    assert!(ok.exits.is_empty());

    let error = same(include_str!(
        "fixtures/embedded/programs/termination/a_main_result_maps_to_the_process_protocol-02.wzi"
    ));
    assert_eq!(error.outcome.code, 1);
    assert!(error.outcome.failure.is_none());
    assert_eq!(error.outcome.entry_error.as_deref(), Some("problem"));
    assert!(error.stderr.is_empty());
    assert!(error.exits.is_empty());

    let explicit_stderr = same(include_str!(
        "fixtures/embedded/programs/termination/entry_results_are_host_outcomes-01.wzi"
    ));
    assert_eq!(explicit_stderr.outcome.code, 1);
    assert_eq!(
        explicit_stderr.outcome.entry_error.as_deref(),
        Some("problem")
    );
    assert!(explicit_stderr.outcome.failure.is_none());
    assert_eq!(explicit_stderr.stderr, "guest:");
    assert!(explicit_stderr.exits.is_empty());
}

#[test]
fn convenience_runners_return_the_entry_error_not_guest_stderr() {
    let source = include_str!(
        "fixtures/embedded/programs/termination/entry_results_are_host_outcomes-01.wzi"
    );
    let (modules, checked) = checked(source);
    let units = units(&modules);
    let mut walked = Vec::new();
    let walk = interp::run_main(
        &checked,
        &units,
        Vec::new(),
        interp::eval::TEST_SEED,
        &mut walked,
    );
    let mut compiled = Vec::new();
    let bytecode = wizc::vm::run_main(
        &checked,
        &units,
        Vec::new(),
        interp::eval::TEST_SEED,
        &mut compiled,
    );
    assert_eq!(walk, Err("problem".to_string()));
    assert_eq!(bytecode, walk);
    assert!(walked.is_empty() && compiled.is_empty());
}

#[test]
fn root_exit_closes_every_live_resource_before_returning() {
    let observed = same(include_str!(
        "fixtures/embedded/programs/termination/root_exit_closes_every_live_resource_before_returning-01.wzi"
    ));
    assert_eq!(observed.outcome.code, 7);
    assert!(observed.outcome.failure.is_none());
    assert_eq!(observed.stdout, "closed second\nclosed first\n");
    assert_eq!(observed.exits, [7]);
}

#[test]
fn exit_during_a_later_operand_cleans_an_owned_temporary() {
    let observed = same(include_str!(
        "fixtures/embedded/programs/termination/exit_during_a_later_operand_cleans_an_owned_temporary-01.wzi"
    ));
    assert_eq!(observed.outcome.code, 7);
    assert!(observed.outcome.failure.is_none());
    assert_eq!(observed.stdout, "closed operand\n");
    assert_eq!(observed.exits, [7]);
}

#[test]
fn the_first_exit_wins_and_cleanup_exits_do_not_skip_later_cleanup() {
    let observed = same(include_str!(
        "fixtures/embedded/programs/termination/the_first_exit_wins_and_cleanup_exits_do_not_skip_later_cleanup-01.wzi"
    ));
    assert_eq!(observed.outcome.code, 7);
    assert_eq!(observed.stdout, "closed second\nclosed first\n");
    assert_eq!(observed.exits, [7, 9, 9]);
    let failure = observed
        .outcome
        .failure
        .expect("suppressed exits are reported");
    assert_eq!(
        failure.matches("suppressed exit(9)").count(),
        2,
        "{failure}"
    );
}

#[test]
fn cleanup_failure_upgrades_success_but_preserves_a_nonzero_exit() {
    let success = same(include_str!(
        "fixtures/embedded/programs/termination/cleanup_failure_upgrades_success_but_preserves_a_nonzero_exit-01.wzi"
    ));
    assert_eq!(success.outcome.code, 1);
    assert_eq!(success.stdout, "closed value\n");
    assert!(
        success
            .outcome
            .failure
            .as_deref()
            .is_some_and(|failure| failure.contains("suppressed panic: cleanup failed"))
    );

    let failed = same(include_str!(
        "fixtures/embedded/programs/termination/cleanup_failure_upgrades_success_but_preserves_a_nonzero_exit-02.wzi"
    ));
    assert_eq!(failed.outcome.code, 4);
    assert_eq!(failed.stdout, "closed value\n");
    assert!(failed.outcome.failure.is_some());
}

#[test]
fn an_exit_from_a_spawned_task_unwinds_the_whole_machine() {
    let source = include_str!(
        "fixtures/embedded/programs/termination/an_exit_from_a_spawned_task_unwinds_the_whole_machine-01.wzi"
    );
    let (modules, checked) = checked(source);
    let units = units(&modules);
    let mut driver = SimulationDriver::new(11);
    let outcome =
        wizc::vm::run_main_with_driver(&checked, &units, &Launch::unflagged(&checked), &mut driver);
    assert_eq!(outcome.code, 6);
    assert!(outcome.failure.is_none(), "{:?}", outcome.failure);
    assert_eq!(driver.requested_exits(), [6]);
    for name in ["stopping", "waiting", "root"] {
        assert!(
            driver.stdout.contains(&format!("closed {name}\n")),
            "{}",
            driver.stdout
        );
    }
}

#[test]
fn termination_closes_an_inflight_inout_resource_without_writeback() {
    let observed = same(include_str!(
        "fixtures/embedded/programs/termination/termination_closes_an_inflight_inout_resource_without_writeback-01.wzi"
    ));
    assert_eq!(observed.outcome.code, 7);
    assert!(observed.outcome.failure.is_none());
    assert_eq!(observed.stdout, "closed renamed\n");
    assert_eq!(observed.exits, [7]);
}
