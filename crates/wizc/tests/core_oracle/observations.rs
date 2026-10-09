use super::core_reference::cleanup::{Cause, Failure, Observation};
use wizc::authority::Launch;
use wizc::execution::{ExecutionOptions, FailureCause, FailureSite, TaskKey};
use wizc::interp::{self, Panic};
use wizc::project;
use wizc::runtime::{EffectEvent, RuntimeDriver, ScheduleStrategy, SimulationDriver};
use wizc::vm;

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
}

struct ObservedDriver<'a> {
    inner: &'a mut SimulationDriver,
    decisions: Vec<usize>,
}

impl RuntimeDriver for ObservedDriver<'_> {
    fn begin_execution(
        &mut self,
        profile: wizc::execution::ExecutionProfile,
    ) -> Result<(), wizc::execution::ConfigurationError> {
        self.inner.begin_execution(profile)
    }
    fn stdout(&mut self, text: &str) -> std::io::Result<()> {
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
    fn fs_read_text(&mut self, path: &str) -> std::io::Result<String> {
        self.inner.fs_read_text(path)
    }
    fn fs_write_text(&mut self, path: &str, text: &str) -> std::io::Result<()> {
        self.inner.fs_write_text(path, text)
    }
    fn fs_exists(&mut self, path: &str) -> bool {
        self.inner.fs_exists(path)
    }
    fn fs_list_dir(&mut self, path: &str) -> std::io::Result<Vec<String>> {
        self.inner.fs_list_dir(path)
    }
    fn now_ms(&mut self) -> i64 {
        self.inner.now_ms()
    }
    fn sleep_ms(&mut self, ms: u64) {
        self.inner.sleep_ms(ms)
    }
    fn entropy(&mut self) -> u64 {
        self.inner.entropy()
    }
    fn request_exit(&mut self, code: u8) {
        self.inner.request_exit(code)
    }
    fn choose_task(&mut self, runnable: &[usize], event: u64) -> usize {
        let index = self.inner.choose_task(runnable, event);
        self.decisions.push(index);
        index
    }
    fn choose_queued_task(
        &mut self,
        runnable: &std::collections::VecDeque<usize>,
        event: u64,
    ) -> usize {
        let index = self.inner.choose_queued_task(runnable, event);
        self.decisions.push(index);
        index
    }
    fn effect_trace(&self) -> &[EffectEvent] {
        self.inner.effect_trace()
    }
    fn requested_exits(&self) -> &[u8] {
        self.inner.requested_exits()
    }
    fn finish(&mut self) {
        self.inner.finish()
    }
}

fn cause(failure: &Panic) -> Cause {
    match &failure.cause {
        FailureCause::Panic => Cause::Panic(failure.message.clone()),
        FailureCause::Cancellation => Cause::Cancellation,
        FailureCause::Termination(code) => Cause::Termination(*code),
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
    run(source, maximum, 41, ScheduleStrategy::Fifo, true)
}

pub(super) fn scheduled(
    source: &str,
    maximum: u32,
    seed: u64,
    strategy: ScheduleStrategy,
) -> Vec<Run> {
    run(source, maximum, seed, strategy, false)
}

fn run(source: &str, maximum: u32, seed: u64, strategy: ScheduleStrategy, tree: bool) -> Vec<Run> {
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
            .flat_map(|module| module.syntax_diagnostics())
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
        assert!(outcome.entry_error.is_none() && outcome.configuration_error.is_none());
        assert!(driver.stderr.is_empty());
        assert_eq!(
            outcome.code,
            if outcome.failure_detail.is_some() {
                1
            } else {
                0
            }
        );
        assert_eq!(outcome.failure.is_some(), outcome.failure_detail.is_some());
        assert_eq!(driver.divergence(), None);
        runs.push(Run {
            backend,
            decisions,
            observation: Observation {
                stdout: driver.stdout,
                failure: outcome.failure_detail.as_ref().map(failure),
            },
        });
    }
    runs
}
