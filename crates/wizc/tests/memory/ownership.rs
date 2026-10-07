use wizc::memory::RuntimeCounters;
use wizc::{interp, vm};

fn counted(source: String, tree: bool) -> (String, RuntimeCounters) {
    std::thread::spawn(move || {
        let session = super::session(&source);
        let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
        let program = vm::compile(&session.checked, &units).expect("counter fixture compiles");
        let mut output = Vec::new();
        wizc::memory::reset_runtime_counters();
        let result = if tree {
            interp::run_main(
                &session.checked,
                &units,
                Vec::new(),
                interp::eval::TEST_SEED,
                &mut output,
            )
        } else {
            let mut stderr = Vec::new();
            let mut driver = wizc::runtime::ProductionDriver::new(
                Vec::new(),
                interp::eval::TEST_SEED,
                &mut output,
                &mut stderr,
            );
            let mut machine = vm::Vm::new(&program, &session.checked, &mut driver)
                .expect("program matches its check");
            machine
                .call_named_fn(session.checked.main_fn().expect("fixture main"))
                .map(|_| ())
                .map_err(|panic| panic.message)
        };
        let counters = wizc::memory::runtime_counters();
        wizc::memory::stop_runtime_counters();
        result.expect("counter fixture runs");
        assert_eq!(counters.live, 0);
        assert_eq!(counters.allocations, counters.logical_frees);
        (String::from_utf8(output).expect("utf-8"), counters)
    })
    .join()
    .expect("counter worker finishes")
}

fn linear_traffic(template: &str, expected: impl Fn(u64) -> String) {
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
    linear_traffic(
        include_str!("../fixtures/embedded/templates/memory/copy_stack-01.wzi"),
        |count| format!("{count} {} 0\n", count * (count + 1) / 2),
    );
}

#[test]
fn closures_inherit_copy_and_data_bounds_for_ownership_classes() {
    linear_traffic(
        include_str!("../fixtures/embedded/templates/memory/copy_closures-01.wzi"),
        |count| format!("{}\n", 2 * count * (count - 1)),
    );
}

#[test]
fn an_intentional_alias_still_copies_without_changing_its_snapshot() {
    let source = include_str!("../fixtures/embedded/programs/memory/alias_then_unique_pop-01.wzi");
    for tree in [true, false] {
        let (output, counters) = counted(source.to_string(), tree);
        assert_eq!(output, "3 1\n");
        assert_eq!(counters.cow_clones, 1, "tree={tree}: {counters:?}");
    }
}

#[test]
fn compiled_defaults_use_the_callee_generic_owner() {
    let source = include_str!("../fixtures/embedded/programs/memory/generic_default_bounds-01.wzi");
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
