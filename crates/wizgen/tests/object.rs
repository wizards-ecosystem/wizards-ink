use std::path::Path;

use wizc::interp::ModuleUnit;
use wizc::project::{self, ModuleData};
use wizc::vm;

#[test]
fn an_executable_refuses_a_spawn_that_requires_the_vm_scheduler() {
    let program = mono("a_join_after_its_scope_exits_panics");
    let error = wizgen::object(&program, b"", wizgen::Target::LinuxMusl)
        .expect_err("an executable cannot schedule a task");
    assert!(
        error.lines().any(|line| line.ends_with(": Spawn")),
        "{error}"
    );
}

fn mono(name: &str) -> wizir::code::Program {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../wizc/tests/programs/core")
        .join(format!("{name}.wzi"));
    let source = std::fs::read_to_string(&path).expect("corpus source");
    let modules = vec![project::analyze_source("main", "main.wzi", source).expect("parses")];
    let modules = project::with_prelude(modules).expect("prelude");
    let checked = project::check_modules(&modules, 0).expect("checks");
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(ModuleData::unit).collect();
    vm::compile_mono(&checked, &units).expect("mono image")
}

#[test]
fn a_program_builds_to_identical_object_bytes_twice() {
    let emit = || {
        let program = mono("scalar_loops_and_calls_build_ahead_of_time");
        wizgen::object(&program, b"launch", wizgen::Target::LinuxMusl)
            .expect("the program compiles")
    };
    assert!(emit() == emit(), "rebuilding changes the object bytes");
}
