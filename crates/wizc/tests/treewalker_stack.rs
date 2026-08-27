use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::vm;

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules
        .iter()
        .map(|module| ModuleUnit {
            name: module.name.clone(),
            path: module.path.clone(),
            source: &module.source,
            ast: &module.lowered.module,
        })
        .collect()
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
    let modules = project::with_prelude(vec![project::analyze_source("main", "main.wzi", source)]);
    for module in &modules {
        let diagnostics = module.syntax_diagnostics();
        assert!(diagnostics.is_empty(), "{}: {diagnostics:?}", module.name);
    }
    let checked = project::check_modules(&modules, 0);
    for (module, tables) in modules.iter().zip(&checked.module_tables) {
        assert!(
            tables.diagnostics.is_empty(),
            "{}: {:?}",
            module.name,
            tables.diagnostics
        );
    }
    let units = units(&modules);

    let mut walked = Vec::new();
    let walked_panic = interp::run_main(
        &checked,
        &units,
        vec!["main.wzi".to_string()],
        interp::eval::TEST_SEED,
        &mut walked,
    )
    .err()
    .unwrap_or_default();

    let mut compiled = Vec::new();
    let compiled_panic = vm::run_main(
        &checked,
        &units,
        vec!["main.wzi".to_string()],
        interp::eval::TEST_SEED,
        &mut compiled,
    )
    .err()
    .unwrap_or_default();

    (
        (
            String::from_utf8(walked).expect("tree-walker output is UTF-8"),
            walked_panic,
        ),
        (
            String::from_utf8(compiled).expect("VM output is UTF-8"),
            compiled_panic,
        ),
    )
}

#[test]
fn guest_calls_use_the_language_stack_on_a_small_host_stack() {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let last_ok = (interp::eval::MAX_CALL_DEPTH - 2) / 2;
            let (walked, compiled) = both(last_ok);
            assert_eq!(walked, ("0\n".to_string(), String::new()));
            assert_eq!(walked, compiled);

            let (walked, compiled) = both(last_ok + 1);
            assert_eq!(walked, compiled, "the backend panic traces diverged");
            assert!(walked.0.is_empty(), "overflowing call printed: {walked:?}");
            assert!(
                walked.1.contains("call depth limit reached"),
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
            let depth = interp::eval::MAX_CALL_DEPTH - 2;
            let (walked, compiled) = non_tail(depth);
            assert_eq!(walked, (format!("{depth}\n"), String::new()));
            assert_eq!(walked, compiled);
        })
        .expect("small-stack thread starts")
        .join()
        .expect("expression continuations stay off the 1 MiB host stack");
}
