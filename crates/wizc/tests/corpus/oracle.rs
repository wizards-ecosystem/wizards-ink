use super::*;

#[path = "../support/elaborate.rs"]
mod elaborate;

const ORACLE_STEPS: u64 = 5_000_000;

// The oracle's values recurse as deep as the data a program builds.
pub(super) const WORKER_STACK: usize = 64 << 20;

#[derive(Default)]
struct OracleTally {
    agreed: usize,
    outside: BTreeMap<String, usize>,
    over_budget: Vec<String>,
    fired: BTreeSet<Rule>,
}

static ORACLE: Mutex<OracleTally> = Mutex::new(OracleTally {
    agreed: 0,
    outside: BTreeMap::new(),
    over_budget: Vec::new(),
    fired: BTreeSet::new(),
});

// The commit tier judges every program that claims a rule and a deterministic third of the rest.
pub(super) fn oracle_sampled(case: &Case) -> bool {
    let hash = case.label.bytes().fold(0u32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(u32::from(byte))
    });
    !case.claims.is_empty() || hash % 3 == 0
}

enum Judgement {
    Agree(BTreeSet<Rule>),
    Outside(String),
    OverBudget(u64),
    Differ(String),
    Counterexample(String),
}

/// The program elaborated into Core and run on the oracle, against what the VM observed.
fn judge(case: &Case, built: &Built, vm: &Observed, watch: bool) -> Judgement {
    let elaborated = match elaborate::elaborate(&built.checked, &built.modules) {
        Ok(elaborated) => elaborated,
        Err(elaborate::Outside(why)) => return Judgement::Outside(why),
    };
    let input = wizcore::Input {
        args: case.args.clone(),
        limit: ExecutionProfile::default().max_call_depth(),
    };
    let budget = wizcore::Budget {
        steps: ORACLE_STEPS,
        watch,
    };
    match wizcore::run(&elaborated.program, &input, budget) {
        Ok(run) => {
            let oracle = Observed {
                stdout: run.stdout,
                stderr: run.stderr,
                exit: run.exit,
            };
            match first_difference(vm, &oracle) {
                None => {
                    let mut fired = elaborated.fired;
                    fired.extend(run.fired);
                    Judgement::Agree(fired)
                }
                Some(difference) => Judgement::Differ(difference),
            }
        }
        Err(wizcore::Stop::Budget { steps }) => Judgement::OverBudget(steps),
        Err(wizcore::Stop::Stuck(stuck)) => Judgement::Counterexample(format!(
            "{:?} at {}: {}; last rules {}",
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

/// A covered program must agree, and every dynamic rule it claims that the oracle implements must have fired.
pub(super) fn oracle_check(case: &Case, built: &Built, vm: &Observed, watch: bool) -> Vec<String> {
    let judgement = judge(case, built, vm, watch);
    let mut tally = ORACLE.lock().unwrap();
    match judgement {
        Judgement::Agree(fired) => {
            tally.agreed += 1;
            let unfired: Vec<&str> = case
                .claims
                .iter()
                .filter_map(|claim| Rule::named(claim))
                .filter(|rule| !rule.is_static() && IMPLEMENTED.contains(rule))
                .filter(|rule| !fired.contains(rule))
                .map(Rule::id)
                .collect();
            tally.fired.extend(fired);
            if unfired.is_empty() {
                Vec::new()
            } else {
                vec![format!(
                    "claims {unfired:?}, which the oracle never fired running it"
                )]
            }
        }
        Judgement::Outside(why) => {
            *tally.outside.entry(why).or_default() += 1;
            Vec::new()
        }
        Judgement::OverBudget(steps) => {
            tally
                .over_budget
                .push(format!("{} ({steps} steps)", case.label));
            Vec::new()
        }
        Judgement::Differ(difference) => vec![format!("the oracle disagrees: {difference}")],
        Judgement::Counterexample(stuck) => vec![format!("the oracle is stuck: {stuck}")],
    }
}

fn print_tally(tally: &OracleTally) {
    let outside: usize = tally.outside.values().sum();
    println!(
        "oracle: {} agreed, {outside} outside its coverage, {} over budget",
        tally.agreed,
        tally.over_budget.len()
    );
    for (why, count) in &tally.outside {
        println!("  outside: {count} {why}");
    }
    for over in &tally.over_budget {
        println!("  over budget: {over}");
    }
}

pub(super) fn oracle_summary() -> Vec<String> {
    let tally = ORACLE.lock().unwrap();
    print_tally(&tally);
    let unfired: Vec<&str> = IMPLEMENTED
        .iter()
        .filter(|rule| !tally.fired.contains(rule))
        .map(|rule| rule.id())
        .collect();
    if unfired.is_empty() {
        Vec::new()
    } else {
        vec![format!(
            "no program the oracle ran fired the Core rules {unfired:?}"
        )]
    }
}

fn built_for(case: &Case) -> Option<Built> {
    let built = built_of(case, case.project.as_deref()).ok()?;
    (!built.checked.has_errors() && built.checked.main_entry().is_some()).then_some(built)
}

#[test]
#[ignore = "every run program against the oracle, its owners counted as it goes; run by the nightly soak"]
fn every_covered_program_agrees_with_the_oracle() {
    let started = std::time::Instant::now();
    let cases: Vec<Case> = cases()
        .into_iter()
        .filter(|case| case.mode == Mode::Run)
        .collect();
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let tally = Mutex::new(OracleTally::default());
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(WORKER_STACK)
                .spawn_scoped(scope, || {
                    while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let judged = catch_unwind(AssertUnwindSafe(|| {
                            let built = built_for(case)?;
                            let vm = observe(&built, case, Engine::Vm);
                            Some(judge(case, &built, &vm, true))
                        }));
                        let mut tally = tally.lock().unwrap();
                        let failure = match judged {
                            Ok(None) => None,
                            Ok(Some(Judgement::Agree(_))) => {
                                tally.agreed += 1;
                                println!("  agreed: {}", case.label);
                                None
                            }
                            Ok(Some(Judgement::Outside(why))) => {
                                println!("  outside: {} ({why})", case.label);
                                *tally.outside.entry(why).or_default() += 1;
                                None
                            }
                            Ok(Some(Judgement::OverBudget(steps))) => {
                                tally
                                    .over_budget
                                    .push(format!("{} ({steps} steps)", case.label));
                                None
                            }
                            Ok(Some(Judgement::Differ(difference))) => {
                                Some(format!("the oracle disagrees: {difference}"))
                            }
                            Ok(Some(Judgement::Counterexample(stuck))) => {
                                Some(format!("the oracle is stuck: {stuck}"))
                            }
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
    print_tally(&tally.into_inner().unwrap());
    println!(
        "oracle sweep: {} run programs in {:.1} s",
        cases.len(),
        started.elapsed().as_secs_f64()
    );
    let mut failures = failures.into_inner().unwrap();
    failures.sort();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
