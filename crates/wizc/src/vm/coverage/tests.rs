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

/// Runs both tests of the Copy-call fixture under coverage, entering the Copy body
/// where the compiler chose it or, for the control, never.
fn copy_call_report(copy: bool) -> (Report, Program, BodyId) {
    let source = include_str!("../../../tests/fixtures/embedded/programs/coverage/copy_calls.wzi");
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut program = super::super::compile(&checked, &units).unwrap();
    let pick = checked
        .world
        .fns
        .iter()
        .position(|info| info.name == "pick")
        .unwrap();
    let general = program.fns[pick];
    assert!(program.copy_fns[pick].is_some());
    if !copy {
        for body in &mut program.bodies {
            body.copy_calls.clear();
        }
    }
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

#[test]
fn a_copy_body_counts_for_its_general_body_and_declares_nothing() {
    let (copied, program, general) = copy_call_report(true);
    let (control, _, _) = copy_call_report(false);
    assert_eq!(copied.total_instructions, control.total_instructions);
    assert_eq!(copied.total_branch_outcomes, control.total_branch_outcomes);
    assert_eq!(
        copied
            .failure_kinds
            .iter()
            .map(|kind| kind.declared)
            .collect::<Vec<_>>(),
        control
            .failure_kinds
            .iter()
            .map(|kind| kind.declared)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        copied.total_instructions,
        program
            .bodies()
            .iter()
            .enumerate()
            .filter(|(index, _)| program.general_body(BodyId(*index as u32)).0 == *index as u32)
            .map(|(_, body)| body.code.len())
            .sum::<usize>()
    );
    assert!(
        copied
            .sites
            .iter()
            .all(|site| site.body == program.general_body(BodyId(site.body)).0)
    );
    let module = program.body(general).module;
    let picked = |body: u32| {
        let info = program.body(BodyId(body));
        info.module == module
            && program.general_body(BodyId(body)).0 == body
            && !info.name.starts_with("test ")
    };
    let covered = |report: &Report| {
        report
            .sites
            .iter()
            .filter(|site| picked(site.body) && site.branch)
            .map(|site| {
                (
                    site.body,
                    site.pc,
                    site.counts.taken > 0,
                    site.counts.not_taken > 0,
                )
            })
            .collect::<Vec<_>>()
    };
    let branches = covered(&copied);
    assert_eq!(branches, covered(&control));
    let closure = program
        .closure_bodies
        .values()
        .find(|body| program.body(**body).module == module)
        .unwrap();
    assert!(
        branches
            .iter()
            .any(|(body, _, taken, not_taken)| *body == closure.0 && *taken && *not_taken),
        "{branches:?}"
    );
    assert!(
        branches
            .iter()
            .any(|(body, _, taken, not_taken)| *body == general.0 && *taken && *not_taken),
        "{branches:?}"
    );
    assert!(
        program
            .copy_of
            .values()
            .any(|body| program.body(*body).name == "default")
    );
    assert!(program.copy_of.values().any(|body| body == closure));
    let source = include_str!("../../../tests/fixtures/embedded/programs/coverage/copy_calls.wzi");
    let lines = |report: &Report| {
        report
            .sites
            .iter()
            .filter(|site| picked(site.body) && site.counts.executions > 0)
            .map(|site| source[..site.span.start as usize].matches('\n').count() + 1)
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(lines(&copied), lines(&control));
    let panicked = |report: &Report| {
        report
            .failures
            .iter()
            .filter(|site| site.body == general.0 && site.kind == "panic" && site.counts.failed())
            .count()
    };
    assert_eq!(panicked(&copied), 1);
    assert_eq!(panicked(&copied), panicked(&control));
}
