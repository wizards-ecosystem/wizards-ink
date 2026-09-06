use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::vm;

const RECORDED_CALL_DEPTH: usize = 4_000;

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|module| module.unit()).collect()
}

fn both(depth: usize) -> ((String, String), (String, String)) {
    run_both(format!(
        include_str!(
            "fixtures/embedded/templates/treewalker_stack/named_and_closure_calls_reach_the_language_limit-01.wzi"
        ),
        depth = depth
    ))
}

fn non_tail(depth: usize) -> ((String, String), (String, String)) {
    run_both(format!(
        include_str!(
            "fixtures/embedded/templates/treewalker_stack/non_tail_calls_keep_explicit_continuations-01.wzi"
        ),
        depth = depth
    ))
}

fn run_both(source: String) -> ((String, String), (String, String)) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source).unwrap(),
    ])
    .unwrap();
    for module in &modules {
        let diagnostics = module.syntax_diagnostics();
        assert!(diagnostics.is_empty(), "{}: {diagnostics:?}", module.name);
    }
    let checked = project::check_modules(&modules, 0).unwrap();
    for (module, tables) in modules.iter().zip(checked.module_tables()) {
        assert!(
            tables.diagnostics.is_empty(),
            "{}: {:?}",
            module.name,
            tables.diagnostics
        );
    }
    let units = units(&modules);

    let profile = wizc::execution::ExecutionOptions {
        max_call_depth: RECORDED_CALL_DEPTH as u32,
    }
    .validate()
    .expect("the recorded workload has a supported profile");
    let launch = wizc::authority::Launch::unflagged(&checked);
    let execute = |native: bool| {
        let mut output = Vec::new();
        let mut stderr = Vec::new();
        let outcome = {
            let mut driver = wizc::runtime::ProductionDriver::new(
                vec!["main.wzi".to_string()],
                interp::eval::TEST_SEED,
                &mut output,
                &mut stderr,
            );
            if native {
                vm::run_main_with_profile(&checked, &units, &launch, &mut driver, profile)
            } else {
                interp::run_main_with_profile(&checked, &units, &launch, &mut driver, profile)
            }
        };
        assert!(stderr.is_empty());
        assert!(outcome.entry_error.is_none() && outcome.configuration_error.is_none());
        if let Some(failure) = &outcome.failure_detail {
            let wizc::execution::FailureCause::ResourceLimit(limit) = &failure.cause else {
                panic!("unexpected failure: {failure:?}");
            };
            assert_eq!((limit.limit, limit.attempted), (4_000, 4_001));
        }
        (
            String::from_utf8(output).expect("UTF-8 output"),
            outcome.failure.unwrap_or_default(),
        )
    };
    (execute(false), execute(true))
}

#[test]
fn guest_calls_use_the_language_stack_on_a_small_host_stack() {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let last_ok = (RECORDED_CALL_DEPTH - 2) / 2;
            let (walked, compiled) = both(last_ok);
            assert_eq!(walked, ("0\n".to_string(), String::new()));
            assert_eq!(walked, compiled);

            let (walked, compiled) = both(last_ok + 1);
            assert_eq!(walked, compiled, "the backend panic traces diverged");
            assert!(walked.0.is_empty(), "overflowing call printed: {walked:?}");
            assert!(
                walked.1.contains(
                    "resource limit reached: guest-call-depth (limit 4000, attempted 4001)"
                ),
                "wrong panic: {}",
                walked.1
            );
            assert!(walked.1.contains("in fn(..) at"), "{}", walked.1);
            assert!(walked.1.contains("in down at"), "{}", walked.1);
        })
        .expect("small-stack thread starts")
        .join()
        .expect("tree-walker stays on the 1 MiB host stack");
}

#[test]
fn calls_inside_expressions_keep_continuations_off_the_host_stack() {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let depth = RECORDED_CALL_DEPTH - 2;
            let (walked, compiled) = non_tail(depth);
            assert_eq!(walked, (format!("{depth}\n"), String::new()));
            assert_eq!(walked, compiled);
        })
        .expect("small-stack thread starts")
        .join()
        .expect("expression continuations stay off the 1 MiB host stack");
}
