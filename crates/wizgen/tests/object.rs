use std::path::Path;

use wizc::interp::ModuleUnit;
use wizc::project::{self, ModuleData};
use wizc::vm;
use wizexec::authority::{Launch, record::LaunchRecord};

fn launch(program: &wizir::code::Program) -> LaunchRecord {
    LaunchRecord {
        launch: Launch::unflagged_for(program),
        profile: wizexec::execution::ExecutionProfile::default(),
    }
}

#[test]
fn a_scheduled_program_must_fit_the_embedded_image() {
    let mut program = mono("concurrency/a_task_list_uses_ordinary_list_storage");
    let target = wizgen::Target::LinuxMusl;
    wizgen::object(&program, &launch(&program), target)
        .expect("spawn and join compile to native code");
    program.bodies[0].registers = wizir::image::MAX_BODY_REGISTERS + 1;
    assert!(matches!(
        wizir::image::encode(&program),
        Err(wizir::image::ImageError::Unrepresentable(_))
    ));
    assert!(wizgen::object(&program, &launch(&program), target).is_err());
}

fn mono(name: &str) -> wizir::code::Program {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../wizc/tests/programs")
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
        let program = mono("core/scalar_loops_and_calls_build_ahead_of_time");
        wizgen::object(&program, &launch(&program), wizgen::Target::LinuxMusl)
            .expect("the program compiles")
    };
    assert!(emit() == emit(), "rebuilding changes the object bytes");
}
