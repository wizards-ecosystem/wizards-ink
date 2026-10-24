//! `Bytes` (G-049, ADR-0134): one meaning on every backend, O(1) slices whose
//! retained storage and copy-on-write separation are counted and explained,
//! byte file I/O, checked UTF-8, task sends and native fallback.

use wizc::api::Session;
use wizc::memory::RuntimeCounters;
use wizc::runtime::{RuntimeDriver, ScriptedFault, SimulationDriver};
use wizc::{interp, project, vm};

#[path = "support/backends.rs"]
mod backends;

fn session(source: &str) -> Session {
    let modules = vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
    Session::from_modules(modules, 0).unwrap()
}

/// The VM's output and the runtime counters of the run.
fn counted(source: &str) -> (String, RuntimeCounters) {
    let source = source.to_owned();
    std::thread::spawn(move || {
        let session = session(&source);
        let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
        let mut output = Vec::new();
        wizc::memory::reset_runtime_counters();
        vm::run_main(
            &session.checked,
            &units,
            vec!["main.wzi".to_string()],
            interp::eval::TEST_SEED,
            &mut output,
        )
        .expect("the program runs");
        let counters = wizc::memory::runtime_counters();
        wizc::memory::stop_runtime_counters();
        (String::from_utf8(output).unwrap(), counters)
    })
    .join()
    .expect("the run finishes")
}

/// Every `explain-memory` decision of one kind, by its source text.
fn decisions(source: &str, kind: &str) -> Vec<(String, Option<&'static str>)> {
    let session = session(source);
    wizc::memory::explain(&session)
        .expect("the program compiles")
        .iter()
        .flat_map(|entry| entry.decisions.clone())
        .filter(|decision| decision.kind == kind)
        .map(|decision| (decision.place, decision.crossing))
        .collect()
}

#[test]
fn bytes_mean_the_same_on_every_backend() {
    backends::assert_everywhere(
        include_str!(
            "fixtures/embedded/programs/bytes/bytes_mean_the_same_on_every_backend-01.wzi"
        ),
        "78\n\
         Bytes[ff fe fe ff ff fe 34 12 12 34]\n\
         Some(-2) Some(-2) Some(-2)\n\
         Some(4660) Some(4660) Some(13330)\n\
         Some(-123456789) Some(3735928559) Some(4022250974)\n\
         Some(-1) Some(72623859790382856) Some(578437695752307201)\n\
         Some(-170141183460469231731687303715884105728) Some(340282366920938463463374607431768211455)\n\
         Some(1.5) Some(-0.25)\n\
         None None Some(0) None\n\
         Bytes[07] Some(52651) Some(-1.0)\n\
         Bytes[ff] Some(4660) false false\n\
         1018\n\
         Bytes[63 61 66 c3 a9 20 f0 9f 98 80] 10 10\n\
         Ok(\"caf\u{e9} \u{1f600}\") Err(Utf8Error(at: 3)) Ok(\"\u{e9}\")\n\
         invalid at 0\n\
         Ok(\"\u{1f600}\") Ok(\"\")\n\
         1 [Bytes[63 61 66]: 2]\n\
         Some(57005) Bytes[]\n",
        None,
    );
}

#[test]
fn out_of_range_bytes_trap_alike() {
    for (source, message, line) in [
        (
            include_str!("fixtures/embedded/programs/bytes/out_of_range_bytes_trap_alike-01.wzi"),
            "index 1 is out of bounds (length 1)",
            4,
        ),
        (
            include_str!("fixtures/embedded/programs/bytes/out_of_range_bytes_trap_alike-02.wzi"),
            "write of 2 bytes at 3 is out of bounds (length 4)",
            4,
        ),
        (
            include_str!("fixtures/embedded/programs/bytes/out_of_range_bytes_trap_alike-03.wzi"),
            "slice 1..3 is out of bounds (length 2)",
            5,
        ),
        (
            include_str!("fixtures/embedded/programs/bytes/out_of_range_bytes_trap_alike-04.wzi"),
            "index -1 is out of bounds (length 1)",
            4,
        ),
    ] {
        backends::traps_everywhere(source, message, line);
    }
}

/// The COW twins: the same writes, to storage nothing else holds and to
/// storage a second binding still reads. Values agree; only the cost differs.
#[test]
fn a_write_separates_only_shared_storage() {
    let unique_source = include_str!(
        "fixtures/embedded/programs/bytes/a_write_separates_only_shared_storage-01.wzi"
    );
    let shared_source = include_str!(
        "fixtures/embedded/programs/bytes/a_write_separates_only_shared_storage-02.wzi"
    );
    let written = "505971 Bytes[09 01 02 03 de ad be ef]\n";
    backends::assert_everywhere(unique_source, written, None);
    backends::assert_everywhere(
        shared_source,
        &format!("{written}505160 Bytes[00 01 02 03 04 05 06 07]\n"),
        None,
    );
    let (_, unique) = counted(unique_source);
    let (_, shared) = counted(shared_source);
    assert_eq!(
        (unique.cow_clones, unique.bytes_copied),
        (0, 0),
        "{unique:?}"
    );
    assert_eq!(
        (shared.cow_clones, shared.bytes_copied),
        (1, 4096),
        "{shared:?}"
    );
    for counters in [unique, shared] {
        assert_eq!(counters.live, 0, "{counters:?}");
        assert_eq!(counters.allocations, counters.logical_frees, "{counters:?}");
    }
    assert_eq!(
        decisions(shared_source, "written"),
        [("data[0] = 9".to_string(), None)]
    );
}

#[test]
fn large_slices_are_windows_that_report_what_they_retain() {
    let source = include_str!(
        "fixtures/embedded/programs/bytes/large_slices_are_windows_that_report_what_they_retain-01.wzi"
    );
    let (output, counters) = counted(source);
    assert_eq!(output, "134488 Bytes[fc fd fe ff] Some(4244504319)\n");
    assert_eq!(counters.byte_slices, 1001, "{counters:?}");
    assert_eq!(
        counters.byte_slice_retained,
        1000 * (65536 - 16) + (65536 - 4),
        "{counters:?}"
    );
    assert_eq!(
        (counters.cow_clones, counters.bytes_copied),
        (0, 0),
        "{counters:?}"
    );
    assert_eq!(
        decisions(source, "sliced"),
        [
            ("data[start * 16..start * 16 + 16]".to_string(), None),
            ("data[65532..65536]".to_string(), None),
        ]
    );
}

#[test]
fn a_retained_slice_keeps_its_backing_and_tooling_says_so() {
    let source =
        include_str!("fixtures/embedded/programs/bytes/a_retained_slice_keeps_its_backing-01.wzi");
    let (output, counters) = counted(source);
    assert_eq!(output, "Bytes[00 01 02 03]\n");
    assert_eq!(
        (counters.byte_slices, counters.byte_slice_retained),
        (1, 8188),
        "{counters:?}"
    );
    assert_eq!(
        decisions(source, "sliced"),
        [("data[0..4]".to_string(), None)]
    );
    let session = session(source);
    let report = wizc::memory::render(&wizc::memory::explain(&session).unwrap());
    assert!(
        report.contains(
            "data[0..4]  a window over shared storage, which it keeps alive while it lives"
        ),
        "{report}"
    );
}

/// What a concurrent program prints on the VM and on the native tier.
fn vm_and_native(source: &str) -> Vec<(&'static str, backends::Launched)> {
    backends::launch_everywhere(source)
        .into_iter()
        .filter(|(backend, _)| *backend != "tree")
        .collect()
}

#[test]
fn bytes_cross_tasks_by_value() {
    let unique_source =
        include_str!("fixtures/embedded/programs/bytes/bytes_cross_tasks_by_value-01.wzi");
    let aliased_source =
        include_str!("fixtures/embedded/programs/bytes/bytes_cross_tasks_by_value-02.wzi");
    let spawned_source =
        include_str!("fixtures/embedded/programs/bytes/bytes_cross_tasks_by_value-03.wzi");
    for (source, expected) in [
        (unique_source, "1000 Bytes[63 01]\n"),
        (aliased_source, "1000 Bytes[63 01]\n1000 Bytes[00 01]\n"),
        (spawned_source, "36 8\n"),
    ] {
        for (backend, launched) in vm_and_native(source) {
            assert_eq!(launched.failure, None, "{backend}");
            assert_eq!(launched.stdout, expected, "{backend}");
        }
    }
    let (_, moved) = counted(unique_source);
    let (_, copied) = counted(aliased_source);
    assert_eq!(
        (moved.crossing_moves, moved.crossing_copies),
        (1, 0),
        "{moved:?}"
    );
    assert_eq!((moved.cow_clones, moved.bytes_copied), (0, 0), "{moved:?}");
    assert_eq!(
        (copied.crossing_moves, copied.crossing_copies),
        (0, 1),
        "{copied:?}"
    );
    assert_eq!(
        (copied.cow_clones, copied.bytes_copied),
        (1, 1000),
        "{copied:?}"
    );
    assert_eq!(
        decisions(unique_source, "sent"),
        [("data".to_string(), Some("move-if-unshared"))]
    );
    assert_eq!(
        decisions(aliased_source, "sent"),
        [("data".to_string(), Some("copy"))]
    );
    let lints = |source: &str| -> Vec<&'static str> {
        session(source)
            .diagnostics()
            .unwrap()
            .iter()
            .map(|entry| entry.diagnostic.code)
            .collect()
    };
    assert!(lints(unique_source).is_empty());
    assert_eq!(lints(aliased_source), ["large-send"]);
    assert_eq!(
        decisions(spawned_source, "captured"),
        [("data".to_string(), Some("copy"))]
    );
}

/// A simulated file system holds bytes: a binary file reads back exactly, and
/// the same file read as text fails as invalid data.
fn simulated() -> SimulationDriver {
    let mut driver = SimulationDriver::new(interp::eval::TEST_SEED);
    driver
        .files
        .insert("image.bin".to_string(), vec![0x89, b'P', b'N', b'G', 0xff]);
    driver.directories.insert("dir".to_string());
    driver
}

fn on_tree_and_vm(
    source: &str,
    driver: impl Fn() -> SimulationDriver,
) -> Vec<(&'static str, SimulationDriver, Option<String>)> {
    let (modules, checked) = backends::checked(source);
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let launch = wizc::authority::Launch::unflagged(&checked);
    let mut tree = driver();
    let tree_failure = interp::run_main_with_driver(&checked, &units, &launch, &mut tree).failure;
    let mut bytecode = driver();
    let vm_failure = vm::run_main_with_driver(&checked, &units, &launch, &mut bytecode).failure;
    vec![("tree", tree, tree_failure), ("VM", bytecode, vm_failure)]
}

#[test]
fn byte_files_round_trip_and_fail_like_text_files() {
    let source = include_str!(
        "fixtures/embedded/programs/bytes/byte_files_round_trip_and_fail_like_text_files-01.wzi"
    );
    for (backend, driver, failure) in on_tree_and_vm(source, simulated) {
        assert_eq!(failure, None, "{backend}");
        assert_eq!(
            driver.stdout,
            "Bytes[89 50 4e 47 ff] Err(Utf8Error(at: 0))\n\
             true 6\n\
             Err(Other(\"image.bin: stream did not contain valid UTF-8\"))\n\
             Err(NotFound(\"missing.bin\"))\n\
             Err(Other(\"dir: dir\"))\n",
            "{backend}"
        );
        assert_eq!(driver.files["copy.bin"], [0x89, b'P', b'N', b'G', 0xff, 0]);
        let trace: Vec<_> = driver
            .effect_trace()
            .iter()
            .map(|event| event.operation.as_str().to_string())
            .collect();
        assert_eq!(
            trace[0],
            "fs.read_bytes:\"image.bin\"=>Ok(Bytes[89 50 4e 47 ff])"
        );
        assert_eq!(
            trace[2],
            "fs.write_bytes:\"copy.bin\":Bytes[89 50 4e 47 ff 00]=>Ok(())"
        );
    }

    let failing = include_str!(
        "fixtures/embedded/programs/bytes/byte_files_round_trip_and_fail_like_text_files-02.wzi"
    );
    let denied = || {
        let mut driver = simulated();
        driver.script_fault(ScriptedFault::new(
            "fs.read_bytes",
            1,
            std::io::ErrorKind::PermissionDenied,
            "denied",
        ));
        driver
    };
    for (backend, driver, failure) in on_tree_and_vm(failing, denied) {
        assert_eq!(failure, None, "{backend}");
        assert_eq!(
            driver.stdout, "failed PermissionDenied(\"image.bin\")\n",
            "{backend}"
        );
        assert_eq!(driver.applied_faults(), 1, "{backend}");
    }
    for (backend, driver, failure) in on_tree_and_vm(failing, simulated) {
        assert_eq!(failure, None, "{backend}");
        assert_eq!(driver.stdout, "read 5\n", "{backend}");
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn byte_files_round_trip_through_the_host_file_system() {
    let source = include_str!(
        "fixtures/embedded/programs/bytes/byte_files_round_trip_and_fail_like_text_files-03.wzi"
    );
    let (modules, checked) = backends::checked(source);
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let launch = wizc::authority::Launch::unflagged(&checked);
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    for backend in ["tree", "VM"] {
        let dir = std::env::temp_dir().join(format!(
            "wizzy-bytes-{backend}-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("image.bin"), [0x89, b'P', b'N', b'G', 0xff]).unwrap();
        let root = dir.to_string_lossy().replace('\\', "/");
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let mut driver = wizc::runtime::ProductionDriver::new(
            vec![root.clone()],
            interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let failure = match backend {
            "tree" => interp::run_main_with_driver(&checked, &units, &launch, &mut driver),
            _ => vm::run_main_with_driver(&checked, &units, &launch, &mut driver),
        }
        .failure;
        let trace: Vec<_> = driver
            .effect_trace()
            .iter()
            .map(|event| event.operation.as_str().to_string())
            .collect();
        let copied = std::fs::read(dir.join("copy.bin"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(failure, None, "{backend}");
        assert_eq!(
            String::from_utf8(stdout).unwrap(),
            format!(
                "Bytes[89 50 4e 47 ff] Err(Utf8Error(at: 0))\n\
                 true 6\n\
                 Err(Other(\"{root}/image.bin: stream did not contain valid UTF-8\"))\n\
                 Err(NotFound(\"{root}/missing.bin\"))\n"
            ),
            "{backend}"
        );
        assert_eq!(
            copied.unwrap(),
            [0x89, b'P', b'N', b'G', 0xff, 0],
            "{backend}"
        );
        assert!(
            trace.contains(&format!(
                "fs.write_bytes:\"{root}/copy.bin\":Bytes[89 50 4e 47 ff 00]=>Ok(())"
            )),
            "{backend}: {trace:?}"
        );
    }
}

/// Native code has no byte views yet (G-077): a body that touches `Bytes`
/// runs through the ordinary VM fallback, and the hot-path check names it.
#[cfg(not(target_family = "wasm"))]
#[test]
fn native_code_falls_back_to_the_vm_for_bytes_by_name() {
    let source = include_str!(
        "fixtures/embedded/programs/bytes/a_write_separates_only_shared_storage-01.wzi"
    );
    let (modules, checked) = backends::checked(source);
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).expect("an executable program");
    let native = wizc::native::NativeProgram::compile(&program).expect("a native program");
    let main = checked.main_fn().expect("program main");
    let refusal = native
        .require_native_hot_paths(&program, program.fn_body(main).expect("main body"))
        .expect_err("byte loops are not native");
    assert!(
        refusal.contains("filled has a loop with a generic VM operation"),
        "{refusal}"
    );
    assert!(
        refusal.contains("total has a loop with a generic VM operation"),
        "{refusal}"
    );
}

#[test]
fn a_byte_vector_is_a_list_of_byte_literals() {
    let session = session(include_str!(
        "fixtures/embedded/programs/bytes/a_byte_vector_is_a_list_of_byte_literals-01.wzi"
    ));
    let codes: Vec<&str> = session
        .diagnostics()
        .unwrap()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect();
    assert_eq!(codes, ["int-literal-range"]);
}
