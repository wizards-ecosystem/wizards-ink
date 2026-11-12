use wizc::authority::Launch;
use wizc::execution::{ExecutionOptions, FailureCause, FailureSite, TaskKey};
use wizc::interp::{self, Panic};
use wizc::project;
use wizc::runtime::{EffectEvent, RuntimeDriver, ScheduleStrategy, SimulationDriver};
use wizc::vm;

use super::core_reference::cleanup::{Cause, Failure, Observation};

#[derive(Clone, Copy, Debug)]
pub(super) enum Backend {
    Tree,
    Vm,
    #[cfg(all(not(target_family = "wasm"), not(miri)))]
    NativeRegions,
}

#[derive(Debug)]
pub(super) struct Run {
    pub backend: Backend,
    pub observation: Observation,
    pub decisions: Vec<usize>,
    pub parking: Parking,
}

#[derive(Default, Debug)]
pub(super) struct Parking {
    pub receive_marker: bool,
    pub received_marker: bool,
    pub receive_parked: bool,
    pub join_parked: bool,
    pub choices: Vec<ParkChoice>,
}

impl Parking {
    pub(super) fn witness(&self, phase: u8) -> Option<&ParkChoice> {
        assert!(
            self.choices
                .windows(2)
                .all(|pair| pair[0].event < pair[1].event)
        );
        self.choices.iter().find(|choice| {
            choice.phase == phase
                && !choice.runnable.contains(&choice.actor)
                && choice.selected != choice.actor
                && choice.runnable.contains(&choice.selected)
        })
    }
}

#[derive(Debug)]
pub(super) struct ParkChoice {
    pub phase: u8,
    pub event: u64,
    pub actor: usize,
    pub runnable: Vec<usize>,
    pub selected: usize,
}

struct ObservedDriver<'inner> {
    inner: &'inner mut SimulationDriver,
    decisions: Vec<usize>,
    current: Option<usize>,
    cleanup: Option<usize>,
    phase: u8,
    parking: Parking,
}

impl ObservedDriver<'_> {
    fn selected(&mut self, runnable: impl Iterator<Item = usize>, index: usize, event: u64) {
        let runnable: Vec<_> = runnable.collect();
        if let Some(actor) = self.cleanup
            && matches!(self.phase, 1 | 2)
        {
            self.parking.choices.push(ParkChoice {
                phase: self.phase,
                event,
                actor,
                selected: runnable[index],
                runnable: runnable.clone(),
            });
        }
        if self.cleanup.is_some_and(|task| !runnable.contains(&task)) {
            self.parking.receive_parked |= self.phase == 1;
            self.parking.join_parked |= self.phase == 2;
        }
        self.current = Some(runnable[index]);
        self.decisions.push(index);
    }
}

impl RuntimeDriver for ObservedDriver<'_> {
    fn begin_execution(
        &mut self,
        profile: wizc::execution::ExecutionProfile,
    ) -> Result<(), wizc::execution::ConfigurationError> {
        self.inner.begin_execution(profile)
    }
    fn stdout(&mut self, text: &str) -> std::io::Result<()> {
        match text.trim_end_matches('\n') {
            "cleanup receive" => {
                self.cleanup = self.current;
                assert!(self.cleanup.is_some());
                self.phase = 1;
                self.parking.receive_marker = true;
            }
            "cleanup received" => {
                assert_eq!(self.current, self.cleanup);
                self.phase = 2;
                self.parking.received_marker = true;
            }
            "cleanup helper done" => self.phase = 3,
            "closed sibling" => self.phase = 4,
            _ => {}
        }
        self.inner.stdout(text)
    }
    fn stderr(&mut self, text: &str) -> std::io::Result<()> {
        self.inner.stderr(text)
    }
    fn read_line(&mut self) -> std::io::Result<Option<String>> {
        self.inner.read_line()
    }
    fn args(&mut self) -> &[String] {
        self.inner.args()
    }
    fn env_var(&mut self, name: &str) -> Option<String> {
        self.inner.env_var(name)
    }
    fn fs_read_text(&mut self, path: &wizc::runtime::files::HostPath) -> std::io::Result<String> {
        self.inner.fs_read_text(path)
    }
    fn fs_write_text(
        &mut self,
        path: &wizc::runtime::files::HostPath,
        text: &str,
    ) -> std::io::Result<()> {
        self.inner.fs_write_text(path, text)
    }
    fn fs_read_bytes(&mut self, path: &wizc::runtime::files::HostPath) -> std::io::Result<Vec<u8>> {
        self.inner.fs_read_bytes(path)
    }
    fn fs_write_bytes(
        &mut self,
        path: &wizc::runtime::files::HostPath,
        bytes: &[u8],
    ) -> std::io::Result<()> {
        self.inner.fs_write_bytes(path, bytes)
    }
    fn fs_exists(&mut self, path: &wizc::runtime::files::HostPath) -> bool {
        self.inner.fs_exists(path)
    }
    fn fs_list_dir(
        &mut self,
        path: &wizc::runtime::files::HostPath,
    ) -> std::io::Result<Vec<String>> {
        self.inner.fs_list_dir(path)
    }
    fn now_ms(&mut self) -> i64 {
        self.inner.now_ms()
    }
    fn monotonic_ms(&mut self) -> i64 {
        self.inner.monotonic_ms()
    }
    fn submit(&mut self, op: wizc::runtime::host::HostOp) -> wizc::runtime::host::OpId {
        self.inner.submit(op)
    }

    fn complete(&mut self, block: bool) -> Vec<wizc::runtime::host::Completion> {
        self.inner.complete(block)
    }

    fn abandon(&mut self, op: wizc::runtime::host::OpId) {
        self.inner.abandon(op);
    }

    fn process(
        &mut self,
        request: wizc::runtime::host::ProcRequest,
    ) -> wizc::runtime::host::ProcOutcome {
        self.inner.process(request)
    }
    fn entropy(&mut self) -> u64 {
        self.inner.entropy()
    }
    fn secret_bytes(&mut self, count: usize) -> std::io::Result<Vec<u8>> {
        self.inner.secret_bytes(count)
    }
    fn loads_native(&self) -> bool {
        self.inner.loads_native()
    }
    fn native(&mut self, call: &str, digest: &str) -> std::io::Result<wizc::runtime::NativeAnswer> {
        self.inner.native(call, digest)
    }
    fn capability(&mut self, event: wizc::authority::audit::CapabilityEvent) {
        self.inner.capability(event);
    }
    fn through(&mut self, capability: &'static str) {
        self.inner.through(capability);
    }
    fn network(&mut self, request: wizc::runtime::NetRequest) -> wizc::runtime::NetOutcome {
        self.inner.network(request)
    }
    fn request_exit(&mut self, code: u8) {
        self.inner.request_exit(code);
    }
    fn choose_task(&mut self, runnable: &[usize], event: u64) -> usize {
        let index = self.inner.choose_task(runnable, event);
        self.selected(runnable.iter().copied(), index, event);
        index
    }
    fn choose_queued_task(
        &mut self,
        runnable: &std::collections::VecDeque<usize>,
        event: u64,
    ) -> usize {
        let index = self.inner.choose_queued_task(runnable, event);
        self.selected(runnable.iter().copied(), index, event);
        index
    }
    fn effect_trace(&self) -> &[EffectEvent] {
        self.inner.effect_trace()
    }
    fn requested_exits(&self) -> &[u8] {
        self.inner.requested_exits()
    }
    fn finish(&mut self) {
        self.inner.finish();
    }
}

fn cause(failure: &Panic) -> Cause {
    match &failure.cause {
        FailureCause::Panic | FailureCause::Deadlock => Cause::Panic(failure.message.clone()),
        FailureCause::Cancellation => Cause::Cancellation,
        FailureCause::Termination(code) => Cause::Termination(*code),
        FailureCause::ComponentTrap(_) => {
            unreachable!("no oracle program instantiates a component")
        }
        FailureCause::ResourceLimit(limit) => Cause::Depth {
            limit: limit.limit,
            attempted: limit.attempted,
            child: limit.task != TaskKey::ROOT,
            callee: limit.callee.name.clone(),
            host: matches!(limit.site, FailureSite::HostEntry),
        },
    }
}

fn failure(failure: &Panic) -> Failure {
    let mut pending: Vec<_> = failure.suppressed.iter().rev().collect();
    let mut suppressed = Vec::new();
    while let Some(next) = pending.pop() {
        suppressed.push(cause(next));
        pending.extend(next.suppressed.iter().rev());
    }
    Failure {
        primary: cause(failure),
        suppressed,
    }
}

pub(super) fn sequential(source: &str, maximum: u32) -> Vec<Run> {
    run(source, maximum, 41, &ScheduleStrategy::Fifo, true)
}

pub(super) fn scheduled(
    source: &str,
    maximum: u32,
    seed: u64,
    strategy: &ScheduleStrategy,
) -> Vec<Run> {
    run(source, maximum, seed, strategy, false)
}

fn run(source: &str, maximum: u32, seed: u64, strategy: &ScheduleStrategy, tree: bool) -> Vec<Run> {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    assert!(
        modules
            .iter()
            .all(|module| module.syntax_diagnostics().is_empty()),
        "{:?}",
        modules
            .iter()
            .flat_map(wizc::project::ModuleData::syntax_diagnostics)
            .collect::<Vec<_>>()
    );
    let checked = project::check_modules(&modules, 0).unwrap();
    let diagnostics: Vec<_> = checked
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter())
        .collect();
    assert!(!checked.has_errors(), "{diagnostics:?}\n{source}");
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let launch = Launch::unflagged(&checked);
    let profile = ExecutionOptions {
        max_call_depth: maximum,
    }
    .validate()
    .unwrap();
    let mut backends = vec![Backend::Vm];
    if tree {
        backends.push(Backend::Tree);
    }
    #[cfg(all(not(target_family = "wasm"), not(miri)))]
    backends.push(Backend::NativeRegions);
    #[cfg(all(not(target_family = "wasm"), not(miri)))]
    let program = vm::compile(&checked, &units).expect("checked source compiles");
    #[cfg(all(not(target_family = "wasm"), not(miri)))]
    let native = wizc::native::NativeProgram::compile(&program).expect("native regions lower");
    let mut runs = Vec::new();
    for backend in backends {
        eprintln!("backend={backend:?}, maximum={maximum}");
        let mut driver = SimulationDriver::with_profile(seed, profile);
        driver.strategy = strategy.clone();
        let mut observed = ObservedDriver {
            inner: &mut driver,
            decisions: Vec::new(),
            current: None,
            cleanup: None,
            phase: 0,
            parking: Parking::default(),
        };
        let outcome = match backend {
            Backend::Tree => {
                interp::run_main_with_profile(&checked, &units, &launch, &mut observed, profile)
            }
            Backend::Vm => {
                vm::run_main_with_profile(&checked, &units, &launch, &mut observed, profile)
            }
            #[cfg(all(not(target_family = "wasm"), not(miri)))]
            Backend::NativeRegions => vm::run_main_on(
                &checked,
                &units,
                &launch,
                &mut observed,
                profile,
                Some(vm::NativeTier {
                    program: &program,
                    native: &native,
                }),
            ),
        };
        let decisions = observed.decisions;
        let parking = observed.parking;
        assert!(outcome.entry_error.is_none() && outcome.configuration_error.is_none());
        assert!(driver.stderr.is_empty());
        assert_eq!(outcome.code, u8::from(outcome.failure_detail.is_some()));
        assert_eq!(outcome.failure.is_some(), outcome.failure_detail.is_some());
        assert_eq!(driver.divergence(), None);
        runs.push(Run {
            backend,
            decisions,
            parking,
            observation: Observation {
                stdout: driver.stdout,
                failure: outcome.failure_detail.as_ref().map(failure),
            },
        });
    }
    runs
}
