use wizc::execution::ExecutionProfile;
use wizc::project;
use wizc::runtime::{RuntimeDriver, SimulationDriver};
use wizc::vm::coverage::SemanticCounts;
use wizc::vm::fault_matrix::MatrixOptions;
use wizc::vm::fault_matrix::SimulationWorld;
use wizc::vm::{self, Vm};

/// Every body but a generic function's Copy body, whose executions count for its general body.
fn declared(program: &vm::Program) -> impl Iterator<Item = &vm::code::Body> {
    program
        .bodies()
        .iter()
        .enumerate()
        .filter(|(index, _)| {
            let body = vm::code::BodyId(*index as u32);
            program.general_body(body) == body
        })
        .map(|(_, body)| body)
}

fn analyzed(source: &str) -> Vec<project::ModuleData> {
    project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap()
}

fn units(modules: &[project::ModuleData]) -> Vec<wizc::interp::ModuleUnit<'_>> {
    modules.iter().map(|module| module.unit()).collect()
}

fn observed_fixture(
    source: &str,
    test: usize,
    profile: ExecutionProfile,
) -> (bool, vm::coverage::Report, String) {
    let modules = analyzed(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units = units(&modules);
    let program = vm::compile(&checked, &units).unwrap();
    let mut plain = SimulationDriver::with_profile(47, profile);
    let plain_failure = Vm::new_with_profile(&program, &checked, &mut plain, profile)
        .unwrap()
        .call_test(test)
        .err();
    let mut driver = SimulationDriver::with_profile(47, profile);
    let (failure, report) = {
        let mut machine = Vm::new_with_profile(&program, &checked, &mut driver, profile).unwrap();
        machine.enable_coverage().unwrap();
        let failure = machine.call_test(test).err();
        (failure, machine.take_coverage(&units).unwrap().unwrap())
    };
    plain.finish();
    driver.finish();
    assert_eq!(plain.recording(), driver.recording());
    assert_eq!(plain.stdout, driver.stdout);
    assert_eq!(
        plain_failure.as_ref().map(|panic| panic.to_json()),
        failure.as_ref().map(|panic| panic.to_json())
    );
    assert!(
        report.origin_errors.is_empty(),
        "{:?}",
        report.origin_errors
    );
    assert!(report.cleanup_complete, "{:?}", report.cleanups);
    (failure.is_some(), report, driver.stdout)
}

/// `fn main` run under coverage: the program, its failure message, the report and the output.
fn covered_main(source: &str) -> (vm::Program, Option<String>, vm::coverage::Report, String) {
    let modules = analyzed(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units = units(&modules);
    let program = vm::compile(&checked, &units).unwrap();
    let profile = ExecutionProfile::default();
    let mut driver = SimulationDriver::with_profile(47, profile);
    let (failure, report) = {
        let mut machine = Vm::new_with_profile(&program, &checked, &mut driver, profile).unwrap();
        machine.enable_coverage().unwrap();
        let failure = machine.call_named_fn(checked.main_fn().unwrap()).err();
        (failure, machine.take_coverage(&units).unwrap().unwrap())
    };
    driver.finish();
    let stdout = driver.stdout.clone();
    (
        program,
        failure.map(|failure| failure.message),
        report,
        stdout,
    )
}

#[test]
fn coverage_preserves_execution_and_counts_actual_branch_edges() {
    let source = include_str!("fixtures/embedded/programs/coverage/branch_sites.wzi");
    let modules = analyzed(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked.module_tables()[0].diagnostics.is_empty(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units = units(&modules);
    let program = vm::compile(&checked, &units).unwrap();
    let mut plain = SimulationDriver::new(47);
    let mut observed = SimulationDriver::new(47);
    Vm::new(&program, &checked, &mut plain)
        .unwrap()
        .call_test(0)
        .unwrap();
    let report = {
        let mut machine = Vm::new(&program, &checked, &mut observed).unwrap();
        machine.enable_coverage().unwrap();
        machine.call_test(0).unwrap();
        machine.take_coverage(&units).unwrap().unwrap()
    };
    plain.finish();
    observed.finish();
    assert_eq!(plain.recording(), observed.recording());
    assert_eq!(plain.stdout, observed.stdout);
    assert!(
        report
            .sites
            .iter()
            .any(|site| site.branch && site.counts.taken > 0 && site.counts.not_taken > 0)
    );
    assert_eq!(
        report.total_instructions,
        declared(&program)
            .map(|body| body.code.len())
            .sum::<usize>()
    );
    assert_eq!(report.sources[0].source, units[0].source);
    assert_eq!(ExecutionProfile::default(), observed.profile());
}

#[test]
fn every_site_joins_its_canonical_source_including_other_modules_and_prelude() {
    let modules = project::with_prelude(
        [
            (
                "main",
                include_str!("fixtures/embedded/programs/coverage/every_site_joins_its_canonical_source_including_other_modules_and_prelude-01.wzi"),
            ),
            (
                "recursive_calls",
                include_str!("fixtures/embedded/programs/coverage/every_site_joins_its_canonical_source_including_other_modules_and_prelude-02.wzi"),
            ),
        ]
        .into_iter()
        .map(|(name, source)| {
            project::analyze_source(name, &format!("{name}.wzi"), source.to_string()).unwrap()
        })
        .collect(),
    )
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units = units(&modules);
    let program = vm::compile(&checked, &units).unwrap();
    let mut driver = SimulationDriver::new(47);
    let report = {
        let mut machine = Vm::new(&program, &checked, &mut driver).unwrap();
        machine.enable_coverage().unwrap();
        machine.call_test(0).unwrap();
        machine.take_coverage(&units).unwrap().unwrap()
    };
    assert_eq!(report.sources.len(), 3);
    for site in &report.sites {
        let body = &program.bodies()[site.body as usize];
        let source = report
            .sources
            .iter()
            .find(|source| source.module == site.module)
            .expect("every instruction has its canonical source");
        let unit = &units[site.module as usize - wizc::check::world::STD_MODULES];
        assert_eq!(source.name, unit.name);
        assert_eq!(source.path, unit.path);
        assert_eq!(source.source, unit.source);
        assert_eq!(site.module, body.module.0);
        assert_eq!(site.span, body.spans[site.pc as usize]);
        assert!(
            source
                .source
                .get(site.span.start as usize..site.span.end as usize)
                .is_some(),
            "site {site:?} has a source-aligned UTF-8 span"
        );
    }
    assert_eq!(
        report.failures.len(),
        declared(&program)
            .map(|body| body.failure_metadata.as_ref().unwrap().sites.len())
            .sum::<usize>()
    );
    for declaration in &report.failures {
        let metadata = program.bodies()[declaration.body as usize]
            .failure_metadata
            .as_ref()
            .unwrap();
        let origin = metadata.sites[declaration.site as usize].origin;
        match origin {
            wizc::execution::FailureSite::Source { module, span } => {
                assert_eq!(declaration.module, Some(module.0));
                assert_eq!(declaration.span, Some(span));
                let source = report
                    .sources
                    .iter()
                    .find(|source| source.module == module.0)
                    .unwrap();
                assert!(
                    source
                        .source
                        .get(span.start as usize..span.end as usize)
                        .is_some()
                );
            }
            wizc::execution::FailureSite::HostEntry => {
                assert_eq!(declaration.module, None);
                assert_eq!(declaration.span, None);
                assert!(declaration.bindings.contains(&None));
            }
        }
        for pc in &declaration.bindings {
            let probes = match pc {
                Some(pc) => &metadata.instructions[*pc as usize],
                None => &metadata.entry_probes,
            };
            assert!(probes.iter().any(|probe| probe.site.0 == declaration.site));
        }
    }
    for name in ["main", "recursive_calls"] {
        let source = report
            .sources
            .iter()
            .find(|source| source.name == name)
            .unwrap();
        assert!(
            report
                .sites
                .iter()
                .any(|site| site.module == source.module && site.counts.executions > 0)
        );
    }
    let prelude = report
        .sources
        .iter()
        .find(|source| source.path == "<prelude>")
        .unwrap();
    assert!(
        report
            .sites
            .iter()
            .any(|site| site.module == prelude.module)
    );
}

#[test]
fn coverage_refuses_foreign_stale_and_reordered_units_without_losing_counts() {
    let source = include_str!("fixtures/embedded/programs/coverage/branch_sites.wzi");
    let modules = analyzed(source);
    let checked = project::check_modules(&modules, 0).unwrap();
    let units = units(&modules);
    let program = vm::compile(&checked, &units).unwrap();
    let mut driver = SimulationDriver::new(47);
    let mut machine = Vm::new(&program, &checked, &mut driver).unwrap();
    machine.enable_coverage().unwrap();
    machine.call_test(0).unwrap();

    let stale_source = source.replace("choose", "select");
    assert_eq!(stale_source.len(), source.len());
    let mut stale: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    stale[0].source = &stale_source;
    assert!(matches!(
        machine.take_coverage(&stale),
        Err(wizc::interp::ExecutionError::UnitMismatch { index: 0, .. })
    ));
    let foreign = project::analyze_source("main", "main.wzi", source.to_string()).unwrap();
    let mut foreign_units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    foreign_units[0] = foreign.unit();
    assert!(matches!(
        machine.take_coverage(&foreign_units),
        Err(wizc::interp::ExecutionError::UnitMismatch { index: 0, .. })
    ));
    let mut reordered: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    reordered.swap(0, 1);
    assert!(matches!(
        machine.take_coverage(&reordered),
        Err(wizc::interp::ExecutionError::UnitMismatch { index: 0, .. })
    ));
    let report = machine.take_coverage(&units).unwrap().unwrap();
    assert!(report.executed_instructions > 0);
    assert!(
        report
            .sites
            .iter()
            .any(|site| site.branch && site.counts.taken > 0 && site.counts.not_taken > 0)
    );
    assert_eq!(report.sources[0].source, source);
    assert!(machine.take_coverage(&units).unwrap().is_none());
    assert!(
        vm::fault_matrix::run(
            &program,
            &checked,
            &stale,
            vm::fault_matrix::MatrixRequest {
                test: 0,
                seed: 47,
                profile: ExecutionProfile::default(),
                world: &SimulationWorld::default(),
                options: MatrixOptions::default(),
                assess_publication: None,
            }
        )
        .is_err()
    );
}

#[test]
fn compiler_try_and_assertion_origins_distinguish_attempts_from_signals() {
    let (_, report, _) = observed_fixture(
        include_str!(
            "fixtures/embedded/programs/coverage/compiler_try_and_assertion_origins_distinguish_attempts_from_signals-01.wzi"
        ),
        0,
        ExecutionProfile::default(),
    );
    let observed: Vec<_> = report
        .failures
        .iter()
        .filter(|site| site.kind == "tryPropagation" && site.counts.attempts > 0)
        .collect();
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].counts.attempts, 2);
    assert_eq!(observed[0].counts.clear_attempts, 1);
    assert_eq!(observed[0].counts.failed_attempts, 1);
    assert_eq!(observed[0].counts.signals, 1);
    assert!(observed[0].bindings.len() >= 2);
    let source = include_str!("fixtures/embedded/programs/coverage/panic_and_assertion.wzi");
    for test in 0..4 {
        let (failed, report, _) = observed_fixture(source, test, ExecutionProfile::default());
        assert_eq!(failed, test != 0);
        let category = if test < 2 { "assertion" } else { "panic" };
        assert!(report.failures.iter().any(|site| site.kind == category
            && if test == 0 {
                site.counts.clear_attempts > 0
            } else {
                site.counts.signals > 0 || site.counts.failed_boundaries > 0
            }));
        assert_eq!(report.failure_kinds.len(), 8);
        assert!(
            report
                .failures
                .iter()
                .any(|site| site.counts == SemanticCounts::default())
        );
    }
}

#[test]
fn cleanup_reports_actual_normal_unwind_and_delivery_lifecycle() {
    let source = include_str!("fixtures/embedded/programs/coverage/cleanup_paths.wzi");
    for (test, mode) in [
        (0, vm::coverage::CleanupMode::Normal),
        (1, vm::coverage::CleanupMode::Unwind),
        (2, vm::coverage::CleanupMode::Delivery),
    ] {
        let (failed, report, output) = observed_fixture(source, test, ExecutionProfile::default());
        assert_eq!(failed, test != 0);
        assert_eq!(report.cleanups.len(), 1, "{:?}", report.cleanups);
        let cleanup = &report.cleanups[0];
        assert_eq!(cleanup.mode, mode);
        assert!(cleanup.entered && cleanup.completed && cleanup.failed.is_none());
        assert!(cleanup.anchor.pc.is_some());
        assert!(output.starts_with("closed "));
    }
}

#[test]
fn a_failing_close_cleans_its_argument_fields_at_a_declared_boundary() {
    let (_, failure, report, stdout) = covered_main(include_str!(
        "fixtures/embedded/programs/resources/a_failing_close_never_closes_its_own_argument_again-07.wzi"
    ));
    assert_eq!(stdout, "closing o\nclosed inner 1\n");
    assert_eq!(failure.as_deref(), Some("before"));
    assert!(
        report.origin_errors.is_empty(),
        "{:?}",
        report.origin_errors
    );
    assert!(report.cleanup_complete, "{:?}", report.cleanups);
    let field = report
        .cleanups
        .iter()
        .find(|cleanup| cleanup.mode == vm::coverage::CleanupMode::Unwind)
        .expect("the argument's field close");
    assert!(field.entered && field.completed && field.failed.is_none());
    assert!(
        report.failures.iter().any(|site| site.kind == "cleanup"
            && site.body == field.anchor.body
            && site.bindings.contains(&field.anchor.pc)),
        "{:?}",
        field.anchor
    );
}

/// The cancellation boundary sits in the task's root body, the spawned thunk.
#[test]
fn a_cancelled_child_fails_its_cancellation_boundary_at_its_last_return() {
    let source = include_str!(
        "fixtures/embedded/programs/concurrency/a_scope_retires_its_children_before_older_owners-10.wzi"
    );
    let (program, failure, report, stdout) = covered_main(source);
    assert!(stdout.ends_with("received\nclosed late\n"), "{stdout}");
    assert_eq!(failure.as_deref(), Some("parent"));
    let thunk = program
        .bodies()
        .iter()
        .position(|body| {
            source.get(body.span.start as usize..body.span.end as usize) == Some("spawn hold(ch)")
        })
        .expect("the spawned thunk") as u32;
    let returns: Vec<_> = program.bodies()[thunk as usize]
        .code
        .iter()
        .enumerate()
        .filter(|(_, op)| matches!(op, vm::code::Op::Return(_)))
        .map(|(pc, _)| Some(pc as u32))
        .collect();
    assert!(
        report
            .failures
            .iter()
            .any(|site| site.kind == "cancellation"
                && site.body == thunk
                && site.counts.failed_boundaries > 0
                && site.bindings.iter().any(|pc| returns.contains(pc))),
        "{:?}",
        report
            .failures
            .iter()
            .filter(|site| site.body == thunk && site.kind == "cancellation")
            .collect::<Vec<_>>()
    );
}

/// A Copy body leaves a scope with its general body's cleanups.
#[test]
fn a_copy_body_credits_a_scope_exit_cleanup_to_its_own_instruction() {
    let (program, failure, report, stdout) = covered_main(include_str!(
        "fixtures/embedded/programs/coverage/a_copy_body_credits_a_scope_exit_cleanup_to_its_own_instruction-01.wzi"
    ));
    assert_eq!(failure, None);
    assert_eq!(stdout, "closed 1\n1\n");
    let general = (0..program.bodies().len())
        .find(|index| {
            let body = vm::code::BodyId(*index as u32);
            program.bodies()[*index].name == "f" && program.general_body(body) == body
        })
        .expect("the general body");
    let cleanup = report
        .cleanups
        .iter()
        .find(|cleanup| cleanup.mode == vm::coverage::CleanupMode::Normal)
        .expect("the close of `r`");
    assert!(cleanup.entered && cleanup.completed && cleanup.failed.is_none());
    assert_eq!(cleanup.anchor.body, general as u32);
    let pc = cleanup.anchor.pc.expect("an instruction anchor") as usize;
    let code = &program.bodies()[general].code;
    assert!(
        matches!(code[pc], vm::code::Op::Cleanup(..))
            && matches!(code[pc - 1], vm::code::Op::ScopeExit),
        "{:?}",
        &code[..=pc]
    );
    assert!(
        report.sites.iter().any(|site| site.body == general as u32
            && site.pc == pc as u32
            && site.counts.executions > 0),
        "{:?}",
        report.sites
    );
}

#[test]
fn scheduler_child_cancellation_and_depth_checkpoints_keep_actual_origins() {
    for source in [
        include_str!("fixtures/embedded/programs/coverage/child_failure.wzi"),
        include_str!("fixtures/embedded/programs/coverage/cancellation.wzi"),
    ] {
        let (failed, report, output) = observed_fixture(source, 0, ExecutionProfile::default());
        assert!(failed);
        for category in ["childTaskFailure", "cancellation"] {
            assert!(
                report
                    .failures
                    .iter()
                    .any(|site| site.kind == category && site.counts.failed_boundaries > 0),
                "missing {category}: {:?}",
                report.observations
            );
        }
        assert!(
            report
                .cleanups
                .iter()
                .any(|cleanup| cleanup.mode == vm::coverage::CleanupMode::Unwind
                    && cleanup.completed)
        );
        assert!(!output.is_empty());
    }
    let source = include_str!("fixtures/embedded/programs/coverage/depth_limit.wzi");
    for limit in [0, 2, 8] {
        let (failed, report, _) = observed_fixture(
            source,
            0,
            wizc::execution::ExecutionOptions {
                max_call_depth: limit,
            }
            .validate()
            .unwrap(),
        );
        assert_eq!(failed, limit != 8);
        assert!(
            report
                .failure_kinds
                .iter()
                .filter(|summary| matches!(summary.kind.as_str(), "panic" | "assertion"))
                .all(|summary| summary.failed == 0)
        );
        if limit == 2 {
            assert!(
                report
                    .observations
                    .iter()
                    .any(|event| event.outcome == "aborted"
                        && event.failure_kind == Some("resource-limit"))
            );
        }
        assert!(
            report
                .failures
                .iter()
                .any(|site| site.kind == "resourceLimit"
                    && if failed {
                        site.counts.failed_boundaries > 0
                    } else {
                        site.counts.clear_boundaries > 0
                    })
        );
        if limit == 0 {
            assert!(
                report
                    .observations
                    .iter()
                    .any(|observation| observation.anchor.pc.is_none()
                        && observation.outcome == "failed")
            );
            assert_eq!(report.executed_instructions, 0);
        }
    }
}

#[test]
fn short_circuit_and_seeded_scheduling_preserve_flags_off_behavior() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/coverage/short_circuit_and_seeded_scheduling_preserve_flags_off_behavior-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/coverage/short_circuit_and_seeded_scheduling_preserve_flags_off_behavior-02.wzi"
        ),
    ] {
        let (failed, first, output) = observed_fixture(source, 0, ExecutionProfile::default());
        let (repeated_failed, repeated, repeated_output) =
            observed_fixture(source, 0, ExecutionProfile::default());
        assert!(!failed && !repeated_failed);
        assert_eq!(first, repeated);
        assert_eq!(output, repeated_output);
    }
}

#[test]
fn recursive_delivery_with_repeated_source_anchors_preserves_each_cleanup_activation() {
    let source = include_str!("fixtures/embedded/programs/coverage/cleanup_paths.wzi");
    for test in [3, 4] {
        let (failed, report, output) = observed_fixture(source, test, ExecutionProfile::default());
        assert!(failed);
        assert_eq!(output, "entered 3\nentered 2\nentered 1\nentered 0\n");
        assert_eq!(report.cleanups.len(), 4);
        assert!(report.cleanups.iter().all(|cleanup| cleanup.mode
            == vm::coverage::CleanupMode::Delivery
            && cleanup.entered
            && !cleanup.completed
            && cleanup.failed.is_some()));
        let repeated = report.cleanups[1].anchor;
        assert_eq!(
            report
                .cleanups
                .iter()
                .filter(|cleanup| cleanup.anchor == repeated)
                .count(),
            3
        );
        let ids: std::collections::BTreeSet<_> =
            report.cleanups.iter().map(|cleanup| cleanup.id).collect();
        assert_eq!(ids.len(), 4);
        assert!(
            report
                .cleanups
                .iter()
                .any(|cleanup| cleanup.failed.as_deref() == Some("leaf cleanup failed"))
        );
    }
}

#[test]
fn a_failed_builtin_under_an_exit_keeps_its_own_cause_when_its_cleanup_fails() {
    let source = include_str!(
        "fixtures/embedded/programs/coverage/a_failed_builtin_under_an_exit_keeps_its_own_cause_when_its_cleanup_fails-01.wzi"
    );
    let (program, _, report, stdout) = covered_main(source);
    assert_eq!(stdout, "closing second\nclosing held\n");
    let holder = program
        .bodies()
        .iter()
        .position(|body| {
            body.code
                .iter()
                .any(|op| matches!(op, vm::code::Op::Call(_, vm::code::Callee::Builtin(_), ..)))
                && source
                    .get(body.span.start as usize..body.span.end as usize)
                    .is_some_and(|text| text.contains("failure.unwrap()"))
        })
        .expect("the close that unwraps") as u32;
    let boundaries: Vec<_> = report
        .observations
        .iter()
        .filter(|event| event.anchor.body == holder && event.phase == "boundary")
        .collect();
    assert!(
        boundaries
            .iter()
            .any(|event| event.outcome == "failed" && event.failure_kind == Some("panic")),
        "{boundaries:?}"
    );
    assert!(
        boundaries.iter().all(|event| event.outcome != "aborted"),
        "{boundaries:?}"
    );
}

#[test]
fn termination_is_an_aborted_panic_consultation_and_real_panics_still_count() {
    let source = include_str!("fixtures/embedded/programs/coverage/panic_and_assertion.wzi");
    let (failed, report, _) = observed_fixture(source, 4, ExecutionProfile::default());
    assert!(failed);
    assert!(
        report
            .failure_kinds
            .iter()
            .filter(|summary| matches!(summary.kind.as_str(), "panic" | "assertion"))
            .all(|summary| summary.failed == 0)
    );
    assert!(
        report
            .observations
            .iter()
            .any(|event| event.outcome == "aborted" && event.failure_kind == Some("termination"))
    );
    for test in [2, 3] {
        let (failed, report, _) = observed_fixture(source, test, ExecutionProfile::default());
        assert!(failed);
        assert!(
            report
                .failure_kinds
                .iter()
                .any(|summary| summary.kind == "panic" && summary.failed > 0)
        );
        assert!(
            report
                .observations
                .iter()
                .any(|event| event.outcome == "failed" && event.failure_kind == Some("panic"))
        );
    }
}
