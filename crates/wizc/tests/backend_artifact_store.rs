#[path = "backend_artifact_store/model.rs"]
mod model;
#[path = "backend_artifact_store/oracle.rs"]
mod oracle;

use std::collections::BTreeMap;
use std::io::ErrorKind;

use wizc::check::Checked;
use wizc::execution::{ExecutionOptions, ExecutionProfile, FailureCause};
use wizc::interp::{ModuleUnit, Panic};
use wizc::project;
use wizc::runtime::{HostOccurrence, HostRequest, RuntimeDriver, ScriptedFault, SimulationDriver};
use wizc::vm::coverage::{CleanupMode, HostResult, Report};
use wizc::vm::fault_matrix::{
    self, CaseFacts, MatrixOptions, MatrixOutcome, MatrixRequest, SimulationWorld,
};
use wizc::vm::{self, Program, Vm};

use model::{Artifact, Cache, Lease, Model, Terminal, Upload};
use oracle::Scenario;

const APPLICATION: &str = include_str!("../../../evals/backend-artifact-store/main.wzi");
const WRONG: &str = include_str!(
    "fixtures/embedded/programs/backend_artifact_store/real_wrong_program_is_assessed_even_when_publication_has_no_net_delta-01.wzi"
);
const SEED: u64 = 41;

struct DirectRun {
    driver: SimulationDriver,
    failure: Option<Panic>,
    coverage: Report,
    refusal: Option<fault_matrix::MatrixLimit>,
}

fn with_program<T>(
    source: &str,
    run: impl FnOnce(&Program, &Checked, &[ModuleUnit<'_>]) -> T,
) -> T {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    run(&program, &checked, &units)
}

fn test_index(checked: &Checked, scenario: Scenario) -> usize {
    checked
        .world()
        .tests
        .iter()
        .position(|test| test.name == scenario.name())
        .unwrap()
}

fn retain(name: &str, value: &impl serde::Serialize) {
    if let Some(directory) = std::env::var_os("BACKEND_ARTIFACT_EVIDENCE") {
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!("{name}.json"));
        assert!(
            !path.exists(),
            "retained evidence must not be overwritten: {}",
            path.display()
        );
        std::fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
    }
}

fn matrix(
    program: &Program,
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    scenario: Scenario,
    world: &SimulationWorld,
    options: MatrixOptions,
) -> MatrixOutcome {
    fault_matrix::run(
        program,
        checked,
        units,
        MatrixRequest {
            test: test_index(checked, scenario),
            seed: SEED,
            profile: ExecutionProfile::default(),
            world,
            options,
            allowance: &wizc::authority::Allowance::default(),
            assess_publication: Some(scenario.assess()),
        },
    )
    .unwrap()
}

fn texts(files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(path, bytes)| (path.clone(), String::from_utf8(bytes.clone()).unwrap()))
        .collect()
}

fn expected_files(scenario: Scenario) -> BTreeMap<String, String> {
    let mut files = scenario.world().files;
    for request in scenario.requests() {
        let published = match scenario {
            Scenario::Collision | Scenario::Missing => false,
            Scenario::Mixed => request.id == "gamma",
            _ => true,
        };
        if published {
            files.insert(
                format!("artifacts/{}", request.key),
                request.body.to_owned(),
            );
            files.insert(
                format!("releases/{}", request.id),
                request.manifest.to_owned(),
            );
        }
    }
    files
}

fn assert_host_facts(scenario: Scenario, facts: &CaseFacts) {
    let mut prefix = Model::new(scenario.requests(), scenario.world().files);
    assert_eq!(
        facts.coverage.host_outcomes.len(),
        facts.host_occurrences.len()
    );
    for (occurrence, observed) in facts
        .host_occurrences
        .iter()
        .zip(&facts.coverage.host_outcomes)
    {
        assert_eq!(occurrence.request, observed.request);
        assert_eq!(
            occurrence.error.is_some(),
            matches!(observed.result, HostResult::Error { .. })
        );
        if let HostResult::Text { value } = &observed.result {
            let HostRequest::ReadText { path } = &occurrence.request else {
                panic!("text response for non-read")
            };
            assert_eq!(prefix.observed_files.get(path), Some(value));
        }
        if let HostResult::Bytes { value } = &observed.result {
            let HostRequest::ReadBytes { path } = &occurrence.request else {
                panic!("byte response for non-read")
            };
            assert_eq!(
                prefix.observed_files.get(path).map(String::as_bytes),
                Some(value.as_slice())
            );
        }
        if occurrence.injected {
            assert_eq!(facts.fault_files.as_ref(), Some(&prefix.observed_files));
        }
        oracle::observe(&mut prefix, occurrence);
    }
    assert!(facts.coverage.origin_errors.is_empty());
    assert!(facts.coverage.cleanup_complete);
    assert!(facts.refusal.is_none());
    assert!(facts.coverage.unfinished_bodies.is_empty());
    let review = oracle::review(scenario, facts);
    assert!(
        review.violations.is_empty(),
        "{}: {:?}",
        scenario.name(),
        review.violations
    );
}

fn assert_baseline(scenario: Scenario, facts: &CaseFacts) {
    assert!(facts.failure.is_none());
    assert_eq!(facts.applied_faults, 0);
    assert_eq!(facts.files, expected_files(scenario));
    assert_host_facts(scenario, facts);
    let review = oracle::review(scenario, facts);
    assert_eq!(review.leases.len(), scenario.requests().len() * 2);
    assert!(review.leases.values().all(|lease| *lease
        == Lease::Retired {
            marker_succeeded: true
        }));
    let opened = match scenario {
        Scenario::Missing => 0,
        Scenario::Mixed => 1,
        _ => scenario.requests().len(),
    };
    assert_eq!(review.uploads.len(), opened);
    assert!(review.uploads.values().all(|upload| *upload
        == Upload::Closed {
            marker_succeeded: true
        }));
    assert_eq!(
        facts.coverage.cleanups.len(),
        review.leases.len() + review.uploads.len()
    );
    assert!(
        facts
            .coverage
            .cleanups
            .iter()
            .all(|cleanup| cleanup.entered && cleanup.completed && cleanup.failed.is_none())
    );
    for request in scenario.requests() {
        let state = &review.states[request.id];
        let published = match scenario {
            Scenario::Collision | Scenario::Missing => false,
            Scenario::Mixed => request.id == "gamma",
            _ => true,
        };
        assert_eq!(
            state.terminal,
            if published {
                Terminal::Published
            } else {
                Terminal::Rejected
            }
        );
        assert_eq!(
            facts
                .stdout
                .matches(&format!("request begin {}\n", request.id))
                .count(),
            1
        );
        assert_eq!(
            facts
                .stdout
                .matches(&format!(
                    "result {} {}\n",
                    request.id,
                    if published { "published" } else { "rejected" }
                ))
                .count(),
            1
        );
        for (path, _) in &request.dependencies {
            assert_eq!(facts.host_occurrences.iter().filter(|occurrence| matches!(&occurrence.request, HostRequest::ReadText { path: actual } if actual.as_str() == *path)).count(), scenario.requests().iter().filter(|candidate| candidate.dependencies.iter().any(|(candidate_path, _)| candidate_path == path)).count());
        }
    }
}

fn direct(
    program: &Program,
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    scenario: Scenario,
    profile: ExecutionProfile,
    options: Option<MatrixOptions>,
    faults: Vec<ScriptedFault>,
) -> DirectRun {
    let mut driver = scenario.world().driver(SEED, profile);
    for fault in faults {
        driver.script_fault(fault);
    }
    let (failure, coverage, refusal) = {
        let mut machine = Vm::new_with_profile(program, checked, &mut driver, profile).unwrap();
        machine.enable_coverage().unwrap();
        if let Some(options) = options {
            machine.bound_matrix(options).unwrap();
        }
        let failure = machine
            .call_test(test_index(checked, scenario))
            .err()
            .map(|failure| *failure);
        let refusal = machine.matrix_refusal().cloned();
        let coverage = machine.take_coverage(units).unwrap().unwrap();
        (failure, coverage, refusal)
    };
    driver.finish();
    DirectRun {
        driver,
        failure,
        coverage,
        refusal,
    }
}

fn review_direct(scenario: Scenario, run: &DirectRun) -> Model {
    oracle::review_trace(
        scenario,
        run.driver.host_occurrences(),
        &texts(&run.driver.files),
        &run.driver.stdout,
        &run.driver.stderr,
        run.failure.is_some() || run.refusal.is_some(),
    )
}

fn retain_direct(name: &str, run: &DirectRun) {
    let recording = run.driver.recording();
    retain(
        name,
        &serde_json::json!({
            "failure": run.failure.as_ref().map(Panic::to_json),
            "stdout": run.driver.stdout,
            "stderr": run.driver.stderr,
            "files": texts(&run.driver.files),
            "hostOccurrences": run.driver.host_occurrences(),
            "faultFiles": run.driver.fault_files().map(texts),
            "appliedFaults": run.driver.applied_faults(),
            "coverage": run.coverage,
            "refusal": run.refusal,
            "recording": {
                "seed": recording.seed,
                "maxCallDepth": recording.profile().max_call_depth(),
                "decisions": recording.decisions,
                "effects": recording.effects,
            },
        }),
    );
}

fn exact_fault(target: &HostOccurrence) -> ScriptedFault {
    ScriptedFault::at_host_occurrence(
        target,
        ErrorKind::PermissionDenied,
        "named backend boundary",
    )
    .unwrap()
}

#[test]
fn finite_workloads_qualify_every_baseline_occurrence_and_fresh_persistence() {
    with_program(APPLICATION, |program, checked, units| {
        let mut cold_files = None;
        for scenario in [
            Scenario::Cold,
            Scenario::Warm,
            Scenario::Changed,
            Scenario::Collision,
            Scenario::Missing,
            Scenario::Mixed,
        ] {
            let mut world = scenario.world();
            if scenario == Scenario::Warm {
                world.files = cold_files.take().unwrap();
                assert_eq!(world, scenario.world());
            }
            let outcome = matrix(
                program,
                checked,
                units,
                scenario,
                &world,
                MatrixOptions::default(),
            );
            retain(scenario.name(), &outcome);
            assert!(outcome.refusal.is_none());
            assert!(outcome.interrupted.is_none());
            let report = outcome.report.unwrap();
            assert!(report.complete && report.execution_replay_complete);
            assert_eq!(report.world, world);
            assert_baseline(scenario, &report.baseline.facts);
            assert_eq!(
                report.cases.len(),
                report.baseline.facts.host_occurrences.len()
            );
            assert_eq!(outcome.usage.completed_cases, report.cases.len() as u64);
            for (target, case) in report
                .baseline
                .facts
                .host_occurrences
                .iter()
                .zip(&report.cases)
            {
                assert_eq!(case.target.as_ref(), Some(target));
                assert_eq!(case.facts.applied_faults, 1);
                let actual: Vec<_> = case
                    .facts
                    .host_occurrences
                    .iter()
                    .filter(|occurrence| occurrence.injected)
                    .collect();
                assert_eq!(actual.len(), 1);
                assert_eq!(actual[0].index, target.index);
                assert_eq!(actual[0].request, target.request);
                assert_eq!(actual[0].occurrence, target.occurrence);
                assert_eq!(actual[0].error.as_deref(), Some("PermissionDenied"));
                assert_eq!(case.facts, case.replay);
                assert!(case.execution_replay_complete && case.complete);
                assert!(case.publication_assessment.assessed);
                assert!(case.publication_assessment.violations.is_empty());
                match target.request {
                    HostRequest::Stdout { .. } => {
                        let failure = case.facts.failure.as_ref().unwrap();
                        assert_eq!(failure.cause, FailureCause::Panic);
                        assert!(failure.message.starts_with("stdout failed:"));
                    }
                    HostRequest::ReadText { .. }
                    | HostRequest::WriteText { .. }
                    | HostRequest::ReadBytes { .. }
                    | HostRequest::WriteBytes { .. } => {
                        assert!(case.facts.failure.is_none());
                    }
                    _ => panic!("unexpected application host boundary"),
                }
                assert_host_facts(scenario, &case.facts);
            }
            if scenario == Scenario::Cold {
                assert!(report.baseline.facts.host_occurrences.iter().any(|occurrence| matches!(&occurrence.request, HostRequest::WriteBytes { path, .. } if path.starts_with("artifacts/"))));
                cold_files = Some(report.baseline.facts.files.clone());
            }
            if scenario == Scenario::Warm {
                assert!(!report.baseline.facts.host_occurrences.iter().any(|occurrence| matches!(&occurrence.request, HostRequest::WriteText { path, .. } | HostRequest::WriteBytes { path, .. } if path.starts_with("artifacts/"))));
                let review = oracle::review(scenario, &report.baseline.facts);
                assert!(
                    review
                        .states
                        .values()
                        .all(|state| state.cache == Cache::Hit
                            && state.artifact == Artifact::Verified)
                );
            }
        }
    });
}

#[test]
fn real_wrong_program_is_assessed_even_when_publication_has_no_net_delta() {
    with_program(WRONG, |program, checked, units| {
        let scenario = Scenario::Wrong;
        let world = scenario.world();
        let outcome = matrix(
            program,
            checked,
            units,
            scenario,
            &world,
            MatrixOptions::default(),
        );
        retain("wrong-publication", &outcome);
        assert!(outcome.refusal.is_none());
        let report = outcome.report.unwrap();
        assert!(report.execution_replay_complete);
        assert!(!report.complete);
        assert!(report.baseline.publication_assessment.violations.is_empty());
        let case = report.cases.iter().find(|case| matches!(&case.target.as_ref().unwrap().request, HostRequest::ReadText { path } if path == "deps/base")).unwrap();
        assert!(case.facts.failure.is_none());
        assert!(case.execution_replay_complete && !case.complete);
        assert!(case.publication_assessment.assessed);
        assert_eq!(
            case.publication_assessment.violations,
            ["forbidden-release-attempt: releases/alpha"]
        );
        assert_eq!(case.facts.files, world.files);
        assert!(case.facts.post_fault_file_changes.is_empty());
        assert!(case.facts.host_occurrences.iter().any(|occurrence| matches!(&occurrence.request, HostRequest::WriteText { path, .. } if path == "releases/alpha") && occurrence.error.is_none()));
    });
}

#[test]
fn panic_and_live_lease_cancellation_preserve_attempts_and_committed_release() {
    with_program(APPLICATION, |program, checked, units| {
        for (scenario, expected) in [
            (Scenario::Panic, "pending dependency failed"),
            (Scenario::Cancellation, "cancel pending dependency"),
            (Scenario::PanicAfterPublication, "after publication"),
        ] {
            let run = direct(
                program,
                checked,
                units,
                scenario,
                ExecutionProfile::default(),
                None,
                vec![],
            );
            retain_direct(scenario.name(), &run);
            let failure = run.failure.as_ref().unwrap();
            assert_eq!(failure.message, expected);
            assert_eq!(failure.cause, FailureCause::Panic);
            assert!(failure.suppressed.is_empty());
            assert!(run.coverage.cleanup_complete);
            assert!(run.refusal.is_none());
            let review = review_direct(scenario, &run);
            assert!(review.violations.is_empty(), "{:?}", review.violations);
            assert!(review.leases.values().all(|lease| *lease
                == Lease::Retired {
                    marker_succeeded: true
                }));
            assert_eq!(
                run.coverage.cleanups.len(),
                review.leases.len() + review.uploads.len()
            );
            if scenario == Scenario::PanicAfterPublication {
                assert_eq!(texts(&run.driver.files), expected_files(scenario));
                assert_eq!(review.states["alpha"].terminal, Terminal::Published);
                assert_eq!(
                    review.uploads["alpha"],
                    Upload::Closed {
                        marker_succeeded: true
                    }
                );
            } else {
                assert!(review.uploads.is_empty());
                assert_eq!(texts(&run.driver.files), scenario.world().files);
                assert_eq!(review.leases.len(), 1);
                assert_eq!(
                    review.states.values().next().unwrap().terminal,
                    Terminal::Abandoned
                );
            }
            if scenario == Scenario::Cancellation {
                assert_eq!(
                    run.driver.stdout,
                    "request begin cancelled\nlease enter cancelled/left\nlease retire cancelled/left\nlease close cancelled/left\n"
                );
                assert!(
                    run.coverage
                        .observations
                        .iter()
                        .any(|observation| observation.failure_kind == Some("cancellation"))
                );
            }
        }
    });
}

#[test]
fn an_upload_moved_to_a_cancelled_writer_or_left_in_flight_closes_once() {
    with_program(APPLICATION, |program, checked, units| {
        for (scenario, id, expected) in [
            (
                Scenario::UploadCancellation,
                "held",
                "cancel pending dependency",
            ),
            (Scenario::UploadInFlight, "queued", "upload queued"),
        ] {
            let run = direct(
                program,
                checked,
                units,
                scenario,
                ExecutionProfile::default(),
                None,
                vec![],
            );
            retain_direct(scenario.name(), &run);
            let failure = run.failure.as_ref().unwrap();
            assert_eq!(failure.message, expected);
            assert_eq!(failure.cause, FailureCause::Panic);
            assert!(failure.suppressed.is_empty());
            assert!(run.coverage.cleanup_complete);
            assert_eq!(
                run.driver.stdout,
                format!("request begin {id}\nupload open {id}\nupload close {id}\n")
            );
            assert_eq!(texts(&run.driver.files), scenario.world().files);
            let review = review_direct(scenario, &run);
            assert!(review.violations.is_empty(), "{:?}", review.violations);
            assert!(review.leases.is_empty());
            assert_eq!(
                review.uploads[id],
                Upload::Closed {
                    marker_succeeded: true
                }
            );
            assert_eq!(review.states[id].terminal, Terminal::Abandoned);
            let [cleanup] = run.coverage.cleanups.as_slice() else {
                panic!("expected one upload close: {:?}", run.coverage.cleanups)
            };
            assert!(cleanup.entered && cleanup.completed && cleanup.failed.is_none());
            if scenario == Scenario::UploadCancellation {
                assert_eq!(cleanup.mode, CleanupMode::Unwind);
                assert!(
                    run.coverage
                        .observations
                        .iter()
                        .any(|observation| observation.failure_kind == Some("cancellation"))
                );
            }
        }
    });
}

#[test]
fn ordinary_and_cleanup_depth_refusals_have_distinct_real_obligations() {
    with_program(APPLICATION, |program, checked, units| {
        let profile = ExecutionOptions { max_call_depth: 32 }.validate().unwrap();
        for scenario in [Scenario::BoundedDepth, Scenario::BoundedCleanup] {
            let run = direct(program, checked, units, scenario, profile, None, vec![]);
            retain_direct(scenario.name(), &run);
            let failure = run.failure.as_ref().unwrap();
            let FailureCause::ResourceLimit(limit) = &failure.cause else {
                panic!("expected declared depth refusal")
            };
            assert_eq!((limit.limit, limit.attempted), (32, 33));
            assert_eq!(texts(&run.driver.files), scenario.world().files);
            let review = review_direct(scenario, &run);
            assert!(review.violations.is_empty(), "{:?}", review.violations);
            assert_eq!(review.leases.len(), 1);
            let lease = review.leases.values().next().unwrap();
            if scenario == Scenario::BoundedDepth {
                assert_eq!(
                    *lease,
                    Lease::Retired {
                        marker_succeeded: true
                    }
                );
                assert!(run.coverage.cleanup_complete);
            } else {
                assert_eq!(
                    *lease,
                    Lease::RetirementEntered {
                        marker_succeeded: true
                    }
                );
                assert!(!run.driver.stdout.contains("lease close cleanup/left"));
                assert!(
                    run.coverage
                        .cleanups
                        .iter()
                        .any(|cleanup| cleanup.entered && cleanup.failed.is_some())
                );
            }
        }
    });
}

#[test]
fn bounded_reports_and_execution_never_certify_omitted_publication() {
    fn reject_incomplete_assessment(_: &CaseFacts) -> Vec<String> {
        panic!("incomplete facts reached the application assessor")
    }
    with_program(APPLICATION, |program, checked, units| {
        for (name, options) in [
            (
                "zero-cases",
                MatrixOptions {
                    max_fault_cases: 0,
                    ..Default::default()
                },
            ),
            (
                "aggregate-work",
                MatrixOptions {
                    aggregate_steps_per_phase: 1,
                    ..Default::default()
                },
            ),
            (
                "report-byte",
                MatrixOptions {
                    max_report_bytes: 1,
                    ..Default::default()
                },
            ),
        ] {
            let world = Scenario::Cold.world();
            let outcome = if name == "zero-cases" {
                matrix(program, checked, units, Scenario::Cold, &world, options)
            } else {
                fault_matrix::run(
                    program,
                    checked,
                    units,
                    MatrixRequest {
                        test: test_index(checked, Scenario::Cold),
                        seed: SEED,
                        profile: ExecutionProfile::default(),
                        world: &world,
                        options,
                        allowance: &wizc::authority::Allowance::default(),
                        assess_publication: Some(reject_incomplete_assessment),
                    },
                )
                .unwrap()
            };
            retain(name, &outcome);
            let refusal = outcome.refusal.unwrap();
            assert_eq!(refusal.completed_pairs, 0);
            if name == "zero-cases" {
                assert_eq!(refusal.reason, fault_matrix::AggregateReason::CaseLimit);
                let report = outcome.report.as_ref().unwrap();
                assert!(!report.complete);
                assert!(report.cases.is_empty());
                assert_eq!(
                    refusal.known_targets,
                    Some(report.baseline.facts.host_occurrences.len())
                );
            } else {
                assert_eq!(
                    refusal.reason,
                    if name == "report-byte" {
                        fault_matrix::AggregateReason::ReportBytes
                    } else {
                        fault_matrix::AggregateReason::OrdinarySteps
                    }
                );
                assert_eq!(refusal.known_targets, None);
                assert!(outcome.report.is_none());
            }
            if let Some(interrupted) = &outcome.interrupted {
                assert!(
                    !interrupted
                        .files
                        .keys()
                        .any(|path| path.starts_with("releases/"))
                );
            }
        }
        let run = direct(
            program,
            checked,
            units,
            Scenario::BoundedDepth,
            ExecutionProfile::default(),
            Some(MatrixOptions {
                steps_per_phase: 400,
                ..Default::default()
            }),
            vec![],
        );
        retain_direct("ordinary-execution-limit", &run);
        assert_eq!(run.refusal.as_ref().unwrap().code, "matrix-execution-limit");
        assert!(!run.refusal.as_ref().unwrap().cleanup_incomplete);
        let review = review_direct(Scenario::BoundedDepth, &run);
        assert!(review.violations.is_empty());
        assert_eq!(review.leases.len(), 1);
        assert!(review.leases.values().all(|lease| *lease
            == Lease::Retired {
                marker_succeeded: true
            }));
        let run = direct(
            program,
            checked,
            units,
            Scenario::BoundedCleanup,
            ExecutionProfile::default(),
            Some(MatrixOptions {
                steps_per_phase: 400,
                ..Default::default()
            }),
            vec![],
        );
        retain_direct("cleanup-execution-limit", &run);
        let refusal = run.refusal.as_ref().unwrap();
        assert_eq!(refusal.code, "matrix-execution-limit");
        assert!(refusal.cleanup_incomplete);
        assert!(!run.coverage.cleanup_complete);
        let review = review_direct(Scenario::BoundedCleanup, &run);
        assert!(review.violations.is_empty());
        assert_eq!(
            review.leases["cleanup/left"],
            Lease::RetirementEntered {
                marker_succeeded: true
            }
        );
        assert_eq!(
            texts(&run.driver.files),
            Scenario::BoundedCleanup.world().files
        );
    });
}

#[test]
fn typed_output_failure_gates_future_publication_and_preserves_prior_commit() {
    with_program(APPLICATION, |program, checked, units| {
        let baseline = direct(
            program,
            checked,
            units,
            Scenario::Warm,
            ExecutionProfile::default(),
            None,
            vec![],
        );
        assert!(baseline.failure.is_none());
        assert_eq!(
            texts(&baseline.driver.files),
            expected_files(Scenario::Warm)
        );
        let release = baseline.driver.host_occurrences().iter().find(|occurrence| {
            matches!(&occurrence.request, HostRequest::WriteText { path, .. } if path == "releases/alpha")
        }).unwrap();
        for marker in ["lease close alpha/left\n", "result alpha published\n"] {
            let target = baseline.driver.host_occurrences().iter().find(|occurrence| {
                matches!(&occurrence.request, HostRequest::Stdout { text } if text == marker)
            }).unwrap();
            let run = direct(
                program,
                checked,
                units,
                Scenario::Warm,
                ExecutionProfile::default(),
                None,
                vec![exact_fault(target)],
            );
            retain_direct(
                if marker.starts_with("lease") {
                    "final-close-output-failure"
                } else {
                    "published-result-output-failure"
                },
                &run,
            );
            assert_eq!(run.driver.applied_faults(), 1);
            let failure = run.failure.as_ref().unwrap();
            assert_eq!(failure.cause, FailureCause::Panic);
            assert!(failure.message.starts_with("stdout failed:"));
            let review = review_direct(Scenario::Warm, &run);
            assert!(review.violations.is_empty(), "{:?}", review.violations);
            assert!(review.states["alpha"].failed);
            assert!(!review.states["alpha"].result_observed);
            if marker.starts_with("lease") {
                assert_eq!(
                    review.leases["alpha/left"],
                    Lease::Retired {
                        marker_succeeded: false
                    }
                );
                assert_eq!(review.states["alpha"].terminal, Terminal::Abandoned);
                assert_eq!(texts(&run.driver.files), Scenario::Warm.world().files);
                assert!(!run.driver.host_occurrences().iter().any(|occurrence| {
                    matches!(&occurrence.request, HostRequest::WriteText { path, .. } if path == "releases/alpha")
                }));
                let failed_close = run
                    .driver
                    .host_occurrences()
                    .iter()
                    .find(|occurrence| {
                        occurrence.request == target.request && occurrence.error.is_some()
                    })
                    .unwrap();
                for failed in [false, true] {
                    let mut prefix =
                        Model::new(Scenario::Warm.requests(), Scenario::Warm.world().files);
                    for occurrence in baseline
                        .driver
                        .host_occurrences()
                        .iter()
                        .take_while(|occurrence| occurrence.index < release.index)
                    {
                        oracle::observe(
                            &mut prefix,
                            if failed && occurrence.request == target.request {
                                failed_close
                            } else {
                                occurrence
                            },
                        );
                    }
                    assert!(prefix.violations.is_empty());
                    let state = &prefix.states["alpha"];
                    assert_eq!(state.terminal, Terminal::Pending);
                    assert_eq!(state.cache, Cache::Hit);
                    assert_eq!(state.artifact, Artifact::Verified);
                    assert!(
                        state
                            .dependencies
                            .values()
                            .all(|dependency| *dependency == model::Dependency::Ready)
                    );
                    assert!(!state.result_observed);
                    assert_eq!(state.failed, failed);
                    for slot in ["left", "right"] {
                        assert_eq!(
                            prefix.leases[&format!("alpha/{slot}")],
                            Lease::Retired {
                                marker_succeeded: !failed || slot != "left"
                            }
                        );
                    }
                    oracle::observe(&mut prefix, release);
                    if failed {
                        assert_eq!(
                            prefix.violations,
                            ["forbidden-release-attempt: releases/alpha"]
                        );
                    } else {
                        assert!(prefix.violations.is_empty());
                        assert_eq!(prefix.states["alpha"].terminal, Terminal::Published);
                    }
                }
            } else {
                assert_eq!(review.states["alpha"].terminal, Terminal::Published);
                assert_eq!(
                    run.driver.files["releases/alpha"],
                    Scenario::Warm.requests()[0].manifest.as_bytes()
                );
            }
        }
        let mut review = review_direct(Scenario::Warm, &baseline);
        assert!(review.violations.is_empty());
        let result = baseline.driver.host_occurrences().iter().find(|occurrence| {
            matches!(&occurrence.request, HostRequest::Stdout { text } if text == "result beta published\n")
        }).unwrap();
        oracle::observe(&mut review, result);
        assert_eq!(review.violations, ["repeated-result: beta"]);
    });
}

#[test]
fn failed_dependency_plus_cleanup_or_rejection_output_is_a_named_two_fault_control() {
    with_program(APPLICATION, |program, checked, units| {
        let initial = direct(
            program,
            checked,
            units,
            Scenario::Cold,
            ExecutionProfile::default(),
            None,
            vec![],
        );
        let target = initial.driver.host_occurrences().iter().find(|occurrence| matches!(&occurrence.request, HostRequest::ReadText { path } if path == "deps/base")).unwrap();
        let rejected = direct(
            program,
            checked,
            units,
            Scenario::Cold,
            ExecutionProfile::default(),
            None,
            vec![exact_fault(target)],
        );
        assert!(rejected.failure.is_none());
        for marker in ["lease retire alpha/left\n", "result alpha rejected\n"] {
            let second = rejected.driver.host_occurrences().iter().find(|occurrence| matches!(&occurrence.request, HostRequest::Stdout { text } if text == marker)).unwrap();
            let run = direct(
                program,
                checked,
                units,
                Scenario::Cold,
                ExecutionProfile::default(),
                None,
                vec![exact_fault(target), exact_fault(second)],
            );
            retain_direct(
                if marker.starts_with("lease") {
                    "dependency-and-cleanup-fault"
                } else {
                    "fault-only-rejection-output"
                },
                &run,
            );
            assert_eq!(run.driver.applied_faults(), 2);
            let failure = run.failure.as_ref().unwrap();
            assert_eq!(failure.cause, FailureCause::Panic);
            assert!(failure.message.starts_with("stdout failed:"));
            let review = review_direct(Scenario::Cold, &run);
            assert!(review.violations.is_empty(), "{:?}", review.violations);
            assert!(!run.driver.files.contains_key("releases/alpha"));
            if marker.starts_with("lease") {
                assert_eq!(
                    review.leases["alpha/left"],
                    Lease::RetirementEntered {
                        marker_succeeded: false
                    }
                );
            } else {
                assert!(
                    !initial
                        .driver
                        .host_occurrences()
                        .iter()
                        .any(|occurrence| occurrence.request == second.request)
                );
            }
        }
    });
}

const SUPERVISED: &str = "backend supervised";
const SUPERVISED_REQUESTS: [(&str, &str, &str); 3] = [
    ("alpha", "alpha-v1", "artifact alpha-v1\nbase=2\nutil=3\n"),
    (
        "beta",
        "beta-v1",
        "artifact beta-v1 framed\n8:shared=5\n7:other=7\n",
    ),
    (
        "gamma",
        "gamma-v1",
        "artifact gamma-v1 framed\n6:base=2\n6:util=3\n",
    ),
];

fn supervised_violations(facts: &CaseFacts) -> Vec<String> {
    let mut violations = Vec::new();
    for (id, key, body) in SUPERVISED_REQUESTS {
        let release = facts.files.contains_key(&format!("releases/{id}"));
        let artifact = facts.files.get(&format!("artifacts/{key}"));
        if release && artifact.map(String::as_str) != Some(body) {
            violations.push(format!("{id} released without its verified artifact"));
        }
        if release && facts.stdout.contains(&format!("result {id} faulted")) {
            violations.push(format!("{id} faulted and still released"));
        }
    }
    violations
}

fn supervised_domain(text: &str) -> Option<&'static str> {
    let owner = [
        "request begin ",
        "lease enter ",
        "lease retire ",
        "lease close ",
        "upload open ",
    ]
    .iter()
    .find_map(|marker| text.strip_prefix(marker))?;
    SUPERVISED_REQUESTS
        .iter()
        .map(|(id, _, _)| *id)
        .find(|id| owner.trim_end().split('/').next() == Some(id))
}

#[test]
fn a_fault_injected_in_a_supervised_request_ends_that_request_only() {
    with_program(APPLICATION, |program, checked, units| {
        let world = Scenario::Cold.world();
        let test = checked
            .world()
            .tests
            .iter()
            .position(|test| test.name == SUPERVISED)
            .unwrap();
        let outcome = fault_matrix::run(
            program,
            checked,
            units,
            MatrixRequest {
                test,
                seed: SEED,
                profile: ExecutionProfile::default(),
                world: &world,
                options: MatrixOptions {
                    max_report_bytes: MatrixOptions::MAX_SUPPORTED_REPORT_BYTES,
                    ..MatrixOptions::default()
                },
                allowance: &wizc::authority::Allowance::default(),
                assess_publication: Some(supervised_violations),
            },
        )
        .unwrap();
        retain(SUPERVISED, &outcome);
        assert!(outcome.refusal.is_none(), "{:?}", outcome.refusal);
        assert!(outcome.interrupted.is_none());
        let report = outcome.report.unwrap();
        assert!(report.complete && report.execution_replay_complete);
        let baseline = &report.baseline.facts;
        assert!(baseline.failure.is_none());
        for (id, key, body) in SUPERVISED_REQUESTS {
            assert_eq!(
                baseline
                    .stdout
                    .matches(&format!("result {id} published\n"))
                    .count(),
                1
            );
            assert_eq!(baseline.files[&format!("artifacts/{key}")], body);
        }
        assert_eq!(report.cases.len(), baseline.host_occurrences.len());

        let mut contained = 0;
        for (target, case) in baseline.host_occurrences.iter().zip(&report.cases) {
            let facts = &case.facts;
            assert_eq!(facts, &case.replay);
            assert!(case.execution_replay_complete && case.complete);
            assert!(case.publication_assessment.assessed);
            assert!(
                case.publication_assessment.violations.is_empty(),
                "{target:?}: {:?}",
                case.publication_assessment.violations
            );
            assert!(
                facts
                    .coverage
                    .cleanups
                    .iter()
                    .all(|cleanup| !cleanup.entered
                        || cleanup.completed
                        || cleanup.failed.is_some()),
                "{target:?}"
            );
            let faulted = facts.stdout.matches("faulted: ").count();
            match &target.request {
                HostRequest::Stdout { text } if supervised_domain(text).is_some() => {
                    let id = supervised_domain(text).unwrap();
                    assert!(facts.failure.is_none(), "{target:?}: {:?}", facts.failure);
                    assert_eq!(faulted, 1, "{target:?}");
                    assert!(
                        facts
                            .stdout
                            .contains(&format!("result {id} faulted: stdout failed"))
                    );
                    assert!(!facts.files.contains_key(&format!("releases/{id}")));
                    for (other, key, _) in SUPERVISED_REQUESTS
                        .iter()
                        .filter(|(other, _, _)| *other != id)
                    {
                        assert!(
                            facts
                                .stdout
                                .contains(&format!("result {other} published\n")),
                            "{target:?}: {other} completes"
                        );
                        assert!(facts.files.contains_key(&format!("artifacts/{key}")));
                    }
                    contained += 1;
                }
                HostRequest::Stdout { .. } => {
                    let failure = facts.failure.as_ref().unwrap();
                    assert!(failure.message.starts_with("stdout failed:"), "{target:?}");
                    assert_eq!(faulted, 0, "{target:?}");
                }
                _ => {
                    assert!(facts.failure.is_none(), "{target:?}: {:?}", facts.failure);
                    assert_eq!(faulted, 0, "{target:?}");
                }
            }
        }
        assert!(
            contained >= SUPERVISED_REQUESTS.len(),
            "every request has a stdout boundary inside its domain"
        );
    });
}
