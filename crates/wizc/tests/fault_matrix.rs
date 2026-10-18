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
                    ..Default::default()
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
                    ..Default::default()
                },
                assess_publication: None,
            },
        )
        .unwrap()
        .report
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
    let report = vm::fault_matrix::run(&program, &checked, &units, request)
        .unwrap()
        .report
        .unwrap();
    assert_eq!(
        report,
        vm::fault_matrix::run(&program, &checked, &units, request)
            .unwrap()
            .report
            .unwrap()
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
        assert!(case.uncovered);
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
        .unwrap()
        .report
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
        .unwrap()
        .report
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
        .unwrap()
        .report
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
    .unwrap()
    .report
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
                    ..Default::default()
                },
                assess_publication: None,
            },
        )
        .unwrap()
        .report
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
            assert!(facts.coverage.observations.iter().any(|observation| {
                observation.phase == "cleanupFailed" && observation.outcome == "failed"
            }));
            let failed_site = facts
                .coverage
                .failures
                .iter()
                .find(|site| site.kind == "cleanup" && site.counts.failed())
                .expect("the failed cleanup site");
            assert!(failed_site.counts.failed_boundaries > 0);
            let summary = facts
                .coverage
                .failure_kinds
                .iter()
                .find(|summary| summary.kind == "cleanup")
                .unwrap();
            assert!(summary.failed >= 1);
        } else {
            assert!(
                report
                    .baseline
                    .incomplete_reasons
                    .iter()
                    .any(|reason| reason == "cleanup-incomplete")
            );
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

fn aggregate_modules() -> (Vec<project::ModuleData>, wizc::check::Checked) {
    let source = include_str!("fixtures/embedded/programs/coverage/fault_matrix_aggregate.wzi");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    (modules, checked)
}

#[test]
fn aggregate_case_admission_preserves_exact_targets_and_a_completed_prefix() {
    use vm::fault_matrix::{AggregateReason, MatrixRequest};
    let (modules, checked) = aggregate_modules();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let world = Default::default();
    for cap in [0, 3, 4] {
        let outcome = vm::fault_matrix::run(
            &program,
            &checked,
            &units,
            MatrixRequest {
                test: 0,
                seed: 41,
                profile: Default::default(),
                world: &world,
                options: MatrixOptions {
                    max_fault_cases: cap,
                    ..Default::default()
                },
                assess_publication: None,
            },
        )
        .unwrap();
        let report = outcome.report.unwrap();
        assert_eq!(report.baseline.facts.host_occurrences.len(), 4);
        assert_eq!(report.cases.len(), cap as usize);
        assert_eq!(outcome.usage.admitted_cases, cap);
        assert_eq!(outcome.usage.completed_cases, cap);
        assert_eq!(report.complete, cap == 4);
        assert_eq!(report.execution_replay_complete, cap == 4);
        for (index, case) in report.cases.iter().enumerate() {
            let target = case.target.as_ref().unwrap();
            assert_eq!(
                (target.index, target.occurrence),
                (index as u64, index as u64 + 1)
            );
            assert!(
                matches!(&target.request, wizc::runtime::HostRequest::ListDirectory { path } if path == "/")
            );
            assert_eq!(case.facts.host_occurrences.len(), 4);
            assert_eq!(case.facts.applied_faults, 1);
            assert!(case.facts.failure.is_none());
            assert_eq!(case.facts, case.replay);
            assert!(!case.publication_assessment.assessed);
        }
        if cap < 4 {
            let refusal = outcome.refusal.unwrap();
            assert_eq!(refusal.reason, AggregateReason::CaseLimit);
            assert_eq!(refusal.seed, 41);
            assert_eq!(refusal.target_index, Some(cap));
            assert_eq!(refusal.occurrence, Some(cap + 1));
            assert_eq!(refusal.known_targets, Some(4));
            assert_eq!(refusal.completed_pairs, cap as usize);
            assert!(outcome.interrupted.is_none());
        } else {
            assert!(outcome.refusal.is_none());
        }
    }
    let pure = vm::fault_matrix::run(
        &program,
        &checked,
        &units,
        MatrixRequest {
            test: 2,
            seed: 41,
            profile: Default::default(),
            world: &world,
            options: MatrixOptions {
                max_fault_cases: 0,
                ..Default::default()
            },
            assess_publication: None,
        },
    )
    .unwrap();
    assert!(pure.report.unwrap().complete);
    assert!(pure.refusal.is_none());
    assert_eq!(pure.usage.admitted_cases, 0);
}

#[test]
fn selected_matrices_share_case_and_storage_owners_without_hiding_ordinary_results() {
    use vm::fault_matrix::{AggregatePhase, AggregateReason};
    let (modules, checked) = aggregate_modules();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    for (cap, pairs) in [(4, 0), (11, 7)] {
        let outcome = vm::run_tests_observed(
            &checked,
            &units,
            41,
            None,
            Default::default(),
            Some((
                &Default::default(),
                MatrixOptions {
                    max_fault_cases: cap,
                    ..Default::default()
                },
            )),
        )
        .unwrap();
        assert_eq!(outcome.outcome.tests.len(), 3);
        assert_eq!(outcome.outcome.passed(), 3);
        assert!(
            outcome
                .outcome
                .tests
                .iter()
                .all(|test| test.output.is_empty() && test.failure_detail.is_none())
        );
        assert_eq!(outcome.matrices.len(), 2);
        assert!(outcome.matrices[0].matrix.complete);
        assert_eq!(outcome.matrices[0].matrix.cases.len(), 4);
        assert_eq!(outcome.matrices[1].matrix.cases.len(), pairs);
        let refusal = outcome.matrix_refusal.unwrap();
        assert_eq!(refusal.reason, AggregateReason::CaseLimit);
        assert_eq!(refusal.test, 1);
        assert_eq!(refusal.pending_tests, 1);
        assert_eq!(refusal.known_targets, Some(8));
        assert_eq!(refusal.completed_pairs, pairs);
        assert_eq!(refusal.target_index, Some(pairs as u64));
        assert_eq!(refusal.occurrence, Some(pairs as u64 + 1));
        assert_eq!(outcome.matrix_usage.unwrap().completed_cases, cap);
    }
    let refused = vm::run_tests_observed(
        &checked,
        &units,
        41,
        None,
        Default::default(),
        Some((
            &Default::default(),
            MatrixOptions {
                max_report_bytes: 1,
                ..Default::default()
            },
        )),
    )
    .unwrap();
    assert_eq!(refused.outcome.passed(), 3);
    assert!(
        refused
            .outcome
            .tests
            .iter()
            .all(|test| test.output.is_empty() && test.failure_detail.is_none())
    );
    assert!(refused.matrices.is_empty());
    assert!(refused.matrix_interrupted.is_none());
    let refusal = refused.matrix_refusal.unwrap();
    assert_eq!(refusal.reason, AggregateReason::ReportBytes);
    assert_eq!(refusal.phase, AggregatePhase::ReportAdmission);
    assert_eq!(refusal.pending_tests, 2);
    assert_eq!(refusal.known_targets, None);
    assert_eq!(refusal.usage.report_bytes, 0);
    assert_eq!(refusal.usage.ordinary_steps, 0);
    assert_eq!(refusal.usage.cleanup_steps, 0);
    assert_eq!(refusal.usage.admitted_cases, 0);
}

#[test]
fn verifier_admitted_success_trace_has_exact_aggregate_work_and_refuses_one_under() {
    use vm::code::Op;
    use vm::fault_matrix::{AggregatePhase, AggregateReason, MatrixRequest};
    let (modules, checked) = aggregate_modules();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let (body_id, body) = program
        .bodies()
        .iter()
        .enumerate()
        .find(|(_, body)| body.name.contains("pure success"))
        .unwrap();
    let mut pc = 0;
    let mut booleans = vec![None; body.registers as usize];
    let mut trace = Vec::new();
    loop {
        trace.push(pc as u32);
        match body.code[pc] {
            Op::Bool(register, value) => booleans[register as usize] = Some(value),
            Op::Unit(_) | Op::Release(_) | Op::Cleanup(_, _) => {}
            Op::Jump(next) => {
                pc = next as usize;
                continue;
            }
            Op::JumpIfTrue(register, next) if booleans[register as usize] == Some(true) => {
                pc = next as usize;
                continue;
            }
            Op::JumpIfFalse(register, next) if booleans[register as usize] == Some(false) => {
                pc = next as usize;
                continue;
            }
            Op::JumpIfTrue(_, _) | Op::JumpIfFalse(_, _) => {}
            Op::Return(_) => break,
            other => panic!("unexpected pure-success reference instruction: {other:?}"),
        }
        pc += 1;
        assert!(trace.len() <= body.code.len());
    }
    let expected = 2 * trace.len() as u64;
    let world = Default::default();
    for (limit, complete) in [(expected, true), (expected - 1, false)] {
        let outcome = vm::fault_matrix::run(
            &program,
            &checked,
            &units,
            MatrixRequest {
                test: 2,
                seed: 41,
                profile: Default::default(),
                world: &world,
                options: MatrixOptions {
                    aggregate_steps_per_phase: limit,
                    ..Default::default()
                },
                assess_publication: None,
            },
        )
        .unwrap();
        assert_eq!(outcome.usage.ordinary_steps, limit);
        assert_eq!(outcome.usage.cleanup_steps, 0);
        if complete {
            let report = outcome.report.unwrap();
            assert!(report.complete);
            assert_eq!(report.baseline.facts, report.baseline.replay);
            assert_eq!(
                report.baseline.facts.quota.ordinary_steps,
                trace.len() as u64
            );
            for site in &report.baseline.facts.coverage.sites {
                assert_eq!(
                    site.counts.executions,
                    u64::from(site.body == body_id as u32 && trace.contains(&site.pc))
                );
            }
            assert!(outcome.refusal.is_none());
        } else {
            assert!(outcome.report.is_none());
            let refusal = outcome.refusal.unwrap();
            assert_eq!(refusal.reason, AggregateReason::OrdinarySteps);
            assert_eq!(refusal.phase, AggregatePhase::Replay);
            assert_eq!(refusal.known_targets, None);
            let interrupted = outcome.interrupted.unwrap();
            assert!(interrupted.failure.is_some());
            assert_eq!(
                interrupted.refusal.unwrap().code,
                "matrix-aggregate-ordinary-limit"
            );
            assert!(interrupted.coverage.cleanup_complete);
            assert!(interrupted.stdout.is_empty());
            assert!(interrupted.stderr.is_empty());
        }
    }
    let phase_limit = trace.len() as u64 - 1;
    let coincident = vm::fault_matrix::run(
        &program,
        &checked,
        &units,
        MatrixRequest {
            test: 2,
            seed: 41,
            profile: Default::default(),
            world: &world,
            options: MatrixOptions {
                steps_per_phase: phase_limit,
                aggregate_steps_per_phase: 2 * phase_limit,
                ..Default::default()
            },
            assess_publication: None,
        },
    )
    .unwrap();
    assert!(coincident.refusal.is_none());
    assert_eq!(coincident.usage.ordinary_steps, 2 * phase_limit);
    let baseline = coincident.report.unwrap().baseline;
    assert!(!baseline.complete && !baseline.execution_replay_complete);
    assert_eq!(baseline.facts, baseline.replay);
    assert_eq!(
        baseline.facts.refusal.unwrap().code,
        "matrix-execution-limit"
    );
}

#[test]
fn aggregate_cleanup_refusal_preserves_real_unfinished_owned_bodies() {
    use vm::fault_matrix::{AggregatePhase, AggregateReason, MatrixRequest};
    let source = include_str!("fixtures/embedded/programs/coverage/cleanup_failure.wzi");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let outcome = vm::fault_matrix::run(
        &program,
        &checked,
        &units,
        MatrixRequest {
            test: 1,
            seed: 41,
            profile: Default::default(),
            world: &Default::default(),
            options: MatrixOptions {
                steps_per_phase: 200,
                aggregate_steps_per_phase: 250,
                ..Default::default()
            },
            assess_publication: Some(|_| panic!("incomplete facts cannot be assessed")),
        },
    )
    .unwrap();
    assert!(outcome.report.is_none());
    let refusal = outcome.refusal.unwrap();
    assert_eq!(refusal.reason, AggregateReason::CleanupSteps);
    assert_eq!(refusal.phase, AggregatePhase::Replay);
    assert!(refusal.cleanup_incomplete);
    assert_eq!(outcome.usage.ordinary_steps, 250);
    assert_eq!(outcome.usage.cleanup_steps, 250);
    let facts = outcome.interrupted.unwrap();
    assert_eq!(facts.stdout, "cleanup entered\n");
    assert!(facts.stderr.is_empty());
    assert!(!facts.coverage.cleanup_complete);
    assert!(!facts.coverage.unfinished_bodies.is_empty());
    assert_eq!(
        facts.refusal.as_ref().unwrap().unfinished_bodies,
        facts.coverage.unfinished_bodies
    );
    assert_eq!(
        facts.refusal.as_ref().unwrap().code,
        "matrix-aggregate-cleanup-limit"
    );
    assert_eq!(facts.quota.ordinary_steps, 50);
    assert_eq!(facts.quota.cleanup_steps, 50);
    for body in &facts.coverage.unfinished_bodies {
        assert!(!program.bodies()[*body as usize].name.is_empty());
    }
}

fn inventory_strings(values: &[String]) -> usize {
    std::mem::size_of_val(values) + values.iter().map(String::len).sum::<usize>()
}

fn inventory_map(values: &std::collections::BTreeMap<String, String>) -> usize {
    values.len() * std::mem::size_of::<(String, String)>()
        + values
            .iter()
            .map(|(key, value)| key.len() + value.len())
            .sum::<usize>()
}

fn inventory_request(request: &wizc::runtime::HostRequest) -> usize {
    use wizc::runtime::HostRequest;
    match request {
        HostRequest::Stdout { text } | HostRequest::Stderr { text } => text.len(),
        HostRequest::ReadLine => 0,
        HostRequest::ReadText { path }
        | HostRequest::ReadBytes { path }
        | HostRequest::ListDirectory { path } => path.len(),
        HostRequest::WriteText { path, text } => path.len() + text.len(),
        HostRequest::WriteBytes { path, bytes } => path.len() + bytes.len(),
    }
}

fn inventory_panic(failure: &wizc::interp::Panic) -> usize {
    failure.message.len()
        + std::mem::size_of_val(failure.stack.as_slice())
        + failure
            .stack
            .iter()
            .map(|entry| entry.name.len())
            .sum::<usize>()
        + match &failure.cause {
            wizc::execution::FailureCause::ResourceLimit(limit) => limit.callee.name.len(),
            _ => 0,
        }
        + std::mem::size_of_val(failure.suppressed.as_slice())
        + failure
            .suppressed
            .iter()
            .map(inventory_panic)
            .sum::<usize>()
}

fn inventory_coverage(report: &vm::coverage::Report) -> usize {
    use vm::coverage::{HostResult, Report};
    let Report {
        program: _,
        sources,
        sites,
        executed_instructions: _,
        total_instructions: _,
        exercised_branch_outcomes: _,
        total_branch_outcomes: _,
        failures,
        observations,
        host_outcomes,
        cleanups,
        failure_kinds,
        cleanup_complete: _,
        origin_errors,
        unfinished_bodies,
    } = report;
    std::mem::size_of_val(sources.as_slice())
        + sources
            .iter()
            .map(|source| source.name.len() + source.path.len() + source.source.len())
            .sum::<usize>()
        + std::mem::size_of_val(sites.as_slice())
        + std::mem::size_of_val(failures.as_slice())
        + failures
            .iter()
            .map(|site| site.kind.len() + std::mem::size_of_val(site.bindings.as_slice()))
            .sum::<usize>()
        + std::mem::size_of_val(observations.as_slice())
        + observations
            .iter()
            .map(|observation| observation.phase.len() + observation.outcome.len())
            .sum::<usize>()
        + std::mem::size_of_val(host_outcomes.as_slice())
        + host_outcomes
            .iter()
            .map(|outcome| {
                inventory_request(&outcome.request)
                    + match &outcome.result {
                        HostResult::Unit => 0,
                        HostResult::Text { value } => value.len(),
                        HostResult::Bytes { value } => value.len(),
                        HostResult::Line { value } => value.as_ref().map_or(0, String::len),
                        HostResult::Directory { entries } => inventory_strings(entries),
                        HostResult::Error {
                            category,
                            message,
                            raw_os_error: _,
                        } => category.len() + message.len(),
                    }
            })
            .sum::<usize>()
        + std::mem::size_of_val(cleanups.as_slice())
        + cleanups
            .iter()
            .map(|cleanup| cleanup.failed.as_ref().map_or(0, String::len))
            .sum::<usize>()
        + std::mem::size_of_val(failure_kinds.as_slice())
        + failure_kinds
            .iter()
            .map(|kind| kind.kind.len())
            .sum::<usize>()
        + inventory_strings(origin_errors)
        + std::mem::size_of_val(unfinished_bodies.as_slice())
}

fn inventory_facts(facts: &vm::fault_matrix::CaseFacts) -> usize {
    use vm::fault_matrix::CaseFacts;
    let CaseFacts {
        failure,
        stdout,
        stderr,
        host_occurrences,
        files,
        fault_files,
        stdin,
        now_ms: _,
        fault_stdin,
        fault_now_ms: _,
        post_fault_file_changes,
        decisions,
        effects,
        requested_exits,
        applied_faults: _,
        quota: _,
        refusal,
        coverage,
    } = facts;
    failure.as_ref().map_or(0, inventory_panic)
        + stdout.len()
        + stderr.len()
        + std::mem::size_of_val(host_occurrences.as_slice())
        + host_occurrences
            .iter()
            .map(|host| {
                host.operation.len()
                    + inventory_request(&host.request)
                    + host.error.as_ref().map_or(0, String::len)
            })
            .sum::<usize>()
        + inventory_map(files)
        + fault_files.as_ref().map_or(0, inventory_map)
        + inventory_strings(stdin)
        + fault_stdin
            .as_ref()
            .map_or(0, |lines| inventory_strings(lines))
        + std::mem::size_of_val(post_fault_file_changes.as_slice())
        + post_fault_file_changes
            .iter()
            .map(|change| {
                change.path.len()
                    + change.before.as_ref().map_or(0, String::len)
                    + change.after.as_ref().map_or(0, String::len)
            })
            .sum::<usize>()
        + std::mem::size_of_val(decisions.as_slice())
        + std::mem::size_of_val(effects.as_slice())
        + effects
            .iter()
            .map(|effect| effect.operation.as_str().len())
            .sum::<usize>()
        + std::mem::size_of_val(requested_exits.as_slice())
        + refusal.as_ref().map_or(0, |refusal| {
            std::mem::size_of_val(refusal.unfinished_bodies.as_slice())
        })
        + inventory_coverage(coverage)
}

fn inventory_case(case: &vm::fault_matrix::CaseReport) -> usize {
    use vm::fault_matrix::CaseReport;
    let CaseReport {
        target,
        facts,
        replay,
        replay_divergence,
        publication_assessment,
        execution_replay_complete: _,
        uncovered: _,
        complete: _,
        incomplete_reasons,
    } = case;
    target.as_ref().map_or(0, |target| {
        target.operation.len()
            + inventory_request(&target.request)
            + target.error.as_ref().map_or(0, String::len)
    }) + inventory_facts(facts)
        + inventory_facts(replay)
        + replay_divergence.as_ref().map_or(0, String::len)
        + inventory_strings(&publication_assessment.violations)
        + inventory_strings(incomplete_reasons)
}

fn inventory_matrix(report: &vm::fault_matrix::MatrixReport) -> usize {
    use std::mem::{size_of, size_of_val};
    use vm::fault_matrix::{MatrixReport, SimulationWorld};
    let MatrixReport {
        seed: _,
        max_call_depth: _,
        options: _,
        world,
        baseline,
        cases,
        execution_replay_complete: _,
        complete: _,
    } = report;
    let SimulationWorld {
        files,
        directories,
        stdin,
        env,
        args,
        now_ms: _,
    } = world;
    size_of::<MatrixReport>()
        + inventory_map(files)
        + directories.len() * size_of::<String>()
        + directories.iter().map(String::len).sum::<usize>()
        + inventory_strings(stdin)
        + inventory_map(env)
        + inventory_strings(args)
        + inventory_case(baseline)
        + size_of_val(cases.as_slice())
        + cases.iter().map(inventory_case).sum::<usize>()
}

#[test]
fn aggregate_report_exact_and_one_under_use_the_complete_independent_owner_inventory() {
    use vm::fault_matrix::{AggregateReason, MatrixRequest, SimulationWorld};
    let source = include_str!("fixtures/embedded/programs/coverage/simulation_inputs.wzi");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let world = SimulationWorld::from_json(r#"{"files":{"work/input":"data"},"directories":["empty"],"stdin":["line","remaining"],"env":{"MODE":"test"},"args":["argument"],"nowMs":17}"#).unwrap();
    let request = MatrixRequest {
        test: 2,
        seed: 41,
        profile: Default::default(),
        world: &world,
        options: Default::default(),
        assess_publication: None,
    };
    let generous = vm::fault_matrix::run(&program, &checked, &units, request).unwrap();
    let report = generous.report.as_ref().unwrap();
    assert!(report.complete && report.execution_replay_complete);
    assert_eq!(report.baseline.facts.files["work/output"], "saved");
    assert_eq!(report.baseline.facts.stdin, ["remaining"]);
    assert_eq!(report.baseline.facts.now_ms, 22);
    assert!(!report.baseline.facts.stdout.is_empty());
    assert!(report.baseline.facts.stderr.is_empty());
    assert_eq!(
        report.cases.len(),
        report.baseline.facts.host_occurrences.len()
    );
    assert!(
        report
            .cases
            .iter()
            .any(|case| !case.facts.post_fault_file_changes.is_empty())
    );
    assert!(
        report
            .cases
            .iter()
            .any(|case| case.facts.fault_stdin.is_some())
    );
    assert!(
        report
            .cases
            .iter()
            .all(|case| !case.facts.coverage.sources.is_empty()
                && !case.facts.coverage.observations.is_empty()
                && !case.facts.coverage.host_outcomes.is_empty())
    );
    let exact_bytes = inventory_matrix(report);
    assert_eq!(generous.usage.report_bytes, exact_bytes);
    assert_eq!(generous.usage.peak_report_bytes, exact_bytes);
    let exact = vm::fault_matrix::run(
        &program,
        &checked,
        &units,
        MatrixRequest {
            options: MatrixOptions {
                max_report_bytes: exact_bytes,
                ..Default::default()
            },
            ..request
        },
    )
    .unwrap();
    assert!(exact.refusal.is_none());
    assert_eq!(exact.report.as_ref().unwrap().baseline, report.baseline);
    assert_eq!(exact.report.as_ref().unwrap().cases, report.cases);
    assert_eq!(exact.usage.report_bytes, exact_bytes);
    let limited = vm::fault_matrix::run(
        &program,
        &checked,
        &units,
        MatrixRequest {
            options: MatrixOptions {
                max_report_bytes: exact_bytes - 1,
                ..Default::default()
            },
            ..request
        },
    )
    .unwrap();
    assert_eq!(
        limited.refusal.unwrap().reason,
        AggregateReason::ReportBytes
    );
    let retained = limited.report.as_ref().map_or(0, inventory_matrix)
        + limited.interrupted.as_ref().map_or(0, |facts| {
            std::mem::size_of::<vm::fault_matrix::CaseFacts>() + inventory_facts(facts)
        });
    assert_eq!(limited.usage.report_bytes, retained);
    assert!(retained < exact_bytes);
    assert!(
        limited
            .report
            .as_ref()
            .is_none_or(|report| !report.complete && !report.execution_replay_complete)
    );
    assert!(limited.report.as_ref().is_none_or(|report| {
        report
            .cases
            .iter()
            .all(|case| !case.publication_assessment.assessed)
    }));
}

#[test]
fn aggregate_case_and_replay_work_boundaries_follow_actual_admitted_instruction_traces() {
    use vm::fault_matrix::{AggregatePhase, AggregateReason, MatrixRequest};
    let (modules, checked) = aggregate_modules();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let world = Default::default();
    let request = MatrixRequest {
        test: 0,
        seed: 41,
        profile: Default::default(),
        world: &world,
        options: Default::default(),
        assess_publication: None,
    };
    let original = vm::fault_matrix::run(&program, &checked, &units, request).unwrap();
    let report = original.report.unwrap();
    let instructions = |facts: &vm::fault_matrix::CaseFacts| {
        let count = facts
            .coverage
            .sites
            .iter()
            .map(|site| site.counts.executions)
            .sum::<u64>();
        assert_eq!(facts.quota.ordinary_steps, count);
        assert_eq!(facts.quota.cleanup_steps, 0);
        count
    };
    let baseline = instructions(&report.baseline.facts) + instructions(&report.baseline.replay);
    let first_case = instructions(&report.cases[0].facts);
    let first_replay = instructions(&report.cases[0].replay);
    let total = baseline
        + report
            .cases
            .iter()
            .map(|case| instructions(&case.facts) + instructions(&case.replay))
            .sum::<u64>();
    assert_eq!(original.usage.ordinary_steps, total);
    for (limit, phase) in [
        (baseline + first_case - 1, AggregatePhase::Case),
        (
            baseline + first_case + first_replay - 1,
            AggregatePhase::Replay,
        ),
    ] {
        let limited = vm::fault_matrix::run(
            &program,
            &checked,
            &units,
            MatrixRequest {
                options: MatrixOptions {
                    aggregate_steps_per_phase: limit,
                    ..Default::default()
                },
                ..request
            },
        )
        .unwrap();
        let refusal = limited.refusal.unwrap();
        assert_eq!(refusal.reason, AggregateReason::OrdinarySteps);
        assert_eq!(refusal.phase, phase);
        assert_eq!(refusal.target_index, Some(0));
        assert_eq!(refusal.occurrence, Some(1));
        assert_eq!(refusal.known_targets, Some(4));
        assert_eq!(refusal.completed_pairs, 0);
        assert_eq!(limited.usage.ordinary_steps, limit);
        assert_eq!(limited.usage.cleanup_steps, 0);
        let prefix = limited.report.unwrap();
        assert!(!prefix.complete && !prefix.execution_replay_complete);
        assert_eq!(prefix.baseline.facts, report.baseline.facts);
        assert_eq!(prefix.baseline.replay, report.baseline.replay);
        assert!(prefix.cases.is_empty());
        let interrupted = limited.interrupted.unwrap();
        assert_eq!(
            interrupted.refusal.as_ref().unwrap().code,
            "matrix-aggregate-ordinary-limit"
        );
        assert!(interrupted.coverage.cleanup_complete);
        assert!(interrupted.failure.is_some());
        assert!(interrupted.stdout.is_empty() && interrupted.stderr.is_empty());
    }
    let exact = vm::fault_matrix::run(
        &program,
        &checked,
        &units,
        MatrixRequest {
            options: MatrixOptions {
                aggregate_steps_per_phase: total,
                ..Default::default()
            },
            ..request
        },
    )
    .unwrap();
    assert!(exact.refusal.is_none());
    assert_eq!(exact.usage.ordinary_steps, total);
    assert_eq!(exact.report.unwrap().cases, report.cases);
}

#[test]
fn aggregate_enabled_failures_keep_typed_outcomes_cleanup_and_publication_separate() {
    use vm::fault_matrix::{MatrixRequest, SimulationWorld};
    let scenarios = [
        (
            include_str!("fixtures/embedded/programs/coverage/panic_and_assertion.wzi"),
            0,
            None,
            "",
            "",
            8_192,
        ),
        (
            include_str!("fixtures/embedded/programs/coverage/panic_and_assertion.wzi"),
            1,
            Some("assertion failed"),
            "",
            "",
            8_192,
        ),
        (
            include_str!("fixtures/embedded/programs/coverage/panic_and_assertion.wzi"),
            2,
            Some("explicit failure"),
            "",
            "",
            8_192,
        ),
        (
            include_str!("fixtures/embedded/programs/coverage/child_failure.wzi"),
            0,
            Some("child failed"),
            "closed child\n",
            "",
            8_192,
        ),
        (
            include_str!("fixtures/embedded/programs/coverage/cancellation.wzi"),
            0,
            Some("cancel sibling"),
            "shielded close completed\n",
            "",
            8_192,
        ),
        (
            include_str!("fixtures/embedded/programs/coverage/cleanup_paths.wzi"),
            1,
            Some("failed body"),
            "closed unwind\n",
            "",
            8_192,
        ),
        (
            include_str!("fixtures/embedded/programs/coverage/cleanup_paths.wzi"),
            3,
            Some("unwrap"),
            "entered 3\nentered 2\nentered 1\nentered 0\n",
            "",
            8_192,
        ),
        (
            include_str!("fixtures/embedded/programs/coverage/cleanup_paths.wzi"),
            4,
            Some("unwrap"),
            "entered 3\nentered 2\nentered 1\nentered 0\n",
            "",
            8_192,
        ),
        (
            include_str!("fixtures/embedded/programs/coverage/host_errors.wzi"),
            0,
            None,
            "stdout\n",
            "stderr",
            8_192,
        ),
        (
            include_str!("fixtures/embedded/programs/coverage/depth_limit.wzi"),
            0,
            Some("guest-call-depth"),
            "closed depth 2\nclosed depth 3\n",
            "",
            3,
        ),
    ];
    for (source, test, message, stdout, stderr, depth) in scenarios {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = vm::compile(&checked, &units).unwrap();
        let profile = wizc::execution::ExecutionOptions {
            max_call_depth: depth,
        }
        .validate()
        .unwrap();
        let mut direct_driver = SimulationDriver::with_profile(41, profile);
        let (direct_failure, direct_coverage) = {
            let mut direct =
                Vm::new_with_profile(&program, &checked, &mut direct_driver, profile).unwrap();
            direct.enable_coverage().unwrap();
            let failure = direct.call_test(test).err().map(|failure| *failure);
            (failure, direct.take_coverage(&units).unwrap().unwrap())
        };
        direct_driver.finish();
        let outcome = vm::fault_matrix::run(
            &program,
            &checked,
            &units,
            MatrixRequest {
                test,
                seed: 41,
                profile,
                world: &SimulationWorld::default(),
                options: Default::default(),
                assess_publication: None,
            },
        )
        .unwrap();
        assert!(outcome.refusal.is_none());
        let report = outcome.report.unwrap();
        assert_eq!(report.complete, message.is_none());
        assert!(report.baseline.execution_replay_complete);
        assert_eq!(report.baseline.facts, report.baseline.replay);
        let facts = &report.baseline.facts;
        assert_eq!(facts.failure, direct_failure);
        assert_eq!(facts.coverage, direct_coverage);
        assert_eq!(facts.stdout, direct_driver.stdout);
        assert_eq!(facts.stderr, direct_driver.stderr);
        assert_eq!(
            facts.files,
            direct_driver
                .files
                .iter()
                .map(|(path, bytes)| (path.clone(), String::from_utf8(bytes.clone()).unwrap()))
                .collect()
        );
        assert_eq!(facts.decisions, direct_driver.decisions());
        assert_eq!(facts.effects, direct_driver.effect_trace());
        assert_eq!(facts.requested_exits, direct_driver.requested_exits());
        assert_eq!(facts.stdout, stdout);
        assert_eq!(facts.stderr, stderr);
        assert!(facts.refusal.is_none());
        assert!(facts.coverage.cleanup_complete);
        assert!(facts.coverage.origin_errors.is_empty());
        assert!(!report.baseline.publication_assessment.assessed);
        match message {
            Some(message) => assert!(
                facts.failure.as_ref().unwrap().message.contains(message),
                "{:?}",
                facts.failure
            ),
            None => assert!(facts.failure.is_none()),
        }
        if depth == 3 {
            assert!(matches!(
                facts.failure.as_ref().unwrap().cause,
                wizc::execution::FailureCause::ResourceLimit(_)
            ));
        }
        if message == Some("unwrap") {
            assert!(!facts.failure.as_ref().unwrap().suppressed.is_empty());
            assert!(
                facts
                    .coverage
                    .cleanups
                    .iter()
                    .any(|cleanup| cleanup.failed.as_deref() == Some("leaf cleanup failed"))
            );
        }
        assert_eq!(outcome.usage.report_bytes, inventory_matrix(&report));
        let partial = vm::fault_matrix::run(
            &program,
            &checked,
            &units,
            MatrixRequest {
                test,
                seed: 41,
                profile,
                world: &SimulationWorld::default(),
                options: MatrixOptions {
                    aggregate_steps_per_phase: 1,
                    ..Default::default()
                },
                assess_publication: Some(|_| {
                    panic!("a partial baseline cannot certify publication")
                }),
            },
        )
        .unwrap();
        assert_eq!(
            partial.refusal.unwrap().reason,
            vm::fault_matrix::AggregateReason::OrdinarySteps
        );
        assert!(partial.report.is_none());
        let interrupted = partial.interrupted.unwrap();
        assert!(interrupted.failure.is_some());
        assert_eq!(
            partial.usage.report_bytes,
            std::mem::size_of::<vm::fault_matrix::CaseFacts>() + inventory_facts(&interrupted)
        );
    }
}

#[test]
fn aggregate_prefixes_never_certify_omitted_or_forbidden_publication() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use vm::fault_matrix::{AggregateReason, CaseFacts, MatrixRequest, SimulationWorld};
    use wizc::runtime::HostRequest;
    static ASSESSED: AtomicUsize = AtomicUsize::new(0);
    fn assess(facts: &CaseFacts) -> Vec<String> {
        assert!(facts.refusal.is_none());
        assert!(facts.coverage.cleanup_complete);
        assert!(facts.coverage.origin_errors.is_empty());
        ASSESSED.fetch_add(1, Ordering::Relaxed);
        let mut failed = false;
        let mut violations = Vec::new();
        for host in &facts.host_occurrences {
            match &host.request {
                HostRequest::ReadText { path } if path == "/input" => {
                    failed |= host.error.is_some()
                }
                HostRequest::WriteText { path, .. }
                    if path == "/published" && failed && host.error.is_none() =>
                {
                    violations.push("published after a failed prerequisite".to_string())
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
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let world = SimulationWorld::from_json(r#"{"files":{"/input":"data"}}"#).unwrap();
    for test in 0..3 {
        let request = MatrixRequest {
            test,
            seed: 41,
            profile: Default::default(),
            world: &world,
            options: Default::default(),
            assess_publication: Some(assess),
        };
        ASSESSED.store(0, Ordering::Relaxed);
        let full = vm::fault_matrix::run(&program, &checked, &units, request).unwrap();
        assert!(full.refusal.is_none());
        let full_bytes = full.usage.report_bytes;
        let full = full.report.unwrap();
        assert_eq!(full.complete, test != 1);
        assert_eq!(ASSESSED.load(Ordering::Relaxed), 1 + full.cases.len());
        assert_eq!(inventory_matrix(&full), full_bytes);
        if test == 1 {
            assert_eq!(
                full.cases[0].publication_assessment.violations,
                ["published after a failed prerequisite"]
            );
            assert_eq!(full.cases[0].facts.files["/published"], "wrong");
        }
        for cap in [0, 1] {
            ASSESSED.store(0, Ordering::Relaxed);
            let limited = vm::fault_matrix::run(
                &program,
                &checked,
                &units,
                MatrixRequest {
                    options: MatrixOptions {
                        max_fault_cases: cap,
                        ..Default::default()
                    },
                    ..request
                },
            )
            .unwrap();
            assert_eq!(limited.refusal.unwrap().reason, AggregateReason::CaseLimit);
            let prefix = limited.report.unwrap();
            assert!(!prefix.complete && !prefix.execution_replay_complete);
            assert_eq!(prefix.cases.len(), cap as usize);
            assert_eq!(ASSESSED.load(Ordering::Relaxed), 1 + cap as usize);
            assert_eq!(prefix.baseline, full.baseline);
            assert_eq!(prefix.cases, full.cases[..cap as usize]);
            assert_eq!(limited.usage.report_bytes, inventory_matrix(&prefix));
            if test == 1 && cap == 1 {
                assert_eq!(
                    prefix.cases[0].publication_assessment.violations,
                    ["published after a failed prerequisite"]
                );
            }
        }
        ASSESSED.store(0, Ordering::Relaxed);
        let partial = vm::fault_matrix::run(
            &program,
            &checked,
            &units,
            MatrixRequest {
                options: MatrixOptions {
                    aggregate_steps_per_phase: 1,
                    ..Default::default()
                },
                ..request
            },
        )
        .unwrap();
        assert!(partial.report.is_none());
        assert!(partial.interrupted.is_some());
        assert!(partial.refusal.is_some());
        assert_eq!(ASSESSED.load(Ordering::Relaxed), 0);
        ASSESSED.store(0, Ordering::Relaxed);
        let absent = vm::fault_matrix::run(
            &program,
            &checked,
            &units,
            MatrixRequest {
                options: MatrixOptions {
                    max_report_bytes: 1,
                    ..Default::default()
                },
                ..request
            },
        )
        .unwrap();
        assert!(absent.report.is_none() && absent.interrupted.is_none());
        assert_eq!(absent.usage.report_bytes, 0);
        assert_eq!(ASSESSED.load(Ordering::Relaxed), 0);
    }
}

#[test]
fn aggregate_storage_refusal_keeps_actual_cleanup_state_without_retaining_unpaid_facts() {
    use vm::fault_matrix::{AggregatePhase, AggregateReason, MatrixReport, MatrixRequest};
    let source = include_str!("fixtures/embedded/programs/coverage/cleanup_failure.wzi");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let outcome = vm::fault_matrix::run(
        &program,
        &checked,
        &units,
        MatrixRequest {
            test: 1,
            seed: 41,
            profile: Default::default(),
            world: &Default::default(),
            options: MatrixOptions {
                steps_per_phase: 200,
                aggregate_steps_per_phase: 250,
                max_report_bytes: std::mem::size_of::<MatrixReport>(),
                ..Default::default()
            },
            assess_publication: Some(|_| panic!("unretained facts cannot certify publication")),
        },
    )
    .unwrap();
    assert!(outcome.report.is_none() && outcome.interrupted.is_none());
    let refusal = outcome.refusal.unwrap();
    assert_eq!(refusal.reason, AggregateReason::ReportBytes);
    assert_eq!(refusal.phase, AggregatePhase::ReportAdmission);
    assert_eq!(refusal.known_targets, None);
    assert!(refusal.cleanup_incomplete);
    assert_eq!(refusal.usage.report_bytes, 0);
    assert_eq!(refusal.usage.ordinary_steps, 200);
    assert_eq!(refusal.usage.cleanup_steps, 200);
    assert_eq!(refusal.usage.admitted_cases, 0);
}

#[test]
fn borrowed_world_validation_precedes_ordinary_publication_and_minimum_report_refusal() {
    use vm::fault_matrix::{AggregateReason, SimulationWorld};
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "wizzy-matrix-validation-{}-{nonce}.txt",
        std::process::id()
    ));
    assert!(!path.exists());
    let source = include_str!("fixtures/embedded/programs/coverage/fault_publication.wzi")
        .replace("/published", &path.to_string_lossy().replace('\\', "/"));
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(checked.module_tables()[0].diagnostics.is_empty());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let options = MatrixOptions {
        max_report_bytes: 1,
        ..Default::default()
    };
    let invalid = SimulationWorld {
        files: [
            ("a/b".to_string(), "one".to_string()),
            ("a\\b".to_string(), "two".to_string()),
        ]
        .into(),
        ..Default::default()
    };
    let error = vm::run_tests_observed(
        &checked,
        &units,
        41,
        Some("a contract can reject publication after failure"),
        Default::default(),
        Some((&invalid, options)),
    )
    .err()
    .unwrap();
    assert_eq!(error, "duplicate simulated file path `a/b`");
    assert!(
        !path.exists(),
        "invalid world must refuse before ordinary effects"
    );
    let world = SimulationWorld {
        files: [("work\\input/".to_string(), "data".repeat(1024))].into(),
        directories: ["empty\\".to_string()].into(),
        ..Default::default()
    };
    let original = world.clone();
    let outcome = vm::run_tests_observed(
        &checked,
        &units,
        41,
        Some("a contract can reject publication after failure"),
        Default::default(),
        Some((&world, options)),
    )
    .unwrap();
    assert_eq!(outcome.outcome.tests.len(), 1);
    assert_eq!(outcome.outcome.passed(), 1);
    assert_eq!(outcome.outcome.tests[0].output, "");
    assert!(outcome.outcome.tests[0].failure_detail.is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "wrong");
    std::fs::remove_file(&path).unwrap();
    assert_eq!(world, original);
    assert!(outcome.matrices.is_empty());
    assert!(outcome.matrix_interrupted.is_none());
    let refusal = outcome.matrix_refusal.unwrap();
    assert_eq!(refusal.reason, AggregateReason::ReportBytes);
    assert_eq!(refusal.usage.report_bytes, 0);
    assert_eq!(refusal.usage.ordinary_steps, 0);
    assert_eq!(refusal.usage.cleanup_steps, 0);
    assert_eq!(refusal.known_targets, None);
}
