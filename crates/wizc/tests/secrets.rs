//! `Secret` and `std.secrets` ([ADR-0139], G-134): a holder that never shows, compares or orders its
//! bytes, and a draw the simulation replays and production does not.

#[path = "support/backends.rs"]
mod backends;

use wizc::authority::CheckedLaunch;
use wizc::interp;
use wizc::vm;
use wizexec::authority::Launch;
use wizexec::authority::record::LaunchRecord;
use wizexec::execution::ExecutionProfile;
use wizexec::interp::RunOutcome;
use wizexec::runtime::{ProductionDriver, RuntimeDriver, SimulationDriver};

const MINTED: [&str; 2] = [
    include_str!(
        "fixtures/embedded/programs/secrets/a_secret_is_minted_exposed_and_compared-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/secrets/a_secret_is_minted_exposed_and_compared-02.wzi"
    ),
];
const TWIN: [&str; 3] = [
    include_str!(
        "fixtures/embedded/programs/secrets/the_twin_is_seeded_apart_from_random_and_the_scheduler-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/secrets/the_twin_is_seeded_apart_from_random_and_the_scheduler-02.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/secrets/the_twin_is_seeded_apart_from_random_and_the_scheduler-03.wzi"
    ),
];
const TRACED: &str = include_str!(
    "fixtures/embedded/programs/secrets/a_trace_names_the_draw_and_never_its_bytes-01.wzi"
);
const FAULT: &str =
    include_str!("fixtures/embedded/programs/secrets/a_fault_report_leaves_secret_text_out-01.wzi");

const URL_SAFE: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

struct Simulated {
    backend: &'static str,
    lines: Vec<String>,
    trace: Vec<String>,
    failure: Option<String>,
}

fn finished(backend: &'static str, driver: &SimulationDriver, outcome: RunOutcome) -> Simulated {
    Simulated {
        backend,
        lines: driver.stdout_text().lines().map(str::to_owned).collect(),
        trace: driver
            .effect_trace()
            .iter()
            .map(|event| event.operation.to_string())
            .collect(),
        failure: outcome.failure,
    }
}

fn simulate(source: &str, seed: u64) -> Vec<Simulated> {
    let source = source.to_owned();
    std::thread::spawn(move || {
        let (modules, checked) = backends::checked(&source);
        let units = backends::units(&modules);
        let launch = Launch::unflagged(&checked, &units).unwrap();
        let mut runs = Vec::new();
        if !source.contains("spawn ") {
            let mut tree = SimulationDriver::new(seed);
            let outcome = interp::run_main_with_driver(&checked, &units, &launch, &mut tree);
            runs.push(finished("tree", &tree, outcome));
        }
        let mut bytecode = SimulationDriver::new(seed);
        let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut bytecode);
        runs.push(finished("VM", &bytecode, outcome));
        let mono = vm::compile_mono(&checked, &units).expect("a mono image");
        let record = LaunchRecord {
            launch: Launch::unflagged_for(&mono),
            profile: ExecutionProfile::default(),
        };
        let loaded = wizgen::load(&mono, &record).expect("the executable's lowering");
        let mut machine = SimulationDriver::new(seed);
        let (program, code, record) = loaded.run_inputs();
        let outcome = wizbin::run_program::<wizbin::Core>(program, code, record, &mut machine);
        runs.push(finished("native", &machine, outcome));
        runs
    })
    .join()
    .expect("the backends finish")
}

/// What `source` prints on every backend, which must agree.
fn printed_everywhere(source: &str, seed: u64) -> Vec<String> {
    let mut runs = simulate(source, seed);
    runs.retain(|run| {
        !run.failure
            .as_deref()
            .is_some_and(|failure| failure.contains(wizexec::interp::VM_ONLY))
    });
    for run in &runs {
        assert_eq!(run.failure, None, "{}", run.backend);
        assert_eq!(
            run.lines, runs[0].lines,
            "{} against the first backend",
            run.backend
        );
    }
    runs.into_iter().next().expect("a run").lines
}

fn production(source: &str, tree_walk: bool) -> Vec<String> {
    let source = source.to_owned();
    std::thread::spawn(move || {
        let (modules, checked) = backends::checked(&source);
        let units = backends::units(&modules);
        let launch = Launch::unflagged(&checked, &units).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut driver = ProductionDriver::new(Vec::new(), 7, &mut out, &mut err);
        let outcome = if tree_walk {
            interp::run_main_with_driver(&checked, &units, &launch, &mut driver)
        } else {
            vm::run_main_with_driver(&checked, &units, &launch, &mut driver)
        };
        drop(driver);
        assert_eq!(outcome.failure, None);
        String::from_utf8(out)
            .expect("UTF-8 output")
            .lines()
            .map(str::to_owned)
            .collect()
    })
    .join()
    .expect("the program finishes")
}

fn is_token(text: &str, length: usize) -> bool {
    text.len() == length && text.chars().all(|character| URL_SAFE.contains(character))
}

#[test]
fn a_secret_is_minted_exposed_and_compared() {
    let ambient = printed_everywhere(MINTED[0], 7);
    assert!(is_token(&ambient[0], 43), "{}", ambient[0]);
    assert_eq!(ambient[1], "<redacted>");
    assert_eq!(ambient[2..8], ["5", "5", "true", "true", "false", "false"]);
    assert_eq!(
        ambient[8..],
        ["correct horse battery", "not text at 0", "Bytes[ff fe]"]
    );
    let capability = printed_everywhere(MINTED[1], 7);
    assert!(is_token(&capability[0], 22), "{}", capability[0]);
    assert_eq!(capability[1..], ["3", "7"]);
}

#[test]
fn a_trace_names_the_draw_and_never_its_bytes() {
    let seed = 7;
    let token = printed_everywhere(TWIN[0], seed).remove(0);
    for run in simulate(TRACED, seed) {
        assert_eq!(run.lines, ["43"], "{}", run.backend);
        assert!(
            run.trace
                .iter()
                .any(|event| event == "secrets.bytes:32=><redacted>"),
            "{}: {:?}",
            run.backend,
            run.trace
        );
        assert!(
            run.trace.iter().all(|event| !event.contains(&token)),
            "{}",
            run.backend
        );
    }
}

#[test]
fn production_draws_differ() {
    for tree_walk in [true, false] {
        let first = production(TWIN[0], tree_walk);
        let second = production(TWIN[0], tree_walk);
        assert!(is_token(&first[0], 43) && is_token(&second[0], 43));
        assert_ne!(first, second);
    }
}

#[test]
fn a_fault_report_leaves_secret_text_out() {
    let source = FAULT.to_owned();
    let run = std::thread::spawn(move || {
        let (modules, checked) = backends::checked(&source);
        let units = backends::units(&modules);
        let mut driver = SimulationDriver::new(7);
        let outcome = vm::run_main_with_driver(
            &checked,
            &units,
            &Launch::unflagged(&checked, &units).unwrap(),
            &mut driver,
        );
        finished("VM", &driver, outcome)
    })
    .join()
    .unwrap();
    assert_eq!(run.failure, None);
    assert_eq!(
        run.lines,
        [
            "false",
            "false",
            "false",
            "false",
            "panic: no session for <redacted>"
        ]
    );
}
