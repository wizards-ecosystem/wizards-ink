use wizc::memory::RuntimeCounters;
use wizc::{interp, vm};

const BACKENDS: &[Backend] = &[
    Backend::Tree,
    Backend::Vm,
    #[cfg(not(target_family = "wasm"))]
    Backend::Native,
];

#[derive(Clone, Copy, Debug)]
enum Backend {
    Tree,
    Vm,
    #[cfg(not(target_family = "wasm"))]
    Native,
}

fn observed(source: String, backend: Backend) -> (String, Option<String>, RuntimeCounters) {
    observed_at_depth(
        source,
        backend,
        wizc::execution::ExecutionOptions::DEFAULT_MAX_CALL_DEPTH,
    )
}

fn observed_at_depth(
    source: String,
    backend: Backend,
    max_call_depth: u32,
) -> (String, Option<String>, RuntimeCounters) {
    std::thread::spawn(move || {
        let profile = wizc::execution::ExecutionOptions { max_call_depth }
            .validate()
            .expect("valid fixture depth");
        let session = super::session(&source);
        let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
        let program = vm::compile(&session.checked, &units).expect("counter fixture compiles");
        #[cfg(not(target_family = "wasm"))]
        let native = matches!(backend, Backend::Native).then(|| {
            wizc::native::NativeProgram::compile(&program).expect("fixture compiles natively")
        });
        let mut output = Vec::new();
        wizc::memory::reset_runtime_counters();
        #[cfg(not(target_family = "wasm"))]
        wizc::native::reset_transitions();
        let mut stderr = Vec::new();
        let result = {
            let mut driver = wizc::runtime::ProductionDriver::new(
                Vec::new(),
                interp::eval::TEST_SEED,
                &mut output,
                &mut stderr,
            );
            match backend {
                Backend::Tree => {
                    let outcome = interp::run_main_with_profile(
                        &session.checked,
                        &units,
                        &wizc::authority::Launch::unflagged(&session.checked),
                        &mut driver,
                        profile,
                    );
                    assert!(outcome.entry_error.is_none(), "{outcome:?}");
                    assert!(outcome.configuration_error.is_none(), "{outcome:?}");
                    outcome.failure.map_or(Ok(()), Err)
                }
                _ => {
                    let machine = match backend {
                        #[cfg(not(target_family = "wasm"))]
                        Backend::Native => vm::Vm::new_native_with_profile(
                            &program,
                            &session.checked,
                            &mut driver,
                            native.as_ref().unwrap(),
                            profile,
                        ),
                        _ => vm::Vm::new_with_profile(
                            &program,
                            &session.checked,
                            &mut driver,
                            profile,
                        ),
                    };
                    machine
                        .expect("program matches its check")
                        .call_named_fn(session.checked.main_fn().expect("fixture main"))
                        .map(|_| ())
                        .map_err(|panic| interp::render_panic(&panic, &units))
                }
            }
        };
        let counters = wizc::memory::runtime_counters();
        wizc::memory::stop_runtime_counters();
        #[cfg(not(target_family = "wasm"))]
        if matches!(backend, Backend::Native) {
            let transitions = wizc::native::transitions();
            assert!(
                transitions.region_starts + transitions.closure_starts > 0,
                "no native execution: {transitions:?}"
            );
        }
        assert_eq!(counters.live, 0, "{backend:?}: {counters:?}");
        assert_eq!(counters.deferred, 0, "{backend:?}: {counters:?}");
        assert_eq!(
            counters.allocations, counters.logical_frees,
            "{backend:?}: {counters:?}"
        );
        (
            String::from_utf8(output).expect("utf-8"),
            result.err(),
            counters,
        )
    })
    .join()
    .expect("counter worker finishes")
}

fn counted(source: String, tree: bool) -> (String, RuntimeCounters) {
    let backend = if tree { Backend::Tree } else { Backend::Vm };
    let (output, failure, counters) = observed(source, backend);
    assert!(failure.is_none(), "{failure:?}");
    (output, counters)
}

fn assert_linear_traffic(template: &str, expected: impl Fn(u64) -> String) {
    for tree in [true, false] {
        let counters: Vec<_> = [64, 128, 256]
            .into_iter()
            .map(|count| {
                let source = template.replace("__COUNT__", &count.to_string());
                let (output, counters) = counted(source, tree);
                assert_eq!(output, expected(count));
                assert_eq!(counters.cow_clones, 0, "tree={tree}: {counters:?}");
                counters
            })
            .collect();
        assert_eq!(
            counters[2].retains - counters[1].retains,
            2 * (counters[1].retains - counters[0].retains),
            "tree={tree}: {counters:?}"
        );
        assert_eq!(
            counters[2].allocations - counters[1].allocations,
            2 * (counters[1].allocations - counters[0].allocations),
            "tree={tree}: {counters:?}"
        );
    }
}

#[test]
fn unique_stack_operations_keep_linear_heap_traffic() {
    assert_linear_traffic(
        include_str!("../fixtures/embedded/templates/memory/copy_stack-01.wzi"),
        |count| format!("{count} {} 0\n", count * (count + 1) / 2),
    );
}

#[test]
fn closures_inherit_copy_and_data_bounds_for_ownership_classes() {
    assert_linear_traffic(
        include_str!("../fixtures/embedded/templates/memory/copy_closures-01.wzi"),
        |count| format!("{}\n", 2 * count * (count - 1)),
    );
}

#[test]
fn an_intentional_alias_still_copies_without_changing_its_snapshot() {
    let source = include_str!(
        "../fixtures/embedded/programs/memory/an_intentional_alias_still_copies_without_changing_its_snapshot-01.wzi"
    );
    for tree in [true, false] {
        let (output, counters) = counted(source.to_string(), tree);
        assert_eq!(output, "3 1\n");
        assert_eq!(counters.cow_clones, 1, "tree={tree}: {counters:?}");
    }
}

#[test]
fn compiled_defaults_use_the_callee_generic_owner() {
    let source = include_str!(
        "../fixtures/embedded/programs/memory/compiled_defaults_use_the_callee_generic_owner-01.wzi"
    );
    let session = super::session(source);
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&session.checked, &units).expect("default fixture compiles");
    let defaults: Vec<_> = program
        .bodies()
        .iter()
        .filter(|body| body.name == "default")
        .collect();
    assert_eq!(defaults.len(), 1);
    assert!(
        defaults[0]
            .result_ownership
            .iter()
            .all(|class| *class != vm::code::OwnershipClass::Linear)
    );
    for tree in [true, false] {
        let (output, _) = counted(source.to_string(), tree);
        assert_eq!(output, "closed unused\n0\n");
    }
}

#[test]
fn ordinary_snapshots_and_normal_cleanup_match_independent_values() {
    let template =
        include_str!("../fixtures/embedded/templates/memory_oracle/snapshot_cleanup-01.wzi");
    let cases = [
        (false, 0, "[[201, 202], [30, 40]]"),
        (false, 1, "[[10, 20], [201, 202]]"),
        (true, 0, "[[101, 102], [30, 40]]"),
        (true, 1, "[[10, 20], [101, 102]]"),
    ];
    for (flag, index, updated) in cases {
        let source = template
            .replace("__FLAG__", &flag.to_string())
            .replace("__INDEX__", &index.to_string());
        let expected = format!("closed second\nclosed first\n[[10, 20], [30, 40]] {updated}\n");
        for tree in [true, false] {
            let (output, counters) = counted(source.clone(), tree);
            assert_eq!(output, expected, "flag={flag}, index={index}, tree={tree}");
            assert_eq!(counters.pooled, 0, "{counters:?}");
            assert_eq!(
                counters.system_allocations, counters.system_frees,
                "{counters:?}"
            );
        }
    }
}

#[test]
fn indexed_and_keyed_pushes_keep_unique_storage() {
    for template in [
        include_str!("../fixtures/embedded/templates/memory/indexed_place_push-01.wzi"),
        include_str!("../fixtures/embedded/templates/memory/keyed_place_push-01.wzi"),
    ] {
        for &backend in BACKENDS {
            for count in [64, 128] {
                let (output, failure, counters) =
                    observed(template.replace("__COUNT__", &count.to_string()), backend);
                assert!(failure.is_none(), "{backend:?}: {failure:?}");
                assert_eq!(output, format!("{count}\n"), "{backend:?}");
                assert_eq!(counters.cow_clones, 0, "{backend:?}: {counters:?}");
            }
        }
    }
}

#[test]
fn indexed_and_keyed_mutation_preserve_outer_and_inner_snapshots() {
    let source = include_str!(
        "../fixtures/embedded/programs/memory/indexed_and_keyed_mutation_preserve_outer_and_inner_snapshots-01.wzi"
    );
    for &backend in BACKENDS {
        let (output, failure, counters) = observed(source.to_string(), backend);
        assert!(failure.is_none(), "{backend:?}: {failure:?}");
        assert_eq!(output, "[[1]] [1] [[1, 2]] [1, 3] [1, 9]\n");
        assert!(counters.cow_clones > 0, "{backend:?}: {counters:?}");
    }
}

#[test]
fn a_panic_retires_taken_indexed_and_keyed_arguments() {
    let source = include_str!(
        "../fixtures/embedded/programs/memory/a_panic_retires_taken_indexed_and_keyed_arguments-01.wzi"
    );
    for keyed in [false, true] {
        let source = source.replace("let keyed = false", &format!("let keyed = {keyed}"));
        for &backend in BACKENDS {
            let (output, failure, _) = observed(source.clone(), backend);
            assert_eq!(output, "closed callee\nclosed caller\n", "{backend:?}");
            assert!(failure.unwrap().starts_with("panic: indexed place failed"));
        }
    }
}

#[test]
fn cancellation_retires_taken_indexed_and_keyed_arguments() {
    let source = include_str!(
        "../fixtures/embedded/programs/memory/cancellation_retires_taken_indexed_and_keyed_arguments-01.wzi"
    );
    for keyed in [false, true] {
        let source = source.replace("let keyed = false", &format!("let keyed = {keyed}"));
        for &backend in BACKENDS
            .iter()
            .filter(|backend| !matches!(backend, Backend::Tree))
        {
            let (output, failure, _) = observed(source.clone(), backend);
            assert_eq!(output, "closed callee\nclosed worker\n", "{backend:?}");
            assert!(failure.unwrap().starts_with("panic: child failed"));
        }
    }
}

#[test]
fn depth_refusal_retires_taken_indexed_and_keyed_arguments() {
    let source = include_str!(
        "../fixtures/embedded/programs/memory/a_panic_retires_taken_indexed_and_keyed_arguments-01.wzi"
    );
    for keyed in [false, true] {
        let source = source.replace("let keyed = false", &format!("let keyed = {keyed}"));
        for &backend in BACKENDS {
            let (output, failure, _) = observed_at_depth(source.clone(), backend, 1);
            assert_eq!(output, "closed caller\n", "{backend:?}");
            let failure = failure.expect("the callee is refused before its body");
            assert!(failure.contains("call-depth"), "{backend:?}: {failure}");
            assert!(
                !failure.contains("indexed place failed"),
                "{backend:?}: {failure}"
            );
        }
    }
}
