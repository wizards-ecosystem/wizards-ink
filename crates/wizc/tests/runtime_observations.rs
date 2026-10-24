use wizc::runtime::observations::{
    Backend, Category, Checkpoint, Collector, HostOperation, HostOutcome, Kind, Limits,
    Observation, ObservedDriver, Refusal, Timing, Wait,
};
use wizc::runtime::{EffectEvent, RuntimeDriver, SimulationDriver};

struct Witness {
    inner: SimulationDriver,
    sites: usize,
    panic_read: bool,
    latch: Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
    /// Runs `SEPARATIONS` unobserved inside each stdout callback, on the tree walker when true.
    nest: Option<bool>,
}

fn modules(source: &str) -> Vec<wizc::project::ModuleData> {
    wizc::project::with_prelude(vec![
        wizc::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap()
}

fn run(
    source: &str,
    driver: &mut dyn RuntimeDriver,
    tree: bool,
    limits: Limits,
    timing: Timing,
) -> (
    wizc::interp::RunOutcome,
    Collector,
    wizc::memory::RuntimeCounters,
) {
    let modules = modules(source);
    let checked = wizc::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|m| m.unit()).collect();
    let launch = wizc::authority::Launch::unflagged(&checked);
    let execute = |driver: &mut dyn RuntimeDriver| {
        if tree {
            wizc::interp::run_main_with_driver(&checked, &units, &launch, driver)
        } else {
            wizc::vm::run_main_with_driver(&checked, &units, &launch, driver)
        }
    };
    let mut observed = ObservedDriver::new(
        driver,
        Collector::new(
            &units,
            if tree { Backend::TreeWalk } else { Backend::Vm },
            47,
            Default::default(),
            timing,
            limits,
        ),
    );
    wizc::memory::reset_runtime_counters();
    let outcome = execute(&mut observed);
    let counters = wizc::memory::runtime_counters();
    wizc::memory::stop_runtime_counters();
    let mut collector = observed.collector;
    collector.finish(&outcome);
    (outcome, collector, counters)
}

fn run_plain(
    source: &str,
    driver: &mut dyn RuntimeDriver,
    tree: bool,
) -> (wizc::interp::RunOutcome, wizc::memory::RuntimeCounters) {
    let modules = modules(source);
    let checked = wizc::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|m| m.unit()).collect();
    let launch = wizc::authority::Launch::unflagged(&checked);
    wizc::memory::reset_runtime_counters();
    let outcome = if tree {
        wizc::interp::run_main_with_driver(&checked, &units, &launch, driver)
    } else {
        wizc::vm::run_main_with_driver(&checked, &units, &launch, driver)
    };
    let counters = wizc::memory::runtime_counters();
    wizc::memory::stop_runtime_counters();
    (outcome, counters)
}

fn twin(source: &str, tree: bool, limits: Limits) -> Collector {
    // Warm the per-thread immortal literals equally before comparing value costs.
    run_plain(source, &mut SimulationDriver::new(47), tree);
    let mut plain = SimulationDriver::new(47);
    let (baseline, costs) = run_plain(source, &mut plain, tree);
    let mut enabled = SimulationDriver::new(47);
    let (outcome, collector, observed_costs) =
        run(source, &mut enabled, tree, limits, Timing::Logical);
    assert_eq!(baseline.code, outcome.code);
    assert_eq!(baseline.failure, outcome.failure);
    assert_eq!(plain.stdout, enabled.stdout);
    assert_eq!(plain.stderr, enabled.stderr);
    assert_eq!(plain.effect_trace(), enabled.effect_trace());
    assert_eq!(plain.recording().decisions, enabled.recording().decisions);
    assert_eq!(plain.files, enabled.files);
    assert_eq!(plain.requested_exits(), enabled.requested_exits());
    assert_eq!(costs, observed_costs);
    collector
}

#[test]
fn pending_join_parks_once_ready_join_does_not_and_logical_replay_is_identical() {
    let source =
        include_str!("fixtures/embedded/programs/runtime_observations/join_ready_and_pending.wzi");
    let collector = twin(source, false, Limits::default());
    assert_eq!(
        collector
            .events
            .iter()
            .filter(|event| matches!(
                event.observation.kind,
                Kind::Parked {
                    wait: Wait::Join { .. },
                    ..
                }
            ))
            .count(),
        1
    );
    assert!(collector.events.iter().any(|event| matches!(
        event.observation.kind,
        Kind::Woken {
            wait: Wait::Join { .. },
            ..
        }
    ) && event.interval.is_some()));
    assert!(
        collector
            .events
            .iter()
            .any(|event| event.observation.kind == Kind::Resumed && event.interval.is_some())
    );
    let mut driver = SimulationDriver::new(47);
    let (_, first, _) = run(
        source,
        &mut driver,
        false,
        Limits::default(),
        Timing::Logical,
    );
    let mut replay = SimulationDriver::replay(driver.recording());
    let (_, second, _) = run(
        source,
        &mut replay,
        false,
        Limits::default(),
        Timing::Logical,
    );
    assert_eq!(first.json().unwrap(), second.json().unwrap());
}

#[test]
fn stream_fixture_preserves_guest_io_and_records_sourced_host_outcomes() {
    let source =
        include_str!("fixtures/embedded/programs/runtime_observations/observation_streams.wzi");
    for present in [false, true] {
        let fresh = || {
            let mut driver = SimulationDriver::new(47);
            if present {
                driver
                    .files
                    .insert("input".to_owned(), b"private host contents".to_vec());
            }
            driver
        };
        run_plain(source, &mut fresh(), false);
        let mut plain = fresh();
        let (baseline, costs) = run_plain(source, &mut plain, false);
        let mut enabled = fresh();
        let (outcome, collector, observed_costs) = run(
            source,
            &mut enabled,
            false,
            Limits::default(),
            Timing::Logical,
        );
        assert_eq!(baseline.code, 0);
        assert!(baseline.failure.is_none());
        assert_eq!(outcome.code, 0);
        assert!(outcome.failure.is_none());
        let expected = if present {
            "guest stdout\ntrue\n42\n"
        } else {
            "guest stdout\nfalse\n42\n"
        };
        assert_eq!(plain.stdout, expected);
        assert_eq!(enabled.stdout, expected);
        assert_eq!(plain.stderr, "guest stderr");
        assert_eq!(enabled.stderr, "guest stderr");
        assert_eq!(plain.effect_trace(), enabled.effect_trace());
        assert_eq!(plain.recording().decisions, enabled.recording().decisions);
        assert_eq!(plain.files, enabled.files);
        assert_eq!(plain.requested_exits(), enabled.requested_exits());
        assert_eq!(costs, observed_costs);
        for (operation, outcome) in [
            (HostOperation::Stdout, HostOutcome::Returned),
            (HostOperation::Stderr, HostOutcome::Returned),
            (
                HostOperation::ReadText,
                if present {
                    HostOutcome::Returned
                } else {
                    HostOutcome::IoError
                },
            ),
        ] {
            assert!(collector.events.iter().any(|event| {
                event.observation.kind == Kind::HostEnd { operation, outcome }
                    && event.observation.site.is_some()
                    && event.interval.is_some()
            }));
        }
        assert!(collector.refusal.is_none());
        let events = serde_json::to_string(&collector.events).unwrap();
        assert!(!events.contains("guest stdout"));
        assert!(!events.contains("private host contents"));
    }
}

#[test]
fn real_concurrency_paths_preserve_guest_behavior_with_and_without_collection() {
    let cases = [
        include_str!(
            "fixtures/embedded/programs/concurrency/threads_are_preempted_by_fuel_not_by_yielding-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_rendezvous_send_waits_for_a_receiver-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_buffered_channel_takes_its_capacity_before_parking-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/sending_on_a_closed_channel_traps-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/cancellation_reaches_a_thread_that_never_blocks-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_failure_reaches_a_parent_that_is_only_computing-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/concurrency/a_scope_failure_supersedes_a_delivered_channel_wake-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/resources/cancellation_runs_shielded_cleanup_that_may_suspend-01.wzi"
        ),
    ];
    let mut kinds = Vec::new();
    for source in cases {
        let collector = twin(source, false, Limits::default());
        assert!(collector.complete());
        parks_have_static_suspension(source, &collector);
        kinds.extend(collector.events.iter().map(|event| event.observation.kind));
        let refused = twin(
            source,
            false,
            Limits {
                events: 1,
                ..Limits::default()
            },
        );
        assert_eq!(refused.refusal, Some(Refusal::EventCapacity));
    }
    assert!(kinds.contains(&Kind::QuantumYield));
    assert!(kinds.iter().any(|kind| matches!(
        kind,
        Kind::Parked {
            wait: Wait::ChannelSend { .. },
            ..
        }
    )));
    assert!(kinds.iter().any(|kind| matches!(
        kind,
        Kind::Parked {
            wait: Wait::ChannelReceive { .. },
            ..
        }
    )));
    for outcome in [
        Checkpoint::Clear,
        Checkpoint::Deferred,
        Checkpoint::Delivered,
    ] {
        assert!(kinds.contains(&Kind::CancellationCheckpoint { outcome }));
    }
    assert!(kinds.iter().any(|kind| matches!(
        kind,
        Kind::ScopeFailureCheckpoint {
            outcome: Checkpoint::Delivered
        }
    )));
}

/// The top-level function whose text holds `offset`, by its column-zero `fn` line.
fn enclosing_function(source: &str, offset: u32) -> Option<&str> {
    let mut current = None;
    let mut start = 0;
    for line in source.split_inclusive('\n') {
        if start > offset as usize {
            break;
        }
        if let Some(rest) = line.strip_prefix("fn ") {
            current = rest.split(['(', '<']).next();
        } else if !line.starts_with([' ', '}', '\n', '\r']) {
            current = None;
        }
        start += line.len();
    }
    current
}

/// Every observed park lies in a function whose static summary admits suspension.
fn parks_have_static_suspension(source: &str, collector: &Collector) -> Vec<String> {
    let session = wizc::api::Session::from_modules(
        vec![wizc::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap()],
        0,
    )
    .unwrap();
    let rows = session.effects().unwrap();
    let main = collector
        .sources
        .iter()
        .find(|source| source.path == "main.wzi")
        .unwrap()
        .module;
    let mut parked = Vec::new();
    for event in &collector.events {
        let (Kind::Parked { .. }, Some(site)) = (event.observation.kind, event.observation.site)
        else {
            continue;
        };
        if site.module != main {
            continue;
        }
        let name = enclosing_function(source, site.span.start)
            .unwrap_or_else(|| panic!("park at {site:?} outside a function"));
        let row = rows.iter().find(|row| row.function == name).unwrap();
        assert!(
            row.unknown || row.behavior.iter().any(|facet| facet == "suspend"),
            "`{name}` parks at {site:?} without a static suspend fact"
        );
        parked.push(name.to_owned());
    }
    parked
}

#[test]
fn every_observed_park_has_a_static_suspend_fact_on_success_and_failure() {
    let source =
        include_str!("fixtures/embedded/programs/runtime_observations/static_suspension_twins.wzi");
    let collector = twin(source, false, Limits::default());
    assert_eq!(collector.guest.unwrap().code, 0);
    let parked = parks_have_static_suspension(source, &collector);
    for name in ["waits_for_children", "joins", "hands_over"] {
        assert!(parked.iter().any(|park| park == name), "{name}: {parked:?}");
    }
    assert!(collector.events.iter().any(|event| matches!(
        event.observation.kind,
        Kind::Parked {
            wait: Wait::Scope { .. },
            ..
        }
    ) && event.observation.site.is_some_and(|site| {
        enclosing_function(source, site.span.start) == Some("waits_for_children")
    })));
    let session = wizc::api::Session::from_modules(
        vec![wizc::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap()],
        0,
    )
    .unwrap();
    let rows = session.effects().unwrap();
    let behavior = |name: &str| {
        rows.iter()
            .find(|row| row.function == name)
            .unwrap()
            .behavior
            .clone()
    };
    assert_eq!(behavior("waits_for_children"), ["suspend"]);
    assert!(behavior("pure_loop").is_empty());
    assert!(behavior("work").is_empty());

    let failing = include_str!(
        "fixtures/embedded/programs/runtime_observations/static_suspension_failure.wzi"
    );
    let collector = twin(failing, false, Limits::default());
    assert_eq!(collector.guest.unwrap().failure_kind, Some("panic"));
    let parked = parks_have_static_suspension(failing, &collector);
    assert!(
        parked
            .iter()
            .any(|park| park == "fails_while_sibling_waits")
    );
}

#[cfg(not(target_family = "wasm"))]
fn observed_natively(source: &str) -> Collector {
    let modules = modules(source);
    let checked = wizc::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = wizc::vm::compile(&checked, &units).unwrap();
    let native = wizc::native::NativeProgram::compile(&program).unwrap();
    let mut driver = SimulationDriver::new(47);
    let collector = Collector::new(
        &units,
        Backend::Native,
        47,
        Default::default(),
        Timing::Logical,
        Limits::default(),
    );
    let mut observed = ObservedDriver::new(&mut driver, collector);
    let outcome = wizc::vm::run_main_on(
        &checked,
        &units,
        &wizc::authority::Launch::unflagged(&checked),
        &mut observed,
        Default::default(),
        Some(wizc::vm::NativeTier {
            program: &program,
            native: &native,
        }),
    );
    observed.collector.finish(&outcome);
    observed.collector
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn every_park_observed_on_the_native_tier_has_a_static_suspend_fact_on_success_and_failure() {
    for (source, failure) in [
        (
            include_str!(
                "fixtures/embedded/programs/runtime_observations/static_suspension_twins.wzi"
            ),
            None,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/runtime_observations/static_suspension_failure.wzi"
            ),
            Some("panic"),
        ),
    ] {
        let natively = observed_natively(source);
        assert_eq!(natively.backend, Backend::Native);
        assert_eq!(natively.guest.unwrap().failure_kind, failure);
        assert!(
            natively
                .events
                .iter()
                .any(|event| matches!(event.observation.kind, Kind::Native { .. })),
            "native code ran"
        );
        let vm = twin(source, false, Limits::default());
        assert_eq!(
            parks_have_static_suspension(source, &natively),
            parks_have_static_suspension(source, &vm)
        );
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_continuations_report_actual_transitions_and_preserve_effects_and_costs() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_scalar_loops_preserve_scheduler_turns-01.wzi"
    );
    let modules = modules(source);
    let checked = wizc::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = wizc::vm::compile(&checked, &units).unwrap();
    let native = wizc::native::NativeProgram::compile(&program).unwrap();
    let launch = wizc::authority::Launch::unflagged(&checked);
    let execute = |driver: &mut dyn RuntimeDriver| {
        wizc::vm::run_main_on(
            &checked,
            &units,
            &launch,
            driver,
            Default::default(),
            Some(wizc::vm::NativeTier {
                program: &program,
                native: &native,
            }),
        )
    };
    execute(&mut SimulationDriver::new(47));
    let mut plain = SimulationDriver::new(47);
    wizc::memory::reset_runtime_counters();
    let baseline = execute(&mut plain);
    let costs = wizc::memory::runtime_counters();
    wizc::memory::stop_runtime_counters();
    let mut inner = SimulationDriver::new(47);
    let c = Collector::new(
        &units,
        Backend::Native,
        47,
        Default::default(),
        Timing::Logical,
        Limits::default(),
    );
    let mut observed = ObservedDriver::new(&mut inner, c);
    wizc::memory::reset_runtime_counters();
    let outcome = execute(&mut observed);
    let observed_costs = wizc::memory::runtime_counters();
    wizc::memory::stop_runtime_counters();
    observed.collector.finish(&outcome);
    assert!(observed.collector.complete());
    assert!(
        observed
            .collector
            .events
            .iter()
            .any(|event| matches!(event.observation.kind, Kind::Native { .. }))
    );
    assert!(observed.collector.events.iter().any(|event| matches!(
        event.observation.kind,
        Kind::Native { .. }
    ) && event.observation.site.is_some()));
    let c = observed.collector;
    assert_eq!(outcome.code, baseline.code);
    assert_eq!(outcome.failure, baseline.failure);
    assert_eq!(inner.stdout, plain.stdout);
    assert_eq!(inner.effect_trace(), plain.effect_trace());
    assert_eq!(inner.recording().decisions, plain.recording().decisions);
    assert_eq!(observed_costs, costs);
    assert_eq!(c.backend, Backend::Native);
}

#[test]
fn tree_walker_reports_shared_host_sources_without_claiming_vm_categories() {
    let source = "fn main() uses io { print(\"private value\") }";
    let collector = twin(source, true, Limits::default());
    let callbacks: Vec<_> = collector
        .events
        .iter()
        .filter(|event| {
            matches!(
                event.observation.kind,
                Kind::HostEnd {
                    operation: HostOperation::Stdout,
                    ..
                }
            )
        })
        .collect();
    assert_eq!(callbacks.len(), 1);
    assert!(callbacks[0].observation.site.is_some());
    assert!(callbacks[0].absent_source.is_none());
    assert!(callbacks[0].interval.is_some());
    assert!(!collector.events.iter().any(|event| matches!(
        event.observation.kind,
        Kind::Queued | Kind::Parked { .. } | Kind::Native { .. }
    )));
    let report: serde_json::Value = serde_json::from_slice(&collector.json().unwrap()).unwrap();
    assert_eq!(report["backend"], "treeWalk");
    assert_eq!(report["supported"], serde_json::json!(["hostCallbacks"]));
    assert!(
        !serde_json::to_string(&report["events"])
            .unwrap()
            .contains("private value")
    );
}

#[test]
fn source_and_aggregate_refusals_preserve_success_and_abnormal_guest_outcomes() {
    for (source, code, stdout, panic) in [
        (
            "fn main() uses io { print(\"success\") }",
            0,
            "success\n",
            None,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/run/later_argument_failure_keeps_evaluation_order_and_never_enters_the_callee-01.wzi"
            ),
            1,
            "2\n",
            Some("later argument failed"),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/cancellation_runs_shielded_cleanup_that_may_suspend-01.wzi"
            ),
            1,
            "closed sibling\n",
            Some("boom"),
        ),
    ] {
        for (limits, reason) in [
            (
                Limits {
                    source_bytes: 0,
                    ..Limits::default()
                },
                Refusal::SourceCapacity,
            ),
            (
                Limits {
                    aggregates: 0,
                    ..Limits::default()
                },
                Refusal::AggregateCapacity,
            ),
        ] {
            let mut baseline = SimulationDriver::new(47);
            let (guest, _) = run_plain(source, &mut baseline, false);
            assert_eq!(guest.code, code);
            assert_eq!(baseline.stdout, stdout);
            assert!(baseline.stderr.is_empty());
            assert_eq!(
                guest.failure_detail.as_ref().map(|p| p.cause.kind()),
                panic.map(|_| "panic"),
            );
            if let Some(message) = panic {
                assert!(guest.failure.as_ref().unwrap().contains(message));
            } else {
                assert!(guest.failure.is_none());
            }
            let c = twin(source, false, limits);
            assert_eq!(
                c.refusal,
                Some(reason),
                "observed {}; guest {:?}; source {source}",
                c.observed,
                c.guest,
            );
            assert!(c.events.is_empty());
            assert!(c.aggregates.is_empty());
            assert_eq!(c.observed, c.omitted);
        }
    }
}

#[test]
fn an_eventless_guest_failure_does_not_refuse_unused_aggregate_capacity() {
    let c = twin(
        "fn main() { panic(\"original guest failure\") }",
        false,
        Limits {
            aggregates: 0,
            ..Limits::default()
        },
    );
    assert_eq!(c.guest.as_ref().unwrap().failure_kind, Some("panic"));
    assert_eq!(c.refusal, None);
    assert_eq!(c.observed, 0);
    assert!(c.events.is_empty());
    assert!(c.aggregates.is_empty());
    assert!(c.complete());
}

#[test]
fn truncated_host_callback_keeps_its_admitted_begin_open() {
    let source = "fn main() uses io { print(\"guest still succeeds\") }";
    let c = twin(
        source,
        true,
        Limits {
            events: 1,
            ..Limits::default()
        },
    );
    assert_eq!(c.guest.unwrap().code, 0);
    assert_eq!(c.events.len(), 1);
    assert!(matches!(
        c.events[0].observation.kind,
        Kind::HostBegin {
            operation: HostOperation::Stdout
        }
    ));
    assert_eq!(c.refusal, Some(Refusal::EventCapacity));
    assert_eq!(c.observed, 2);
    assert_eq!(c.omitted, 1);
    assert_eq!(c.open_intervals, 1);
}

impl RuntimeDriver for Witness {
    fn observe(&mut self, _event: Observation) {}
    fn observation_site(&mut self, _site: Option<wizc::runtime::observations::SourceSite>) {
        self.sites += 1;
    }
    fn stdout(&mut self, v: &str) -> std::io::Result<()> {
        if let Some(tree) = self.nest {
            let modules = modules(SEPARATIONS);
            let checked = wizc::project::check_modules(&modules, 0).unwrap();
            let units: Vec<_> = modules.iter().map(|m| m.unit()).collect();
            let launch = wizc::authority::Launch::unflagged(&checked);
            let mut nested = SimulationDriver::new(47);
            let outcome = if tree {
                wizc::interp::run_main_with_driver(&checked, &units, &launch, &mut nested)
            } else {
                wizc::vm::run_main_with_driver(&checked, &units, &launch, &mut nested)
            };
            assert_eq!(outcome.code, 0);
        }
        self.inner.stdout(v)
    }
    fn stderr(&mut self, v: &str) -> std::io::Result<()> {
        self.inner.stderr(v)
    }
    fn read_line(&mut self) -> std::io::Result<Option<String>> {
        self.inner.read_line()
    }
    fn args(&mut self) -> &[String] {
        self.inner.args()
    }
    fn env_var(&mut self, v: &str) -> Option<String> {
        self.inner.env_var(v)
    }
    fn fs_read_text(&mut self, v: &str) -> std::io::Result<String> {
        if let Some((entered, release)) = &self.latch {
            entered.send(()).unwrap();
            release.recv().unwrap();
        }
        assert!(!self.panic_read, "original host panic");
        self.inner.fs_read_text(v)
    }
    fn fs_write_text(&mut self, p: &str, v: &str) -> std::io::Result<()> {
        self.inner.fs_write_text(p, v)
    }
    fn fs_read_bytes(&mut self, p: &str) -> std::io::Result<Vec<u8>> {
        self.inner.fs_read_bytes(p)
    }
    fn fs_write_bytes(&mut self, p: &str, v: &[u8]) -> std::io::Result<()> {
        self.inner.fs_write_bytes(p, v)
    }
    fn fs_exists(&mut self, v: &str) -> bool {
        self.inner.fs_exists(v)
    }
    fn fs_list_dir(&mut self, v: &str) -> std::io::Result<Vec<String>> {
        self.inner.fs_list_dir(v)
    }
    fn now_ms(&mut self) -> i64 {
        self.inner.now_ms()
    }
    fn sleep_ms(&mut self, v: u64) {
        self.inner.sleep_ms(v)
    }
    fn entropy(&mut self) -> u64 {
        self.inner.entropy()
    }
    fn request_exit(&mut self, v: u8) {
        self.inner.request_exit(v)
    }
    fn choose_task(&mut self, v: &[usize], n: u64) -> usize {
        self.inner.choose_task(v, n)
    }
    fn effect_trace(&self) -> &[EffectEvent] {
        self.inner.effect_trace()
    }
    fn requested_exits(&self) -> &[u8] {
        self.inner.requested_exits()
    }
}

#[test]
fn shared_builtin_source_context_reaches_the_observed_driver_on_both_backends() {
    let modules = wizc::project::with_prelude(vec![
        wizc::project::analyze_source(
            "main",
            "main.wzi",
            "fn main() uses io { print(\"witness\") }".to_string(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = wizc::project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|m| m.unit()).collect();
    let launch = wizc::authority::Launch::unflagged(&checked);
    for tree in [true, false] {
        let mut driver = Witness {
            inner: SimulationDriver::new(47),
            sites: 0,
            panic_read: false,
            latch: None,
            nest: None,
        };
        let outcome = if tree {
            wizc::interp::run_main_with_driver(&checked, &units, &launch, &mut driver)
        } else {
            wizc::vm::run_main_with_driver(&checked, &units, &launch, &mut driver)
        };
        assert_eq!(outcome.code, 0);
        assert!(driver.sites > 0, "source hooks missing on tree={tree}");
    }
}

#[test]
fn synchronous_callbacks_match_success_error_panic_and_externally_released_delay() {
    let source = include_str!(
        "fixtures/embedded/programs/runtime_observations/host_callback_boundaries.wzi"
    );
    for tree in [false, true] {
        for present in [false, true] {
            let mut driver = SimulationDriver::new(47);
            if present {
                driver
                    .files
                    .insert("input".into(), "secret host data".into());
            }
            let (outcome, c, _) = run(
                source,
                &mut driver,
                tree,
                Limits::default(),
                Timing::Logical,
            );
            assert_eq!(outcome.code, 0);
            let end = c
                .events
                .iter()
                .find(|event| {
                    matches!(
                        event.observation.kind,
                        Kind::HostEnd {
                            operation: HostOperation::ReadText,
                            ..
                        }
                    )
                })
                .unwrap();
            assert_eq!(
                end.observation.kind,
                Kind::HostEnd {
                    operation: HostOperation::ReadText,
                    outcome: if present {
                        HostOutcome::Returned
                    } else {
                        HostOutcome::IoError
                    }
                }
            );
            assert!(end.interval.is_some());
            assert!(end.observation.site.is_some());
            assert!(
                !serde_json::to_string(&c.events)
                    .unwrap()
                    .contains("secret host data")
            );
        }
    }
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut inner = Witness {
            inner: SimulationDriver::new(47),
            sites: 0,
            panic_read: false,
            latch: Some((entered_tx, release_rx)),
            nest: None,
        };
        let c = Collector::new(
            &[],
            Backend::Vm,
            47,
            Default::default(),
            Timing::Monotonic,
            Limits::default(),
        );
        let mut observed = ObservedDriver::new(&mut inner, c);
        assert!(observed.fs_read_text("private argument").is_err());
        done_tx.send(()).unwrap();
        observed.collector
    });
    entered_rx.recv().unwrap();
    assert_eq!(
        done_rx.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    );
    release_tx.send(()).unwrap();
    let c = worker.join().unwrap();
    assert_eq!(c.events.len(), 2);
    assert!(c.events[1].interval.unwrap().nanoseconds.is_some());
    assert_eq!(
        c.events[0].absent_source,
        Some(wizc::runtime::observations::AbsentSource::HostEntry)
    );
    assert!(
        !serde_json::to_string(&c.events)
            .unwrap()
            .contains("private argument")
    );

    let mut inner = Witness {
        inner: SimulationDriver::new(47),
        sites: 0,
        panic_read: true,
        latch: None,
        nest: None,
    };
    let c = Collector::new(
        &[],
        Backend::Vm,
        47,
        Default::default(),
        Timing::Logical,
        Limits::default(),
    );
    let mut observed = ObservedDriver::new(&mut inner, c);
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        observed.fs_read_text("private argument")
    }))
    .unwrap_err();
    assert_eq!(
        panic.downcast_ref::<&str>().copied(),
        Some("original host panic")
    );
    assert_eq!(
        observed.collector.events[1].observation.kind,
        Kind::HostEnd {
            operation: HostOperation::ReadText,
            outcome: HostOutcome::Panic
        }
    );
    assert!(observed.collector.events[1].interval.is_some());
}

#[test]
fn callback_panic_from_a_real_builtin_is_preserved_even_after_observation_refusal() {
    let source = include_str!(
        "fixtures/embedded/programs/runtime_observations/host_callback_boundaries.wzi"
    );
    let modules = modules(source);
    let checked = wizc::project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let launch = wizc::authority::Launch::unflagged(&checked);
    for tree in [false, true] {
        for events in [0, 1, Limits::default().events] {
            let mut inner = Witness {
                inner: SimulationDriver::new(47),
                sites: 0,
                panic_read: true,
                latch: None,
                nest: None,
            };
            let c = Collector::new(
                &units,
                if tree { Backend::TreeWalk } else { Backend::Vm },
                47,
                Default::default(),
                Timing::Logical,
                Limits {
                    events,
                    ..Limits::default()
                },
            );
            let mut observed = ObservedDriver::new(&mut inner, c);
            let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if tree {
                    wizc::interp::run_main_with_driver(&checked, &units, &launch, &mut observed)
                } else {
                    wizc::vm::run_main_with_driver(&checked, &units, &launch, &mut observed)
                }
            }))
            .unwrap_err();
            assert_eq!(
                panic.downcast_ref::<&str>().copied(),
                Some("original host panic")
            );
            if events > 1 {
                let end = observed
                    .collector
                    .events
                    .iter()
                    .find(|event| {
                        matches!(
                            event.observation.kind,
                            Kind::HostEnd {
                                operation: HostOperation::ReadText,
                                outcome: HostOutcome::Panic
                            }
                        )
                    })
                    .unwrap();
                assert!(end.interval.is_some());
                assert!(end.observation.site.is_some());
            } else {
                assert_eq!(observed.collector.refusal, Some(Refusal::EventCapacity));
            }
        }
    }
}

/// Each crossing reports how its value travelled, and collecting the reports
/// changes neither the guest's behavior nor its costs.
#[test]
fn crossings_report_how_each_value_crossed() {
    use wizc::runtime::observations::{Crossing, CrossingSite};
    let crossed = |source: &str| -> Vec<(CrossingSite, Crossing)> {
        let collector = twin(source, false, Limits::default());
        assert!(collector.complete());
        collector
            .events
            .iter()
            .filter_map(|event| match event.observation.kind {
                Kind::Crossed { site, mode } => Some((site, mode)),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        crossed(include_str!(
            "fixtures/embedded/programs/memory/unique_and_aliased_sends_differ_only_in_cost-01.wzi"
        )),
        [(CrossingSite::Send, Crossing::Move)]
    );
    assert_eq!(
        crossed(include_str!(
            "fixtures/embedded/programs/memory/unique_and_aliased_sends_differ_only_in_cost-02.wzi"
        )),
        [(CrossingSite::Send, Crossing::Copy)]
    );
    assert_eq!(
        crossed(include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-10.wzi"
        )),
        [
            (CrossingSite::Spawn, Crossing::Move),
            (CrossingSite::Result, Crossing::Copy)
        ]
    );
    assert_eq!(
        crossed(include_str!(
            "fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-13.wzi"
        )),
        [(CrossingSite::Result, Crossing::Move)]
    );
}

const SEPARATIONS: &str = "fn main() uses io {
    let base = [1, 2, 3, 4]
    var unique = [0, 0]
    for i in 0..3 {
        var copy = base
        copy[0] = i
        unique[1] = copy[0]
    }
    print(\"{base[0]} {unique[1]}\")
}
";

/// Each separation's one-based line, elements copied and native flag.
fn separations(c: &Collector) -> Vec<(usize, u64, bool)> {
    let source = c
        .sources
        .iter()
        .find(|source| source.path == "main.wzi")
        .unwrap();
    c.events
        .iter()
        .filter_map(|event| match event.observation.kind {
            Kind::CopyOnWrite { elements, native } => {
                let site = event.observation.site.unwrap();
                assert_eq!(site.module, source.module);
                let line = source.source[..site.span.start as usize]
                    .matches('\n')
                    .count()
                    + 1;
                Some((line, elements, native))
            }
            _ => None,
        })
        .collect()
}

/// Each write that separates shared storage is one event at its line, with
/// the elements it copied; a write to unique storage is none.
#[test]
fn copy_on_write_separations_report_each_writing_instruction_and_its_copy() {
    let c = twin(SEPARATIONS, false, Limits::default());
    assert!(c.complete());
    assert_eq!(separations(&c), [(6, 4, false); 3]);
    let rows: Vec<_> = c
        .aggregates
        .iter()
        .filter(|row| matches!(row.kind, Category::CopyOnWrite { .. }))
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, Category::CopyOnWrite { native: false });
    assert_eq!(rows[0].count, 3);
    let summary = String::from_utf8(c.summary().unwrap()).unwrap();
    assert!(
        summary.contains(
            "main.wzi:6 task Some(Task { slot: 0, generation: 0 }) CopyOnWrite { native: false }: count 3,"
        ),
        "{summary}"
    );
    let report: serde_json::Value = serde_json::from_slice(&c.json().unwrap()).unwrap();
    let event = report["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["observation"]["kind"]["kind"] == "copyOnWrite")
        .unwrap();
    assert_eq!(event["observation"]["kind"]["elements"], 4);
    assert_eq!(event["observation"]["kind"]["native"], false);
    assert!(event["absentSource"].is_null());
    assert!(
        report["supported"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("copyOnWrite"))
    );
    let tree = twin(SEPARATIONS, true, Limits::default());
    assert!(separations(&tree).is_empty());
    let report: serde_json::Value = serde_json::from_slice(&tree.json().unwrap()).unwrap();
    assert!(
        report["unsupported"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("copyOnWrite"))
    );
}

#[cfg(not(target_family = "wasm"))]
fn run_native(source: &str) -> (Collector, wizc::memory::RuntimeCounters) {
    let modules = modules(source);
    let checked = wizc::project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = wizc::vm::compile(&checked, &units).unwrap();
    let native = wizc::native::NativeProgram::compile(&program).unwrap();
    let launch = wizc::authority::Launch::unflagged(&checked);
    let mut inner = SimulationDriver::new(47);
    let mut observed = ObservedDriver::new(
        &mut inner,
        Collector::new(
            &units,
            Backend::Native,
            47,
            Default::default(),
            Timing::Logical,
            Limits::default(),
        ),
    );
    wizc::memory::reset_runtime_counters();
    let outcome = wizc::vm::run_main_on(
        &checked,
        &units,
        &launch,
        &mut observed,
        Default::default(),
        Some(wizc::vm::NativeTier {
            program: &program,
            native: &native,
        }),
    );
    let counters = wizc::memory::runtime_counters();
    wizc::memory::stop_runtime_counters();
    assert_eq!(outcome.code, 0, "{:?}", outcome.failure);
    let mut c = observed.collector;
    c.finish(&outcome);
    assert!(c.complete());
    (c, counters)
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_separations_carry_the_site_of_the_transition_ending_their_chunk() {
    let (c, counters) = run_native(SEPARATIONS);
    assert_eq!(counters.cow_clones, 3);
    assert_eq!(separations(&c), [(9, 4, true); 3]);
    let ended = c
        .events
        .iter()
        .find(|event| matches!(event.observation.kind, Kind::Native { .. }))
        .unwrap();
    assert!(
        c.events
            .iter()
            .filter(|event| matches!(event.observation.kind, Kind::CopyOnWrite { .. }))
            .all(|event| event.sequence < ended.sequence
                && event.observation.site == ended.observation.site)
    );
}

#[test]
fn separations_before_a_guest_panic_and_past_collector_capacity_are_accounted() {
    let failing = SEPARATIONS
        .replace(" uses io", "")
        .replace("    print(", "    panic(");
    let c = twin(&failing, false, Limits::default());
    assert_eq!(c.guest.unwrap().failure_kind, Some("panic"));
    assert_eq!(separations(&c), [(6, 4, false); 3]);
    for (limits, reason, retained) in [
        (
            Limits {
                events: 2,
                ..Limits::default()
            },
            Refusal::EventCapacity,
            2,
        ),
        (
            Limits {
                aggregates: 0,
                ..Limits::default()
            },
            Refusal::AggregateCapacity,
            0,
        ),
    ] {
        let c = twin(SEPARATIONS, false, limits);
        assert_eq!(c.guest.unwrap().code, 0);
        assert_eq!(c.refusal, Some(reason));
        assert_eq!(separations(&c), vec![(6, 4, false); retained]);
        assert_eq!(c.events.len(), retained);
        assert_eq!(c.observed, c.omitted + retained as u64);
        assert!(c.observed > 3);
        assert_eq!(
            c.aggregates.iter().map(|row| row.count).sum::<u64>(),
            retained as u64
        );
    }
}

/// A shared native container copied into the VM's representation on a read
/// reports every element the copy received.
#[cfg(not(target_family = "wasm"))]
#[test]
fn shared_native_containers_read_by_the_vm_report_their_full_copy() {
    let (c, counters) = run_native(
        "fn main() uses io {
    var table = Map<Int, Int>()
    var values: List<Int> = []
    for i in 0..4 {
        table[i] = i * 10
        values.push(i)
        values.push(i)
    }
    let aliased_table = table
    let aliased_values = values
    print(\"{table[2]} {values} {aliased_table.len()} {aliased_values.len()}\")
}
",
    );
    assert_eq!(
        separations(&c),
        [(11, 4, false), (11, 8, false), (11, 8, false)]
    );
    assert_eq!(counters.cow_clones, 3);
}

/// An unobserved VM or tree walker that runs inside an observed instruction,
/// here from a host callback, adds nothing to the observed report.
#[test]
fn separations_belong_to_the_machine_that_executes_them() {
    for tree in [false, true] {
        let mut driver = Witness {
            inner: SimulationDriver::new(47),
            sites: 0,
            panic_read: false,
            latch: None,
            nest: Some(tree),
        };
        let (outcome, c, counters) = run(
            SEPARATIONS,
            &mut driver,
            false,
            Limits::default(),
            Timing::Logical,
        );
        assert_eq!(outcome.code, 0);
        assert!(c.complete());
        assert_eq!(counters.cow_clones, 6, "tree={tree}");
        assert_eq!(separations(&c), [(6, 4, false); 3], "tree={tree}");
    }
}

/// A task cancelled while it keeps separating still reports each separation
/// it made before cancellation reached it.
#[test]
fn a_cancelled_task_reports_the_separations_it_made() {
    let source = "fn boom() -> Int {
    panic(\"stop\")
}

fn copies(ch: Channel<Int>) -> Int {
    let base = [1, 2, 3, 4]
    var total = 0
    for i in 0..3 {
        var copy = base
        copy[0] = i
        total += copy[1]
    }
    let _ = ch.receive()
    total
}

fn main() {
    let ch: Channel<Int> = channel(0)
    scope {
        let a = spawn copies(ch)
        let _ = spawn boom()
        let _ = a.join()
    }
}
";
    twin(source, false, Limits::default());
    let (outcome, c, counters) = run(
        source,
        &mut SimulationDriver::new(47),
        false,
        Limits::default(),
        Timing::Logical,
    );
    assert_eq!(c.guest.unwrap().failure_kind, Some("panic"));
    assert_eq!(outcome.code, 1);
    assert!(c.complete());
    assert_eq!(separations(&c), [(10, 4, false); 3]);
    assert_eq!(counters.cow_clones, 3);
    let copier = c
        .events
        .iter()
        .find(|event| matches!(event.observation.kind, Kind::CopyOnWrite { .. }))
        .unwrap()
        .observation
        .task;
    assert_ne!(copier.unwrap().slot, 0);
    let delivered = c
        .events
        .iter()
        .position(|event| {
            event.observation.task == copier
                && event.observation.kind
                    == (Kind::CancellationCheckpoint {
                        outcome: Checkpoint::Delivered,
                    })
        })
        .unwrap();
    assert!(
        !c.events[delivered..]
            .iter()
            .any(|event| matches!(event.observation.kind, Kind::CopyOnWrite { .. }))
    );
}

/// Separations made before a host callback panics are reported, with the
/// callback's own panic outcome.
#[test]
fn separations_before_a_host_callback_panic_are_reported() {
    let source = "import std.fs
fn main() uses io, fs.read {
    let base = [1, 2, 3, 4]
    var unique = [0, 0]
    for i in 0..3 {
        var copy = base
        copy[0] = i
        unique[1] = copy[0]
    }
    let _ = fs.read_text(\"input\")
    print(\"{base[0]} {unique[1]}\")
}
";
    let modules = modules(source);
    let checked = wizc::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let launch = wizc::authority::Launch::unflagged(&checked);
    let mut inner = Witness {
        inner: SimulationDriver::new(47),
        sites: 0,
        panic_read: true,
        latch: None,
        nest: None,
    };
    let mut observed = ObservedDriver::new(
        &mut inner,
        Collector::new(
            &units,
            Backend::Vm,
            47,
            Default::default(),
            Timing::Logical,
            Limits::default(),
        ),
    );
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        wizc::vm::run_main_with_driver(&checked, &units, &launch, &mut observed)
    }))
    .unwrap_err();
    assert_eq!(
        panic.downcast_ref::<&str>().copied(),
        Some("original host panic")
    );
    let c = observed.collector;
    assert_eq!(separations(&c), [(7, 4, false); 3]);
    assert!(c.events.iter().any(|event| event.observation.kind
        == Kind::HostEnd {
            operation: HostOperation::ReadText,
            outcome: HostOutcome::Panic
        }));
}
