use super::*;

#[test]
fn counts_preserve_both_outcomes_and_do_not_wrap() {
    let mut collector = Collector {
        counts: vec![vec![Counts::default()]],
        failures: vec![vec![]],
        bindings: vec![(vec![], vec![vec![]])],
        observations: vec![],
        cleanups: vec![],
        host_outcomes: vec![],
        origin_errors: vec![],
    };
    collector.instruction(BodyId(0), 0);
    collector.branch(BodyId(0), 0, true);
    collector.branch(BodyId(0), 0, false);
    assert_eq!(
        collector.counts[0][0],
        Counts {
            executions: 1,
            taken: 1,
            not_taken: 1
        }
    );
    collector.counts[0][0].executions = u64::MAX;
    collector.instruction(BodyId(0), 0);
    assert_eq!(collector.counts[0][0].executions, u64::MAX);
}

#[test]
fn driver_forwards_every_method_and_records_actual_errors_after_calls() {
    use crate::runtime::RuntimeDriver;
    use std::collections::VecDeque;
    struct Custom {
        simulation: crate::runtime::SimulationDriver,
        calls: Vec<&'static str>,
    }
    impl Custom {
        fn fail<T>(&mut self, operation: &'static str) -> std::io::Result<T> {
            self.calls.push(operation);
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                operation,
            ))
        }
    }
    impl RuntimeDriver for Custom {
        fn begin_execution(
            &mut self,
            profile: crate::execution::ExecutionProfile,
        ) -> Result<(), crate::execution::ConfigurationError> {
            self.calls.push("begin");
            Err(crate::execution::ConfigurationError::DriverCallDepth {
                configured: 1,
                requested: profile.max_call_depth(),
            })
        }
        fn stdout(&mut self, _: &str) -> std::io::Result<()> {
            self.fail("stdout")
        }
        fn stderr(&mut self, _: &str) -> std::io::Result<()> {
            self.fail("stderr")
        }
        fn read_line(&mut self) -> std::io::Result<Option<String>> {
            self.fail("read_line")
        }
        fn args(&mut self) -> &[String] {
            self.calls.push("args");
            &self.simulation.args
        }
        fn env_var(&mut self, name: &str) -> Option<String> {
            self.calls.push("env_var");
            self.simulation.env.get(name).cloned()
        }
        fn fs_read_text(&mut self, _: &str) -> std::io::Result<String> {
            self.fail("read_text")
        }
        fn fs_write_text(&mut self, _: &str, _: &str) -> std::io::Result<()> {
            self.fail("write_text")
        }
        fn fs_read_bytes(&mut self, _: &str) -> std::io::Result<Vec<u8>> {
            self.fail("read_bytes")
        }
        fn fs_write_bytes(&mut self, _: &str, _: &[u8]) -> std::io::Result<()> {
            self.fail("write_bytes")
        }
        fn fs_exists(&mut self, _: &str) -> bool {
            self.calls.push("exists");
            true
        }
        fn fs_list_dir(&mut self, _: &str) -> std::io::Result<Vec<String>> {
            self.fail("list_dir")
        }
        fn now_ms(&mut self) -> i64 {
            self.calls.push("now");
            self.simulation.now_ms
        }
        fn sleep_ms(&mut self, ms: u64) {
            self.calls.push("sleep");
            self.simulation.sleep_ms(ms);
        }
        fn entropy(&mut self) -> u64 {
            self.calls.push("entropy");
            17
        }
        fn request_exit(&mut self, code: u8) {
            self.calls.push("exit");
            self.simulation.request_exit(code);
        }
        fn choose_task(&mut self, _: &[usize], _: u64) -> usize {
            self.calls.push("choose");
            1
        }
        fn choose_queued_task(&mut self, _: &VecDeque<usize>, _: u64) -> usize {
            self.calls.push("queued");
            0
        }
        fn effect_trace(&self) -> &[crate::runtime::EffectEvent] {
            self.simulation.effect_trace()
        }
        fn requested_exits(&self) -> &[u8] {
            self.simulation.requested_exits()
        }
        fn finish(&mut self) {
            self.calls.push("finish");
            self.simulation.finish();
        }
    }
    let mut custom = Custom {
        simulation: crate::runtime::SimulationDriver::new(1),
        calls: Vec::new(),
    };
    custom.simulation.args.push("argument".to_string());
    custom
        .simulation
        .env
        .insert("MODE".to_string(), "value".to_string());
    let mut driver = Driver::new(&mut custom);
    assert!(driver.begin_execution(Default::default()).is_err());
    assert!(driver.outcomes.is_empty());
    driver.observed(
        || panic!("flags-off request construction"),
        &Ok(()),
        |_| panic!("flags-off result mapping"),
    );
    assert!(driver.outcomes.is_empty());
    driver.anchor = Some(CodeAnchor {
        body: 3,
        pc: Some(7),
    });
    assert!(driver.stdout("out").is_err());
    assert!(driver.stderr("err").is_err());
    assert!(driver.read_line().is_err());
    assert!(driver.fs_read_text("a").is_err());
    assert!(driver.fs_write_text("a", "value").is_err());
    assert!(driver.fs_list_dir("/").is_err());
    assert_eq!(driver.outcomes.len(), 6);
    assert!(driver.outcomes.iter().all(|outcome| outcome.anchor == CodeAnchor { body: 3, pc: Some(7) } && matches!(&outcome.result, HostResult::Error { category, raw_os_error: None, .. } if category == "PermissionDenied")));
    assert_eq!(driver.args(), ["argument"]);
    assert_eq!(driver.env_var("MODE").as_deref(), Some("value"));
    assert!(driver.fs_exists("anything"));
    assert_eq!(driver.now_ms(), 0);
    driver.sleep_ms(5);
    assert_eq!(driver.now_ms(), 5);
    assert_eq!(driver.entropy(), 17);
    driver.request_exit(2);
    assert_eq!(driver.requested_exits(), [2]);
    assert_eq!(driver.choose_task(&[7, 8], 9), 1);
    assert_eq!(driver.choose_queued_task(&VecDeque::from([7, 8]), 9), 0);
    assert_eq!(driver.effect_trace().len(), 2);
    driver.finish();
    drop(driver);
    assert_eq!(
        custom.calls,
        [
            "begin",
            "stdout",
            "stderr",
            "read_line",
            "read_text",
            "write_text",
            "list_dir",
            "args",
            "env_var",
            "exists",
            "now",
            "sleep",
            "now",
            "entropy",
            "exit",
            "choose",
            "queued",
            "finish"
        ]
    );
}

#[test]
fn missing_metadata_and_native_coverage_refuse_before_guest_execution() {
    let source =
        include_str!("../../../tests/fixtures/embedded/programs/coverage/branch_sites.wzi");
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut program = super::super::compile(&checked, &units).unwrap();
    let mut driver = crate::runtime::SimulationDriver::new(1);
    #[cfg(not(target_family = "wasm"))]
    {
        let native = crate::native::NativeProgram::compile(&program).unwrap();
        let mut vm =
            super::super::Vm::new_native(&program, &checked, &mut driver, &native).unwrap();
        assert!(vm.enable_coverage().unwrap_err().contains("native"));
    }
    program.bodies[0].failure_metadata = None;
    let mut vm = super::super::Vm::new(&program, &checked, &mut driver).unwrap();
    assert!(vm.enable_coverage().unwrap_err().contains("metadata"));
    assert!(vm.take_coverage(&units).unwrap().is_none());
    drop(vm);
    assert!(driver.stdout.is_empty());
}

fn copy_call_report(copy: bool) -> (Report, Program, BodyId) {
    let source = include_str!("../../../tests/fixtures/embedded/programs/coverage/copy_calls.wzi");
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let mut checked = crate::project::check_modules(&modules, 0).unwrap();
    if !copy {
        checked.drop_copy_plan();
    }
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = super::super::compile(&checked, &units).unwrap();
    let pick = checked
        .world
        .fns
        .iter()
        .position(|info| info.name == "pick")
        .unwrap();
    let general = program.fns[pick];
    assert_eq!(program.copy_fns[pick].is_some(), copy);
    let mut driver = crate::runtime::SimulationDriver::new(1);
    let report = {
        let mut vm = super::super::Vm::new(&program, &checked, &mut driver).unwrap();
        vm.enable_coverage().unwrap();
        vm.call_test(0).unwrap();
        assert!(vm.call_test(1).is_err());
        vm.take_coverage(&units).unwrap().unwrap()
    };
    (report, program, general)
}

/// The general bodies of `pick`, its default and its closure, which every plan shares.
fn picked(program: &Program, general: BodyId, body: u32) -> bool {
    let info = program.body(BodyId(body));
    info.module == program.body(general).module
        && program.general_body(BodyId(body)).0 == body
        && !info.name.starts_with("test ")
}

/// Branch outcomes of `pick`'s bodies, keyed by body span and pc, which both
/// programs share although their body ids differ.
fn branch_outcomes(
    report: &Report,
    program: &Program,
    general: BodyId,
) -> Vec<(Span, u32, bool, bool)> {
    let mut outcomes: Vec<_> = report
        .sites
        .iter()
        .filter(|site| picked(program, general, site.body) && site.branch)
        .map(|site| {
            (
                program.body(BodyId(site.body)).span,
                site.pc,
                site.counts.taken > 0,
                site.counts.not_taken > 0,
            )
        })
        .collect();
    outcomes.sort_by_key(|(span, pc, ..)| (span.start, span.end, *pc));
    outcomes
}

/// The run without Copy plans is the control: a Copy body declares no sites,
/// and what runs there counts for the general body's sites. Callers are left
/// out of the comparison, since a caller that enters a Copy body compiles its
/// default arguments with the Copy plan's classes.
#[test]
fn a_copy_body_counts_for_its_general_body_and_declares_nothing() {
    let (copied, program, general) = copy_call_report(true);
    let (control, plain, plain_general) = copy_call_report(false);
    assert!(plain.copy_of.is_empty());
    assert_eq!(copied.total_instructions, control.total_instructions);
    assert_eq!(copied.total_branch_outcomes, control.total_branch_outcomes);
    let declared = |report: &Report, program: &Program, general: BodyId| {
        let mut kinds: Vec<_> = report
            .failures
            .iter()
            .filter(|site| picked(program, general, site.body))
            .map(|site| (program.body(BodyId(site.body)).span, site.kind.clone()))
            .collect();
        kinds.sort_by(|left, right| {
            (left.0.start, left.0.end, &left.1).cmp(&(right.0.start, right.0.end, &right.1))
        });
        kinds
    };
    assert_eq!(
        declared(&copied, &program, general),
        declared(&control, &plain, plain_general)
    );
    assert!(
        copied
            .sites
            .iter()
            .all(|site| site.body == program.general_body(BodyId(site.body)).0)
    );
    let branches = branch_outcomes(&copied, &program, general);
    assert_eq!(branches, branch_outcomes(&control, &plain, plain_general));
    let closure = *program
        .closure_bodies
        .values()
        .find(|body| program.body(**body).module == program.body(general).module)
        .unwrap();
    for body in [general, closure] {
        let span = program.body(body).span;
        assert!(
            branches
                .iter()
                .any(|(at, _, taken, not_taken)| *at == span && *taken && *not_taken),
            "{branches:?}"
        );
    }
    assert!(
        program
            .copy_of
            .values()
            .any(|body| program.body(*body).name == "default")
    );
    assert!(program.copy_of.values().any(|body| *body == closure));
    let source = include_str!("../../../tests/fixtures/embedded/programs/coverage/copy_calls.wzi");
    let lines = |report: &Report, program: &Program, general: BodyId| {
        report
            .sites
            .iter()
            .filter(|site| picked(program, general, site.body) && site.counts.executions > 0)
            .map(|site| source[..site.span.start as usize].matches('\n').count() + 1)
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(
        lines(&copied, &program, general),
        lines(&control, &plain, plain_general)
    );
    let panicked = |report: &Report, general: BodyId| {
        report
            .failures
            .iter()
            .filter(|site| site.body == general.0 && site.kind == "panic" && site.counts.failed())
            .count()
    };
    assert_eq!(panicked(&copied, general), 1);
    assert_eq!(panicked(&control, plain_general), 1);
}

#[test]
fn a_copy_body_failure_observation_without_a_counterpart_is_an_origin_error() {
    let observation = |site| SemanticObservation {
        sequence: 0,
        anchor: CodeAnchor {
            body: 1,
            pc: Some(0),
        },
        site,
        phase: "boundary".to_string(),
        outcome: "failed".to_string(),
        failure_kind: None,
    };
    let mut collector = Collector {
        counts: vec![vec![Counts::default()], vec![Counts::default()]],
        failures: vec![vec![], vec![]],
        bindings: vec![(vec![], vec![vec![]]), (vec![], vec![vec![]])],
        observations: vec![observation(0), observation(1)],
        cleanups: vec![],
        host_outcomes: vec![],
        origin_errors: vec![],
    };
    let homes = [
        None,
        Some(Home {
            body: 0,
            pcs: vec![Some(0)],
            sites: vec![None, Some(0)],
        }),
    ];
    collector.fold_copies(&homes);
    assert_eq!(collector.observations.len(), 1);
    assert_eq!(collector.observations[0].site, 0);
    assert_eq!(collector.observations[0].anchor.body, 0);
    assert_eq!(
        collector.origin_errors,
        ["failure origin is absent for body 1 site 0"]
    );
}

#[test]
fn a_copy_body_site_beyond_its_general_body_counts_at_the_site_with_its_origin() {
    use crate::check::types::ModuleId;
    use crate::span::Span;
    let site = |start| FailureSite {
        kind: FailureSiteKind::Panic,
        origin: FailureOrigin::Source {
            module: ModuleId(0),
            span: Span::new(start, start + 1),
        },
    };
    let general = [site(1), site(2)];
    let copy = [site(2), site(1), site(1), site(9)];
    let paired = pair_sites(&copy, &general);
    assert_eq!(paired, [Some(1), Some(0), Some(0), None]);
    let observation = |site| SemanticObservation {
        sequence: 0,
        anchor: CodeAnchor {
            body: 1,
            pc: Some(0),
        },
        site,
        phase: "boundary".to_string(),
        outcome: "clear".to_string(),
        failure_kind: None,
    };
    let mut collector = Collector {
        counts: vec![vec![Counts::default()], vec![Counts::default()]],
        failures: vec![vec![], vec![]],
        bindings: vec![(vec![], vec![vec![]]), (vec![], vec![vec![]])],
        observations: vec![observation(2), observation(3)],
        cleanups: vec![],
        host_outcomes: vec![],
        origin_errors: vec![],
    };
    collector.fold_copies(&[
        None,
        Some(Home {
            body: 0,
            pcs: vec![Some(0)],
            sites: paired,
        }),
    ]);
    assert_eq!(collector.observations.len(), 1);
    assert_eq!(collector.observations[0].site, 0);
    assert_eq!(collector.observations[0].anchor.body, 0);
    assert_eq!(
        collector.origin_errors,
        ["failure origin is absent for body 1 site 3"]
    );
}
