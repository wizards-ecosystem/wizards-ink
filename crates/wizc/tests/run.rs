use std::path::Path;

use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::vm;

fn analyzed(sources: &[(&str, &str)]) -> Vec<ModuleData> {
    project::with_prelude(
        sources
            .iter()
            .map(|(name, source)| {
                project::analyze_source(name, &format!("{name}.wzi"), source.to_string()).unwrap()
            })
            .collect(),
    )
    .unwrap()
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|module| module.unit()).collect()
}

/// The run result and captured stdout of `fn main()`.
fn vm_outcome(sources: Vec<(String, String)>, args: Vec<String>) -> (Result<(), String>, String) {
    std::thread::spawn(move || {
        let refs: Vec<(&str, &str)> = sources
            .iter()
            .map(|(name, source)| (name.as_str(), source.as_str()))
            .collect();
        let modules = analyzed(&refs);
        let checked = project::check_modules(&modules, 0).unwrap();
        let units = units(&modules);
        let mut output = Vec::new();
        let result = vm::run_main(
            &checked,
            &units,
            args,
            wizc::interp::eval::TEST_SEED,
            &mut output,
        );
        (result, String::from_utf8(output).expect("utf-8 output"))
    })
    .join()
    .expect("interpreter thread completes")
}

fn modules_outcome(
    sources: Vec<(String, String)>,
    args: Vec<String>,
) -> (Result<(), String>, String) {
    std::thread::spawn(move || {
        let refs: Vec<(&str, &str)> = sources
            .iter()
            .map(|(name, source)| (name.as_str(), source.as_str()))
            .collect();
        let modules = analyzed(&refs);
        for m in &modules {
            let diags = m.syntax_diagnostics();
            assert!(diags.is_empty(), "{}: {:?}", m.name, diags);
        }
        let checked = project::check_modules(&modules, 0).unwrap();
        for (m, t) in modules.iter().zip(checked.module_tables()) {
            assert!(t.diagnostics.is_empty(), "{}: {:?}", m.name, t.diagnostics);
        }
        let units = units(&modules);
        let mut output = Vec::new();
        let result = interp::run_main(
            &checked,
            &units,
            args,
            wizc::interp::eval::TEST_SEED,
            &mut output,
        );
        (result, String::from_utf8(output).expect("utf-8 output"))
    })
    .join()
    .expect("interpreter thread completes")
}

fn outcome(source: &str) -> (Result<(), String>, String) {
    modules_outcome(
        vec![("main".to_string(), source.to_string())],
        vec!["main".to_string()],
    )
}

fn ok_output(source: &str) -> String {
    let (result, output) = outcome(source);
    if let Err(panic) = result {
        panic!("unexpected panic:\n{panic}\n--- output so far:\n{output}");
    }
    output
}

fn panic_text(source: &str) -> String {
    let (result, output) = outcome(source);
    match result {
        Err(panic) => panic,
        Ok(()) => panic!("expected a panic, got output:\n{output}"),
    }
}

fn corpus(version: &str) -> Vec<std::path::PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(version);
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .expect("corpus directory")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "wzi"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no examples in {}", dir.display());
    paths
}

/// Examples that serve until stopped, so no golden output ends them; `crates/wzi/tests/cli.rs` and `host_net.rs` drive them.
const SERVICES: &[&str] = &["http_service"];

fn assert_matches_golden(version: &str, golden_subdir: &str) {
    let golden_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(golden_subdir);
    for path in corpus(version) {
        let stem = path.file_stem().unwrap().to_string_lossy().to_string();
        if SERVICES.contains(&stem.as_str()) {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("readable example");
        let golden_path = golden_dir.join(format!("{stem}.out"));
        let golden = std::fs::read_to_string(&golden_path)
            .unwrap_or_else(|_| panic!("missing golden file {}", golden_path.display()))
            .replace("\r\n", "\n");

        let sources = vec![(stem.clone(), source)];
        let args = vec![format!("{stem}.wzi")];
        let (result, output) = modules_outcome(sources.clone(), args.clone());
        // The tree walker is v0.1's reference backend: where it says a program needs the VM, the VM decides.
        let (result, output) = match &result {
            Err(panic) if panic.contains(interp::VM_ONLY) => vm_outcome(sources, args),
            _ => (result, output),
        };
        if let Err(panic) = result {
            panic!("{stem} panicked:\n{panic}");
        }
        assert_eq!(output, golden, "{stem}: output diverged from golden file");
    }
}

/// How many test blocks a corpus ran, every one of them passing.
fn corpus_test_blocks(version: &str) -> usize {
    let mut total = 0;
    for path in corpus(version) {
        let stem = path.file_stem().unwrap().to_string_lossy().to_string();
        let source = std::fs::read_to_string(&path).expect("readable example");
        let outcome = std::thread::spawn(move || {
            let modules = analyzed(&[(&stem, &source)]);
            let checked = project::check_modules(&modules, 0).unwrap();
            let units = units(&modules);
            let walked = interp::run_tests(&checked, &units, wizc::interp::eval::TEST_SEED, None)
                .expect("program is executable");
            let vm_only = |test_run: &interp::TestRun| {
                test_run
                    .failure
                    .as_deref()
                    .is_some_and(|report| report.contains(interp::VM_ONLY))
            };
            let outcome = if walked.tests.iter().any(vm_only) {
                vm::run_tests(&checked, &units, wizc::interp::eval::TEST_SEED, None)
                    .expect("program is executable")
            } else {
                walked
            };
            let failures: Vec<interp::TestRun> = outcome
                .tests
                .iter()
                .filter(|test| test.failure.is_some())
                .cloned()
                .collect();
            (outcome.passed(), failures)
        })
        .join()
        .expect("interpreter thread completes");
        assert!(outcome.1.is_empty(), "failed tests: {:?}", outcome.1);
        total += outcome.0;
    }
    total
}

#[test]
fn v01_examples_run_to_golden_output() {
    assert_matches_golden("v0.1", ".");
}

#[test]
fn v02_examples_run_to_golden_output() {
    assert_matches_golden("v0.2", "v0.2");
}

#[test]
fn v03_examples_run_to_golden_output() {
    assert_matches_golden("v0.3", "v0.3");
}

#[test]
fn v01_example_test_blocks_all_pass() {
    assert!(corpus_test_blocks("v0.1") >= 9);
}

#[test]
fn v02_example_test_blocks_all_pass() {
    assert!(corpus_test_blocks("v0.2") >= 3);
}

#[test]
fn v03_example_test_blocks_all_pass() {
    assert!(corpus_test_blocks("v0.3") >= 1);
}

#[test]
fn ordinary_arguments_snapshot_before_later_inout_and_callback_mutation() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/run/ordinary_arguments_snapshot_before_later_inout_and_callback_mutation-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/run/ordinary_arguments_snapshot_before_later_inout_and_callback_mutation-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/run/ordinary_arguments_snapshot_before_later_inout_and_callback_mutation-03.wzi"
        ),
    ] {
        assert_eq!(ok_output(source), "1\n2\n");
        assert_eq!(
            vm_outcome(vec![("main".into(), source.into())], vec!["main".into()]),
            (Ok(()), "1\n2\n".into()),
        );
    }
}

#[test]
fn later_argument_failure_keeps_evaluation_order_and_never_enters_the_callee() {
    let source = include_str!(
        "fixtures/embedded/programs/run/later_argument_failure_keeps_evaluation_order_and_never_enters_the_callee-01.wzi"
    );
    for (result, output) in [
        outcome(source),
        vm_outcome(vec![("main".into(), source.into())], vec!["main".into()]),
    ] {
        assert_eq!(output, "2\n");
        assert!(result.unwrap_err().contains("later argument failed"));
    }
}

#[test]
fn constants_evaluate_in_dependency_order() {
    let output = ok_output(include_str!(
        "fixtures/embedded/programs/run/constants_evaluate_in_dependency_order-01.wzi"
    ));
    assert_eq!(output, "42\n");
}

#[test]
fn generic_functions_run_type_erased() {
    let output = ok_output(include_str!(
        "fixtures/embedded/programs/run/generic_functions_run_type_erased-01.wzi"
    ));
    assert_eq!(output, "a 1\n");
}

#[test]
fn project_modules_run_qualified() {
    let geometry =
        include_str!("fixtures/embedded/programs/run/project_modules_run_qualified-01.wzi");
    let main = include_str!("fixtures/embedded/programs/run/project_modules_run_qualified-02.wzi");
    let (result, output) = modules_outcome(
        vec![
            ("main".to_string(), main.to_string()),
            ("geometry".to_string(), geometry.to_string()),
        ],
        vec!["main".to_string()],
    );
    result.expect("runs clean");
    assert_eq!(output, "5.0 0.0\n");
}

#[test]
fn an_int_overflow_traps_at_its_line() {
    let panic = panic_text(include_str!(
        "fixtures/embedded/programs/run/an_int_overflow_traps_at_its_line-01.wzi"
    ));
    assert!(panic.contains("Int overflow"), "{panic}");
    assert!(panic.contains("main.wzi:3"), "{panic}");
}

#[test]
fn a_panic_location_counts_every_line_terminator() {
    let source = include_str!(
        "fixtures/embedded/programs/run/a_panic_location_counts_every_line_terminator-01.wzi"
    );
    for terminator in ["\n", "\r\n", "\r"] {
        let panic = panic_text(&source.replace('\n', terminator));
        assert!(panic.contains("main.wzi:2:5"), "{terminator:?}: {panic}");
    }
}

#[test]
fn a_panic_column_counts_characters_as_diagnostics_do() {
    let panic = panic_text(include_str!(
        "fixtures/embedded/programs/run/a_panic_column_counts_characters_as_diagnostics_do-01.wzi"
    ));
    assert!(panic.contains("main.wzi:2:18"), "{panic}");
}

#[test]
fn division_by_zero_traps() {
    let panic = panic_text(include_str!(
        "fixtures/embedded/programs/run/division_by_zero_traps-01.wzi"
    ));
    assert!(panic.contains("division by zero"), "{panic}");
}

#[test]
fn out_of_bounds_traps() {
    let panic = panic_text(include_str!(
        "fixtures/embedded/programs/run/out_of_bounds_traps-01.wzi"
    ));
    assert!(panic.contains("out of bounds"), "{panic}");
}

#[test]
fn unwrap_none_traps_with_stack() {
    let panic = panic_text(include_str!(
        "fixtures/embedded/programs/run/unwrap_none_traps_with_stack-01.wzi"
    ));
    assert!(panic.contains("unwrap on None"), "{panic}");
    assert!(panic.contains("in deep"), "{panic}");
    assert!(panic.contains("in mid"), "{panic}");
}

#[test]
fn an_assert_message_interpolates_its_values() {
    let panic = panic_text(include_str!(
        "fixtures/embedded/programs/run/an_assert_message_interpolates_its_values-01.wzi"
    ));
    assert!(panic.contains("got 90"), "{panic}");
}

#[test]
fn finite_float_arithmetic_and_numeric_order_are_consistent() {
    let output = ok_output(include_str!(
        "fixtures/embedded/programs/run/finite_float_arithmetic_and_numeric_order_are_consistent-01.wzi"
    ));
    assert_eq!(output, "0.30000000000000004 true false\n");
}

#[test]
fn integer_division_truncates_toward_zero() {
    let output = ok_output(include_str!(
        "fixtures/embedded/programs/run/integer_division_truncates_toward_zero-01.wzi"
    ));
    assert_eq!(output, "-3 -1\n");
}

#[test]
fn map_iteration_is_insertion_ordered() {
    let output = ok_output(include_str!(
        "fixtures/embedded/programs/run/map_iteration_is_insertion_ordered-01.wzi"
    ));
    assert_eq!(output, "bca\n");
}

/// [spec/05](../../../docs/spec/05-functions.md): the copy goes back however the callee returned.
#[test]
fn inout_writes_back_on_every_way_out() {
    let output = ok_output(include_str!(
        "fixtures/embedded/programs/run/inout_writes_back_on_every_way_out-01.wzi"
    ));
    assert_eq!(output, "1 Err(\"no\") 2 7 3\n");
}

/// [spec/08](../../../docs/spec/08-strings.md): negative hex is sign-magnitude, as `Int` states no width.
#[test]
fn every_format_spec_renders_what_the_table_says() {
    let output = ok_output(include_str!(
        "fixtures/embedded/programs/run/every_format_spec_renders_what_the_table_says-01.wzi"
    ));
    assert_eq!(
        output,
        "1,234,567|+1234567|01234567|12d687|12D687|100101101011010000111|+1,234,567|   1234567|  1234567  \n\
         -42|-0000042|-42|-ff|-11111111|0\n\
         3.14|3|    3.14|3.14    |  3.14  |+3.14|3.14159e0|314.2%|00003.14\n\
         hi   |   hi| hi  |hi|  true\n\
         1,234,567.5|1,234,567.50\n"
    );
}

#[test]
fn interpolation_holes_hold_whole_expressions_and_nested_strings() {
    let output = ok_output(include_str!(
        "fixtures/embedded/programs/resilience/interpolation_holes_hold_whole_expressions_and_nested_strings-01.wzi"
    ));
    assert_eq!(
        output,
        "wizzy {literal} nested wizzy 3\nmulti wizzy\nyes\n\n"
    );
}
