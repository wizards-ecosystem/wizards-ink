use super::*;

use wizc::execution::FailureCause;

const PCT_DEPTH: u32 = 3;

// The concurrent programs the full sweep's oracle replays judge, at least: raised when coverage grows.
const REPLAYED: usize = 44;

/// Each concurrent program's oracle verdict: how many distinct schedules it replayed, or why it judged none.
#[derive(Default)]
struct Replays {
    judged: BTreeMap<String, usize>,
    not_judged: BTreeMap<String, String>,
}

/// One run of a program under one schedule: what the guest saw, how it ended, and what it left behind.
struct Run {
    observed: Observed,
    /// A host panic, or a failure the engine raised with no guest panic behind it.
    internal: Option<String>,
    deadlocked: bool,
    /// Simulated files still open, host operations still outstanding, and heap nodes still live.
    left: (usize, usize, i64),
    driver: SimulationDriver,
}

fn scheduled(built: &Built, case: &Case, driver: SimulationDriver) -> Run {
    let mut driver = host(case, driver);
    let launch = Launch::unflagged_for(&built.program);
    wizc::memory::reset_runtime_counters();
    let before = wizc::memory::runtime_counters().live;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        vm::run_compiled_main(
            &built.program,
            &launch,
            &mut driver,
            ExecutionProfile::default(),
        )
    }));
    let live = wizc::memory::runtime_counters().live as i64 - before as i64;
    wizc::memory::stop_runtime_counters();
    let mut stderr = driver.stderr.clone();
    let (exit, internal, deadlocked) = match outcome {
        Ok(outcome) => {
            let internal = outcome
                .failure
                .as_ref()
                .filter(|_| outcome.failure_detail.is_none())
                .cloned();
            let deadlocked = outcome
                .failure_detail
                .as_ref()
                .is_some_and(|panic| matches!(panic.cause, FailureCause::Deadlock));
            if let Some(message) = outcome.failure.or(outcome.entry_error) {
                stderr.push_str(&message);
                stderr.push('\n');
            }
            (outcome.code, internal, deadlocked)
        }
        Err(_) => (101, Some("the host panicked".to_string()), false),
    };
    Run {
        observed: Observed {
            stdout: driver.stdout.clone(),
            stderr,
            exit,
            counted: Counted::default(),
        },
        internal,
        deadlocked,
        left: (driver.open_files(), driver.outstanding_operations(), live),
        driver,
    }
}

/// What no schedule may break: the run ends with no internal error, deadlocks only where its recorded run does,
/// and leaves no simulated file open, no host operation outstanding and no heap node live.
fn laws_broken(run: &Run, recorded_deadlock: bool) -> Vec<String> {
    let mut broken = Vec::new();
    if let Some(internal) = &run.internal {
        broken.push(format!("an internal error: {internal}"));
    }
    if run.deadlocked && !recorded_deadlock {
        broken.push("a deadlock its recorded run does not have".to_string());
    }
    let (files, operations, live) = run.left;
    if files != 0 || operations != 0 || live != 0 {
        broken.push(format!(
            "left {files} files open, {operations} host operations outstanding and {live} heap nodes live"
        ));
    }
    broken
}

/// A concurrent program, one whose FIFO run chooses two tasks, under that schedule and `seeds` PCT schedules
/// (Burckhardt et al., ASPLOS 2010) on the simulated host: every run keeps `laws_broken`'s laws and replays exactly from its
/// recording. The language promises no output under another schedule, so the judge of a schedule's output is the
/// oracle given the same decisions, once per distinct decision sequence.
fn schedules_hold(
    case: &Case,
    seeds: u64,
    watch: bool,
    explored: &AtomicUsize,
    replays: &Mutex<Replays>,
) -> Vec<String> {
    let built = match built_of(case, case.project.as_deref()) {
        Ok(built) => built,
        Err(error) => return vec![error],
    };
    if built.checked.main_entry().is_none() {
        return Vec::new();
    }
    let fifo = scheduled(&built, case, scheduled_by(ScheduleStrategy::Fifo));
    let decisions = fifo.driver.decisions();
    if decisions.iter().collect::<BTreeSet<_>>().len() < 2 {
        return Vec::new();
    }
    let mut failures: Vec<String> = laws_broken(&fifo, fifo.deadlocked)
        .into_iter()
        .map(|law| format!("FIFO: {law}"))
        .collect();
    explored.fetch_add(1, Ordering::Relaxed);
    let steps = decisions.len().saturating_sub(1) as u64;
    let mut replayed_on_oracle = BTreeSet::new();
    let mut not_judged = None;
    for seed in 0..seeds {
        let strategy = ScheduleStrategy::Pct {
            seed,
            depth: PCT_DEPTH,
            steps,
        };
        let run = scheduled(&built, case, scheduled_by(strategy));
        let decisions = run.driver.decisions();
        let schedule = format!(
            "PCT seed {seed}, {} decisions, first {:?}",
            decisions.len(),
            &decisions[..decisions.len().min(64)]
        );
        failures.extend(
            laws_broken(&run, fifo.deadlocked)
                .into_iter()
                .map(|law| format!("{schedule}: {law}")),
        );
        if replayed_on_oracle.insert(decisions.to_vec()) {
            match oracle_replays(
                case,
                &built,
                &run.observed,
                run.driver.host_occurrences(),
                decisions,
                watch,
            ) {
                Judgement::Agree(_) => {}
                Judgement::NotJudged(why) => not_judged = Some(why),
                Judgement::Fails(failure) => failures.push(format!("{schedule}: {failure}")),
            }
        }
        let replayed = scheduled(
            &built,
            case,
            SimulationDriver::replay(run.driver.recording()),
        );
        if let Some(divergence) = replayed.driver.divergence() {
            failures.push(format!("{schedule}: its replay diverged: {divergence}"));
        } else if replayed.observed != run.observed {
            failures.push(format!(
                "{schedule}: its replay gave {:?}, not {:?}",
                replayed.observed, run.observed
            ));
        }
    }
    let mut replays = replays.lock().unwrap();
    if let Some(why) = not_judged {
        replays.not_judged.insert(case.label.clone(), why);
    } else {
        replays
            .judged
            .insert(case.label.clone(), replayed_on_oracle.len());
    }
    failures
}

/// `watch` counts the oracle's owners as it goes; `floor` holds the full sweep to `REPLAYED`.
fn schedules_explored(sample: usize, seeds: u64, watch: bool, floor: bool) {
    let explored = AtomicUsize::new(0);
    let replays = Mutex::new(Replays::default());
    let mut failures = on_workers(&cases(), sample, |case| {
        schedules_hold(case, seeds, watch, &explored, &replays)
    });
    let replays = replays.into_inner().unwrap();
    eprintln!(
        "schedules: {} concurrent programs under {seeds} PCT schedules each; the oracle judged {} on {} distinct schedules, {} not judged",
        explored.load(Ordering::Relaxed),
        replays.judged.len(),
        replays.judged.values().sum::<usize>(),
        replays.not_judged.len()
    );
    for (label, schedules) in &replays.judged {
        eprintln!("  judged: {label}: {schedules} schedules");
    }
    for (label, why) in &replays.not_judged {
        eprintln!("  not judged: {label}: {why}");
    }
    if floor && replays.judged.len() < REPLAYED {
        failures.push(format!(
            "the oracle judged the schedules of {} concurrent programs, fewer than the {REPLAYED} it judged before",
            replays.judged.len()
        ));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_sample_of_concurrent_programs_holds_under_pct_schedules() {
    schedules_explored(2, 4, false, false);
}

#[test]
#[ignore = "every concurrent program, run by the nightly soak"]
fn every_concurrent_program_holds_under_pct_schedules() {
    schedules_explored(1, 256, true, true);
}
