use wizc::project;
use wizc::runtime::{RuntimeDriver, SimulationDriver};
use wizc::vm::fault_matrix::MatrixOptions;
use wizc::vm::{self, Vm};

#[test]
fn bounded_execution_unwinds_resources_and_retains_cleanup_failure() {
    for (source, cleanup_fails) in [
        (
            include_str!("fixtures/embedded/programs/coverage/fault_cleanup.wzi"),
            false,
        ),
        (
            include_str!("fixtures/embedded/programs/coverage/cleanup_failure.wzi"),
            true,
        ),
    ] {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            checked.module_tables()[0].diagnostics.is_empty(),
            "{:?}",
            checked.module_tables()[0].diagnostics
        );
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = vm::compile(&checked, &units).unwrap();
        let mut driver = SimulationDriver::new(41);
        let (failure, refusal) = {
            let mut machine = Vm::new(&program, &checked, &mut driver).unwrap();
            machine
                .bound_matrix(MatrixOptions {
                    steps_per_phase: 100,
                })
                .unwrap();
            let failure = machine.call_test(0).unwrap_err();
            (failure, machine.matrix_refusal().cloned().unwrap())
        };
        driver.finish();
        assert_eq!(refusal.code, "matrix-execution-limit");
        assert!(!refusal.cleanup_incomplete);
        assert_eq!(driver.stdout, "closed loop\n");
        assert_eq!(
            failure
                .suppressed
                .iter()
                .any(|failure| failure.message == "cleanup failed"),
            cleanup_fails
        );
    }
}

#[test]
fn cleanup_and_retries_have_a_finite_harness_bound() {
    for (source, test, unfinished) in [
        (
            include_str!("fixtures/embedded/programs/coverage/cleanup_failure.wzi"),
            1,
            true,
        ),
        (
            include_str!("fixtures/embedded/programs/coverage/cleanup_failure.wzi"),
            2,
            true,
        ),
        (
            include_str!("fixtures/embedded/programs/coverage/fault_occurrences.wzi"),
            1,
            false,
        ),
    ] {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            checked.module_tables()[0].diagnostics.is_empty(),
            "{:?}",
            checked.module_tables()[0].diagnostics
        );
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = vm::compile(&checked, &units).unwrap();
        let report = vm::fault_matrix::run(
            &program,
            &checked,
            &units,
            vm::fault_matrix::MatrixRequest {
                test,
                seed: 41,
                profile: Default::default(),
                world: &Default::default(),
                options: MatrixOptions {
                    steps_per_phase: 200,
                },
                assess_publication: None,
            },
        )
        .unwrap();
        assert!(!report.execution_replay_complete);
        let baseline = &report.baseline;
        assert_eq!(baseline.replay_divergence, None);
        let refusal = baseline.facts.refusal.as_ref().unwrap();
        assert_eq!(refusal.cleanup_incomplete, unfinished);
        assert_eq!(!refusal.unfinished_bodies.is_empty(), unfinished);
        assert!(
            baseline.facts.quota.ordinary_steps + baseline.facts.quota.cleanup_steps
                <= baseline.facts.quota.maximum_total_steps
        );
        if unfinished {
            assert_eq!(baseline.facts.stdout, "cleanup entered\n");
            assert_eq!(baseline.facts.quota.cleanup_steps, 200);
        }
        if test == 2 {
            let worker = program
                .bodies()
                .iter()
                .position(|body| body.name == "parked_cleanup")
                .unwrap() as u32;
            assert_eq!(
                refusal
                    .unfinished_bodies
                    .iter()
                    .filter(|body| **body == worker)
                    .count(),
                2,
                "active and parked owned cleanup activations remain unfinished"
            );
        }
    }
}

#[test]
fn every_reachable_host_occurrence_gets_one_fresh_fault_and_independent_replay() {
    let source = include_str!("fixtures/embedded/programs/coverage/fault_occurrences.wzi");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let world = Default::default();
    let request = vm::fault_matrix::MatrixRequest {
        test: 0,
        seed: 41,
        profile: Default::default(),
        world: &world,
        options: MatrixOptions::default(),
        assess_publication: None,
    };
    let report = vm::fault_matrix::run(&program, &checked, &units, request).unwrap();
    assert_eq!(
        report,
        vm::fault_matrix::run(&program, &checked, &units, request).unwrap()
    );
    assert!(report.execution_replay_complete);
    assert_eq!(report.cases.len(), 2);
    for (index, case) in report.cases.iter().enumerate() {
        assert_eq!(case.target.as_ref().unwrap().occurrence, index as u64 + 1);
        assert_eq!(case.facts.applied_faults, 1);
        assert_eq!(
            case.facts
                .host_occurrences
                .iter()
                .filter(|site| site.injected)
                .count(),
            1
        );
        assert_eq!(case.facts.files["a"], "one");
        assert_eq!(case.facts, case.replay);
        assert!(!case.publication_assessment.assessed);
    }
}

#[test]
fn supplied_publication_contract_checks_post_failure_writes_only() {
    use vm::fault_matrix::{CaseFacts, SimulationWorld};
    use wizc::runtime::HostRequest;
    fn assess(facts: &CaseFacts) -> Vec<String> {
        let mut prerequisite_failed = false;
        let mut violations = Vec::new();
        for occurrence in &facts.host_occurrences {
            match &occurrence.request {
                HostRequest::ReadText { path } if path == "/input" => {
                    prerequisite_failed |= occurrence.error.is_some();
                }
                HostRequest::WriteText { path, .. }
                    if path == "/published"
                        && prerequisite_failed
                        && occurrence.error.is_none() =>
                {
                    violations.push("published after a failed prerequisite".to_string());
                }
                _ => {}
            }
        }
        violations
    }
    let source = include_str!("fixtures/embedded/programs/coverage/fault_publication.wzi");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked.module_tables()[0].diagnostics.is_empty(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let world = SimulationWorld::from_json(r#"{"files":{"/input":"data"}}"#).unwrap();
    for (test, complete) in [(0, true), (1, false), (2, true)] {
        let report = vm::fault_matrix::run(
            &program,
            &checked,
            &units,
            vm::fault_matrix::MatrixRequest {
                test,
                seed: 41,
                profile: Default::default(),
                world: &world,
                options: MatrixOptions::default(),
                assess_publication: Some(assess),
            },
        )
        .unwrap();
        assert!(report.execution_replay_complete);
        assert_eq!(report.complete, complete);
        assert!(
            report
                .cases
                .iter()
                .all(|case| case.publication_assessment.assessed)
        );
        if test == 1 {
            assert_eq!(report.cases[0].publication_assessment.violations.len(), 1);
            assert!(report.cases[0].execution_replay_complete);
            assert!(
                report.cases[0]
                    .incomplete_reasons
                    .iter()
                    .any(|reason| reason == "publication-contract-violation")
            );
            assert_eq!(
                report.cases[0].facts.post_fault_file_changes[0].path,
                "/published"
            );
        }
        if test == 2 {
            let case = report
                .cases
                .iter()
                .find(|case| {
                    matches!(
                        &case.target.as_ref().unwrap().request,
                        HostRequest::ReadText { .. }
                    )
                })
                .unwrap();
            assert_eq!(
                case.facts.fault_files.as_ref().unwrap()["/authorized"],
                "before"
            );
            assert_eq!(case.facts.files["/authorized"], "before");
            assert!(case.publication_assessment.violations.is_empty());
        }
    }
}

#[test]
fn publication_assertions_keep_guest_failure_separate_from_replay_completion() {
    use vm::fault_matrix::SimulationWorld;
    use wizc::runtime::HostRequest;

    let source =
        include_str!("fixtures/embedded/programs/coverage/fault_publication_assertions.wzi");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let world = SimulationWorld::from_json(r#"{"files":{"input":"data"}}"#).unwrap();
    for test in [0, 1] {
        let report = vm::fault_matrix::run(
            &program,
            &checked,
            &units,
            vm::fault_matrix::MatrixRequest {
                test,
                seed: 47,
                profile: Default::default(),
                world: &world,
                options: MatrixOptions::default(),
                assess_publication: None,
            },
        )
        .unwrap();
        assert!(report.execution_replay_complete && report.complete);
        assert!(report.baseline.facts.failure.is_none());
        let case = report
            .cases
            .iter()
            .find(|case| {
                matches!(
                    &case.target.as_ref().unwrap().request,
                    HostRequest::ReadText { path } if path == "input"
                )
            })
            .unwrap();
        assert_eq!(case.facts, case.replay);
        assert!(!case.publication_assessment.assessed);
        if test == 0 {
            assert!(case.facts.failure.is_none());
            assert!(!case.facts.files.contains_key("published"));
        } else {
            let failure = case.facts.failure.as_ref().unwrap();
            assert!(failure.message.contains("assertion failed"));
            assert_eq!(
                &source[failure.span.start as usize..failure.span.end as usize],
                "assert (!published || prerequisite)"
            );
            let wire = serde_json::to_value(&case.facts).unwrap();
            assert_eq!(wire["failure"], failure.to_json());
            assert_eq!(case.facts.files["published"], "data");
            assert!(
                case.facts
                    .post_fault_file_changes
                    .iter()
                    .any(|change| change.path == "published")
            );
        }
    }
}

#[test]
fn nested_guest_filesystem_and_mutable_worlds_replay_actual_state() {
    let source = include_str!("fixtures/embedded/programs/coverage/simulation_inputs.wzi");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked.module_tables()[0].diagnostics.is_empty(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let world = vm::fault_matrix::SimulationWorld::from_json(
        r#"{"files":{"/work/nested/a":"value"},"stdin":["first","remaining"],"nowMs":17}"#,
    )
    .unwrap();
    for test in [0, 1] {
        let report = vm::fault_matrix::run(
            &program,
            &checked,
            &units,
            vm::fault_matrix::MatrixRequest {
                test,
                seed: 41,
                profile: Default::default(),
                world: &world,
                options: MatrixOptions::default(),
                assess_publication: None,
            },
        )
        .unwrap();
        assert!(report.execution_replay_complete, "{report:?}");
        assert_eq!(report.baseline.facts, report.baseline.replay);
        if test == 0 {
            assert_eq!(report.baseline.facts.files["/work/nested/a"], "value");
            assert_eq!(report.baseline.facts.files["/work/new"], "valid");
            assert!(!report.baseline.facts.files.contains_key("/work"));
            assert!(!report.baseline.facts.files.contains_key("/missing/child"));
        } else {
            assert!(report.baseline.facts.stdin.is_empty());
            assert_eq!(report.baseline.facts.now_ms, 25);
            let case = report
                .cases
                .iter()
                .find(|case| {
                    matches!(
                        case.target.as_ref().unwrap().request,
                        wizc::runtime::HostRequest::ReadText { .. }
                    )
                })
                .unwrap();
            assert_eq!(case.facts.fault_stdin.as_ref().unwrap(), &["remaining"]);
            assert_eq!(case.facts.fault_now_ms, Some(22));
            assert!(case.facts.stdin.is_empty());
            assert_eq!(case.facts.now_ms, 25);
            assert_eq!(case.facts, case.replay);
        }
    }
}

#[test]
fn all_six_host_errors_keep_driver_outcomes_distinct_from_guest_mapping() {
    let source = include_str!("fixtures/embedded/programs/coverage/host_errors.wzi");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let world = vm::fault_matrix::SimulationWorld::from_json(
        r#"{"files":{"/input":"data"},"stdin":["line"]}"#,
    )
    .unwrap();
    let report = vm::fault_matrix::run(
        &program,
        &checked,
        &units,
        vm::fault_matrix::MatrixRequest {
            test: 0,
            seed: 29,
            profile: Default::default(),
            world: &world,
            options: Default::default(),
            assess_publication: None,
        },
    )
    .unwrap();
    assert!(report.complete);
    assert_eq!(report.cases.len(), 6);
    assert_eq!(report.baseline.facts.coverage.host_outcomes.len(), 6);
    for case in &report.cases {
        assert!(case.complete, "{:?}", case.incomplete_reasons);
        let target = case.target.as_ref().unwrap();
        let observed = case
            .facts
            .coverage
            .host_outcomes
            .iter()
            .find(|outcome| {
                outcome.request == target.request
                    && matches!(outcome.result, vm::coverage::HostResult::Error { .. })
            })
            .unwrap();
        assert!(
            case.facts
                .coverage
                .failures
                .iter()
                .any(|site| site.body == observed.anchor.body
                    && site.kind == "hostError"
                    && site.counts.failed_boundaries == 1)
        );
        if matches!(target.request, wizc::runtime::HostRequest::ReadLine) {
            assert!(
                case.facts
                    .failure
                    .as_ref()
                    .unwrap()
                    .message
                    .contains("stdin failed")
            );
            assert_eq!(case.facts.stdin, ["line"]);
        }
        assert_eq!(case.facts, case.replay);
        assert!(!case.publication_assessment.assessed);
    }
}

#[test]
fn cleanup_failures_and_case_limits_report_actual_lifecycle_and_quiescence() {
    let source = include_str!("fixtures/embedded/programs/coverage/cleanup_failure.wzi");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    for test in 0..3 {
        let report = vm::fault_matrix::run(
            &program,
            &checked,
            &units,
            vm::fault_matrix::MatrixRequest {
                test,
                seed: 41,
                profile: Default::default(),
                world: &Default::default(),
                options: MatrixOptions {
                    steps_per_phase: 200,
                },
                assess_publication: None,
            },
        )
        .unwrap();
        assert!(!report.complete);
        let facts = &report.baseline.facts;
        assert!(facts.coverage.origin_errors.is_empty());
        assert!(
            report
                .baseline
                .incomplete_reasons
                .iter()
                .any(|reason| reason == "matrix-execution-limit")
        );
        if test == 0 {
            assert!(facts.coverage.cleanup_complete);
            assert!(facts.coverage.unfinished_bodies.is_empty());
            assert_eq!(facts.coverage.cleanups.len(), 1);
            let cleanup = &facts.coverage.cleanups[0];
            assert!(cleanup.entered && !cleanup.completed);
            assert_eq!(cleanup.failed.as_deref(), Some("cleanup failed"));
            assert_eq!(cleanup.mode, vm::coverage::CleanupMode::Unwind);
        } else {
            assert!(!facts.coverage.cleanup_complete);
            assert!(!facts.coverage.unfinished_bodies.is_empty());
            assert!(
                facts.coverage.cleanups.iter().any(|cleanup| cleanup.entered
                    && !cleanup.completed
                    && cleanup.failed.is_none())
            );
            assert_eq!(
                facts.refusal.as_ref().unwrap().unfinished_bodies,
                facts.coverage.unfinished_bodies
            );
            if test == 2 {
                assert!(facts.coverage.unfinished_bodies.len() >= 3);
            }
        }
        assert_eq!(facts, &report.baseline.replay);
    }
}
