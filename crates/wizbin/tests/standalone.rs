//! The runtime half of an executable without a linker: each program's mono image is compiled by the JIT, laid
//! out in the three symbols an object carries, and run by `wizbin` with no VM; stdout, stderr and the exit status
//! must be the VM's.

use std::io::Write;
use std::path::Path;

use wizbin::layout::Embedded;
use wizc::authority::CheckedLaunch;
use wizc::interp::ModuleUnit;
use wizc::project;
use wizexec::authority::Launch;
use wizexec::authority::record::LaunchRecord;
use wizexec::execution::ExecutionProfile;
use wizexec::native::{CompiledProgram, facts};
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
    let native = wizgen::compile(&mono).expect("the mono image lowers");
    let image = wizir::image::encode(&mono).expect("the mono image encodes");
    let record = LaunchRecord { launch, profile }
        .encode()
        .expect("the launch has a record");
    let (table, image, record) = (entry_table(&native), prefixed(&image), prefixed(&record));
    // SAFETY: the three buffers are laid out as the symbols are, 8-byte aligned, and outlive the run; every
    // entry is `native`'s code for the image's bodies, which stays executable while `native` lives.
    let embedded = unsafe { Embedded::read(table.as_ptr(), image.as_ptr(), record.as_ptr()) }
        .expect("the symbols read");
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = wizbin::run(&embedded, args, &mut stdout, &mut stderr);
    drop(native);
    let executable = Ran {
        stdout: String::from_utf8(stdout).expect("UTF-8 stdout"),
        stderr: String::from_utf8(stderr).expect("UTF-8 stderr"),
        code,
    };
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

/// `wizzy_entries` as an object lays it out: the body count, one code address per body, the facts.
fn entry_table(native: &CompiledProgram) -> Vec<u64> {
    let (entries, parts) = native.table();
    let mut words = vec![entries.len() as u64];
    words.extend(
        entries
            .iter()
            .map(|entry| entry.map_or(0, |entry| entry as usize as u64)),
    );
    words.extend(prefixed(&facts::encode(&parts).expect("the facts encode")));
    words
}

/// A length-prefixed symbol.
fn prefixed(bytes: &[u8]) -> Vec<u64> {
    let mut words = vec![bytes.len() as u64];
    words.extend(words_of(bytes));
    words
}

fn words_of(bytes: &[u8]) -> impl Iterator<Item = u64> + '_ {
    bytes.chunks(8).map(|chunk| {
        let mut word = [0; 8];
        word[..chunk.len()].copy_from_slice(chunk);
        u64::from_le_bytes(word)
    })
}
