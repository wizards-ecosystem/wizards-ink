use wizc::authority::Launch;
use wizc::execution::{ExecutionOptions, ExecutionProfile, FailureCause};
use wizc::interp::{self, RunOutcome};
use wizc::project::{self, ModuleData};
use wizc::runtime::{ScheduleStrategy, SimulationDriver};
use wizc::vm;

#[derive(PartialEq, Eq, Debug)]
struct Observed {
    stdout: String,
    stderr: String,
    outcome: RunOutcome,
}

enum TreeExpectation {
    Agrees,
    RefusesConcurrency,
}

fn modules(source: &str) -> Vec<ModuleData> {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    for module in &modules {
        assert!(module.syntax_diagnostics().is_empty());
    }
    modules
}

fn agree(
    source: &'static str,
    profile: ExecutionProfile,
    native_body: Option<&str>,
    tree: TreeExpectation,
) -> Observed {
    let native_body = native_body.map(str::to_owned);
    std::thread::spawn(move || {
        let modules = modules(source);
        let checked = project::check_modules(&modules, 0).unwrap();
        for table in checked.module_tables() {
            assert!(table.diagnostics.is_empty(), "{:?}", table.diagnostics);
        }
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let launch = Launch::unflagged(&checked);
        let driver = || {
            let mut driver = SimulationDriver::with_profile(interp::eval::TEST_SEED, profile);
            driver.strategy = ScheduleStrategy::Fifo;
            driver
        };
        let mut walked = driver();
        let outcome =
            interp::run_main_with_profile(&checked, &units, &launch, &mut walked, profile);
        let walked = Observed {
            stdout: walked.stdout,
            stderr: walked.stderr,
            outcome,
        };
        assert_eq!(walked.outcome.configuration_error, None);
        assert_eq!(walked.outcome.entry_error, None);
        let mut compiled = driver();
        let outcome = vm::run_main_with_profile(&checked, &units, &launch, &mut compiled, profile);
        let compiled = Observed {
            stdout: compiled.stdout,
            stderr: compiled.stderr,
            outcome,
        };
        assert_eq!(compiled.outcome.configuration_error, None);
        assert_eq!(compiled.outcome.entry_error, None);
        match tree {
            TreeExpectation::Agrees => assert_eq!(walked, compiled, "tree and VM observations"),
            TreeExpectation::RefusesConcurrency => {
                assert_eq!(walked.outcome.code, 1);
                assert!(walked.stdout.is_empty());
                assert!(walked.stderr.is_empty());
                let failure = walked.outcome.failure_detail.unwrap();
                assert_eq!(failure.cause, FailureCause::Panic);
                assert_eq!(failure.message, wizc::interp::VM_ONLY);
                assert_eq!(
                    &source[failure.span.start as usize..failure.span.end as usize],
                    "channel(0)"
                );
                assert!(failure.suppressed.is_empty());
            }
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let program = vm::compile(&checked, &units).unwrap();
            let native = wizc::native::NativeProgram::compile(&program).unwrap();
            if let Some(name) = &native_body {
                let body = program
                    .bodies()
                    .iter()
                    .position(|body| &body.name == name)
                    .map(|index| vm::code::BodyId(index as u32))
                    .expect("the callback exists");
                assert!(native.supports(body), "{name} has a native body");
            }
            let mut executed = driver();
            wizc::native::reset_transitions();
            let outcome = vm::run_main_on(
                &checked,
                &units,
                &launch,
                &mut executed,
                profile,
                Some(vm::NativeTier {
                    program: &program,
                    native: &native,
                }),
            );
            if native_body.is_some() {
                assert!(wizc::native::transitions().region_starts > 0);
            }
            assert_eq!(
                compiled,
                Observed {
                    stdout: executed.stdout,
                    stderr: executed.stderr,
                    outcome,
                },
                "VM and native-enabled observations"
            );
        }
        compiled
    })
    .join()
    .expect("the runtime does not panic the host")
}

fn succeeds(
    source: &'static str,
    native_body: Option<&str>,
    expected: &str,
    tree: TreeExpectation,
) {
    let observed = agree(source, ExecutionProfile::default(), native_body, tree);
    assert_eq!(observed.stdout, expected);
    assert!(observed.stderr.is_empty());
    assert_eq!(observed.outcome.code, 0);
    assert_eq!(observed.outcome.failure, None);
}

#[test]
fn any_visits_in_order_stops_at_the_first_match_and_preserves_snapshots() {
    succeeds(
        include_str!(
            "fixtures/embedded/programs/list_any/any_visits_in_order_stops_at_the_first_match_and_preserves_snapshots-01.wzi"
        ),
        Some("is_two"),
        "1: true [1]\n2: true [1, 2]\n3: true [1, 2, 3]\n4: false [1, 2, 3]\n\
         true [1, 2, 3, 9, 9] [1, 2, 3]\n",
        TreeExpectation::Agrees,
    );
}

#[test]
fn any_uses_the_existing_local_shadowing_rule() {
    succeeds(
        include_str!(
            "fixtures/embedded/programs/list_any/any_uses_the_existing_local_shadowing_rule-01.wzi"
        ),
        None,
        "false false\n",
        TreeExpectation::Agrees,
    );
}

#[test]
fn any_resumes_a_suspended_callback_without_visiting_after_a_match() {
    succeeds(
        include_str!(
            "fixtures/embedded/programs/list_any/any_resumes_a_suspended_callback_without_visiting_after_a_match-01.wzi"
        ),
        None,
        "1 after 7\n2 after 2\ntrue\n",
        TreeExpectation::RefusesConcurrency,
    );
}

#[test]
fn any_preserves_callback_panic_and_cancellation_cleanup() {
    for (source, expected, failure, tree) in [
        (
            include_str!(
                "fixtures/embedded/programs/list_any/any_preserves_callback_panic_and_cancellation_cleanup-01.wzi"
            ),
            "visited 1\nclosed predicate\nclosed caller\n",
            "panic: predicate failed",
            TreeExpectation::Agrees,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/list_any/any_preserves_callback_panic_and_cancellation_cleanup-02.wzi"
            ),
            "closed predicate\nclosed caller\n",
            "panic: sibling failed",
            TreeExpectation::RefusesConcurrency,
        ),
    ] {
        let observed = agree(source, ExecutionProfile::default(), None, tree);
        assert_eq!(observed.stdout, expected);
        assert!(observed.stderr.is_empty());
        assert_ne!(observed.outcome.code, 0);
        assert!(
            observed
                .outcome
                .failure
                .as_ref()
                .unwrap()
                .starts_with(failure)
        );
    }
}

#[test]
fn any_refused_callback_entry_closes_the_caller_owner() {
    let source = include_str!(
        "fixtures/embedded/programs/list_any/any_refused_callback_entry_closes_the_caller_owner-01.wzi"
    );
    succeeds(
        source,
        Some("holds"),
        "true\nclosed caller\n",
        TreeExpectation::Agrees,
    );
    let profile = ExecutionOptions { max_call_depth: 2 }.validate().unwrap();
    let observed = agree(source, profile, None, TreeExpectation::Agrees);
    assert_eq!(observed.stdout, "closed caller\n");
    assert!(observed.stderr.is_empty());
    let failure = observed.outcome.failure_detail.unwrap();
    let FailureCause::ResourceLimit(limit) = failure.cause else {
        panic!("expected a typed depth refusal, got {failure:?}");
    };
    assert_eq!((limit.limit, limit.attempted), (2, 3));
    assert_eq!(limit.callee.name, "holds");
}

#[test]
fn any_requires_copy_and_preserves_effects_even_for_an_empty_list() {
    for (source, expected) in [
        (
            include_str!(
                "fixtures/embedded/programs/list_any/any_requires_copy_and_preserves_effects_even_for_an_empty_list-01.wzi"
            ),
            "copyable-type-argument",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/list_any/any_requires_copy_and_preserves_effects_even_for_an_empty_list-02.wzi"
            ),
            "missing-effect",
        ),
    ] {
        let checked = project::check_modules(&modules(source), 0).unwrap();
        let codes: Vec<_> = checked.module_tables()[0]
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect();
        assert!(codes.contains(&expected), "{codes:?}");
    }
    let checked = project::check_modules(
        &modules(include_str!(
            "fixtures/embedded/programs/list_any/any_requires_copy_and_preserves_effects_even_for_an_empty_list-01.wzi"
        )),
        0,
    )
    .unwrap();
    let refusal = &checked.module_tables()[0].diagnostics[0];
    assert_eq!(
        refusal.fixits[0].message,
        "`any` comes with the language and takes only copyable values: consume the resources with a `for` loop, `pop` or `remove`"
    );
}
