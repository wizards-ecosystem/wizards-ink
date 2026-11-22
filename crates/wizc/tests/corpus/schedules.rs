use super::*;

const PCT_DEPTH: u32 = 3;

/// What a run leaves that no schedule may change: open simulated files, unfinished host operations, and heap nodes
/// still live.
#[derive(PartialEq, Eq, Debug)]
struct Residue {
    files: usize,
    operations: usize,
    live: i64,
}

fn scheduled(
    built: &Built,
    case: &Case,
    driver: SimulationDriver,
) -> (Observed, Residue, SimulationDriver) {
    let mut driver = host(case, driver);
    wizc::memory::reset_runtime_counters();
    let before = wizc::memory::runtime_counters().live;
    let observed = run_on(built, Engine::Compiled(&built.program), &mut driver);
    let live = wizc::memory::runtime_counters().live as i64 - before as i64;
    wizc::memory::stop_runtime_counters();
    let residue = Residue {
        files: driver.open_files(),
        operations: driver.outstanding_operations(),
        live,
    };
    (observed, residue, driver)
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

/// A concurrent program under `seeds` PCT schedules (Burckhardt et al., ASPLOS 2010) on the simulated host: no
/// schedule panics the host, leaves a residue the FIFO run does not, or fails to replay from its recording. The
/// language promises no output under another schedule, so a program whose output varies is listed in `varied`.
fn schedules_hold(
    case: &Case,
    seeds: u64,
    explored: &AtomicUsize,
    varied: &Mutex<Vec<String>>,
) -> Vec<String> {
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
    let (fifo, residue, driver) = scheduled(&built, case, scheduled_by(ScheduleStrategy::Fifo));
    let decisions = driver.decisions();
    if decisions.iter().collect::<BTreeSet<_>>().len() < 2 {
        return Vec::new();
    }
    explored.fetch_add(1, Ordering::Relaxed);
    let steps = decisions.len().saturating_sub(1) as u64;
    let mut failures = Vec::new();
    let mut differing = Vec::new();
    for seed in 0..seeds {
        let strategy = ScheduleStrategy::Pct {
            seed,
            depth: PCT_DEPTH,
            steps,
        };
        let (observed, left, driver) = scheduled(&built, case, scheduled_by(strategy));
        let decisions = driver.decisions();
        let schedule = format!(
            "PCT seed {seed}, {} decisions, first {:?}",
            decisions.len(),
            &decisions[..decisions.len().min(64)]
        );
        if observed.stderr.ends_with("host panic\n") && !fifo.stderr.ends_with("host panic\n") {
            failures.push(format!("{schedule}: the host panicked"));
        }
        if left != residue {
            failures.push(format!(
                "{schedule}: left {left:?} where FIFO left {residue:?}"
            ));
        }
        let (replayed, _, replay) =
            scheduled(&built, case, SimulationDriver::replay(driver.recording()));
        if let Some(divergence) = replay.divergence() {
            failures.push(format!("{schedule}: its replay diverged: {divergence}"));
        } else if replayed != observed {
            failures.push(format!(
                "{schedule}: its replay gave {replayed:?}, not {observed:?}"
            ));
        }
        if observed != fifo {
            differing.push((seed, observed));
        }
    }
    if let Some((seed, observed)) = differing.first() {
        varied.lock().unwrap().push(format!(
            "{}: {} of {seeds} schedules differ from FIFO; PCT seed {seed} gives exit {}, stdout {:?}, stderr {:?}",
            case.label,
            differing.len(),
            observed.exit,
            excerpt(&observed.stdout),
            observed.stderr
        ));
    }
    failures
}

fn schedules_explored(sample: usize, seeds: u64) {
    let explored = AtomicUsize::new(0);
    let varied = Mutex::new(Vec::new());
    let failures = on_workers(&cases(), sample, |case| {
        schedules_hold(case, seeds, &explored, &varied)
    });
    let mut varied = varied.into_inner().unwrap();
    varied.sort();
    eprintln!(
        "schedules: {} concurrent programs under {seeds} PCT schedules each; output varies in {}\n{}",
        explored.load(Ordering::Relaxed),
        varied.len(),
        varied.join("\n")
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
