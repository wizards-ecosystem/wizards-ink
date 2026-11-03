//! The differential gate: every program produces byte-identical output on the bytecode VM and the tree walker,
//! including the text of a panic and the frames of its stack trace.

use std::path::{Path, PathBuf};

use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::vm;

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|module| module.unit()).collect()
}

fn modules(source: String) -> Vec<ModuleData> {
    project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source).unwrap(),
    ])
    .unwrap()
}

fn main_module(source: &str) -> Vec<(String, String)> {
    vec![("main".to_string(), source.to_string())]
}

/// The (output, panic) pairs of one program on both backends.
fn both(sources: Vec<(String, String)>, args: Vec<String>) -> ((String, String), (String, String)) {
    outcomes(sources, args, true)
}

/// The VM alone, for a property only the VM has.
fn only_vm(sources: Vec<(String, String)>, args: Vec<String>) -> (String, String) {
    outcomes(sources, args, false).1
}

fn outcomes(
    sources: Vec<(String, String)>,
    args: Vec<String>,
    walk: bool,
) -> ((String, String), (String, String)) {
    outcomes_with_profile(sources, args, walk, None)
}

fn outcomes_with_profile(
    sources: Vec<(String, String)>,
    args: Vec<String>,
    walk: bool,
    profile: Option<wizc::execution::ExecutionProfile>,
) -> ((String, String), (String, String)) {
    std::thread::spawn(move || {
        let modules: Vec<ModuleData> = sources
            .iter()
            .map(|(name, source)| {
                project::analyze_source(name, &format!("{name}.wzi"), source.clone()).unwrap()
            })
            .collect();
        let modules = project::with_prelude(modules).unwrap();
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

        let execute = |use_vm: bool, output: &mut Vec<u8>| {
            let Some(profile) = profile else {
                return if use_vm {
                    vm::run_main(
                        &checked,
                        &units,
                        args.clone(),
                        interp::eval::TEST_SEED,
                        output,
                    )
                } else {
                    interp::run_main(
                        &checked,
                        &units,
                        args.clone(),
                        interp::eval::TEST_SEED,
                        output,
                    )
                }
                .err()
                .unwrap_or_default();
            };
            let mut stderr = Vec::new();
            let launch = wizc::authority::Launch::unflagged(&checked);
            let outcome = {
                let mut driver = wizc::runtime::ProductionDriver::new(
                    args.clone(),
                    interp::eval::TEST_SEED,
                    output,
                    &mut stderr,
                );
                if use_vm {
                    vm::run_main_with_profile(&checked, &units, &launch, &mut driver, profile)
                } else {
                    interp::run_main_with_profile(&checked, &units, &launch, &mut driver, profile)
                }
            };
            assert!(stderr.is_empty());
            assert!(outcome.entry_error.is_none() && outcome.configuration_error.is_none());
            let failure = outcome
                .failure_detail
                .expect("the recorded depth case refuses a call");
            let wizc::execution::FailureCause::ResourceLimit(limit) = failure.cause else {
                panic!("unexpected failure: {failure:?}");
            };
            assert_eq!((limit.limit, limit.attempted), (4_000, 4_001));
            outcome.failure.expect("rendered resource limit")
        };
        let mut walked = Vec::new();
        let walk_panic = if walk {
            execute(false, &mut walked)
        } else {
            String::new()
        };
        let mut compiled = Vec::new();
        let vm_panic = execute(true, &mut compiled);

        (
            (String::from_utf8(walked).expect("utf-8"), walk_panic),
            (String::from_utf8(compiled).expect("utf-8"), vm_panic),
        )
    })
    .join()
    .expect("no overflow")
}

fn recorded_depth_profile() -> wizc::execution::ExecutionProfile {
    wizc::execution::ExecutionOptions {
        max_call_depth: 4_000,
    }
    .validate()
    .expect("the original regression budget is supported")
}

fn vm_output(label: &str, source: &str) -> String {
    let compiled = only_vm(main_module(source), vec!["main".to_string()]);
    assert!(compiled.1.is_empty(), "{label} panicked:\n{}", compiled.1);
    compiled.0
}

fn agree(label: &str, source: &str) -> String {
    let (walked, compiled) = both(main_module(source), vec!["main".to_string()]);
    assert_eq!(
        walked.0, compiled.0,
        "{label}: output diverged\n--- tree-walker\n{}\n--- vm\n{}",
        walked.0, compiled.0
    );
    assert_eq!(
        walked.1, compiled.1,
        "{label}: panic diverged\n--- tree-walker\n{}\n--- vm\n{}",
        walked.1, compiled.1
    );
    walked.0
}

fn agree_ok(label: &str, source: &str) -> String {
    let (walked, compiled) = both(main_module(source), vec!["main".to_string()]);
    assert_eq!(walked, compiled, "{label}: backends diverged");
    assert!(
        walked.1.is_empty(),
        "{label} panicked:
{}",
        walked.1
    );
    walked.0
}

#[cfg(not(target_family = "wasm"))]
fn native_run(source: &str, native_body: &str, complete: bool) -> (String, String) {
    native_run_mode(source, native_body, complete, false).0
}

#[cfg(not(target_family = "wasm"))]
fn native_run_counted(
    source: &str,
    native_body: &str,
    complete: bool,
) -> ((String, String), wizc::memory::RuntimeCounters) {
    native_run_mode(source, native_body, complete, true)
}

#[cfg(not(target_family = "wasm"))]
fn native_run_mode(
    source: &str,
    native_body: &str,
    complete: bool,
    count_memory: bool,
) -> ((String, String), wizc::memory::RuntimeCounters) {
    let modules = modules(source.to_string());
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|tables| tables.diagnostics.is_empty()),
        "native fixture must check"
    );
    let units = units(&modules);
    let program = vm::compile(&checked, &units).expect("program is executable");
    let body = program
        .bodies()
        .iter()
        .position(|body| body.name == native_body)
        .map(|index| vm::code::BodyId(index as u32))
        .expect("named native fixture body");
    let native = wizc::native::NativeProgram::compile(&program).expect("compile native program");
    let body_info = program.body(body);
    if complete {
        assert!(
            native.supports(body),
            "{native_body} must lower completely: {:?}\nscalar types: {:?}",
            body_info.code,
            body_info.scalar_types
        );
    } else {
        assert!(
            body_info
                .code
                .iter()
                .enumerate()
                .any(|(pc, _)| native.supports_region(body, pc)),
            "{native_body} must contain a native region"
        );
        assert!(
            !native.supports(body),
            "the region fixture must exercise VM exits"
        );
    }

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = wizc::runtime::ProductionDriver::new(
        Vec::new(),
        wizc::interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    if count_memory {
        wizc::memory::reset_runtime_counters();
    }
    let main = checked.main_fn().expect("fixture main");
    let panic = {
        let mut machine = vm::Vm::new_native(&program, &checked, &mut driver, &native)
            .expect("native program matches its bytecode");
        machine
            .call_named_fn(main)
            .err()
            .map(|panic| interp::render_panic(&panic, &units))
            .unwrap_or_default()
    };
    let counters = if count_memory {
        wizc::memory::runtime_counters()
    } else {
        wizc::memory::RuntimeCounters::default()
    };
    if count_memory {
        wizc::memory::stop_runtime_counters();
    }
    drop(driver);
    ((String::from_utf8(stdout).expect("utf-8"), panic), counters)
}

#[cfg(not(target_family = "wasm"))]
fn vm_run_counted(source: &str) -> ((String, String), wizc::memory::RuntimeCounters) {
    let source = source.to_string();
    std::thread::spawn(move || {
        let modules = modules(source);
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            checked
                .module_tables()
                .iter()
                .all(|tables| tables.diagnostics.is_empty()),
            "counter fixture must check"
        );
        let units = units(&modules);
        let program = vm::compile(&checked, &units).expect("program is executable");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = wizc::runtime::ProductionDriver::new(
            Vec::new(),
            wizc::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        wizc::memory::reset_runtime_counters();
        let main = checked.main_fn().expect("fixture main");
        let panic = {
            let mut machine =
                vm::Vm::new(&program, &checked, &mut driver).expect("program matches its check");
            machine
                .call_named_fn(main)
                .err()
                .map(|panic| interp::render_panic(&panic, &units))
                .unwrap_or_default()
        };
        let counters = wizc::memory::runtime_counters();
        wizc::memory::stop_runtime_counters();
        drop(driver);
        ((String::from_utf8(stdout).expect("utf-8"), panic), counters)
    })
    .join()
    .expect("no overflow")
}

#[cfg(not(target_family = "wasm"))]
fn native_call(source: &str, native_body: &str) -> (String, String) {
    native_run(source, native_body, true)
}

#[cfg(not(target_family = "wasm"))]
fn native_regions(source: &str, native_body: &str) -> (String, String) {
    native_run(source, native_body, false)
}

fn corpus(version: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(version);
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("corpus directory")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "wzi"))
        .collect();
    paths.sort();
    paths
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_scalar_calls_agree_with_the_vm() {
    let source =
        include_str!("fixtures/embedded/programs/vm/native_scalar_calls_agree_with_the_vm-01.wzi");
    assert_eq!(
        native_call(source, "add"),
        only_vm(main_module(source), Vec::new(),)
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_scalar_regions_cross_generic_vm_boundaries() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_scalar_regions_cross_generic_vm_boundaries-01.wzi"
    );
    let native = native_run_counted(source, "main", false);
    let vm = vm_run_counted(source);
    assert_eq!(native.0, vm.0);
    assert_eq!(native.1, vm.1);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_checked_primitives_cross_generic_boundaries() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_checked_primitives_cross_generic_boundaries-01.wzi"
    );
    let native = native_run_counted(source, "probe", false);
    let vm = vm_run_counted(source);
    assert_eq!(native.0, vm.0);
    assert_eq!(native.1, vm.1);
    assert_eq!(
        native.0,
        (
            concat!(
                "None None None\n",
                "None None None Some(0)\n",
                "None None Some(-9223372036854775808) None\n",
                "Some(2) None\n",
                "Some(1.75) Some(0.75) Some(-6.0)\n",
                "Some(-3.5) Some(-1.0) None\n",
                "None None\n",
                "Some(3.0) None\n",
                "Some(2) Some(-2) None\n",
                "6 -1\n",
                "4.0 -1.0\n",
            )
            .to_string(),
            String::new(),
        )
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_character_options_materialize_across_generic_boundaries() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_character_options_materialize_across_generic_boundaries-01.wzi"
    );
    let native = native_run_counted(source, "materialize_character", false);
    let vm = vm_run_counted(source);
    assert_eq!(native.0, vm.0);
    assert_eq!(native.1, vm.1);
    assert_eq!(
        native.0,
        (
            concat!(
                "66 234 30029\n",
                "Some(\"A\") Some(\"é\") Some(\"界\")\n",
                "None None None\n",
            )
            .to_string(),
            String::new(),
        )
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_code_point_panics_cross_a_generic_boundary() {
    for (source, found) in [
        (
            include_str!(
                "fixtures/embedded/programs/vm/native_code_point_panics_cross_a_generic_boundary-01.wzi"
            ),
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/vm/native_code_point_panics_cross_a_generic_boundary-02.wzi"
            ),
            0,
        ),
    ] {
        let native = native_run_counted(source, "code_after_boundary", false);
        let vm = vm_run_counted(source);
        assert_eq!(native.0, vm.0);
        assert_eq!(native.1, vm.1);
        assert!(
            native.0.1.starts_with(&format!(
                "panic: code_point expects one character, found {found}"
            )),
            "{:?}",
            native.0
        );
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_returns_publish_inout_writebacks() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_returns_publish_inout_writebacks-01.wzi"
    );
    let native = native_call(source, "bump");
    let vm = only_vm(main_module(source), Vec::new());
    assert_eq!(native, vm);
    assert_eq!(native.0, "0\n");
    assert!(native.1.starts_with("panic: division by zero\n"));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_taken_places_keep_their_writeback_roots() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_taken_places_keep_their_writeback_roots-01.wzi"
    );
    let native = native_call(source, "twice");
    let vm = only_vm(main_module(source), Vec::new());
    assert_eq!(native, vm);
    assert_eq!(native, ("3\n".to_string(), String::new()));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_nested_enum_matches_preserve_scalar_payloads() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_nested_enum_matches_preserve_scalar_payloads-01.wzi"
    );
    assert_eq!(
        native_call(source, "twice"),
        only_vm(main_module(source), Vec::new())
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_enum_match_results_reach_typed_builtins() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_enum_match_results_reach_typed_builtins-01.wzi"
    );
    let native = native_call(source, "twice");
    let vm = only_vm(main_module(source), Vec::new());
    assert_eq!(native, vm);
    assert_eq!(native, ("100\n".to_string(), String::new()));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_mutating_iteration_stays_on_the_hot_tier() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_mutating_iteration_stays_on_the_hot_tier-01.wzi"
    );
    let modules = modules(source.to_string());
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|tables| tables.diagnostics.is_empty())
    );
    let units = units(&modules);
    let program = vm::compile(&checked, &units).expect("program is executable");
    let main = program
        .bodies()
        .iter()
        .position(|body| body.name == "main")
        .map(|index| vm::code::BodyId(index as u32))
        .expect("main body");
    let native = wizc::native::NativeProgram::compile(&program).expect("native program");
    assert_eq!(native.require_native_hot_paths(&program, main), Ok(()));
    assert_eq!(
        native_regions(source, "main"),
        only_vm(main_module(source), Vec::new())
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_regions_construct_and_consume_scalar_structs() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_regions_construct_and_consume_scalar_structs-01.wzi"
    );
    let native = native_run_counted(source, "main", false);
    let vm = vm_run_counted(source);
    assert_eq!(native.0, vm.0);
    assert_eq!(native.1, vm.1);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_tree_fallback_preserves_nested_unsupported_fields() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_tree_fallback_preserves_nested_unsupported_fields-01.wzi"
    );
    let native = native_run_counted(source, "build", false);
    let vm = vm_run_counted(source);
    assert_eq!(native.0, vm.0);
    assert_eq!(native.1, vm.1);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_regions_build_unary_aggregate_chains_with_exact_counters() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_regions_build_unary_aggregate_chains_with_exact_counters-01.wzi"
    );
    let native = native_run_counted(source, "build", false);
    let vm = vm_run_counted(source);
    assert_eq!(native.0, vm.0);
    assert_eq!(native.1, vm.1);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_recursive_aggregate_calls_match_vm_and_counters() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_recursive_aggregate_calls_match_vm_and_counters-01.wzi"
    );
    let native = native_run_counted(source, "build", false);
    let vm = vm_run_counted(source);
    assert_eq!(native.0, vm.0);
    assert_eq!(native.1, vm.1);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_direct_tree_calls_guard_vm_imported_aggregates() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_direct_tree_calls_guard_vm_imported_aggregates-01.wzi"
    );
    assert_eq!(
        native_regions(source, "main"),
        only_vm(main_module(source), Vec::new())
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_direct_helper_fallback_preserves_scheduler_fuel() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_direct_helper_fallback_preserves_scheduler_fuel-01.wzi"
    );
    assert_eq!(
        native_regions(source, "worker"),
        only_vm(main_module(source), Vec::new())
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_tree_arenas_are_isolated_and_reused_across_vms() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_recursive_aggregate_calls_match_vm_and_counters-01.wzi"
    );
    let modules = modules(source.to_string());
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|tables| tables.diagnostics.is_empty())
    );
    let units = units(&modules);
    let program = vm::compile(&checked, &units).expect("program is executable");
    let native = wizc::native::NativeProgram::compile(&program).expect("native program");
    let main = checked.main_fn().expect("fixture main");

    let mut first_stdout = Vec::new();
    let mut first_stderr = Vec::new();
    let mut second_stdout = Vec::new();
    let mut second_stderr = Vec::new();
    {
        let mut first_driver = wizc::runtime::ProductionDriver::new(
            Vec::new(),
            wizc::interp::eval::TEST_SEED,
            &mut first_stdout,
            &mut first_stderr,
        );
        let mut second_driver = wizc::runtime::ProductionDriver::new(
            Vec::new(),
            wizc::interp::eval::TEST_SEED,
            &mut second_stdout,
            &mut second_stderr,
        );
        let mut first = vm::Vm::new_native(&program, &checked, &mut first_driver, &native)
            .expect("first native VM");
        let mut second = vm::Vm::new_native(&program, &checked, &mut second_driver, &native)
            .expect("second native VM");
        assert!(first.call_named_fn(main).is_ok());
        assert!(second.call_named_fn(main).is_ok());
    }
    assert_eq!(first_stdout, second_stdout);
    assert!(first_stderr.is_empty());
    assert!(second_stderr.is_empty());

    let mut reused_stdout = Vec::new();
    let mut reused_stderr = Vec::new();
    {
        let mut driver = wizc::runtime::ProductionDriver::new(
            Vec::new(),
            wizc::interp::eval::TEST_SEED,
            &mut reused_stdout,
            &mut reused_stderr,
        );
        let mut machine =
            vm::Vm::new_native(&program, &checked, &mut driver, &native).expect("reused native VM");
        assert!(machine.call_named_fn(main).is_ok());
    }
    assert_eq!(reused_stdout, first_stdout);
    assert!(reused_stderr.is_empty());
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_wrapper_projection_uses_pointwise_scalar_proof() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_wrapper_projection_uses_pointwise_scalar_proof-01.wzi"
    );
    let native = native_run_counted(source, "build", false);
    let vm = vm_run_counted(source);
    assert_eq!(native.0, vm.0);
    assert_eq!(native.1, vm.1);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_recursive_calls_preserve_scheduler_turns() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_recursive_calls_preserve_scheduler_turns-01.wzi"
    );
    assert_eq!(
        native_call(source, "fib"),
        only_vm(main_module(source), Vec::new())
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_recursive_calls_continue_through_heap_frames() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_recursive_calls_continue_through_heap_frames-01.wzi"
    );
    assert_eq!(
        native_call(source, "descend"),
        only_vm(main_module(source), Vec::new())
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_regions_mutate_unique_integer_lists_with_exact_counters() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_regions_mutate_unique_integer_lists_with_exact_counters-01.wzi"
    );
    let native = native_run_counted(source, "main", false);
    let vm = vm_run_counted(source);
    assert_eq!(native.0, vm.0);
    assert_eq!(native.1, vm.1);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_loop_carried_indexes_keep_runtime_bounds() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_loop_carried_indexes_keep_runtime_bounds-01.wzi"
    );
    let native = native_regions(source, "main");
    let vm = only_vm(main_module(source), Vec::new());
    assert_eq!(native, vm);
    assert!(native.0.is_empty());
    assert!(native.1.contains("index 1 is out of bounds (length 1)"));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_regions_mutate_integer_maps_with_exact_counters() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_regions_mutate_integer_maps_with_exact_counters-01.wzi"
    );
    let native = native_run_counted(source, "main", false);
    let vm = vm_run_counted(source);
    assert_eq!(native.0, vm.0);
    assert_eq!(native.1, vm.1);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_int_map_indexes_survive_non_monotonic_keys() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_int_map_indexes_survive_non_monotonic_keys-01.wzi"
    );
    let native = native_run_counted(source, "main", false);
    let vm = vm_run_counted(source);
    assert_eq!(vm.0.0, "17\n");
    assert_eq!(native.0, vm.0);
    assert_eq!(native.1, vm.1);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_scalar_tasks_preserve_scheduler_and_memory_counters() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_scalar_tasks_preserve_scheduler_and_memory_counters-01.wzi"
    );
    let native = native_run_counted(source, "main", false);
    let vm = vm_run_counted(source);
    assert_eq!(native.0, vm.0);
    assert_eq!(native.1, vm.1);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_object_copies_preserve_shared_list_cow_across_vm_exits() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_object_copies_preserve_shared_list_cow_across_vm_exits-01.wzi"
    );
    let native = native_run_counted(source, "main", false);
    let vm = vm_run_counted(source);
    assert_eq!(native.0, vm.0);
    assert_eq!(native.1, vm.1);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_region_traps_keep_the_vm_site_and_stack() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_region_traps_keep_the_vm_site_and_stack-01.wzi"
    );
    assert_eq!(
        native_regions(source, "main"),
        only_vm(main_module(source), Vec::new())
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_region_traps_close_vm_owned_resources() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_region_traps_close_vm_owned_resources-01.wzi"
    );
    let native = native_regions(source, "crash");
    let vm = only_vm(main_module(source), Vec::new());
    assert_eq!(native, vm);
    assert_eq!(native.0, "closed 7\n");
    assert!(native.1.starts_with("panic: division by zero\n"));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_regions_preserve_scheduler_turns_across_vm_exits() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_regions_preserve_scheduler_turns_across_vm_exits-01.wzi"
    );
    assert_eq!(
        native_regions(source, "spin"),
        only_vm(main_module(source), Vec::new())
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_float_calls_agree_with_the_vm() {
    let source =
        include_str!("fixtures/embedded/programs/vm/native_float_calls_agree_with_the_vm-01.wzi");
    assert_eq!(
        native_call(source, "half"),
        only_vm(main_module(source), Vec::new(),)
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_scalar_traps_keep_the_vm_site_and_stack() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_scalar_traps_keep_the_vm_site_and_stack-01.wzi"
    );
    assert_eq!(
        native_call(source, "overflow"),
        only_vm(main_module(source), Vec::new(),)
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_integer_edges_agree_with_the_vm() {
    enum Expected {
        Value(&'static str),
        Panic(&'static str),
    }

    let cases = [
        (
            "addition overflow",
            "a: Int, b: Int",
            "a + b",
            "9223372036854775807, 1",
            Expected::Panic("Int overflow in `+`"),
        ),
        (
            "subtraction overflow",
            "a: Int, b: Int",
            "a - b",
            "-9223372036854775808, 1",
            Expected::Panic("Int overflow in `-`"),
        ),
        (
            "multiplication overflow",
            "a: Int, b: Int",
            "a * b",
            "-9223372036854775808, -1",
            Expected::Panic("Int overflow in `*`"),
        ),
        (
            "division overflow",
            "a: Int, b: Int",
            "a / b",
            "-9223372036854775808, -1",
            Expected::Panic("Int overflow in `/`"),
        ),
        (
            "division by zero",
            "a: Int, b: Int",
            "a / b",
            "1, 0",
            Expected::Panic("division by zero"),
        ),
        (
            "remainder by zero",
            "a: Int, b: Int",
            "a % b",
            "1, 0",
            Expected::Panic("modulo by zero"),
        ),
        (
            "negation overflow",
            "a: Int",
            "-a",
            "-9223372036854775808",
            Expected::Panic("Int overflow in negation"),
        ),
        (
            "minimum remainder negative one",
            "a: Int, b: Int",
            "a % b",
            "-9223372036854775808, -1",
            Expected::Value("0\n"),
        ),
        (
            "negative divided by positive",
            "a: Int, b: Int",
            "a / b",
            "-7, 2",
            Expected::Value("-3\n"),
        ),
        (
            "positive divided by negative",
            "a: Int, b: Int",
            "a / b",
            "7, -2",
            Expected::Value("-3\n"),
        ),
        (
            "negative divided by negative",
            "a: Int, b: Int",
            "a / b",
            "-7, -2",
            Expected::Value("3\n"),
        ),
        (
            "negative remainder positive",
            "a: Int, b: Int",
            "a % b",
            "-7, 2",
            Expected::Value("-1\n"),
        ),
        (
            "positive remainder negative",
            "a: Int, b: Int",
            "a % b",
            "7, -2",
            Expected::Value("1\n"),
        ),
        (
            "negative remainder negative",
            "a: Int, b: Int",
            "a % b",
            "-7, -2",
            Expected::Value("-1\n"),
        ),
    ];

    for (label, params, expression, arguments, expected) in cases {
        let source = include_str!(
            "fixtures/embedded/templates/vm/native_integer_edges_agree_with_the_vm-01.wzi"
        )
        .replace("$PARAMS", params)
        .replace("$EXPRESSION", expression)
        .replace("$ARGUMENTS", arguments);
        let native = native_call(&source, "edge");
        let vm = only_vm(vec![("main".to_string(), source)], Vec::new());
        assert_eq!(native, vm, "{label}");
        match expected {
            Expected::Value(output) => assert_eq!(native, (output.to_string(), String::new())),
            Expected::Panic(message) => {
                assert!(native.0.is_empty(), "{label}: {:?}", native.0);
                assert!(
                    native.1.starts_with(&format!("panic: {message}\n")),
                    "{label}: {}",
                    native.1
                );
            }
        }
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_scalar_loops_resume_and_agree_with_the_vm() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_scalar_loops_resume_and_agree_with_the_vm-01.wzi"
    );
    assert_eq!(
        native_call(source, "sum"),
        only_vm(main_module(source), Vec::new())
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_traps_after_resumption_keep_the_vm_site_and_stack() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_traps_after_resumption_keep_the_vm_site_and_stack-01.wzi"
    );
    assert_eq!(
        native_call(source, "overflow_after"),
        only_vm(main_module(source), Vec::new())
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_scalar_loops_preserve_scheduler_turns() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_scalar_loops_preserve_scheduler_turns-01.wzi"
    );
    assert_eq!(
        native_call(source, "sum"),
        only_vm(main_module(source), Vec::new())
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_scalar_loops_deliver_pending_scope_failures() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/native_scalar_loops_deliver_pending_scope_failures-01.wzi"
    );
    assert_eq!(
        native_call(source, "sum"),
        only_vm(main_module(source), Vec::new())
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn cancellation_unwinds_a_suspended_native_scalar_loop() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/cancellation_unwinds_a_suspended_native_scalar_loop-01.wzi"
    );
    assert_eq!(
        native_call(source, "sum"),
        only_vm(main_module(source), Vec::new())
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn cancellation_closes_a_resource_held_across_a_native_loop() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/cancellation_closes_a_resource_held_across_a_native_loop-01.wzi"
    );
    let native = native_regions(source, "spin");
    let vm = only_vm(main_module(source), Vec::new());
    assert_eq!(native, vm);
    assert_eq!(native.0, "closed 9\n");
    assert!(native.1.starts_with("panic: child failed\n"));
}

#[test]
fn cancellation_at_a_loop_checkpoint_closes_vm_owned_resources() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/cancellation_closes_a_resource_held_across_a_native_loop-01.wzi"
    );
    let vm = only_vm(main_module(source), Vec::new());
    assert_eq!(vm.0, "closed 9\n");
    assert!(vm.1.starts_with("panic: child failed\n"));
}

#[test]
fn parameter_and_local_struct_binders_agree() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/parameter_and_local_struct_binders_agree-01.wzi"
    );
    assert_eq!(agree("parameter binders", source), "14\n21\n3\n");
}

/// `break` and `continue` inside `while let` act on it ([ADR-0136]).
#[test]
fn conditional_patterns_bind_only_when_they_match() {
    let output = agree(
        "conditional patterns",
        include_str!(
            "fixtures/embedded/programs/vm/conditional_patterns_bind_only_when_they_match-01.wzi"
        ),
    );
    assert_eq!(
        output,
        "3.0 6.0 0.0\nfirst even 4\nparsed 3\nfailed: empty\nseen 1 left [5, 4, 3]\nnone\n"
    );
}

/// Left to right, stopping at the first comparison that fails ([ADR-0136]).
#[test]
fn an_ordering_chain_evaluates_each_operand_once() {
    let output = agree(
        "ordering chains",
        include_str!(
            "fixtures/embedded/programs/vm/an_ordering_chain_evaluates_each_operand_once-01.wzi"
        ),
    );
    assert_eq!(
        output,
        "true [\"a\", \"b\", \"c\", \"d\"]\n\
         false [\"a\", \"b\"]\n\
         false [\"a\", \"b\", \"c\"]\n\
         true false true\n\
         true false true\n\
         true false true\n\
         true\n\
         true false true\n\
         one digit\n"
    );
}

#[test]
fn bitwise_int_operators_agree() {
    let output = agree(
        "bitwise Int",
        include_str!("fixtures/embedded/programs/vm/bitwise_int_operators_agree-01.wzi"),
    );
    assert_eq!(output, "-1 1 7 6\n-9223372036854775808 0 -1\n");

    for (source, count) in [
        (
            include_str!("fixtures/embedded/programs/vm/bitwise_int_operators_agree-02.wzi"),
            -1,
        ),
        (
            include_str!("fixtures/embedded/programs/vm/bitwise_int_operators_agree-03.wzi"),
            64,
        ),
    ] {
        let (walked, compiled) = both(main_module(source), vec!["main.wzi".to_string()]);
        assert_eq!(walked, compiled);
        assert!(
            walked
                .1
                .starts_with(&format!("panic: shift count {count} is outside 0..63"))
        );
    }
}

#[test]
fn jumps_in_expression_positions_never_lower_to_missing() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/vm/jumps_in_expression_positions_never_lower_to_missing-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/vm/jumps_in_expression_positions_never_lower_to_missing-02.wzi"
        ),
    ] {
        let modules = modules(source.to_string());
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(checked.module_tables()[0].diagnostics.is_empty());
        let units = units(&modules);
        let walked = interp::run_tests(&checked, &units, interp::eval::TEST_SEED, None)
            .expect("program is executable");
        let compiled = vm::run_tests(&checked, &units, interp::eval::TEST_SEED, None)
            .expect("program is executable");
        assert_eq!(walked.tests, compiled.tests);
        assert!(compiled.tests.iter().all(|test| test.failure.is_none()));
    }
}

#[test]
fn the_whole_corpus_agrees() {
    for version in ["v0.1", "v0.2", "v0.3"] {
        for path in corpus(version) {
            let stem = path.file_stem().unwrap().to_string_lossy().to_string();
            let source = std::fs::read_to_string(&path).expect("readable example");
            let (walked, compiled) =
                both(vec![(stem.clone(), source)], vec![format!("{stem}.wzi")]);
            // Green threads exist only on the VM; where the tree walker says so, that refusal is the agreement checked.
            if walked.1.contains(interp::VM_ONLY) {
                assert!(
                    !compiled.1.contains(interp::VM_ONLY),
                    "{stem}: the VM refused a program only it can run"
                );
                continue;
            }
            assert_eq!(walked.0, compiled.0, "{stem}: output diverged");
            assert_eq!(walked.1, compiled.1, "{stem}: panic diverged");
        }
    }
}

#[test]
fn typed_empty_collection_constructors_agree() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/typed_empty_collection_constructors_agree-01.wzi"
    );
    assert_eq!(agree("typed empty collection constructors", source), "");
}

#[test]
fn explicit_type_application_agrees() {
    let source =
        include_str!("fixtures/embedded/programs/vm/explicit_type_application_agrees-01.wzi");
    assert_eq!(
        agree("explicit type application", source),
        "stored 42 true 42\n"
    );
}

#[test]
fn qualified_explicit_type_application_agrees() {
    let generic = include_str!(
        "fixtures/embedded/programs/vm/qualified_explicit_type_application_agrees-01.wzi"
    );
    let main = include_str!(
        "fixtures/embedded/programs/vm/qualified_explicit_type_application_agrees-02.wzi"
    );
    let (walked, compiled) = both(
        vec![
            ("main".to_string(), main.to_string()),
            ("generic".to_string(), generic.to_string()),
        ],
        vec!["main".to_string()],
    );
    assert_eq!(walked, compiled);
    assert_eq!(walked, ("qualified 7\n".to_string(), String::new()));
}

#[test]
fn set_and_deque_agree() {
    let source = include_str!("fixtures/embedded/programs/vm/set_and_deque_agree-01.wzi");
    assert_eq!(agree("Set and Deque", source), "");
}

#[test]
fn a_tombstoned_container_keeps_its_order() {
    let source =
        include_str!("fixtures/embedded/programs/vm/a_tombstoned_container_keeps_its_order-01.wzi");
    assert_eq!(agree("tombstoned containers", source), "");
}

#[test]
fn triple_quoted_strings_agree() {
    let source = include_str!("fixtures/embedded/programs/vm/triple_quoted_strings_agree-01.wzi");
    for (name, source) in [
        ("LF", source.to_string()),
        ("CRLF", source.replace('\n', "\r\n")),
        ("CR", source.replace('\n', "\r")),
    ] {
        assert_eq!(
            agree(&format!("triple-quoted strings with {name}"), &source),
            ""
        );
    }
}

#[test]
fn every_test_block_agrees() {
    for version in ["v0.1", "v0.2", "v0.3"] {
        for path in corpus(version) {
            let stem = path.file_stem().unwrap().to_string_lossy().to_string();
            let source = std::fs::read_to_string(&path).expect("readable example");
            let (walked, compiled) = std::thread::spawn(move || {
                let modules = project::with_prelude(vec![
                    project::analyze_source(&stem, "x.wzi", source).unwrap(),
                ])
                .unwrap();
                let checked = project::check_modules(&modules, 0).unwrap();
                let units = units(&modules);
                let walked =
                    interp::run_tests(&checked, &units, wizc::interp::eval::TEST_SEED, None)
                        .expect("program is executable");
                let compiled = vm::run_tests(&checked, &units, wizc::interp::eval::TEST_SEED, None)
                    .expect("program is executable");
                (walked.tests, compiled.tests)
            })
            .join()
            .expect("no overflow");
            // A test the tree walker refuses because it needs the VM is not a disagreement.
            if walked.iter().any(|test| {
                test.failure
                    .as_deref()
                    .is_some_and(|failure| failure.contains(interp::VM_ONLY))
            }) {
                let vm_failures: Vec<&interp::TestRun> = compiled
                    .iter()
                    .filter(|test| test.failure.is_some())
                    .collect();
                assert!(
                    vm_failures.is_empty(),
                    "{}: VM test failures {vm_failures:?}",
                    path.display()
                );
                continue;
            }
            assert_eq!(walked, compiled, "{}", path.display());
        }
    }
}

#[test]
fn return_exits_a_test_body_on_both_backends() {
    let (walked, compiled) = std::thread::spawn(|| {
        let modules = project::with_prelude(vec![
            project::analyze_source(
                "main",
                "main.wzi",
                include_str!(
                    "fixtures/embedded/programs/vm/return_exits_a_test_body_on_both_backends-01.wzi"
                )
                .to_string(),
            )
            .unwrap(),
        ])
        .unwrap();
        assert!(modules[0].syntax_diagnostics().is_empty());
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(checked.module_tables()[0].diagnostics.is_empty());
        let units = units(&modules);
        (
            interp::run_tests(&checked, &units, interp::eval::TEST_SEED, None)
                .expect("program is executable"),
            vm::run_tests(&checked, &units, interp::eval::TEST_SEED, None)
                .expect("program is executable"),
        )
    })
    .join()
    .expect("no overflow");
    assert_eq!(walked.passed(), 2);
    assert_eq!(walked.tests, compiled.tests);
}

#[test]
fn callable_fields_and_optional_short_circuit_agree() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/callable_fields_and_optional_short_circuit_agree-01.wzi"
    );
    assert_eq!(agree("callable fields", source), "4 Some(5) None\n");
}

#[test]
fn value_semantics_agree() {
    let output = agree_ok(
        "deep value semantics",
        include_str!("fixtures/embedded/programs/vm/value_semantics_agree-01.wzi"),
    );
    assert_eq!(output, "[99, 2]\n[1, 2]\n");
}

#[test]
fn inout_place_paths_agree() {
    let output = agree_ok(
        "inout paths",
        include_str!("fixtures/embedded/programs/vm/inout_place_paths_agree-01.wzi"),
    );
    assert_eq!(output, "2 [1, 4, 4, 2, 5] 6\n");
}

/// A panic in an argument leaves the place untaken; a place an argument invalidated fails when access begins.
#[test]
fn two_phase_calls_agree() {
    let output = agree(
        "two-phase calls",
        include_str!("fixtures/embedded/programs/vm/two_phase_calls_agree-01.wzi"),
    );
    assert_eq!(output, "[9, 2, 3, 3, 1, 50, 60, 7]\n");
    for (label, source, printed, failure) in [
        (
            "a panicking argument",
            include_str!("fixtures/embedded/programs/vm/two_phase_calls_agree-02.wzi"),
            "closed audit [1, 1]\n",
            "panic: stop",
        ),
        (
            "an argument that invalidates a place",
            include_str!("fixtures/embedded/programs/vm/two_phase_calls_agree-03.wzi"),
            "before\n",
            "panic: index 1 is out of bounds (length 1)",
        ),
    ] {
        let (walked, compiled) = both(main_module(source), vec!["main".to_string()]);
        assert_eq!(walked, compiled, "{label}");
        assert_eq!(walked.0, printed, "{label}");
        assert!(walked.1.starts_with(failure), "{label}: {}", walked.1);
    }
    // Cancellation needs a task, which the tree walker refuses by name.
    let (walked, compiled) = both(
        vec![(
            "main".to_string(),
            include_str!(
                "fixtures/embedded/programs/concurrency/cancellation_during_argument_evaluation_writes_nothing_back-01.wzi"
            )
            .to_string(),
        )],
        vec!["main".to_string()],
    );
    assert_eq!(walked.0, "");
    assert!(walked.1.contains(interp::VM_ONLY), "{}", walked.1);
    assert_eq!(compiled.0, "closed task [1]\n");
    assert!(compiled.1.starts_with("panic: stop"), "{}", compiled.1);
}

/// Any label order evaluates as written, patterns bind by label, and a stored constructor is positional.
#[test]
fn labeled_variants_agree() {
    let output = agree(
        "labeled variants",
        include_str!("fixtures/embedded/programs/vm/labeled_variants_agree-01.wzi"),
    );
    assert_eq!(
        output,
        "evaluated bad\nevaluated b.toml\nNotFound(path: \"a.txt\") missing a.txt\n\
         InvalidConfig(path: \"b.toml\", reason: \"bad\") invalid: bad\nRetry(3) retry 3\n\
         Cancelled cancelled\n[NotFound(path: \"x\"), NotFound(path: \"y\")]\ntrue\nSome(1)\n"
    );
    let output = agree(
        "labeled resource payloads",
        include_str!("fixtures/embedded/programs/vm/labeled_variants_agree-02.wzi"),
    );
    assert_eq!(
        output,
        "ada releases\nclosed audit\nnothing held\nclosed kept\nbob keeps it\n"
    );
    let output = agree(
        "labeled variants through interfaces and derived traits",
        include_str!("fixtures/embedded/programs/vm/labeled_variants_agree-03.wzi"),
    );
    assert_eq!(
        output,
        "[Circle(radius: 5), Rect(width: 1, height: 9), Rect(width: 3, height: 2)]\n\
         circle 5\nrect 1x9\nrect 3x2\nSome(1) true true\n"
    );
    let output = agree(
        "labeled variants in conditional patterns",
        include_str!("fixtures/embedded/programs/vm/labeled_variants_agree-04.wzi"),
    );
    assert_eq!(
        output,
        "invalid: bad\nother NotFound(path: \"b\")\nmissing y\nmissing x\n"
    );
}

/// The base evaluates first and once, replacements left to right; a panic in one closes the base already taken.
#[test]
fn struct_updates_agree() {
    let output = agree(
        "struct updates",
        include_str!("fixtures/embedded/programs/vm/struct_updates_agree-01.wzi"),
    );
    assert_eq!(
        output,
        "Point(x: 1, y: 2, label: \"p\") Point(x: 10, y: 2, label: \"p\")\n\
         evaluated base\nevaluated x\nPoint(x: 7, y: 5, label: \"p\")\n\
         Pair(first: 1, second: 3)\n\
         Point(x: 10, y: 2, label: \"moved\") Point(x: 10, y: 2, label: \"p\")\n\
         Point(x: 1, y: 2, label: \"copy\") Point(x: 99, y: 2, label: \"p\")\n"
    );
    let (walked, compiled) = both(
        vec![(
            "main".to_string(),
            include_str!("fixtures/embedded/programs/vm/struct_updates_agree-02.wzi").to_string(),
        )],
        vec!["main".to_string()],
    );
    assert_eq!(walked, compiled);
    assert_eq!(walked.0, "renamed\nclosed b [1]\n");
    assert!(walked.1.starts_with("panic: stop"), "{}", walked.1);
    // Fields have no defaults; an update builds a constant and a parameter default from a constant base.
    let output = agree(
        "struct updates in constants and parameter defaults",
        include_str!("fixtures/embedded/programs/vm/struct_updates_agree-03.wzi"),
    );
    assert_eq!(
        output,
        "Point(x: 0, y: 0) Point(x: 1, y: 0)\n\
         Point(x: 2, y: 2) Point(x: 6, y: 2) Point(x: 1, y: 0)\n"
    );
    // A moved linear field restored by assignment makes the base whole again.
    let output = agree(
        "struct update of a restored base",
        include_str!("fixtures/embedded/programs/vm/struct_updates_agree-04.wzi"),
    );
    assert_eq!(output, "closed old\nretired bob\nclosed new\n");
}

#[test]
fn mutating_iteration_agrees() {
    let output = agree(
        "mutating iteration",
        include_str!("fixtures/embedded/programs/vm/mutating_iteration_agrees-01.wzi"),
    );
    assert_eq!(
        output,
        "[10, 20, 30, 4] [1, 2, 3, 4]\n[[1, 2], [4]] 1\n3 [[2, 3, 7], [3]]\nErr(\"stop\") [9, 5]\n[]\n"
    );
}

#[test]
fn public_fs_error_variants_agree() {
    let output = agree(
        "public filesystem errors",
        include_str!("fixtures/embedded/programs/vm/public_fs_error_variants_agree-01.wzi"),
    );
    assert_eq!(output, "missing:a denied:b other:c\n");
}

#[test]
fn list_and_string_slices_agree() {
    let output = agree_ok(
        "slices",
        include_str!("fixtures/embedded/programs/vm/list_and_string_slices_agree-01.wzi"),
    );
    assert_eq!(output, "[2, 3, 4] [9, 3, 4, 5]\nwiz\n");
}

#[test]
fn list_slice_windows_copy_only_when_mutated_and_write_back_once() {
    let output = agree(
        "List slice COW windows",
        include_str!(
            "fixtures/embedded/programs/vm/list_slice_windows_copy_only_when_mutated_and_write_back_once-01.wzi"
        ),
    );
    assert_eq!(
        output,
        "[1, 2, 3] [2, 3, 4] [10, 2, 3]\n[2, 3, 8, 6, 7, 2, 3, 4, 5]\n"
    );
}

#[test]
fn named_returned_and_stored_ranges_slice_everywhere() {
    let output = agree(
        "computed Range slices",
        include_str!(
            "fixtures/embedded/programs/vm/named_returned_and_stored_ranges_slice_everywhere-01.wzi"
        ),
    );
    assert_eq!(
        output,
        "[1, 2, 3] [2, 3] [0, 1]\n\
         [1, 2, 3] \u{e9}\u{754c}\u{1f642} a\u{e9} \u{754c}\u{1f642} \u{e9}\n\
         5 5 11 <>\n\
         [8, 9, 2, 10, 3, 4]\n\
         [[7, 8], [3, 4], [5, 6]]\n\
         literal stored\n"
    );
}

/// A removal leaves a tombstone; the churn case crosses the threshold where a mis-rebuilt index would show ([ADR-0095]).
#[test]
fn a_removed_map_entry_leaves_its_neighbours() {
    let output = agree(
        "map removal",
        include_str!(
            "fixtures/embedded/programs/vm/a_removed_map_entry_leaves_its_neighbours-01.wzi"
        ),
    );
    assert_eq!(
        output,
        "3 [\"a\": 1, \"c\": 1, \"e\": 1] Some((\"a\", 1))\n\
         [\"a\", \"c\", \"e\"] [\"a\", \"c\", \"e\"]\n\
         [\"a\", \"c\", \"e\", \"b\"] Some(9) None\n\
         3 [38, 39, 100]\n\
         0 [:] [] None\n"
    );
}

#[test]
fn a_heap_answers_in_pop_order() {
    let output = agree(
        "heap",
        include_str!("fixtures/embedded/programs/vm/a_heap_answers_in_pop_order-01.wzi"),
    );
    assert_eq!(
        output,
        "6 Some(1) Heap([1, 2, 3, 5, 8, 9])\n\
         [1, 2, 3, 5, 8, 9] None 0 None\n\
         Some(Desc(8)) Heap([Desc(8), Desc(5), Desc(3)])\n\
         true false\n"
    );
}

#[test]
fn the_recorded_collection_surface_agrees() {
    let output = agree(
        "recorded collection surface",
        include_str!("fixtures/embedded/programs/vm/the_recorded_collection_surface_agrees-01.wzi"),
    );
    assert_eq!(
        output,
        "[0, 0, 0] [\"x\", \"x\"] []\n\
         [1, 2, 3, 4] [1, 2]\n\
         Some(1) None\n\
         1 3\n\
         0 4\n\
         [1, 2, 3] [3, 1, 2]\n\
         Some(1) Some(3) None\n\
         ababab \n\
         Some((\"b\", 2)) None\n\
         true true false\n\
         false true true\n\
         dorw\n"
    );
}

#[test]
fn the_catalogue_library_helpers_agree() {
    let output = agree(
        "catalogue library helpers",
        include_str!("fixtures/embedded/programs/vm/the_catalogue_library_helpers_agree-01.wzi"),
    );
    assert_eq!(
        output,
        "14 0 2 0\n\
         true false true\n\
         false 3\n\
         Some(5) None [5, 1, 4, 1, 3] [] [3, 1, 4, 1, 5]\n\
         Set([3, 1, 4, 5]) 0\n\
         [2, 3, 4] [2, 3, 4, 5] [] [3]\n\
         [\"aet\": [\"eat\", \"tea\", \"ate\"], \"ant\": [\"tan\", \"nat\"]]\n\
         [\"aet\": [\"eat\", \"tea\", \"ate\"], \"ant\": [\"tan\"]]\n\
         Deque([2, 3]) Deque([0, 1, 2, 3, 4, 5]) 3\n\
         Deque([]) 0\n\
         9 1\n"
    );
}

#[test]
fn a_drain_predicate_that_panics_agrees() {
    let (walked, compiled) = both(
        vec![(
            "main".to_string(),
            include_str!(
                "fixtures/embedded/programs/vm/the_catalogue_library_helpers_agree-02.wzi"
            )
            .to_string(),
        )],
        vec!["main".to_string()],
    );
    assert_eq!(walked, compiled);
    assert_eq!(walked.0, "Deque([0, 1, 2, 3, 4])\n");
    assert!(walked.1.contains("stopped at 2"), "{}", walked.1);
}

#[test]
fn raw_string_literals_agree() {
    let output = agree(
        "raw strings",
        include_str!("fixtures/embedded/programs/vm/raw_string_literals_agree-01.wzi"),
    );
    assert_eq!(
        output,
        "{} \\n \\u{41} {{\n\
         C:\\Users\\ada\n\
         // demo\n\
         fn main() {\n\
         \x20   print(\"hi\")\n\
         }\n\
         \n\
         5 2\n"
    );
}

#[test]
fn character_and_code_point_agree() {
    let output = agree(
        "code points",
        include_str!("fixtures/embedded/programs/vm/character_and_code_point_agree-01.wzi"),
    );
    assert_eq!(
        output,
        "[65, 233, 30028]\n\
         Some(\"A\") Some(\"0\") None\n\
         None None true\n\
         Some(\"A\") Some(\"\u{e9}\") None None\n"
    );
}

#[test]
fn adversarial_unicode_text_agrees() {
    let output = agree(
        "adversarial Unicode text",
        include_str!("fixtures/embedded/programs/vm/adversarial_unicode_text_agrees-01.wzi"),
    );
    assert_eq!(output, "13312 27648 525486080\n");
}

#[test]
fn code_point_needs_exactly_one_character() {
    for (source, found) in [
        (
            include_str!(
                "fixtures/embedded/programs/vm/code_point_needs_exactly_one_character-01.wzi"
            ),
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/vm/code_point_needs_exactly_one_character-02.wzi"
            ),
            0,
        ),
    ] {
        let (walked, compiled) = both(main_module(source), vec!["main.wzi".to_string()]);
        assert_eq!(walked, compiled);
        assert!(
            walked.1.starts_with(&format!(
                "panic: code_point expects one character, found {found}"
            )),
            "{walked:?}"
        );
    }
}

#[test]
fn checked_arithmetic_methods_agree() {
    let output = agree(
        "checked arithmetic",
        include_str!("fixtures/embedded/programs/vm/checked_arithmetic_methods_agree-01.wzi"),
    );
    assert_eq!(
        output,
        "None Some(9223372036854775807) None\n\
         None Some(-3) Some(-1)\n\
         None None None\n\
         Some(0) None None\n\
         None Some(-9223372036854775808) None Some(2)\n\
         None None None\n\
         Some(1.75) None Some(3.0)\n\
         None Some(2) Some(-2)\n\
         Ok(5) Err(\"sum does not fit in Int\")\n"
    );
}

#[test]
fn checked_integer_arithmetic_matches_64_bit_boundary_operations() {
    use std::fmt::Write as _;

    let values = [
        (i64::MIN, "-9223372036854775807 - 1"),
        (i64::MIN + 1, "-9223372036854775807"),
        (-2, "-2"),
        (-1, "-1"),
        (0, "0"),
        (1, "1"),
        (2, "2"),
        (i64::MAX - 1, "9223372036854775806"),
        (i64::MAX, "9223372036854775807"),
    ];
    let counts = [-1, 0, 1, 62, 63, 64, i64::MAX];
    let mut statements = String::new();
    let mut expected = String::new();

    for (index, (_, literal)) in values.iter().enumerate() {
        writeln!(statements, "    let n{index} = {literal}").expect("a write to a String");
    }
    for (left_index, (left, _)) in values.iter().enumerate() {
        for (right_index, (right, _)) in values.iter().enumerate() {
            writeln!(
                statements,
                "    print(\"{{n{left_index}.checked_add(n{right_index})}} {{n{left_index}.checked_sub(n{right_index})}} {{n{left_index}.checked_mul(n{right_index})}} {{n{left_index}.checked_div(n{right_index})}} {{n{left_index}.checked_rem(n{right_index})}}\")"
            )
            .expect("a write to a String");
            writeln!(
                expected,
                "{:?} {:?} {:?} {:?} {:?}",
                left.checked_add(*right),
                left.checked_sub(*right),
                left.checked_mul(*right),
                left.checked_div(*right),
                (*right != 0).then(|| left.wrapping_rem(*right)),
            )
            .expect("a write to a String");
        }
    }
    for (value_index, (value, _)) in values.iter().enumerate() {
        writeln!(
            statements,
            "    print(\"{{n{value_index}.checked_neg()}} {{n{value_index}.checked_abs()}}\")"
        )
        .expect("a write to a String");
        writeln!(
            expected,
            "{:?} {:?}",
            value.checked_neg(),
            value.checked_abs()
        )
        .expect("a write to a String");

        for count in counts {
            writeln!(
                statements,
                "    print(\"{{n{value_index}.checked_shl({count})}} {{n{value_index}.checked_shr({count})}}\")"
            )
            .expect("a write to a String");
            let shift = u32::try_from(count).ok().filter(|count| *count < i64::BITS);
            writeln!(
                expected,
                "{:?} {:?}",
                shift.map(|shift| (*value as u64).wrapping_shl(shift) as i64),
                shift.map(|shift| *value >> shift),
            )
            .expect("a write to a String");
        }
    }
    let source = include_str!(
        "fixtures/embedded/templates/vm/checked_integer_arithmetic_matches_64_bit_boundary_operations-01.wzi"
    )
    .replace("    // generated cases\n", &statements);

    assert_eq!(agree("checked integer boundaries", &source), expected);
}

#[test]
fn compile_time_integer_arithmetic_agrees_at_boundaries() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/compile_time_integer_arithmetic_agrees_at_boundaries-01.wzi"
    );
    assert_eq!(
        agree("compile-time integer boundary successes", source),
        "9223372036854775807 -9223372036854775808 21 -3 0\n"
    );

    for (label, expression, message) in [
        ("addition", "9223372036854775807 + 1", "Int overflow in `+`"),
        (
            "subtraction",
            "(0 - 9223372036854775807 - 1) - 1",
            "Int overflow in `-`",
        ),
        (
            "multiplication",
            "(0 - 9223372036854775807 - 1) * -1",
            "Int overflow in `*`",
        ),
        (
            "division overflow",
            "(0 - 9223372036854775807 - 1) / -1",
            "Int overflow in `/`",
        ),
        ("division by zero", "1 / 0", "division by zero"),
        ("remainder by zero", "1 % 0", "modulo by zero"),
        (
            "negation",
            "-(0 - 9223372036854775807 - 1)",
            "Int overflow in negation",
        ),
    ] {
        let source = include_str!(
            "fixtures/embedded/templates/vm/compile_time_integer_arithmetic_agrees_at_boundaries-02.wzi"
        )
        .replace("$EXPRESSION", expression);
        let (walked, compiled) = both(
            vec![("main".to_string(), source)],
            vec!["main.wzi".to_string()],
        );
        assert_eq!(walked, compiled, "compile-time {label}");
        assert!(
            walked.1.contains(message),
            "compile-time {label} reported {:?}",
            walked.1
        );
    }
}

#[test]
fn string_range_failures_agree() {
    for (label, source, message) in [
        (
            "character range bounds",
            include_str!("fixtures/embedded/programs/vm/string_range_failures_agree-01.wzi"),
            "slice 0..3 is out of bounds (length 2)",
        ),
        (
            "UTF-8 byte boundary",
            include_str!("fixtures/embedded/programs/vm/string_range_failures_agree-02.wzi"),
            "string byte slice does not fall on character boundaries",
        ),
        (
            "backwards inclusive range",
            include_str!("fixtures/embedded/programs/vm/string_range_failures_agree-03.wzi"),
            "slice 1..=0 is out of bounds (length 2)",
        ),
    ] {
        let (walked, compiled) = both(main_module(source), vec!["main.wzi".to_string()]);
        assert_eq!(walked, compiled, "{label}: backend divergence");
        assert!(walked.1.contains(message), "{label}: {walked:?}");
    }
}

#[test]
fn closures_and_their_captures_agree() {
    assert_eq!(
        agree_ok(
            "non-escaping closures share",
            include_str!("fixtures/embedded/programs/vm/closures_and_their_captures_agree-01.wzi"),
        ),
        "[2, 4, 6] 6\n"
    );
    assert_eq!(
        agree_ok(
            "escaping closures snapshot",
            include_str!("fixtures/embedded/programs/vm/closures_and_their_captures_agree-02.wzi"),
        ),
        "10\n"
    );
    assert_eq!(
        agree_ok(
            "nested closures",
            include_str!("fixtures/embedded/programs/vm/closures_and_their_captures_agree-03.wzi"),
        ),
        "[[11, 21], [12, 22]] 90\n"
    );
}

#[test]
fn optional_chains_agree_on_short_circuits() {
    let output = agree_ok(
        "optional chains short-circuit",
        include_str!(
            "fixtures/embedded/programs/vm/optional_chains_agree_on_short_circuits-01.wzi"
        ),
    );
    assert_eq!(output, "true\n");
}

#[test]
fn optional_field_chains_agree() {
    let output = agree(
        "optional field chains",
        include_str!("fixtures/embedded/programs/vm/optional_field_chains_agree-01.wzi"),
    );
    assert_eq!(output, "A\nnone\n3\n");
}

#[test]
fn tuple_assignment_swaps_agree() {
    let output = agree_ok(
        "tuple assignment",
        include_str!("fixtures/embedded/programs/vm/tuple_assignment_swaps_agree-01.wzi"),
    );
    assert_eq!(output, "2 1\n");
}

#[test]
fn traps_agree_including_their_stacks() {
    for (label, source) in [
        (
            "overflow",
            include_str!("fixtures/embedded/programs/vm/traps_agree_including_their_stacks-01.wzi"),
        ),
        (
            "division by zero",
            include_str!("fixtures/embedded/programs/vm/traps_agree_including_their_stacks-02.wzi"),
        ),
        (
            "index out of bounds",
            include_str!("fixtures/embedded/programs/vm/traps_agree_including_their_stacks-03.wzi"),
        ),
        (
            "unwrap on None",
            include_str!("fixtures/embedded/programs/vm/traps_agree_including_their_stacks-04.wzi"),
        ),
        (
            "assert with an interpolated message",
            include_str!("fixtures/embedded/programs/vm/traps_agree_including_their_stacks-05.wzi"),
        ),
        (
            "explicit panic",
            include_str!("fixtures/embedded/programs/vm/traps_agree_including_their_stacks-06.wzi"),
        ),
        (
            "oversized string repeat",
            include_str!("fixtures/embedded/programs/vm/traps_agree_including_their_stacks-07.wzi"),
        ),
    ] {
        let (walked, compiled) = both(main_module(source), vec!["main".to_string()]);
        assert!(!walked.1.is_empty(), "{label}: expected a panic");
        assert_eq!(walked.0, compiled.0, "{label}: output before the trap");
        assert_eq!(walked.1, compiled.1, "{label}: panic report");
        if label == "oversized string repeat" {
            assert!(
                walked.1.contains("repeat result is too large"),
                "{}",
                walked.1
            );
        }
    }
}

#[test]
fn generics_and_traits_agree() {
    let output = agree(
        "generics, sorting, hashable keys",
        include_str!("fixtures/embedded/programs/vm/generics_and_traits_agree-01.wzi"),
    );
    assert_eq!(
        output,
        "[Cell(row: 1, col: 9), Cell(row: 2, col: 1)]\n2\n[-2.0, -0.0, 1.5]\n"
    );
}

#[test]
fn defaults_labels_and_writebacks_agree() {
    let output = agree(
        "defaults, labels, inout writeback",
        include_str!("fixtures/embedded/programs/vm/defaults_labels_and_writebacks_agree-01.wzi"),
    );
    assert_eq!(output, "0 10 5\n[1, 1, 7, 9]\n");
}

#[test]
fn loops_with_break_and_continue_agree() {
    let output = agree(
        "loops with break and continue",
        include_str!("fixtures/embedded/programs/vm/loops_with_break_and_continue_agree-01.wzi"),
    );
    assert_eq!(
        output,
        "a\nb\n[0, 2, 3, 4, 5, 6, 10, 30, 100, 200, 1002, 2002, 1, 2]\n"
    );
}

#[test]
fn variant_range_struct_and_tuple_patterns_agree() {
    let output = agree(
        "variant, range, struct and tuple patterns",
        include_str!(
            "fixtures/embedded/programs/vm/variant_range_struct_and_tuple_patterns_agree-01.wzi"
        ),
    );
    assert_eq!(
        output,
        "circle 2.0\n1.0x2.0\nnothing\nlow mid high huge\n7\n1x\n"
    );
}

#[test]
fn bare_variants_and_struct_collisions_agree() {
    let output = agree(
        "bare variants and struct collisions",
        include_str!(
            "fixtures/embedded/programs/vm/bare_variants_and_struct_collisions_agree-01.wzi"
        ),
    );
    assert_eq!(output, "red\nshade 4\nshade 5\nstruct 6\nstruct 7\n");
}

#[test]
fn try_error_propagation_agrees() {
    let output = agree(
        "try",
        include_str!("fixtures/embedded/programs/vm/try_error_propagation_agrees-01.wzi"),
    );
    assert_eq!(output, "Ok(3)\nErr(Bad(\"z\"))\n");
}

#[test]
fn string_format_specs_agree() {
    let output = agree(
        "format specs",
        include_str!("fixtures/embedded/programs/vm/string_format_specs_agree-01.wzi"),
    );
    assert!(output.contains("Wizzy     |"), "{output}");
}

#[test]
fn finite_percent_formatting_agrees() {
    let output = agree(
        "finite percent formatting",
        include_str!("fixtures/embedded/programs/vm/finite_percent_formatting_agrees-01.wzi"),
    );
    assert_eq!(
        output,
        "1.7976931348623157e310%|-1.7976931348623157e310%\n\
         5e-322%|-0.0%|-0.00%\n\
         0.0001%|1e-5%|1000000000000000.0%|1e16%\n\
         314.2%|12%|1,234,500%|13%\n\
         \x20\x20+25.0%|-000.00%\n"
    );
}

#[test]
fn direct_and_mutual_recursion_agree() {
    let output = agree(
        "recursion and mutual recursion",
        include_str!("fixtures/embedded/programs/vm/direct_and_mutual_recursion_agree-01.wzi"),
    );
    assert_eq!(output, "true true 6765\n");
}

#[test]
fn constants_that_depend_on_each_other_agree() {
    let output = agree(
        "constants that depend on each other",
        include_str!(
            "fixtures/embedded/programs/vm/constants_that_depend_on_each_other_agree-01.wzi"
        ),
    );
    assert_eq!(output, "base 10, doubled 20\n20\n");
}

#[test]
fn modules_agree() {
    let geometry = include_str!("fixtures/embedded/programs/vm/modules_agree-01.wzi");
    let main = include_str!("fixtures/embedded/programs/vm/modules_agree-02.wzi");
    let (walked, compiled) = both(
        vec![
            ("main".to_string(), main.to_string()),
            ("geometry".to_string(), geometry.to_string()),
        ],
        vec!["main".to_string()],
    );
    assert_eq!(walked, compiled);
    assert_eq!(walked.0, "12\n");
}

#[test]
fn first_class_functions_agree() {
    let output = agree(
        "first-class functions",
        include_str!("fixtures/embedded/programs/vm/first_class_functions_agree-01.wzi"),
    );
    assert_eq!(
        output,
        "20\n14\n[Wrap(value: 1), Wrap(value: 2)]\n[Some(1), Some(2)]\n"
    );
}

#[test]
fn audited_divergences_stay_fixed() {
    let cases = [
        (
            "a passing assert never builds its message",
            include_str!("fixtures/embedded/programs/vm/audited_divergences_stay_fixed-01.wzi"),
        ),
        (
            "index expressions in a place run in source order",
            include_str!("fixtures/embedded/programs/vm/audited_divergences_stay_fixed-02.wzi"),
        ),
        (
            "the least Int modulo -1 is 0, which is an Int",
            include_str!("fixtures/embedded/programs/vm/audited_divergences_stay_fixed-03.wzi"),
        ),
        (
            "the least Int divided by -1 is not an Int, and traps",
            include_str!("fixtures/embedded/programs/vm/audited_divergences_stay_fixed-04.wzi"),
        ),
        (
            "modulo by zero says modulo",
            include_str!("fixtures/embedded/programs/vm/audited_divergences_stay_fixed-05.wzi"),
        ),
        (
            "negation overflow says negation",
            include_str!("fixtures/embedded/programs/vm/audited_divergences_stay_fixed-06.wzi"),
        ),
        (
            "a trap reading an inout place points at the place",
            include_str!("fixtures/embedded/programs/vm/audited_divergences_stay_fixed-07.wzi"),
        ),
        (
            "a trap reading an inout slice points at the slice",
            include_str!("fixtures/embedded/programs/vm/audited_divergences_stay_fixed-08.wzi"),
        ),
        (
            "a missing map key as an inout place points at the key",
            include_str!("fixtures/embedded/programs/vm/audited_divergences_stay_fixed-09.wzi"),
        ),
        (
            "call depth is one limit with one message",
            include_str!("fixtures/embedded/programs/vm/audited_divergences_stay_fixed-10.wzi"),
        ),
        (
            "a lazily-taken range costs nothing past the break",
            include_str!("fixtures/embedded/programs/vm/audited_divergences_stay_fixed-11.wzi"),
        ),
    ];
    for (label, source) in cases {
        let profile =
            (label == "call depth is one limit with one message").then(recorded_depth_profile);
        let (walked, compiled) =
            outcomes_with_profile(main_module(source), vec!["main".to_string()], true, profile);
        assert_eq!(
            walked.0, compiled.0,
            "{label}: output diverged\n--- tree-walker\n{}\n--- vm\n{}",
            walked.0, compiled.0
        );
        assert_eq!(
            walked.1, compiled.1,
            "{label}: panic diverged\n--- tree-walker\n{}\n--- vm\n{}",
            walked.1, compiled.1
        );
    }
}

#[test]
fn ownership_threading_leaves_no_hole() {
    // Every route back fills the hole: return, early `return`, failing `try`, its cleanup ([docs/design/memory.md]).
    let output = agree(
        "ownership threading",
        include_str!("fixtures/embedded/programs/vm/ownership_threading_leaves_no_hole-01.wzi"),
    );
    assert_eq!(
        output,
        "[3]\nclosed 7 with 1\nok 3\nclosed 7 with 0\nerr negative\n"
    );
}

#[test]
fn a_place_taken_from_is_still_a_copy_of_what_shares_it() {
    // A shared value's copy does not follow a move out of its place.
    let output = agree(
        "threading keeps value semantics",
        include_str!(
            "fixtures/embedded/programs/vm/a_place_taken_from_is_still_a_copy_of_what_shares_it-01.wzi"
        ),
    );
    assert_eq!(
        output,
        "[1, 2, 3] [1, 2]\n[\"a\": [1, 2]] [\"a\": [1]]\n[[1], [2, 7]] [[1], [2]]\n"
    );
}

#[test]
fn a_list_built_by_thousands_of_pushes_accepts_index_writes() {
    // Quick when `inout` accumulation is linear and far too slow when each `push` copies the list.
    // VM only: ownership threading is an IR-level optimisation the tree walker lacks ([docs/design/memory.md]).
    let output = vm_output(
        "accumulation",
        include_str!(
            "fixtures/embedded/programs/vm/a_list_built_by_thousands_of_pushes_accepts_index_writes-01.wzi"
        ),
    );
    assert_eq!(output, "6000 6000\n");
}

#[test]
fn a_place_is_taken_only_when_nothing_else_can_run() {
    // A place is checked where it is written and taken only once the call is ready.

    // Two places whose paths are evaluated before either is taken; reading the other's root is an exclusivity error.
    assert_eq!(
        agree(
            "a sibling place expression",
            include_str!(
                "fixtures/embedded/programs/vm/a_place_is_taken_only_when_nothing_else_can_run-01.wzi"
            ),
        ),
        "[1, 2, 3, 1] [[9, 2], [8], [7]]\n"
    );

    assert_eq!(
        agree(
            "a try in a sibling argument",
            include_str!(
                "fixtures/embedded/programs/vm/a_place_is_taken_only_when_nothing_else_can_run-02.wzi"
            ),
        ),
        "[\"a\": [1]] Box(items: [7]) 5 [[1], [2]]\n\
         [Err(\"nope\")][Err(\"nope\")][Err(\"nope\")][Err(\"nope\")]\n"
    );

    assert_eq!(
        agree(
            "a resource across a failing sibling",
            include_str!(
                "fixtures/embedded/programs/vm/a_place_is_taken_only_when_nothing_else_can_run-03.wzi"
            ),
        ),
        "r = [Err(\"nope\")]\nclosed 7 with []\n"
    );
}

#[test]
fn a_runaway_stack_trace_counts_its_middle() {
    // Both backends print the same elided trace of thousands of identical frames.
    let (walked, compiled) = outcomes_with_profile(
        vec![(
            "main".to_string(),
            include_str!(
                "fixtures/embedded/programs/vm/a_runaway_stack_trace_counts_its_middle-01.wzi"
            )
            .to_string(),
        )],
        vec!["main".to_string()],
        true,
        Some(recorded_depth_profile()),
    );
    assert_eq!(walked.1, compiled.1, "the two backends diverged");
    let trace = compiled.1;
    assert!(
        trace.contains("resource limit reached: guest-call-depth (limit 4000, attempted 4001)"),
        "{trace}"
    );
    assert!(trace.contains("more frames ..."), "{trace}");
    assert!(trace.contains("in main at"), "{trace}");
    assert!(
        trace.lines().count() < 40,
        "a trace nobody can read is a trace nobody reads: {} lines",
        trace.lines().count()
    );
}

#[test]
fn one_order_for_the_whole_language() {
    // `Show` preserves zero's sign, so the stable-sort assertion also proves ties keep their source order.
    let output = agree(
        "float order",
        include_str!("fixtures/embedded/programs/vm/one_order_for_the_whole_language-01.wzi"),
    );
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(
        lines[0], "true false false true true",
        "scalar Float equality and order disagree: {output}"
    );
    assert_eq!(
        lines[1], "true false false true",
        "aggregate Float equality and order disagree: {output}"
    );
    assert_eq!(
        lines[2], "[-1.0, 0.0, -0.0, 1.0]",
        "stable sorting must preserve signed-zero ties: {output}"
    );
}

#[test]
fn sort_by_key_and_desc_agree() {
    let output = agree(
        "sort_by_key and Desc",
        include_str!("fixtures/embedded/programs/vm/sort_by_key_and_desc_agree-01.wzi"),
    );
    assert_eq!(
        output,
        "key Ada\nkey Lin\nkey Bea\n[Player(name: \"Lin\", score: 12), Player(name: \"Bea\", score: 12), Player(name: \"Ada\", score: 9)]\n[Player(name: \"Bea\", score: 12), Player(name: \"Lin\", score: 12), Player(name: \"Ada\", score: 9)]\n[\"c\", \"b\", \"a\"]\n[(1, 3), (1, 2), (0, 9)]\n[1, 2, 3]\nordinary enum\none\nnegative\npositive\n[1, 2]\n"
    );
}

/// All three traversals are iterative, because a value nests as deep as the program that built it.
#[test]
fn a_deeply_nested_value_can_be_compared_and_printed() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/a_deeply_nested_value_can_be_compared_and_printed-01.wzi"
    );
    let (walked, vm) = both(main_module(source), vec!["main.wzi".to_string()]);
    assert_eq!(
        walked.0, "true false\ntrue\n750013\n",
        "tree-walker: {walked:?}"
    );
    assert_eq!(vm, walked, "the backends disagree");
}

/// `b` may be `Int.MAX`, so the upper bound is never materialised as `end + 1`.
#[test]
fn an_inclusive_range_reaches_its_last_element() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/an_inclusive_range_reaches_its_last_element-01.wzi"
    );
    let (walked, vm) = both(main_module(source), vec!["main.wzi".to_string()]);
    assert_eq!(walked.0, "3 1 6 0 3 5\n[20, 30] [20]\n", "{walked:?}");
    assert_eq!(walked.1, "", "it panicked: {}", walked.1);
    assert_eq!(vm, walked, "the backends disagree");
}

/// `Ord` on `Float` is numeric; signed zeros compare equal, so stable operations keep the first ([ADR-0069]).
#[test]
fn min_and_max_agree_with_less_than() {
    let source =
        include_str!("fixtures/embedded/programs/vm/min_and_max_agree_with_less_than-01.wzi");
    let output = agree("float order", source);
    assert_eq!(
        output,
        "false -0.0 -0.0\n\
         0.0 0.0\n\
         [-1.0, 0.0, -0.0, 1.0]\n\
         -0.0 -0.0 0.0 -1.5\n"
    );
}

/// spec/03: a map remembers its insertion order, and sorting keys for hashing must not make the sort observable.
#[test]
fn a_unit_pattern_matches_unit() {
    let source = include_str!("fixtures/embedded/programs/vm/a_unit_pattern_matches_unit-01.wzi");
    assert_eq!(
        agree("a unit pattern", source),
        "a unit value
a bound key
a matched key
"
    );
}

#[test]
fn a_map_used_as_a_key_keeps_its_order() {
    let source =
        include_str!("fixtures/embedded/programs/vm/a_map_used_as_a_key_keeps_its_order-01.wzi");
    // The order each was written in survives, and both spellings find the same entry.
    assert_eq!(
        agree("a map as a key", source),
        "[[\"b\": 1, \"a\": 2]: 7]\n[[\"a\": 2, \"b\": 1]: 9]\n7 7\n"
    );
}

#[test]
fn a_write_through_an_equal_map_key_stores_that_key() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/a_write_through_an_equal_map_key_stores_that_key-01.wzi"
    );
    assert_eq!(
        agree("a write through an equal key", source),
        "[[2: 2, 1: 1]: 4]
[[2: 2, 1: 1]: [5]]
[[2: 2, 1: 1]: P(v: 5)]
[[2: 2, 1: 1]: [0, 1]]
"
    );
    let missing = include_str!(
        "fixtures/embedded/programs/vm/a_write_through_an_equal_map_key_stores_that_key-02.wzi"
    );
    let (walked, vm) = both(main_module(missing), vec!["main.wzi".to_string()]);
    assert!(walked.1.contains("no value for this key"), "{walked:?}");
    assert_eq!(vm, walked, "the backends disagree");
    let out_of_bounds = include_str!(
        "fixtures/embedded/programs/vm/a_write_through_an_equal_map_key_stores_that_key-03.wzi"
    );
    let (walked, vm) = both(main_module(out_of_bounds), vec!["main.wzi".to_string()]);
    assert!(walked.1.contains("out of bounds"), "{walked:?}");
    assert_eq!(vm, walked, "the backends disagree");
}

/// `n == 0` is an ordinary length, while two slice bounds are positions the author picked in one sequence.
#[test]
fn an_empty_range_is_empty_and_a_backwards_slice_is_not() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/an_empty_range_is_empty_and_a_backwards_slice_is_not-01.wzi"
    );
    let (walked, vm) = both(main_module(source), vec!["main.wzi".to_string()]);
    assert_eq!(walked.0, "1 [] []\n", "{walked:?}");
    assert_eq!(vm, walked, "the backends disagree");

    let backwards = include_str!(
        "fixtures/embedded/programs/vm/an_empty_range_is_empty_and_a_backwards_slice_is_not-02.wzi"
    );
    let (walked, vm) = both(main_module(backwards), vec!["main.wzi".to_string()]);
    assert!(
        walked.1.contains("slice 3..1 is out of bounds"),
        "{walked:?}"
    );
    assert_eq!(vm, walked, "the backends disagree");
}

/// The tree walker builds the text by formatting and the VM by concatenating registers, so this runs on both.
#[test]
fn a_failed_comparison_shows_both_sides() {
    for (source, expected) in [
        ("assert 1 + 2 == 4", "assertion failed: 3 == 4"),
        ("assert \"abc\" == \"abd\"", "assertion failed: abc == abd"),
        (
            "assert [1, 2] == [1, 3]",
            "assertion failed: [1, 2] == [1, 3]",
        ),
        ("assert 5 < 3", "assertion failed: 5 < 3"),
        ("assert 2.5 >= 9.0", "assertion failed: 2.5 >= 9.0"),
        ("assert 1 != 1", "assertion failed: 1 != 1"),
        // Not a comparison, so there are no two sides.
        ("assert false", "assertion failed"),
        ("assert 1 == 2, \"one is not two\"", "one is not two"),
    ] {
        let program = format!(
            include_str!(
                "fixtures/embedded/templates/vm/a_failed_comparison_shows_both_sides-01.wzi"
            ),
            source = source
        );
        let (walked, vm) = both(
            vec![("main".to_string(), program.clone())],
            vec!["main.wzi".to_string()],
        );
        assert!(
            walked.1.starts_with(&format!("panic: {expected}")),
            "{source}: got {:?}",
            walked.1
        );
        assert_eq!(vm, walked, "the backends disagree on `{source}`");
    }
}

#[test]
fn showing_both_sides_evaluates_neither_twice() {
    let source = include_str!(
        "fixtures/embedded/programs/vm/showing_both_sides_evaluates_neither_twice-01.wzi"
    );
    let (walked, vm) = both(main_module(source), vec!["main.wzi".to_string()]);
    assert!(
        walked.1.starts_with("panic: assertion failed: 1 == 11"),
        "{walked:?}"
    );
    assert_eq!(vm, walked, "the backends disagree");
}

#[test]
fn a_bad_mutating_iteration_place_panics_at_the_place() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/vm/a_bad_mutating_iteration_place_panics_at_the_place-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/vm/a_bad_mutating_iteration_place_panics_at_the_place-02.wzi"
        ),
    ] {
        let (walked, vm) = both(main_module(source), vec!["main.wzi".to_string()]);
        assert!(walked.1.contains("main.wzi:3:21"), "{walked:?}");
        assert_eq!(vm, walked, "the backends disagree");
    }
}

#[test]
fn a_module_overload_selects_by_its_first_argument() {
    agree_ok(
        "module overload",
        include_str!(
            "fixtures/embedded/programs/vm/a_module_overload_selects_by_its_first_argument-01.wzi"
        ),
    );
}
