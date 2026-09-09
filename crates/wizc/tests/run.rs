use std::path::Path;

use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::vm;

fn analyze(sources: &[(&str, &str)]) -> Vec<ModuleData> {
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
    modules.iter().map(|m| m.unit()).collect()
}

/// Checks and runs `fn main()`; returns (run result, captured stdout).
fn run_on_vm(sources: Vec<(String, String)>, args: Vec<String>) -> (Result<(), String>, String) {
    std::thread::spawn(move || {
        let refs: Vec<(&str, &str)> = sources
            .iter()
            .map(|(n, s)| (n.as_str(), s.as_str()))
            .collect();
        let modules = analyze(&refs);
        let checked = project::check_modules(&modules, 0).unwrap();
        let units = units(&modules);
        let mut out = Vec::new();
        let result = vm::run_main(
            &checked,
            &units,
            args,
            wizc::interp::eval::TEST_SEED,
            &mut out,
        );
        (result, String::from_utf8(out).expect("utf-8 output"))
    })
    .join()
    .expect("interpreter thread completes")
}

fn run_modules(sources: Vec<(String, String)>, args: Vec<String>) -> (Result<(), String>, String) {
    std::thread::spawn(move || {
        let refs: Vec<(&str, &str)> = sources
            .iter()
            .map(|(n, s)| (n.as_str(), s.as_str()))
            .collect();
        let modules = analyze(&refs);
        for m in &modules {
            let diags = m.syntax_diagnostics();
            assert!(diags.is_empty(), "{}: {:?}", m.name, diags);
        }
        let checked = project::check_modules(&modules, 0).unwrap();
        for (m, t) in modules.iter().zip(checked.module_tables()) {
            assert!(t.diagnostics.is_empty(), "{}: {:?}", m.name, t.diagnostics);
        }
        let units = units(&modules);
        let mut out = Vec::new();
        let result = interp::run_main(
            &checked,
            &units,
            args,
            wizc::interp::eval::TEST_SEED,
            &mut out,
        );
        (result, String::from_utf8(out).expect("utf-8 output"))
    })
    .join()
    .expect("interpreter thread completes")
}

fn run(source: &str) -> (Result<(), String>, String) {
    run_modules(
        vec![("main".to_string(), source.to_string())],
        vec!["main".to_string()],
    )
}

fn run_ok(source: &str) -> String {
    let (result, out) = run(source);
    if let Err(panic) = result {
        panic!("unexpected panic:\n{panic}\n--- output so far:\n{out}");
    }
    out
}

fn run_panics(source: &str) -> String {
    let (result, out) = run(source);
    match result {
        Err(panic) => panic,
        Ok(()) => panic!("expected a panic, got output:\n{out}"),
    }
}

// ---- the acceptance corpus ----

/// Every `.wzi` in one example directory, sorted.
fn corpus(version: &str) -> Vec<std::path::PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(version);
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .expect("corpus directory")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "wzi"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no examples in {}", dir.display());
    paths
}

/// Every example runs, and its output matches the recorded one byte for byte.
fn run_to_golden(version: &str, golden_subdir: &str) {
    let golden_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(golden_subdir);
    for path in corpus(version) {
        let stem = path.file_stem().unwrap().to_string_lossy().to_string();
        let source = std::fs::read_to_string(&path).expect("readable example");
        let golden_path = golden_dir.join(format!("{stem}.out"));
        let golden = std::fs::read_to_string(&golden_path)
            .unwrap_or_else(|_| panic!("missing golden file {}", golden_path.display()))
            .replace("\r\n", "\n");

        let sources = vec![(stem.clone(), source)];
        let args = vec![format!("{stem}.wzi")];
        let (result, out) = run_modules(sources.clone(), args.clone());
        // The tree-walker is v0.1's reference backend: where it says a program
        // needs the VM, the VM is what produces the golden.
        let (result, out) = match &result {
            Err(panic) if panic.contains(interp::VM_ONLY) => run_on_vm(sources, args),
            _ => (result, out),
        };
        if let Err(panic) = result {
            panic!("{stem} panicked:\n{panic}");
        }
        assert_eq!(out, golden, "{stem}: output diverged from golden file");
    }
}

#[test]
fn v01_examples_run_to_golden_output() {
    run_to_golden("v0.1", ".");
}

#[test]
fn v02_examples_run_to_golden_output() {
    run_to_golden("v0.2", "v0.2");
}

#[test]
fn v03_examples_run_to_golden_output() {
    run_to_golden("v0.3", "v0.3");
}

/// Every test block in a corpus passes; returns how many ran.
fn corpus_test_blocks(version: &str) -> usize {
    let mut total = 0;
    for path in corpus(version) {
        let stem = path.file_stem().unwrap().to_string_lossy().to_string();
        let source = std::fs::read_to_string(&path).expect("readable example");
        let outcome = std::thread::spawn(move || {
            let modules = analyze(&[(&stem, &source)]);
            let checked = project::check_modules(&modules, 0).unwrap();
            let units = units(&modules);
            let walked = interp::run_tests(&checked, &units, wizc::interp::eval::TEST_SEED, None)
                .expect("program is executable");
            let vm_only = |run: &interp::TestRun| {
                run.failure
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
                .filter(|t| t.failure.is_some())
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

// ---- semantics probes beyond the corpus ----

#[test]
fn value_semantics_are_deep() {
    let out = run_ok(include_str!(
        "fixtures/embedded/programs/run/value_semantics_are_deep-01.wzi"
    ));
    assert_eq!(out, "[99, 2]\n[1, 2]\n");
}

#[test]
fn inout_paths_reach_fields_indexes_and_slices() {
    let out = run_ok(include_str!(
        "fixtures/embedded/programs/run/inout_paths_reach_fields_indexes_and_slices-01.wzi"
    ));
    assert_eq!(out, "2 [1, 4, 4, 2, 5] 6\n");
}

#[test]
fn slice_reads_and_writes() {
    let out = run_ok(include_str!(
        "fixtures/embedded/programs/run/slice_reads_and_writes-01.wzi"
    ));
    assert_eq!(out, "[2, 3, 4] [9, 3, 4, 5]\nwiz\n");
}

#[test]
fn nonescaping_closures_share_mutations() {
    let out = run_ok(include_str!(
        "fixtures/embedded/programs/run/nonescaping_closures_share_mutations-01.wzi"
    ));
    assert_eq!(out, "[2, 4, 6] 6\n");
}

#[test]
fn escaping_closures_snapshot_captures() {
    let out = run_ok(include_str!(
        "fixtures/embedded/programs/run/escaping_closures_snapshot_captures-01.wzi"
    ));
    assert_eq!(out, "10\n");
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
        assert_eq!(run_ok(source), "1\n2\n");
        assert_eq!(
            run_on_vm(vec![("main".into(), source.into())], vec!["main".into()]),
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
        run(source),
        run_on_vm(vec![("main".into(), source.into())], vec!["main".into()]),
    ] {
        assert_eq!(output, "2\n");
        assert!(result.unwrap_err().contains("later argument failed"));
    }
}

#[test]
fn optional_chain_short_circuits_argument_evaluation() {
    let out = run_ok(include_str!(
        "fixtures/embedded/programs/run/optional_chain_short_circuits_argument_evaluation-01.wzi"
    ));
    assert_eq!(out, "true\n");
}

#[test]
fn tuple_assignment_swaps() {
    let out = run_ok(include_str!(
        "fixtures/embedded/programs/run/tuple_assignment_swaps-01.wzi"
    ));
    assert_eq!(out, "2 1\n");
}

#[test]
fn constants_evaluate_in_dependency_order() {
    let out = run_ok(include_str!(
        "fixtures/embedded/programs/run/constants_evaluate_in_dependency_order-01.wzi"
    ));
    assert_eq!(out, "42\n");
}

#[test]
fn generic_functions_run_type_erased() {
    let out = run_ok(include_str!(
        "fixtures/embedded/programs/run/generic_functions_run_type_erased-01.wzi"
    ));
    assert_eq!(out, "a 1\n");
}

#[test]
fn project_modules_run_qualified() {
    let geometry =
        include_str!("fixtures/embedded/programs/run/project_modules_run_qualified-01.wzi");
    let main = include_str!("fixtures/embedded/programs/run/project_modules_run_qualified-02.wzi");
    let (result, out) = run_modules(
        vec![
            ("main".to_string(), main.to_string()),
            ("geometry".to_string(), geometry.to_string()),
        ],
        vec!["main".to_string()],
    );
    result.expect("runs clean");
    assert_eq!(out, "5.0 0.0\n");
}

// ---- panics: traps are real and carry positions ----

#[test]
fn int_overflow_traps() {
    let panic = run_panics(include_str!(
        "fixtures/embedded/programs/run/int_overflow_traps-01.wzi"
    ));
    assert!(panic.contains("Int overflow"), "{panic}");
    assert!(panic.contains("main.wzi:3"), "{panic}");
}

#[test]
fn division_by_zero_traps() {
    let panic = run_panics(include_str!(
        "fixtures/embedded/programs/run/division_by_zero_traps-01.wzi"
    ));
    assert!(panic.contains("division by zero"), "{panic}");
}

#[test]
fn out_of_bounds_traps() {
    let panic = run_panics(include_str!(
        "fixtures/embedded/programs/run/out_of_bounds_traps-01.wzi"
    ));
    assert!(panic.contains("out of bounds"), "{panic}");
}

#[test]
fn unwrap_none_traps_with_stack() {
    let panic = run_panics(include_str!(
        "fixtures/embedded/programs/run/unwrap_none_traps_with_stack-01.wzi"
    ));
    assert!(panic.contains("unwrap on None"), "{panic}");
    assert!(panic.contains("in deep"), "{panic}");
    assert!(panic.contains("in mid"), "{panic}");
}

#[test]
fn assert_messages_interpolate() {
    let panic = run_panics(include_str!(
        "fixtures/embedded/programs/run/assert_messages_interpolate-01.wzi"
    ));
    assert!(panic.contains("got 90"), "{panic}");
}

#[test]
fn finite_float_arithmetic_and_numeric_order_are_consistent() {
    let out = run_ok(include_str!(
        "fixtures/embedded/programs/run/float_semantics_are_ieee-01.wzi"
    ));
    assert_eq!(out, "0.30000000000000004 true false\n");
}

#[test]
fn integer_division_truncates_toward_zero() {
    let out = run_ok(include_str!(
        "fixtures/embedded/programs/run/integer_division_truncates_toward_zero-01.wzi"
    ));
    assert_eq!(out, "-3 -1\n");
}

#[test]
fn map_iteration_is_insertion_ordered() {
    let out = run_ok(include_str!(
        "fixtures/embedded/programs/run/map_iteration_is_insertion_ordered-01.wzi"
    ));
    assert_eq!(out, "bca\n");
}

/// `inout` is call-by-value-result, and "result" means every way out.
///
/// [spec/05](../../../docs/spec/05-functions.md) now says so: the copy goes
/// back when the callee returns, whether that return carries an `Err`, comes
/// from an early `return`, or falls off the end. A write-back conditional on
/// how a function ended would make `inout` a reference in the easy case and
/// something else in the hard one.
#[test]
fn inout_writes_back_on_every_way_out() {
    let out = run_ok(include_str!(
        "fixtures/embedded/programs/run/inout_writes_back_on_every_way_out-01.wzi"
    ));
    assert_eq!(out, "1 Err(\"no\") 2 7 3\n");
}

/// What every format spec actually renders, on both backends.
///
/// [spec/08](../../../docs/spec/08-strings.md) gives the grammar and a table of
/// meanings; this is the table run rather than read. Negative hex is here
/// because it is the one the spec had to choose: sign-magnitude, since `Int` is
/// one 64-bit type and a two's-complement rendering states a width nobody wrote.
#[test]
fn every_format_spec_renders_what_the_table_says() {
    let out = run_ok(include_str!(
        "fixtures/embedded/programs/run/every_format_spec_renders_what_the_table_says-01.wzi"
    ));
    assert_eq!(
        out,
        "1,234,567|+1234567|01234567|12d687|12D687|100101101011010000111|+1,234,567|   1234567|  1234567  \n\
         -42|-0000042|-42|-ff|-11111111|0\n\
         3.14|3|    3.14|3.14    |  3.14  |+3.14|3.14159e0|314.2%|00003.14\n\
         hi   |   hi| hi  |hi|  true\n\
         1,234,567.5|1,234,567.50\n"
    );
}
