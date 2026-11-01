use std::process::Command;
use std::time::{Duration, Instant};

use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::vm;

const CHILD: &str = "WIZC_CONST_STACK_CHILD";
const CHAIN_LEN: usize = 20_000;

type Run = (Result<(), String>, Vec<u8>);

fn chain(cycle: bool) -> String {
    let mut source = String::with_capacity(CHAIN_LEN * 70);
    for index in 0..CHAIN_LEN - 1 {
        if cycle {
            source.push_str(&format!(
                include_str!(
                    "fixtures/embedded/templates/const_stack/long_constant_graphs_are_stack_safe-06.wzi"
                ),
                index,
                index + 1
            ));
        } else {
            source.push_str(&format!(
                include_str!(
                    "fixtures/embedded/templates/const_stack/long_constant_graphs_are_stack_safe-01.wzi"
                ),
                index,
                index + 1
            ));
        }
    }
    if cycle {
        source.push_str(&format!(
            include_str!(
                "fixtures/embedded/templates/const_stack/long_constant_graphs_are_stack_safe-02.wzi"
            ),
            CHAIN_LEN - 1
        ));
    } else {
        source.push_str(&format!(
            include_str!(
                "fixtures/embedded/templates/const_stack/long_constant_graphs_are_stack_safe-03.wzi"
            ),
            CHAIN_LEN - 1
        ));
        for index in (0..CHAIN_LEN).rev() {
            source.push_str(&format!(
                include_str!(
                    "fixtures/embedded/templates/const_stack/long_constant_graphs_are_stack_safe-04.wzi"
                ),
                index
            ));
        }
        source.push_str(include_str!(
            "fixtures/embedded/templates/const_stack/long_constant_graphs_are_stack_safe-05.wzi"
        ));
    }
    source
}

fn scheduler_chain() -> String {
    let mut source = String::with_capacity(CHAIN_LEN * 20);
    for index in 0..CHAIN_LEN - 1 {
        source.push_str(&format!(
            include_str!(
                "fixtures/embedded/templates/const_stack/long_constant_graphs_are_stack_safe-06.wzi"
            ),
            index,
            index + 1
        ));
    }
    source.push_str(&format!(
        include_str!(
            "fixtures/embedded/templates/const_stack/constant_evaluation_is_one_scheduler_turn-01.wzi"
        ),
        CHAIN_LEN - 1
    ));
    source.push_str(include_str!(
        "fixtures/embedded/templates/const_stack/constant_evaluation_is_one_scheduler_turn-02.wzi"
    ));
    source
}

fn shared_failed_chain() -> String {
    let mut source = String::with_capacity(CHAIN_LEN * 70);
    for index in 0..CHAIN_LEN - 1 {
        source.push_str(&format!(
            include_str!(
                "fixtures/embedded/templates/const_stack/shared_failed_constant_cores_stay_linear-01.wzi"
            ),
            index,
            index + 1
        ));
    }
    source.push_str(&format!(
        include_str!(
            "fixtures/embedded/templates/const_stack/shared_failed_constant_cores_stay_linear-02.wzi"
        ),
        CHAIN_LEN - 1
    ));
    for index in 0..CHAIN_LEN {
        source.push_str(&format!(
            include_str!(
                "fixtures/embedded/templates/const_stack/shared_failed_constant_cores_stay_linear-03.wzi"
            ),
            index
        ));
    }
    source.push_str(include_str!(
        "fixtures/embedded/templates/const_stack/shared_failed_constant_cores_stay_linear-04.wzi"
    ));
    for index in 0..CHAIN_LEN {
        source.push_str(&format!(
            include_str!(
                "fixtures/embedded/templates/const_stack/shared_failed_constant_cores_stay_linear-05.wzi"
            ),
            index
        ));
    }
    source.push_str(include_str!(
        "fixtures/embedded/templates/const_stack/shared_failed_constant_cores_stay_linear-06.wzi"
    ));
    source
}

fn analyzed(source: String) -> Vec<ModuleData> {
    project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source).unwrap(),
    ])
    .unwrap()
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|module| module.unit()).collect()
}

fn both_runs(source: &str) -> (Run, Run) {
    let modules = analyzed(source.to_string());
    for module in &modules {
        assert!(
            module.syntax_diagnostics().is_empty(),
            "{}: {:?}",
            module.name,
            module.syntax_diagnostics()
        );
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
    let mut walked = Vec::new();
    let walk = interp::run_main(
        &checked,
        &units,
        vec!["main.wzi".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut walked,
    );
    let mut compiled = Vec::new();
    let compile = vm::run_main(
        &checked,
        &units,
        vec!["main.wzi".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut compiled,
    );
    ((walk, walked), (compile, compiled))
}

fn exercise() {
    let modules = analyzed(chain(false));
    for module in &modules {
        assert!(
            module.syntax_diagnostics().is_empty(),
            "{}: {:?}",
            module.name,
            module.syntax_diagnostics()
        );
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

    let mut walked = Vec::new();
    // The runtime has no work meter; a superlinear walk of this width takes minutes.
    let started = Instant::now();
    interp::run_main(
        &checked,
        &units,
        vec!["main.wzi".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut walked,
    )
    .expect("tree-walker runs the constant chain");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(10),
        "tree-walking a wide constant initializer took {elapsed:?}"
    );
    assert_eq!(walked, b"20000 true false\n");

    let mut compiled = Vec::new();
    vm::run_main(
        &checked,
        &units,
        vec!["main.wzi".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut compiled,
    )
    .expect("VM runs the constant chain");
    assert_eq!(compiled, walked);

    let modules = analyzed(chain(true));
    for module in &modules {
        assert!(
            module.syntax_diagnostics().is_empty(),
            "{}: {:?}",
            module.name,
            module.syntax_diagnostics()
        );
    }
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked
            .module_tables()
            .iter()
            .flat_map(|tables| &tables.diagnostics)
            .any(|diagnostic| diagnostic.code == "const-cycle"),
        "the long cycle must be diagnosed"
    );
}

fn exercise_shared_failure() {
    let modules = analyzed(shared_failed_chain());
    assert!(modules[0].syntax_diagnostics().is_empty());
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(checked.module_tables()[0].diagnostics.is_empty());
    let units = units(&modules);

    let mut walked = Vec::new();
    // The runtime has no work meter; a superlinear walk of this width takes minutes.
    let started = Instant::now();
    interp::run_main(
        &checked,
        &units,
        vec!["main.wzi".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut walked,
    )
    .expect("lazy parents do not surface their shared failure");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(10),
        "tree-walking shared failed constant plans took {elapsed:?}"
    );
    assert_eq!(walked, b"20000\n");

    let mut compiled = Vec::new();
    vm::run_main(
        &checked,
        &units,
        vec!["main.wzi".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut compiled,
    )
    .expect("VM keeps the same lazy result");
    assert_eq!(compiled, walked);
}

fn on_small_stack(name: &str, exercise: fn()) {
    if std::env::var_os(CHILD).is_some() {
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(exercise)
            .expect("1 MiB worker thread")
            .join()
            .expect("constant graph work fits a 1 MiB host stack");
        return;
    }

    let output = Command::new(std::env::current_exe().expect("test executable"))
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .output()
        .expect("constant stack subprocess");
    assert!(
        output.status.success(),
        "constant stack subprocess failed\n--- stdout\n{}\n--- stderr\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn long_constant_graphs_are_stack_safe() {
    on_small_stack("long_constant_graphs_are_stack_safe", exercise);
}

#[test]
fn shared_failed_constant_cores_stay_linear() {
    on_small_stack(
        "shared_failed_constant_cores_stay_linear",
        exercise_shared_failure,
    );
}

#[test]
fn qualified_constant_edges_participate_in_cycle_checks() {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "left",
            "left.wzi",
            include_str!(
                "fixtures/embedded/programs/const_stack/qualified_constant_edges_participate_in_cycle_checks-01.wzi"
            )
            .to_string(),
        ).unwrap(),
        project::analyze_source(
            "right",
            "right.wzi",
            include_str!(
                "fixtures/embedded/programs/const_stack/qualified_constant_edges_participate_in_cycle_checks-02.wzi"
            )
            .to_string(),
        ).unwrap(),
    ]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked
            .module_tables()
            .iter()
            .flat_map(|tables| &tables.diagnostics)
            .any(|diagnostic| diagnostic.code == "const-cycle")
    );
}

#[test]
fn an_acyclic_dependent_is_not_blamed_for_a_constant_cycle() {
    let modules = analyzed(
        include_str!(
            "fixtures/embedded/programs/const_stack/an_acyclic_dependent_is_not_blamed_for_a_constant_cycle-01.wzi"
        )
        .to_string(),
    );
    let checked = project::check_modules(&modules, 0).unwrap();
    let cycles: Vec<_> = checked
        .module_tables()
        .iter()
        .flat_map(|tables| &tables.diagnostics)
        .filter(|diagnostic| diagnostic.code == "const-cycle")
        .collect();
    assert_eq!(cycles.len(), 1, "{cycles:?}");
    assert!(cycles[0].message.starts_with("`loop_a` depends on itself"));
}

#[test]
fn lazy_constant_edges_only_trap_when_demanded() {
    let ((walk, walked), (compile, compiled)) = both_runs(include_str!(
        "fixtures/embedded/programs/const_stack/lazy_constant_edges_only_trap_when_demanded-01.wzi"
    ));
    assert_eq!(walked, b"false true 7\n");
    assert_eq!(compiled, walked);
    let walk = walk.expect_err("the demanded constant traps");
    let compile = compile.expect_err("the demanded constant traps");
    assert_eq!(compile, walk);
    assert_eq!(walk.matches("panic: division by zero").count(), 1, "{walk}");
    assert!(walk.contains("main.wzi:3"), "{walk}");
    assert!(walk.contains("in demand at"), "{walk}");
    assert!(!walk.contains("in warm at"), "{walk}");
}

#[test]
fn constructors_and_collections_keep_first_trap_source_order() {
    let ((walk, walked), (compile, compiled)) = both_runs(include_str!(
        "fixtures/embedded/programs/const_stack/constructors_and_collections_keep_first_trap_source_order-01.wzi"
    ));
    assert!(walked.is_empty());
    assert_eq!(compiled, walked);
    let walk = walk.expect_err("the first constructor argument traps");
    let compile = compile.expect_err("the first constructor argument traps");
    assert_eq!(compile, walk);
    assert_eq!(walk.matches("panic: division by zero").count(), 1, "{walk}");
    assert!(walk.contains("main.wzi:6"), "{walk}");
    assert!(!walk.contains("main.wzi:8"), "{walk}");
}

#[test]
fn vm_constant_evaluation_is_one_scheduler_turn() {
    let modules = analyzed(scheduler_chain());
    assert!(modules[0].syntax_diagnostics().is_empty());
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(checked.module_tables()[0].diagnostics.is_empty());
    let units = units(&modules);
    let mut printed = Vec::new();
    vm::run_main(
        &checked,
        &units,
        vec!["main.wzi".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut printed,
    )
    .expect("constant evaluation does not yield to a ready child");
    assert_eq!(printed, b"true\nchild\n");
}
