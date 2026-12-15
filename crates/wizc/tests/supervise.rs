//! `supervise`: a panic or resource limit in the body is a value for its supervisor, and nothing
//! else catches it. Every program runs again without `supervise` and ends the process with code 1.

use wizc::authority::CheckedLaunch;
use wizc::check::Checked;
use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::vm;
use wizexec::execution::{ExecutionOptions, ExecutionProfile};
use wizexec::interp::RunOutcome;
use wizexec::runtime::ProductionDriver;

const PLUGIN: [&str; 2] = [
    include_str!("fixtures/embedded/programs/supervise/a_plugin_panic_is_contained-01.wzi"),
    include_str!("fixtures/embedded/programs/supervise/a_plugin_panic_is_contained-02.wzi"),
];
const TAKEN: [&str; 2] = [
    include_str!(
        "fixtures/embedded/programs/supervise/a_supervised_body_closes_the_resource_it_took-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/supervise/a_supervised_body_closes_the_resource_it_took-02.wzi"
    ),
];
const CANCELLATION: [&str; 2] = [
    include_str!(
        "fixtures/embedded/programs/supervise/cancellation_reaches_a_supervised_body-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/supervise/cancellation_reaches_a_supervised_body-02.wzi"
    ),
];

struct Run {
    stdout: String,
    outcome: RunOutcome,
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(ModuleData::unit).collect()
}

fn checked(source: &str) -> (Vec<ModuleData>, Checked) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let diagnostics = &checked.module_tables()[0].diagnostics;
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    (modules, checked)
}

fn run(source: &str, max_call_depth: Option<u32>) -> Run {
    let source = source.to_string();
    std::thread::spawn(move || {
        let (modules, checked) = checked(&source);
        let units = units(&modules);
        let launch = wizexec::authority::Launch::unflagged(&checked, &units).unwrap();
        let profile = max_call_depth.map_or_else(ExecutionProfile::default, |max_call_depth| {
            ExecutionOptions {
                max_call_depth,
                ..ExecutionOptions::default()
            }
            .validate()
            .unwrap()
        });
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let outcome = {
            let mut driver = ProductionDriver::new(
                vec!["main.wzi".to_string()],
                interp::eval::TEST_SEED,
                &mut stdout,
                &mut stderr,
            );
            vm::run_main_with_profile(&checked, &units, &launch, &mut driver, profile)
        };
        Run {
            stdout: String::from_utf8(stdout).expect("utf-8"),
            outcome,
        }
    })
    .join()
    .expect("no overflow")
}

fn supervised(pair: [&str; 2], max_call_depth: Option<u32>) -> String {
    let twin = run(pair[1], max_call_depth);
    assert_eq!(
        twin.outcome.code, 1,
        "the unsupervised twin ends the process"
    );
    let run = run(pair[0], max_call_depth);
    assert_eq!(
        run.outcome.code, 0,
        "a supervised fault is a value: {:?}\n{}",
        run.outcome.failure, run.stdout
    );
    run.stdout
}

fn twin_output(pair: [&str; 2]) -> (String, String) {
    let twin = run(pair[1], None);
    assert_eq!(twin.outcome.code, 1);
    (twin.stdout, twin.outcome.failure.expect("a failure text"))
}

fn lines(expected: &[&str]) -> String {
    expected.join("\n") + "\n"
}

#[test]
fn a_plugin_that_panics_is_contained() {
    assert_eq!(
        supervised(PLUGIN, None),
        lines(&[
            "1 -> 8",
            "1 -> 0",
            "5 -> 12",
            "5 -> plugin failed: division by zero",
            "9 -> 16",
            "9 -> 2",
        ])
    );
    let (output, _) = twin_output(PLUGIN);
    assert_eq!(output, lines(&["1 -> 8", "1 -> 0", "5 -> 12"]));
}

#[test]
fn a_supervised_body_closes_the_resource_it_took() {
    assert_eq!(
        supervised(TAKEN, None),
        lines(&["closing M", "fault: body failed", "5", "closing N"])
    );
    let (output, _) = twin_output(TAKEN);
    assert_eq!(output, "closing M\n");
}

#[test]
fn cancellation_reaches_a_supervised_body_and_is_not_converted() {
    let supervised = run(CANCELLATION[0], None);
    assert_eq!(supervised.outcome.code, 1);
    assert_eq!(supervised.stdout, "");
    assert!(
        supervised
            .outcome
            .failure
            .is_some_and(|failure| failure.starts_with("panic: sibling failed")),
        "the sibling's panic is the primary failure"
    );
    let (output, failure) = twin_output(CANCELLATION);
    assert_eq!(output, "");
    assert!(failure.starts_with("panic: sibling failed"), "{failure}");
}
