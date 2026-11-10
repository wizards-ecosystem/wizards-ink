mod call_depth_reference;

use wizc::authority::Launch;
use wizc::execution::{ExecutionOptions, ExecutionProfile, FailureCause, FailureSite, TaskKey};
use wizc::interp::{self, Panic};
use wizc::project;
use wizc::runtime::{ProductionDriver, RuntimeDriver, SimulationDriver};

use call_depth_reference::{
    Adapter, Cause, Event, Failure, Kind, Observation, Origin, Role, Variant, scenarios, simulate,
};

const IDS: [&str; 14] = [
    "entry_zero_and_one",
    "four_frame_named_chain",
    "closures_and_function_values",
    "loops_and_sequential_calls",
    "constant_defaults_are_synthetic",
    "refused_transferred_resource_and_inout",
    "cleanup_entry_at_saturation",
    "cleanup_with_one_remaining_guest_slot",
    "task_roots_and_parent_ancestry",
    "first_child_limit_and_shielded_cleanup",
    "native_handoff_and_summaries",
    "repl_and_fresh_execution",
    "primary_cause_precedence",
    "profile_and_abstract_minimum",
];

fn profile(maximum: u32) -> ExecutionProfile {
    ExecutionOptions {
        max_call_depth: maximum,
    }
    .validate()
    .expect("a supported fixture profile")
}

fn cause(cause: &FailureCause) -> Cause {
    match cause {
        FailureCause::Panic | FailureCause::Deadlock => Cause::Panic,
        FailureCause::Cancellation => Cause::Cancellation,
        FailureCause::Termination(code) => Cause::Termination(*code),
        FailureCause::ComponentTrap(_) => {
            unreachable!("no oracle program instantiates a component")
        }
        FailureCause::ResourceLimit(limit) => Cause::Depth {
            limit: limit.limit,
            attempted: limit.attempted,
            task: if limit.task == TaskKey::ROOT {
                Role::Root
            } else {
                Role::Child
            },
            callee: limit.callee.name.clone(),
            origin: match limit.site {
                FailureSite::HostEntry => Origin::Host,
                FailureSite::Source { .. } => Origin::Guest,
            },
        },
    }
}

fn projected_actual(failure: &Panic) -> Failure {
    // Existing backends group nested cleanup differently; compare ordered causes.
    let mut pending: Vec<_> = failure.suppressed.iter().rev().collect();
    let mut suppressed = Vec::new();
    while let Some(next) = pending.pop() {
        suppressed.push(Failure {
            cause: cause(&next.cause),
            suppressed: Vec::new(),
        });
        pending.extend(next.suppressed.iter().rev());
    }
    Failure {
        cause: cause(&failure.cause),
        suppressed,
    }
}

fn projected_expected(failure: &Failure) -> Failure {
    let mut pending: Vec<_> = failure.suppressed.iter().rev().collect();
    let mut suppressed = Vec::new();
    while let Some(next) = pending.pop() {
        suppressed.push(Failure {
            cause: next.cause.clone(),
            suppressed: Vec::new(),
        });
        pending.extend(next.suppressed.iter().rev());
    }
    Failure {
        cause: failure.cause.clone(),
        suppressed,
    }
}

fn compare(expected: &Observation, stdout: &str, code: Option<u8>, failure: Option<&Panic>) {
    assert_eq!(stdout, expected.stdout);
    if let Some(code) = code {
        assert_eq!(code, expected.code);
    }
    assert_eq!(
        failure.map(projected_actual),
        expected.failure.as_ref().map(projected_expected)
    );
}

fn public_program(variant: &Variant, expected: &Observation) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", variant.source.to_owned()).unwrap(),
    ])
    .unwrap();
    assert!(
        modules
            .iter()
            .all(|module| module.syntax_diagnostics().is_empty())
    );
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let launch = Launch::unflagged(&checked);
    let requested = profile(variant.maximum);
    let args = vec!["argument".to_string(); usize::from(variant.arguments)];
    if variant.adapter != Adapter::Native {
        for tree in [false, true] {
            if tree && variant.adapter == Adapter::Tasks {
                continue;
            }
            for default in [false, true] {
                if default && variant.adapter != Adapter::DefaultProfile {
                    continue;
                }
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                let mut driver = ProductionDriver::new(args.clone(), 41, &mut stdout, &mut stderr);
                let outcome = match (tree, default) {
                    (true, false) => interp::run_main_with_profile(
                        &checked,
                        &units,
                        &launch,
                        &mut driver,
                        requested,
                    ),
                    (true, true) => {
                        interp::run_main_with_driver(&checked, &units, &launch, &mut driver)
                    }
                    (false, false) => wizc::vm::run_main_with_profile(
                        &checked,
                        &units,
                        &launch,
                        &mut driver,
                        requested,
                    ),
                    (false, true) => {
                        wizc::vm::run_main_with_driver(&checked, &units, &launch, &mut driver)
                    }
                };
                drop(driver);
                assert!(stderr.is_empty());
                assert!(outcome.configuration_error.is_none() && outcome.entry_error.is_none());
                compare(
                    expected,
                    std::str::from_utf8(&stdout).unwrap(),
                    Some(outcome.code),
                    outcome.failure_detail.as_ref(),
                );
            }
        }
    }
    #[cfg(not(target_family = "wasm"))]
    {
        let program = wizc::vm::compile(&checked, &units).expect("checked fixture");
        let native = wizc::native::NativeProgram::compile(&program).expect("native regions");
        let run = |driver: &mut dyn RuntimeDriver| {
            let result = {
                let mut machine = wizc::vm::Vm::new_native_with_profile(
                    &program, &checked, driver, &native, requested,
                )
                .expect("matching profile");
                machine.call_named_fn(checked.main_entry().unwrap().function)
            };
            driver.finish();
            if let Ok(value) = &result {
                assert!(matches!(value, interp::value::Value::Unit));
            }
            result
        };
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = ProductionDriver::new(args.clone(), 41, &mut stdout, &mut stderr);
        let result = run(&mut driver);
        drop(driver);
        assert!(stderr.is_empty());
        compare(
            expected,
            std::str::from_utf8(&stdout).unwrap(),
            None,
            result.as_ref().err().map(Box::as_ref),
        );
        let mut recorded = SimulationDriver::with_profile(41, requested);
        recorded.args.clone_from(&args);
        let result = run(&mut recorded);
        compare(
            expected,
            &recorded.stdout,
            None,
            result.as_ref().err().map(Box::as_ref),
        );
        assert!(recorded.stderr.is_empty());
        let recording = recorded.recording();
        let mut replay = SimulationDriver::replay(recording.clone());
        replay.args.clone_from(&args);
        let replayed = run(&mut replay);
        assert_eq!(replayed.as_ref().err(), result.as_ref().err());
        compare(
            expected,
            &replay.stdout,
            None,
            replayed.as_ref().err().map(Box::as_ref),
        );
        assert!(replay.stderr.is_empty());
        assert_eq!(replay.recording(), recording);
        assert_eq!(replay.divergence(), None);
    }
    if variant.adapter != Adapter::Native {
        let mut recorded = SimulationDriver::with_profile(41, requested);
        recorded.args.clone_from(&args);
        let outcome =
            wizc::vm::run_main_with_profile(&checked, &units, &launch, &mut recorded, requested);
        compare(
            expected,
            &recorded.stdout,
            Some(outcome.code),
            outcome.failure_detail.as_ref(),
        );
        assert!(recorded.stderr.is_empty());
        let recording = recorded.recording();
        let mut replay = SimulationDriver::replay(recording.clone());
        replay.args = args;
        let replayed =
            wizc::vm::run_main_with_profile(&checked, &units, &launch, &mut replay, requested);
        assert_eq!(replayed, outcome);
        assert_eq!(replay.recording(), recording);
        assert_eq!(replay.divergence(), None);
    }
}

fn public_repl(variant: &Variant, expected: &[Observation]) {
    let mut repl = wizc::repl::Repl::with_profile(profile(variant.maximum));
    let entries = include_str!("fixtures/embedded/templates/guest_depth_repl/session-01.wzi");
    let mut entries = entries.lines();
    assert!(matches!(
        repl.feed(entries.next().unwrap()).unwrap(),
        wizc::repl::Answer::Quiet
    ));
    let entries: Vec<_> = entries.collect();
    assert_eq!(entries.len(), expected.len());
    for (entry, expected) in entries.into_iter().zip(expected) {
        let text = match repl.feed(entry).unwrap() {
            wizc::repl::Answer::Quiet | wizc::repl::Answer::Panicked(_) => String::new(),
            wizc::repl::Answer::Printed(text) => text,
            wizc::repl::Answer::Rejected(error) => panic!("valid oracle REPL entry: {error}"),
        };
        compare(expected, &text, None, repl.last_failure());
    }
}

#[test]
fn fourteen_declared_controls_have_independent_ledger_expectations() {
    let cases = scenarios();
    assert_eq!(cases.iter().map(|case| case.id).collect::<Vec<_>>(), IDS);
    let expectations: Vec<_> = cases
        .iter()
        .map(|case| {
            case.variants
                .iter()
                .map(|variant| simulate(variant.maximum, &variant.events))
                .collect::<Vec<_>>()
        })
        .collect();
    for (case, expected) in cases.iter().zip(expectations) {
        for (variant, predicted) in case.variants.iter().zip(expected) {
            eprintln!("{} / {} / {:?}", case.id, variant.label, variant.adapter);
            match variant.adapter {
                Adapter::ModelOnly => assert_eq!(predicted.len(), 1),
                Adapter::Repl => {
                    assert_eq!(predicted.len(), 3);
                    public_repl(variant, &predicted);
                }
                _ => {
                    assert_eq!(predicted.len(), 1);
                    public_program(variant, &predicted[0]);
                }
            }
        }
    }
}

#[test]
fn early_delivery_retirement_changes_only_the_symbolic_helper_admission() {
    let cases = scenarios();
    let delivery = cases
        .iter()
        .find(|case| case.id == "native_handoff_and_summaries")
        .unwrap()
        .variants
        .iter()
        .find(|variant| variant.label == "retained-delivery")
        .unwrap();
    let baseline = simulate(delivery.maximum, &delivery.events);
    assert_eq!(baseline[0].stdout, "closed argument\nclosed result\n");
    let failure = baseline[0].failure.as_ref().unwrap();
    assert_eq!(failure.cause, Cause::Panic);
    assert_eq!(failure.suppressed.len(), 2);
    for failure in &failure.suppressed {
        assert!(
            matches!(&failure.cause, Cause::Depth {limit:2,attempted:3,callee,..} if callee=="helper")
        );
    }
    let mut changed = delivery.events.clone();
    let event = changed
        .iter_mut()
        .find(|event| matches!(event, Event::FailedDelivery { .. }))
        .unwrap();
    *event = Event::FailedDelivery {
        task: 0,
        retire_early: true,
    };
    let altered = simulate(delivery.maximum, &changed);
    assert_eq!(
        altered[0].stdout,
        "closed argument\nhelper\nclosed result\nhelper\n"
    );
    assert_eq!(
        altered[0].failure,
        Some(Failure {
            cause: Cause::Panic,
            suppressed: Vec::new()
        })
    );
    assert_ne!(baseline, altered);
}

#[test]
fn declared_maximum_is_an_abstract_ledger_bound() {
    let mut ledger = vec![Kind::Guest; 65_536];
    assert!(
        ledger
            .iter()
            .enumerate()
            .all(|(position, _)| position < 65_536)
    );
    ledger.extend([Kind::Cleanup, Kind::Synthetic]);
    let occupied = ledger.iter().filter(|&&kind| kind == Kind::Guest).count();
    assert_eq!(occupied, 65_536);
    assert_eq!(occupied as u64 + 1, 65_537);
    assert_eq!(ExecutionProfile::default(), profile(65_536));
    assert!(
        ExecutionOptions {
            max_call_depth: 65_537
        }
        .validate()
        .is_err()
    );
    assert!(
        ExecutionOptions {
            max_call_depth: u32::MAX
        }
        .validate()
        .is_err()
    );
    while ledger.pop().is_some() {}
    assert!(ledger.is_empty());
}
