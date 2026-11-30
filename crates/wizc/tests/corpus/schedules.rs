use super::*;

use wizc::execution::FailureCause;

const PCT_DEPTH: u32 = 3;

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

fn spawns(case: &Case) -> bool {
    let sources = match &case.project {
        Some(root) => wzi_files(&root.join("src"), true)
            .iter()
            .map(|path| read(path))
            .collect(),
        None => vec![case.source.clone()],
    };
    sources
        .iter()
        .any(|source| source.contains("spawn") || source.contains("supervise"))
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

/// A concurrent program under its recorded FIFO schedule and `seeds` PCT schedules (Burckhardt et al., ASPLOS 2010)
/// on the simulated host: every run keeps `laws_broken`'s laws, and replays exactly from its recording. The language
/// promises no output under another schedule, and no corpus header marks a program schedule-independent, so output
/// is not compared here.
fn schedules_hold(case: &Case, seeds: u64, explored: &AtomicUsize) -> Vec<String> {
    if !spawns(case) {
        return Vec::new();
    }
    let built = match built_of(case, case.project.as_deref()) {
        Ok(built) => built,
        Err(error) => return vec![error],
    };
    if built.checked.main_entry().is_none() {
        return Vec::new();
    }
    let fifo = scheduled(&built, case, scheduled_by(ScheduleStrategy::Fifo));
    let mut failures: Vec<String> = laws_broken(&fifo, fifo.deadlocked)
        .into_iter()
        .map(|law| format!("FIFO: {law}"))
        .collect();
    let decisions = fifo.driver.decisions();
    if decisions.iter().collect::<BTreeSet<_>>().len() < 2 {
        return failures;
    }
    explored.fetch_add(1, Ordering::Relaxed);
    let steps = decisions.len().saturating_sub(1) as u64;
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
    failures
}

fn schedules_explored(sample: usize, seeds: u64) {
    let explored = AtomicUsize::new(0);
    let failures = on_workers(&cases(), sample, |case| {
        schedules_hold(case, seeds, &explored)
    });
    eprintln!(
        "schedules: {} concurrent programs under {seeds} PCT schedules each",
        explored.load(Ordering::Relaxed)
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_sample_of_concurrent_programs_holds_under_pct_schedules() {
    schedules_explored(2, 4);
}

#[test]
#[ignore = "every concurrent program, run by the nightly soak"]
fn every_concurrent_program_holds_under_pct_schedules() {
    schedules_explored(1, 256);
}
