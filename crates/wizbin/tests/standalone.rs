//! The runtime half of an executable without a linker: each program's mono image is lowered as an executable's is,
//! loaded in process, and run by `wizbin` with no VM; stdout, stderr and the exit status must be the VM's.

use std::io::Write;
use std::path::Path;

use wizc::authority::CheckedLaunch;
use wizc::interp::ModuleUnit;
use wizc::project;
use wizexec::authority::Launch;
use wizexec::authority::record::LaunchRecord;
use wizexec::execution::ExecutionProfile;
use wizexec::runtime::ProductionDriver;

const SEED: u64 = 1;

#[derive(PartialEq, Eq, Debug)]
struct Ran {
    stdout: String,
    stderr: String,
    code: u8,
}

#[test]
fn an_executable_runs_main_as_the_vm_does() {
    for (path, code) in [
        ("tests/programs/mandelbrot.wzi", 0),
        ("tests/programs/bounce.wzi", 0),
        ("tests/programs/towers.wzi", 0),
        ("tests/programs/overflow.wzi", 1),
        ("tests/programs/narrow.wzi", 1),
        ("tests/programs/text.wzi", 1),
        ("tests/programs/inout.wzi", 0),
        (
            "../wizc/tests/programs/core/an_entry_error_is_the_programs_outcome.wzi",
            1,
        ),
        (
            "../wizc/tests/programs/core/a_failed_assert_deep_in_compiled_calls_releases_what_each_frame_holds.wzi",
            1,
        ),
        (
            "../wizc/tests/programs/core/a_panic_through_compiled_calls_releases_what_each_caller_holds.wzi",
            1,
        ),
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
        let source = std::fs::read_to_string(&path).expect("the program is readable");
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("a program is a named file")
            .to_string();
        let file = name.clone();
        let (vm, executable) = std::thread::spawn(move || both(&file, source))
            .join()
            .expect("the run finishes");
        assert_eq!(vm.code, code, "{name} on the VM: {vm:?}");
        assert_eq!(executable, vm, "{name} as an executable");
    }
}

fn both(path: &str, source: String) -> (Ran, Ran) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", path, source).expect("the program parses"),
    ])
    .expect("the prelude loads");
    let checked = project::check_modules(&modules, 0).expect("the program checks");
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();
    let launch = Launch::unflagged(&checked, &units).unwrap();
    let profile = ExecutionProfile::default();
    let args = vec![path.to_string()];

    let vm = reported(|stdout, stderr| {
        let mut driver = ProductionDriver::new(args.clone(), SEED, stdout, stderr);
        let outcome =
            wizc::vm::run_main_with_profile(&checked, &units, &launch, &mut driver, profile);
        (outcome.code, outcome.entry_error, outcome.failure)
    });

    let mono = wizc::vm::compile_mono(&checked, &units).expect("the mono image compiles");
    let record = LaunchRecord {
        launch: Launch::unflagged_for(&mono),
        profile,
    };
    let native = wizgen::load(&mono, &record).expect("the mono image lowers");
    let executable = reported(|stdout, stderr| {
        let mut driver = ProductionDriver::new(args, SEED, stdout, stderr);
        let (program, code, record) = native.run_inputs();
        let outcome = wizbin::run_program::<wizbin::Core>(program, code, record, &mut driver);
        (outcome.code, outcome.entry_error, outcome.failure)
    });
    (vm, executable)
}

/// A VM run reported as `wzi run` reports it: the entry's error, then the failure, on stderr.
fn reported(
    run: impl FnOnce(&mut dyn Write, &mut dyn Write) -> (u8, Option<String>, Option<String>),
) -> Ran {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let (code, entry_error, failure) = run(&mut stdout, &mut stderr);
    if let Some(error) = entry_error {
        writeln!(stderr, "{error}").expect("a Vec accepts every write");
    }
    if let Some(failure) = failure {
        write!(stderr, "{failure}").expect("a Vec accepts every write");
    }
    Ran {
        stdout: String::from_utf8(stdout).expect("UTF-8 stdout"),
        stderr: String::from_utf8(stderr).expect("UTF-8 stderr"),
        code,
    }
}
