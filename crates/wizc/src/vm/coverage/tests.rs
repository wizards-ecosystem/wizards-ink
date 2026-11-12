use super::*;

use crate::execution::ExecutionProfile;

#[test]
fn counts_preserve_both_outcomes_and_do_not_wrap() {
    let mut collector = Collector {
        counts: vec![vec![Counts::default()]],
        failures: vec![vec![]],
        site_kinds: vec![vec![]],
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
        fn fs_read_text(&mut self, _: &crate::runtime::files::HostPath) -> std::io::Result<String> {
            self.fail("read_text")
        }
        fn fs_write_text(
            &mut self,
            _: &crate::runtime::files::HostPath,
            _: &str,
        ) -> std::io::Result<()> {
            self.fail("write_text")
        }
        fn fs_read_bytes(
            &mut self,
            _: &crate::runtime::files::HostPath,
        ) -> std::io::Result<Vec<u8>> {
            self.fail("read_bytes")
        }
        fn fs_write_bytes(
            &mut self,
            _: &crate::runtime::files::HostPath,
            _: &[u8],
        ) -> std::io::Result<()> {
            self.fail("write_bytes")
        }
        fn fs_exists(&mut self, _: &crate::runtime::files::HostPath) -> bool {
            self.calls.push("exists");
            true
        }
        fn fs_list_dir(
            &mut self,
            _: &crate::runtime::files::HostPath,
        ) -> std::io::Result<Vec<String>> {
            self.fail("list_dir")
        }
        fn now_ms(&mut self) -> i64 {
            self.calls.push("now");
            self.simulation.now_ms
        }
        fn monotonic_ms(&mut self) -> i64 {
            self.simulation.monotonic_ms()
        }
        fn submit(&mut self, op: crate::runtime::host::HostOp) -> crate::runtime::host::OpId {
            self.calls.push("sleep");
            self.simulation.submit(op)
        }

        fn complete(&mut self, block: bool) -> Vec<crate::runtime::host::Completion> {
            self.simulation.complete(block)
        }

        fn abandon(&mut self, op: crate::runtime::host::OpId) {
            self.simulation.abandon(op);
        }

        fn process(
            &mut self,
            request: crate::runtime::host::ProcRequest,
        ) -> crate::runtime::host::ProcOutcome {
            self.simulation.process(request)
        }
        fn entropy(&mut self) -> u64 {
            self.calls.push("entropy");
            17
        }
        fn secret_bytes(&mut self, count: usize) -> std::io::Result<Vec<u8>> {
            self.calls.push("secret_bytes");
            self.simulation.secret_bytes(count)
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
    assert!(driver.begin_execution(ExecutionProfile::default()).is_err());
    assert!(driver.outcomes.is_empty());
    driver.observed(
        || panic!("flags-off request construction"),
        &Ok(()),
        |()| panic!("flags-off result mapping"),
    );
    assert!(driver.outcomes.is_empty());
    driver.anchor = Some(CodeAnchor {
        body: 3,
        pc: Some(7),
    });
    assert!(driver.stdout("out").is_err());
    assert!(driver.stderr("err").is_err());
    assert!(driver.read_line().is_err());
    assert!(driver.fs_read_text(&"a".into()).is_err());
    assert!(driver.fs_write_text(&"a".into(), "value").is_err());
    assert!(driver.fs_list_dir(&"/".into()).is_err());
    assert_eq!(driver.outcomes.len(), 6);
    assert!(driver.outcomes.iter().all(|outcome| outcome.anchor == CodeAnchor { body: 3, pc: Some(7) } && matches!(&outcome.result, HostResult::Error { category, raw_os_error: None, .. } if category == "PermissionDenied")));
    assert_eq!(driver.args(), ["argument"]);
    assert_eq!(driver.env_var("MODE").as_deref(), Some("value"));
    assert!(driver.fs_exists(&"anything".into()));
    assert_eq!(driver.now_ms(), 0);
    driver.submit(crate::runtime::host::HostOp::Sleep { ms: 5 });
    assert_eq!(driver.complete(true).len(), 1);
    assert_eq!(driver.now_ms(), 5);
    assert_eq!(driver.entropy(), 17);
    driver.request_exit(2);
    assert_eq!(driver.requested_exits(), [2]);
    assert_eq!(driver.choose_task(&[7, 8], 9), 1);
    assert_eq!(driver.choose_queued_task(&VecDeque::from([7, 8]), 9), 0);
    assert_eq!(
        driver
            .effect_trace()
            .last()
            .map(|event| event.operation.as_str()),
        Some("proc.exit:2=>Ok")
    );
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
    let mut program = crate::vm::compile(&checked, &units).unwrap();
    let mut driver = crate::runtime::SimulationDriver::new(1);
    #[cfg(not(target_family = "wasm"))]
    {
        let native = crate::native::NativeProgram::compile(&program).unwrap();
        let mut vm = crate::vm::Vm::new_native(&program, &checked, &mut driver, &native).unwrap();
        assert!(vm.enable_coverage().unwrap_err().contains("native"));
    }
    program.bodies[0].failure_metadata = None;
    let mut vm = crate::vm::Vm::new(&program, &checked, &mut driver).unwrap();
    assert!(vm.enable_coverage().unwrap_err().contains("metadata"));
    assert!(vm.take_coverage(&units).unwrap().is_none());
    drop(vm);
    assert!(driver.stdout.is_empty());
}
