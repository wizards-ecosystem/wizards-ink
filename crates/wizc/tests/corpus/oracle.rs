use super::*;

use crate::generated::{elaborate, world};

#[path = "../support/component.rs"]
mod component;

// A run of the oracle that has not finished after this many steps fails, naming its program: every corpus
// program ends inside it, the sha512 and ed25519 vectors taking past 100,000,000.
const ORACLE_STEPS: u64 = 1_000_000_000;

// The oracle's values recurse as deep as the data a program builds.
pub(super) const WORKER_STACK: usize = 64 << 20;

const LAWS: &str = "crates/wizc/tests/programs/laws/";

// The run programs the full sweep judges, at least: raised when coverage grows, so it never erodes unnoticed.
const JUDGED: usize = 545;

// The soak counts the oracle's owners every this many steps.
const SOAK_WATCH: u64 = 64;

// The handoff sweep's budget: a concurrent law program is explored when its FIFO run takes at most
// `SCHEDULE_STEPS` steps and its schedules number at most `SCHEDULES_EXPLORED`, so it runs at most that many
// schedules of that many steps, each counting owners at every step; a deep recursion is named, not explored.
const SCHEDULES_EXPLORED: usize = 256;
const SCHEDULE_STEPS: u64 = 100_000;

// The concurrent law programs whose every schedule the handoff sweep explores, at least.
const EXHAUSTED: usize = 19;

pub(super) struct OracleTally {
    agreed: usize,
    failed: usize,
    not_judged: BTreeMap<String, String>,
    fired: BTreeSet<Rule>,
    claimed: BTreeSet<Rule>,
    laws: BTreeMap<String, String>,
}

impl OracleTally {
    pub(super) const fn new() -> Self {
        Self {
            agreed: 0,
            failed: 0,
            not_judged: BTreeMap::new(),
            fired: BTreeSet::new(),
            claimed: BTreeSet::new(),
            laws: BTreeMap::new(),
        }
    }

    /// Counts a program as agreeing, failing or not judged: a covered program must agree, and every
    /// dynamic rule it claims that the oracle implements must have fired.
    pub(super) fn record(&mut self, case: &Case, judgement: Judgement) -> Option<String> {
        self.claimed
            .extend(case.claims.iter().filter_map(|claim| Rule::named(claim)));
        let (verdict, failure) = match judgement {
            Judgement::Agree(fired) => {
                let unfired: Vec<&str> = case
                    .claims
                    .iter()
                    .filter_map(|claim| Rule::named(claim))
                    .filter(|rule| !rule.is_static() && IMPLEMENTED.contains(rule))
                    .filter(|rule| !fired.contains(rule))
                    .map(Rule::id)
                    .collect();
                self.fired.extend(fired);
                if unfired.is_empty() {
                    self.agreed += 1;
                    ("agrees".to_string(), None)
                } else {
                    self.failed += 1;
                    let failure =
                        format!("claims {unfired:?}, which the oracle never fired running it");
                    ("fails".to_string(), Some(failure))
                }
            }
            Judgement::NotJudged(why) if case.claims.iter().any(|rule| rule == "E-PROGRAM") => {
                self.failed += 1;
                let failure = format!("claims E-PROGRAM but Core could not judge it: {why}");
                ("fails".to_string(), Some(failure))
            }
            Judgement::NotJudged(why) => {
                let verdict = format!("not judged: {why}");
                self.not_judged.insert(case.label.clone(), why);
                (verdict, None)
            }
            Judgement::Fails(failure) => {
                self.failed += 1;
                ("fails".to_string(), Some(failure))
            }
        };
        if let Some(law) = case.label.strip_prefix(LAWS) {
            self.laws.insert(law.to_string(), verdict);
        }
        failure
    }

    /// Prints every program the oracle did not judge with its reason, the law programs one by one, the
    /// rules that fired and the rules no judged program fired; every rule the oracle implements must have
    /// fired, and no other. `floor` holds the full sweep to `JUDGED`.
    pub(super) fn summary(&self, floor: bool) -> Vec<String> {
        let judged = self.agreed + self.failed;
        println!(
            "oracle: {judged} judged ({} agree, {} fail), {} not judged",
            self.agreed,
            self.failed,
            self.not_judged.len()
        );
        let mut reasons: BTreeMap<&str, usize> = BTreeMap::new();
        for why in self.not_judged.values() {
            *reasons.entry(why).or_default() += 1;
        }
        for (why, count) in &reasons {
            println!("  not judged: {count} {why}");
        }
        for (label, why) in &self.not_judged {
            println!("  not judged: {label}: {why}");
        }
        let laws = self
            .laws
            .values()
            .filter(|verdict| *verdict == "agrees")
            .count();
        println!("oracle laws: {laws} of {} agree", self.laws.len());
        for (law, verdict) in &self.laws {
            println!("  {law}: {verdict}");
        }
        let ids = |rules: &mut dyn Iterator<Item = &Rule>| {
            rules.map(|rule| rule.id()).collect::<Vec<_>>().join(" ")
        };
        println!(
            "oracle rules fired: {} of {}: {}",
            self.fired.len(),
            Rule::COUNT,
            ids(&mut self.fired.iter())
        );
        let unfired: Vec<&Rule> = Rule::ALL
            .iter()
            .filter(|rule| !self.fired.contains(rule))
            .collect();
        let dynamic: Vec<&Rule> = unfired
            .iter()
            .copied()
            .filter(|rule| !rule.is_static())
            .collect();
        println!(
            "oracle rules no judged program fired: {} of {} ({} static, judged by the checker; {} dynamic): {}",
            unfired.len(),
            Rule::COUNT,
            unfired.len() - dynamic.len(),
            dynamic.len(),
            ids(&mut unfired.iter().copied())
        );
        let claimed_unjudged: Vec<&Rule> = unfired
            .iter()
            .copied()
            .filter(|rule| self.claimed.contains(rule))
            .collect();
        println!(
            "oracle rules claimed by programs but fired by no judged one: {}: {}",
            claimed_unjudged.len(),
            ids(&mut claimed_unjudged.iter().copied())
        );
        let mut failures = Vec::new();
        let component = component_core_coverage();
        println!(
            "independent locked component comparison: {}",
            ids(&mut component.iter())
        );
        let never: Vec<&str> = IMPLEMENTED
            .iter()
            .filter(|rule| !self.fired.contains(rule) && !component.contains(rule))
            .map(|rule| rule.id())
            .collect();
        if !never.is_empty() {
            failures.push(format!(
                "no program the oracle ran fired the Core rules {never:?}"
            ));
        }
        let unlisted: Vec<&str> = self
            .fired
            .iter()
            .filter(|rule| !IMPLEMENTED.contains(rule))
            .map(|rule| rule.id())
            .collect();
        if !unlisted.is_empty() {
            failures.push(format!(
                "the oracle fired the Core rules {unlisted:?}, which IMPLEMENTED does not list"
            ));
        }
        if floor && judged < JUDGED {
            failures.push(format!(
                "the oracle judged {judged} run programs, fewer than the {JUDGED} it judged before"
            ));
        }
        failures
    }
}

static ORACLE: Mutex<OracleTally> = Mutex::new(OracleTally::new());

// The commit tier judges every program that claims a rule and a deterministic third of the rest.
pub(super) fn oracle_sampled(case: &Case) -> bool {
    let hash = case.label.bytes().fold(0u32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(u32::from(byte))
    });
    !case.claims.is_empty() || hash % 3 == 0
}

pub(super) enum Judgement {
    Agree(BTreeSet<Rule>),
    NotJudged(String),
    Fails(String),
}

/// The program elaborated into Core and run on the oracle under `schedule`, against what the VM observed
/// and, when given, the task the VM's driver chose at each scheduling decision.
pub(super) fn judge(
    built: &Built,
    case: &Case,
    vm: &Observed,
    requests: &[HostOccurrence],
    schedule: wizcore::Schedule,
    decisions: Option<&[usize]>,
    watch: bool,
) -> Judgement {
    let mut elaborated =
        match elaborate::elaborate(&built.checked, &built.modules, built.launch.root()) {
            Ok(elaborated) => elaborated,
            Err(elaborate::Refusal::Outside(why)) => {
                return Judgement::NotJudged(format!("outside its coverage: {why}"));
            }
            Err(elaborate::Refusal::Stuck(why)) => {
                return Judgement::Fails(format!("the oracle's elaboration is stuck: {why}"));
            }
        };
    let input = wizcore::Input {
        limit: ExecutionProfile::default().max_call_depth(),
        schedule,
    };
    let mut world = world::World::new(
        host(case, scheduled_by(ScheduleStrategy::Fifo)),
        &built.modules,
        &built.launch,
    );
    let budget = wizcore::Budget {
        steps: ORACLE_STEPS,
        watch: if watch { SOAK_WATCH } else { 0 },
    };
    match elaborated.run(&input, &mut world, budget) {
        Ok(run) => {
            let oracle = Observed {
                stdout: run.stdout,
                stderr: run.stderr,
                exit: run.exit,
                counted: Counted::default(),
            };
            if let Some(difference) = first_difference(vm, &oracle) {
                let alike = match &input.schedule {
                    wizcore::Schedule::Fifo => String::new(),
                    wizcore::Schedule::Replay(decisions)
                    | wizcore::Schedule::Explore(decisions) => {
                        format!(
                            "
  with all {} decisions taken alike",
                            decisions.len()
                        )
                    }
                };
                return Judgement::Fails(format!("the oracle disagrees: {difference}{alike}"));
            }
            let asked = world.host.host_occurrences();
            if asked != requests {
                let at = asked
                    .iter()
                    .zip(requests)
                    .position(|(oracle, vm)| oracle != vm)
                    .unwrap_or_else(|| asked.len().min(requests.len()));
                return Judgement::Fails(format!(
                    "the oracle disagrees: host request {at} of {} (vm) and {} (oracle): vm {:?}, oracle {:?}",
                    requests.len(),
                    asked.len(),
                    requests.get(at).map(|request| &request.request),
                    asked.get(at).map(|request| &request.request)
                ));
            }
            let chosen: Vec<usize> = run.decisions.iter().map(|task| *task as usize).collect();
            if let Some(decisions) = decisions.filter(|decisions| **decisions != chosen) {
                let at = decisions
                    .iter()
                    .zip(&chosen)
                    .position(|(vm, oracle)| vm != oracle)
                    .unwrap_or_else(|| decisions.len().min(chosen.len()));
                return Judgement::Fails(format!(
                    "the oracle disagrees: the scheduling decisions differ at decision {at} of {} (vm) and {} (oracle): vm chose {:?}, oracle {:?}",
                    decisions.len(),
                    chosen.len(),
                    decisions.get(at),
                    chosen.get(at)
                ));
            }
            let mut fired = elaborated.fired();
            fired.extend(run.fired);
            Judgement::Agree(fired)
        }
        Err(wizcore::Stop::Outside(why)) => {
            Judgement::NotJudged(format!("outside its coverage: {why}"))
        }
        Err(wizcore::Stop::Diverged {
            decision,
            wanted,
            runnable,
        }) => Judgement::Fails(format!(
            "the oracle disagrees: the replayed schedule diverged at decision {decision}: the engine chose task {wanted:?}, the oracle could run {runnable:?}"
        )),
        Err(wizcore::Stop::Budget { steps }) => {
            Judgement::Fails(format!("the oracle did not finish within {steps} steps"))
        }
        Err(wizcore::Stop::Stuck(stuck)) => Judgement::Fails(format!(
            "the oracle is stuck: {:?} at {}: {}; last rules {}",
            stuck.monitor,
            stuck.rule,
            stuck.redex,
            stuck
                .trail
                .iter()
                .map(|rule| rule.id())
                .collect::<Vec<_>>()
                .join(" ")
        )),
    }
}

/// The first field the two disagree on, around its first differing byte.
fn first_difference(vm: &Observed, oracle: &Observed) -> Option<String> {
    let around = |field: &str, left: &[u8], right: &[u8]| {
        let at = left
            .iter()
            .zip(right)
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| left.len().min(right.len()));
        let from = at.saturating_sub(40);
        let shown = |bytes: &[u8]| {
            let end = (at + 40).min(bytes.len());
            String::from_utf8_lossy(&bytes[from.min(end)..end]).into_owned()
        };
        format!(
            "{field} differs at byte {at}\n  vm:     {:?}\n  oracle: {:?}",
            shown(left),
            shown(right)
        )
    };
    if vm.stdout != oracle.stdout {
        return Some(around("stdout", &vm.stdout, &oracle.stdout));
    }
    if vm.stderr != oracle.stderr {
        return Some(around(
            "stderr",
            vm.stderr.as_bytes(),
            oracle.stderr.as_bytes(),
        ));
    }
    (vm.exit != oracle.exit).then(|| {
        format!(
            "exit differs\n  vm:     {}\n  oracle: {}",
            vm.exit, oracle.exit
        )
    })
}

pub(super) fn oracle_check(
    case: &Case,
    built: &Built,
    vm: &Observed,
    driver: &SimulationDriver,
) -> Option<String> {
    let judgement = judge(
        built,
        case,
        vm,
        driver.host_occurrences(),
        wizcore::Schedule::Fifo,
        Some(driver.decisions()),
        false,
    );
    ORACLE.lock().unwrap().record(case, judgement)
}

pub(super) fn oracle_summary() -> Vec<String> {
    ORACLE.lock().unwrap().summary(false)
}

/// A PCT run of a concurrent program replayed on the oracle: `[R-SCHEDULE]`'s `D.choose` answers with the
/// task the engine's driver chose at each decision, the oracle refuses one it does not list as runnable, must
/// take every decision and no more, and must observe what the engine observed with its monitors holding.
pub(super) fn oracle_replays(
    case: &Case,
    built: &Built,
    engine: &Observed,
    requests: &[HostOccurrence],
    decisions: &[usize],
    watch: bool,
) -> Judgement {
    let schedule = wizcore::Schedule::Replay(decisions.iter().map(|task| *task as u32).collect());
    judge(built, case, engine, requests, schedule, None, watch)
}

#[test]
fn a_locked_component_returns_or_traps_alike_in_core_the_vm_and_native_code() {
    assert!(component_core_coverage().contains(&Rule::RDirty));
}

pub(super) fn component_core_coverage() -> &'static BTreeSet<Rule> {
    static COVERED: OnceLock<BTreeSet<Rule>> = OnceLock::new();
    COVERED.get_or_init(locked_components)
}

fn locked_components() -> BTreeSet<Rule> {
    use wizexec::foreign::sources::{LockedComponent, Sources};

    let path = repo().join(
        "crates/wizc/tests/programs/core/a_component_with_no_lock_is_refused_at_instantiate.wzi",
    );
    let case = program_case(&path, None, Golden::Beside(path.clone()), vec![]);
    let mut session = program_case(&path, None, Golden::Beside(path.clone()), vec![]);
    session.claims.push(Rule::RDirty.id().to_owned());
    r#"component tally from "tally.wasm" {
    world "wizzy:example/tally"
    import measure(n: Int32) -> Int32 uses io
    resource Session {
        fn width(s: read Session) -> Int32
    }
    fn open(n: Int32) -> Session
    fn finish(s: Session)
}

fn main() uses io {
    let prefix = "measuring"
    let instance = tally.instantiate(measure: fn(n: Int32) {
        print("{prefix} {n}")
        n + 1
    })
    let first = instance.open(4)
    let last = instance.open(7)
    print("{first.width()}")
    instance.finish(first)
    print("{last.width()}")
}
"#
    .clone_into(&mut session.source);
    let mut raised = program_case(&path, None, Golden::Beside(path.clone()), vec![]);
    raised.claims.clone_from(&session.claims);
    raised.source = session.source.replace(
        "n + 1",
        "if n == 0 { panic(\"measurement failed\") }\n        n + 1",
    );
    let (declaration, _) = session.source.split_once("\nfn main()").unwrap();
    let [spawns, supervises] = [
        "scope {
            let _ = spawn print(\"child\")
            print(\"after the spawn\")
        }
        n",
        "let answer = supervise { n }
        print(\"after the supervise\")
        match answer {
            Ok(found) => found
            Err(_) => n
        }",
    ]
    .map(|callback| {
        let mut case = program_case(&path, None, Golden::Beside(path.clone()), vec![]);
        case.claims.clone_from(&session.claims);
        case.source = format!(
            r#"{declaration}
fn begin(measure: fn(Int32) -> Int32 uses io) uses io {{
    let instance = tally.instantiate(measure: measure)
    let first = instance.open(4)
    print("{{first.width()}}")
    instance.finish(first)
}}

fn main() uses io {{
    begin(fn(n: Int32) {{
        {callback}
    }})
}}
"#
        );
        case
    });
    let resource = component::assemble(
        &[r"
            package wizzy:example;
            interface sessions {
                resource session { width: func() -> s32; }
                open: func(n: s32) -> session;
                finish: func(s: session);
            }
            world tally { import measure: func(n: s32) -> s32; export sessions; }
        "],
        r#"(module
            (import "$root" "measure" (func $measure (param i32) (result i32)))
            (import "[export]wizzy:example/sessions" "[resource-new]session" (func $new (param i32) (result i32)))
            (import "[export]wizzy:example/sessions" "[resource-drop]session" (func $drop (param i32)))
            (func (export "wizzy:example/sessions#open") (param i32) (result i32) (call $new (local.get 0)))
            (func (export "wizzy:example/sessions#[method]session.width") (param i32) (result i32) (call $measure (local.get 0)))
            (func (export "wizzy:example/sessions#finish") (param i32) (drop (call $measure (i32.const 0))) (call $drop (local.get 0)))
            (func (export "wizzy:example/sessions#[dtor]session") (param i32)))"#,
        "tally",
    );
    let root = std::env::temp_dir().join(format!("wizzy-core-component-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let scalar = |body: &str| {
        wat::parse_str(format!(
            r#"
            (component
                (core module $m (func (export "total") (param i32) (result i32) {body}))
                (core instance $i (instantiate $m))
                (func (export "total") (param "n" s32) (result s32)
                    (canon lift (core func $i "total"))))
            "#
        ))
        .unwrap()
    };
    let mut covered = BTreeSet::new();
    for (case, bytes, expected) in [
        (
            &case,
            scalar("local.get 0 i32.const 3 i32.add"),
            Ok("instantiating\n5\n"),
        ),
        (&case, scalar("unreachable"), Err("component trap")),
        (
            &session,
            resource.clone(),
            Ok("measuring 4\n5\nmeasuring 0\nmeasuring 7\n8\n"),
        ),
        (&raised, resource.clone(), Err("measurement failed")),
        (&spawns, resource.clone(), Err("callback-suspends")),
        (&supervises, resource, Err("callback-suspends")),
    ] {
        let mut built = build(case, analyze(case)).unwrap();
        let artifact = "tally.wasm";
        std::fs::write(root.join(artifact), &bytes).unwrap();
        let sources = Sources {
            root: root.clone(),
            components: vec![LockedComponent {
                package: String::new(),
                major: 0,
                artifact: artifact.into(),
                sha256: wizexec::sha256::sha256(&bytes),
                path: artifact.into(),
            }],
            libraries: vec![],
        };
        built.launch = built.launch.with_components(sources.clone());
        let mut driver = host(case, scheduled_by(ScheduleStrategy::Fifo));
        let (vm, _) = run_on(&built, Engine::Vm, &mut driver);
        match expected {
            Ok(stdout) => {
                assert_eq!(vm.stdout, stdout.as_bytes(), "{vm:?}");
                assert_eq!(vm.exit, 0, "{vm:?}");
            }
            Err(message) => {
                assert!(vm.stderr.contains(message), "{vm:?}");
                assert!(
                    !String::from_utf8_lossy(&vm.stdout).contains("after"),
                    "{vm:?}"
                );
            }
        }
        let units: Vec<_> = built.modules.iter().map(|module| module.unit()).collect();
        let mono = vm::compile_mono(&built.checked, &units).unwrap();
        let record = LaunchRecord {
            launch: Launch::unflagged_for(&mono).with_components(sources),
            profile: ExecutionProfile::default(),
        };
        let loaded = wizgen::load(&mono, &record).unwrap();
        let mut native_driver = host(case, scheduled_by(ScheduleStrategy::Fifo));
        let (native, _) = run_on(&built, Engine::Native(&loaded), &mut native_driver);
        if let Some(divergence) = loaded_divergence("native code", &vm, &native) {
            panic!("{divergence}");
        }
        match judge(
            &built,
            case,
            &vm,
            driver.host_occurrences(),
            wizcore::Schedule::Fifo,
            Some(driver.decisions()),
            true,
        ) {
            Judgement::Agree(rules) => {
                for rule in case.claims.iter().filter_map(|claim| Rule::named(claim)) {
                    if !rule.is_static() {
                        assert!(
                            rules.contains(&rule),
                            "a locked component did not fire {rule}"
                        );
                        covered.insert(rule);
                    }
                }
            }
            Judgement::NotJudged(why) | Judgement::Fails(why) => panic!("{why}"),
        }
    }
    std::fs::remove_file(root.join("tally.wasm")).unwrap();
    std::fs::remove_dir(root).unwrap();
    covered
}

#[test]
#[ignore = "every run program against the oracle, its owners counted as it goes; run by the nightly soak"]
fn every_covered_program_agrees_with_the_oracle() {
    let started = std::time::Instant::now();
    let cases: Vec<Case> = cases().into_iter().filter(runs).collect();
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let tally = Mutex::new(OracleTally::new());
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(WORKER_STACK)
                .spawn_scoped(scope, || {
                    while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let judged = catch_unwind(AssertUnwindSafe(|| {
                            let built = match built_of(case, case.project.as_deref()) {
                                Ok(built) if built.checked.has_errors() => {
                                    return Judgement::NotJudged("it does not check".to_string());
                                }
                                Ok(built) if built.checked.main_entry().is_none() => {
                                    return Judgement::NotJudged("it has no main".to_string());
                                }
                                Ok(built) => built,
                                Err(error) => {
                                    return Judgement::NotJudged(format!(
                                        "it does not build: {}",
                                        error.lines().next().unwrap_or_default()
                                    ));
                                }
                            };
                            let mut driver = host(case, scheduled_by(ScheduleStrategy::Fifo));
                            let (vm, _) = run_on(&built, Engine::Vm, &mut driver);
                            let decisions = driver.decisions().to_vec();
                            judge(
                                &built,
                                case,
                                &vm,
                                driver.host_occurrences(),
                                wizcore::Schedule::Fifo,
                                Some(&decisions),
                                true,
                            )
                        }));
                        let failure = match judged {
                            Ok(judgement) => tally.lock().unwrap().record(case, judgement),
                            Err(_) => {
                                Some("the compiler, the VM or the oracle panicked".to_string())
                            }
                        };
                        if let Some(failure) = failure {
                            failures
                                .lock()
                                .unwrap()
                                .push(format!("{}:\n  {failure}", case.label));
                        }
                    }
                })
                .expect("oracle worker");
        }
    });
    let mut failures = failures.into_inner().unwrap();
    failures.sort();
    failures.extend(tally.into_inner().unwrap().summary(true));
    println!(
        "oracle sweep: {} run programs in {:.1} s",
        cases.len(),
        started.elapsed().as_secs_f64()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Every schedule of one concurrent law program on the oracle, its owners counted at every step: each run
/// replays a prefix and continues FIFO, and each later decision's other offered tasks start a new prefix.
fn every_schedule(case: &Case) -> Result<usize, Explored> {
    let built = built_of(case, case.project.as_deref()).map_err(Explored::Fails)?;
    if built.checked.main_entry().is_none() {
        return Err(Explored::Skipped("it has no main".to_string()));
    }
    let mut elaborated =
        match elaborate::elaborate(&built.checked, &built.modules, built.launch.root()) {
            Ok(elaborated) => elaborated,
            Err(elaborate::Refusal::Outside(why)) => {
                return Err(Explored::Skipped(format!("outside the oracle: {why}")));
            }
            Err(elaborate::Refusal::Stuck(why)) => {
                return Err(Explored::Fails(format!(
                    "the oracle's elaboration is stuck: {why}"
                )));
            }
        };
    let limit = ExecutionProfile::default().max_call_depth();
    let fifo = wizcore::Input {
        limit,
        schedule: wizcore::Schedule::Fifo,
    };
    let mut world = world::World::new(
        host(case, scheduled_by(ScheduleStrategy::Fifo)),
        &built.modules,
        &built.launch,
    );
    let unwatched = wizcore::Budget {
        steps: SCHEDULE_STEPS,
        watch: 0,
    };
    match elaborated.run(&fifo, &mut world, unwatched) {
        Ok(run) if run.offered.iter().all(|offered| offered.len() < 2) => {
            return Err(Explored::Skipped("it has one schedule".to_string()));
        }
        Err(wizcore::Stop::Outside(why)) => return Err(Explored::Skipped(why)),
        Ok(_) => {}
        Err(wizcore::Stop::Budget { .. }) => {
            return Err(Explored::Skipped(format!(
                "its FIFO run takes more than {SCHEDULE_STEPS} steps"
            )));
        }
        Err(stop) => return Err(Explored::Fails(format!("its FIFO run: {stop:?}"))),
    }
    let budget = wizcore::Budget {
        steps: SCHEDULE_STEPS,
        watch: 1,
    };
    let mut pending = vec![Vec::new()];
    let mut schedules = 0;
    while let Some(prefix) = pending.pop() {
        if schedules == SCHEDULES_EXPLORED {
            return Err(Explored::Skipped(format!(
                "more than {SCHEDULES_EXPLORED} schedules"
            )));
        }
        let input = wizcore::Input {
            limit,
            schedule: wizcore::Schedule::Explore(prefix.clone()),
        };
        let mut world = world::World::new(
            host(case, scheduled_by(ScheduleStrategy::Fifo)),
            &built.modules,
            &built.launch,
        );
        let run = match elaborated.run(&input, &mut world, budget) {
            Ok(run) => run,
            Err(wizcore::Stop::Outside(why)) => return Err(Explored::Skipped(why)),
            Err(wizcore::Stop::Stuck(stuck)) => {
                return Err(Explored::Fails(format!(
                    "the schedule {prefix:?} then FIFO: {:?} at {}: {}",
                    stuck.monitor, stuck.rule, stuck.redex
                )));
            }
            Err(wizcore::Stop::Budget { .. }) => {
                return Err(Explored::Skipped(format!(
                    "the schedule {prefix:?} then FIFO takes more than {SCHEDULE_STEPS} steps"
                )));
            }
            Err(stop) => {
                return Err(Explored::Fails(format!(
                    "the schedule {prefix:?} then FIFO: {stop:?}"
                )));
            }
        };
        schedules += 1;
        let choices = run.offered.iter().zip(&run.decisions).enumerate();
        for (at, (offered, chosen)) in choices.skip(prefix.len()) {
            for other in offered.iter().filter(|task| *task != chosen) {
                let mut next = run.decisions[..at].to_vec();
                next.push(*other);
                pending.push(next);
            }
        }
    }
    Ok(schedules)
}

enum Explored {
    Skipped(String),
    Fails(String),
}

#[test]
#[ignore = "every schedule of the concurrent law programs on the oracle, up to a bound; run by the nightly soak"]
fn every_schedule_of_a_law_program_keeps_one_owner_and_one_close() {
    let cases: Vec<Case> = cases()
        .into_iter()
        .filter(|case| case.label.starts_with(LAWS) && runs(case))
        .collect();
    let next = AtomicUsize::new(0);
    let outcomes = Mutex::new(BTreeMap::new());
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(WORKER_STACK)
                .spawn_scoped(scope, || {
                    while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let explored = catch_unwind(AssertUnwindSafe(|| every_schedule(case)))
                            .unwrap_or_else(|_| {
                                Err(Explored::Fails(
                                    "the compiler or the oracle panicked".to_string(),
                                ))
                            });
                        match &explored {
                            Ok(schedules) => {
                                eprintln!("  every schedule: {}: {schedules}", case.label);
                            }
                            Err(Explored::Skipped(why)) => {
                                eprintln!("  not explored: {}: {why}", case.label);
                            }
                            Err(Explored::Fails(failure)) => {
                                eprintln!("  fails: {}: {failure}", case.label);
                            }
                        }
                        outcomes
                            .lock()
                            .unwrap()
                            .insert(case.label.clone(), explored);
                    }
                })
                .expect("handoff worker");
        }
    });
    let outcomes = outcomes.into_inner().unwrap();
    let mut failures = Vec::new();
    let mut exhausted = 0;
    for (label, outcome) in &outcomes {
        match outcome {
            Ok(_) => exhausted += 1,
            Err(Explored::Skipped(_)) => {}
            Err(Explored::Fails(failure)) => failures.push(format!("{label}:\n  {failure}")),
        }
    }
    println!(
        "handoffs: {exhausted} concurrent law programs explored in every schedule, {} in all",
        outcomes
            .values()
            .filter_map(|outcome| outcome.as_ref().ok())
            .sum::<usize>()
    );
    if exhausted < EXHAUSTED {
        failures.push(format!(
            "every schedule of {exhausted} law programs was explored, fewer than the {EXHAUSTED} before"
        ));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
