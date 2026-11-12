//! The native boundary end to end: vendored C built with `cc`, declared in Wizzy, called through the shape table.
#![cfg(target_os = "linux")]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use wizc::authority::Launch;
use wizc::execution::{ExecutionProfile, FailureCause};
use wizc::foreign::component::{LockedLibrary, Sources};
use wizc::foreign::native::libraries::host_triple;
use wizc::interp::RunOutcome;
use wizc::project;
use wizc::runtime::{ProductionDriver, SimulationDriver};
use wizc::vm;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/native");

fn scratch() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("wizc-native-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    })
}

fn build(name: &str, sources: &[PathBuf], flags: &[String]) -> PathBuf {
    let out = scratch().join(format!("{name}.so"));
    let status = Command::new("cc")
        .args(["-shared", "-fPIC", "-w"])
        .args(flags)
        .args(sources)
        .arg("-o")
        .arg(&out)
        .status()
        .expect("a C compiler named `cc` is needed to build the native fixtures");
    assert!(status.success(), "cc failed building {name}");
    out
}

fn c_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "c"))
        .collect();
    files.sort();
    files
}

fn cb_export() -> &'static Path {
    static LIB: OnceLock<PathBuf> = OnceLock::new();
    LIB.get_or_init(|| {
        let dir = Path::new(FIXTURES).join("cb_export");
        build(
            "cb_export",
            &c_files(&dir),
            &["-O1".into(), "-pthread".into()],
        )
    })
}

fn zstd() -> &'static Path {
    static LIB: OnceLock<PathBuf> = OnceLock::new();
    LIB.get_or_init(|| {
        let root = Path::new(FIXTURES).join("zstd/lib");
        let mut sources = Vec::new();
        for part in ["common", "compress", "decompress"] {
            sources.extend(c_files(&root.join(part)));
        }
        let flags = ["-O2", "-DZSTD_DISABLE_ASM", "-DXXH_NAMESPACE=ZSTD_"]
            .map(String::from)
            .into_iter()
            .chain(
                ["common", "compress", "decompress", "."]
                    .map(|part| format!("-I{}", root.join(part).display())),
            )
            .collect::<Vec<_>>();
        build("zstd", &sources, &flags)
    })
}

fn sqlite() -> &'static Path {
    static LIB: OnceLock<PathBuf> = OnceLock::new();
    LIB.get_or_init(|| {
        let dir = Path::new(FIXTURES).join("sqlite");
        let flags = [
            "-O1",
            "-DSQLITE_THREADSAFE=0",
            "-DSQLITE_OMIT_LOAD_EXTENSION",
        ]
        .map(String::from)
        .into_iter()
        .chain([format!("-I{}", dir.display())])
        .collect::<Vec<_>>();
        build("sqlite", &c_files(&dir), &flags)
    })
}

fn locked(library: &str, path: &Path) -> LockedLibrary {
    LockedLibrary {
        library: library.to_string(),
        triple: host_triple(),
        sha256: Sources::digest_of(&std::fs::read(path).unwrap()),
        path: path.to_path_buf(),
    }
}

fn sources(libraries: Vec<LockedLibrary>) -> Sources {
    Sources {
        root: scratch().to_path_buf(),
        digests: std::collections::BTreeMap::default(),
        locations: std::collections::BTreeMap::new(),
        libraries,
    }
}

type Module = (&'static str, String);

fn analyzed(modules: &[Module]) -> Vec<project::ModuleData> {
    project::with_prelude(
        modules
            .iter()
            .map(|(name, source)| {
                project::analyze_source(name, &format!("{name}.wzi"), source.clone()).unwrap()
            })
            .collect(),
    )
    .unwrap()
}

fn diagnostics(modules: &[Module]) -> Vec<(String, String)> {
    let modules = analyzed(modules);
    let mut found: Vec<(String, String)> = Vec::new();
    for module in &modules {
        found.extend(
            module
                .syntax_diagnostics()
                .iter()
                .map(|d| (d.code.to_string(), d.message.clone())),
        );
    }
    let checked = project::check_modules(&modules, 0).unwrap();
    for tables in checked.module_tables() {
        found.extend(
            tables
                .diagnostics
                .iter()
                .map(|d| (d.code.to_string(), d.message.clone())),
        );
    }
    found
}

struct Ran {
    stdout: String,
    outcome: RunOutcome,
}

impl Ran {
    fn failure(&self) -> &str {
        self.outcome
            .failure
            .as_deref()
            .unwrap_or_else(|| panic!("expected a failure, stdout was {:?}", self.stdout))
    }

    fn lines(&self) -> Vec<&str> {
        self.stdout.lines().collect()
    }
}

fn run(modules: &[Module], libraries: Vec<LockedLibrary>) -> Ran {
    run_with(modules, libraries, ExecutionProfile::default(), false)
}

fn simulate(modules: &[Module], libraries: Vec<LockedLibrary>) -> Ran {
    run_with(modules, libraries, ExecutionProfile::default(), true)
}

fn run_with(
    modules: &[Module],
    libraries: Vec<LockedLibrary>,
    profile: ExecutionProfile,
    simulated: bool,
) -> Ran {
    let modules = modules.to_vec();
    let sources = sources(libraries);
    std::thread::spawn(move || {
        let modules = analyzed(&modules);
        for module in &modules {
            assert!(
                module.syntax_diagnostics().is_empty(),
                "{:?}",
                module.syntax_diagnostics()
            );
        }
        let checked = project::check_modules(&modules, 0).unwrap();
        for tables in checked.module_tables() {
            assert!(tables.diagnostics.is_empty(), "{:?}", tables.diagnostics);
        }
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let launch = Launch::unflagged(&checked).with_components(sources);
        if simulated {
            let mut driver = SimulationDriver::new(7);
            let outcome =
                vm::run_main_with_profile(&checked, &units, &launch, &mut driver, profile);
            Ran {
                stdout: driver.stdout.clone(),
                outcome,
            }
        } else {
            let mut printed = Vec::new();
            let mut stderr = Vec::new();
            let mut driver = ProductionDriver::new(Vec::new(), 7, &mut printed, &mut stderr);
            let outcome =
                vm::run_main_with_profile(&checked, &units, &launch, &mut driver, profile);
            drop(driver);
            Ran {
                stdout: String::from_utf8(printed).unwrap(),
                outcome,
            }
        }
    })
    .join()
    .unwrap()
}

const TYPES: &str = "
pub enum CbError {
    TooSmall
    Other(Int)
}

pub fn from_code(code: Int64) -> CbError {
    if code == -7 { TooSmall } else { Other(code) }
}
";

const TWIN: &str = "
import cb_types
import cb_types.CbError

pub fn add(a: Int, b: Int) -> Int {
    a + b
}

pub fn half(n: Int) -> Result<Int, CbError> {
    if n < 0 { Err(cb_types.from_code(-7)) } else { Ok(n / 2) }
}
";

const CB: &str = "
import cb_types
import cb_types.CbError
import cb_twin

binding cbt from \"cbx\" {
    abi c
    trust trusted-native
    affinity any
    twin cb_twin
    error CbError

    fn add(a: Int, b: Int) -> Int
        symbol \"cb_add\"
        returns value
        blocking none
        callbacks none
        reentrancy none
        cleanup none

    fn half(n: Int) -> Result<Int, CbError>
        symbol \"cb_half\"
        returns size-or-error
        blocking none
        callbacks none
        reentrancy none
        cleanup none
}

binding cb from \"cbx\" {
    abi c
    trust trusted-native
    affinity any
    twin none
    error CbError
    resource Cell cleanup \"cb_close\"

    fn each(n: Int, visit: fn(Int, Int) -> Int uses io) -> Result<Int, CbError>
        symbol \"cb_each\"
        returns size-or-error
        blocking bounded
        callbacks visit via 2 abort 1
        reentrancy none
        cleanup none

    fn len(text: read String) -> Int
        symbol \"cb_len\"
        returns value
        blocking none
        callbacks none
        reentrancy none
        cleanup none

    fn fill(dst: inout Bytes, byte: Uint8, count: Uint64) -> Result<Int, CbError>
        symbol \"cb_fill\"
        returns size-or-error
        blocking none
        callbacks none
        reentrancy none
        cleanup none

    fn lie(dst: inout Bytes) -> Result<Int, CbError>
        symbol \"cb_lie\"
        returns size-or-error
        blocking none
        callbacks none
        reentrancy none
        cleanup none

    fn status(code: Int32) -> Result<(), CbError>
        symbol \"cb_status\"
        returns status
        blocking none
        callbacks none
        reentrancy none
        cleanup none

    fn wide(a: Uint32, b: Int8) -> Int32
        symbol \"cb_wide\"
        returns value
        blocking none
        callbacks none
        reentrancy none
        cleanup none

    fn scale(x: Float, f: Float32) -> Float
        symbol \"cb_scale\"
        returns value
        blocking none
        callbacks none
        reentrancy none
        cleanup none

    fn open(n: Int) -> Option<Cell>
        symbol \"cb_open\"
        returns nullable-handle
        blocking none
        callbacks none
        reentrancy none
        cleanup none

    fn value(cell: read Cell) -> Int
        symbol \"cb_value\"
        returns value
        blocking none
        callbacks none
        reentrancy none
        cleanup none

    fn live() -> Int
        symbol \"cb_live\"
        returns value
        blocking none
        callbacks none
        reentrancy none
        cleanup none

    fn retain(visit: fn(Int, Int) -> Int)
        symbol \"cb_retain\"
        returns value
        blocking none
        callbacks visit via 1 abort 1
        reentrancy none
        cleanup none

    fn fire(n: Int) -> Int
        symbol \"cb_fire\"
        returns value
        blocking none
        callbacks none
        reentrancy none
        cleanup none
}
";

fn cb_modules(main: &str) -> Vec<Module> {
    vec![
        ("main", format!("{CB}\n{main}")),
        ("cb_types", TYPES.to_string()),
        ("cb_twin", TWIN.to_string()),
    ]
}

fn cb_lock() -> Vec<LockedLibrary> {
    vec![locked("cbx", cb_export())]
}

fn ok(ran: &Ran) {
    assert_eq!(ran.outcome.failure, None, "stdout {:?}", ran.stdout);
}

#[test]
fn a_callback_runs_during_the_call_and_scalars_cross_at_their_widths() {
    let ran = run(
        &cb_modules(
            r#"
fn main() uses io {
    let total = cb.each(4, fn(index: Int, value: Int) -> Int {
        print("visit {index} {value}")
        0
    })
    print("{total}")
    print("{cb.len("héllo")}")
    print("{cb.wide(10, -3)}")
    print("{cb.scale(1.5, 2.0)}")
}
"#,
        ),
        cb_lock(),
    );
    ok(&ran);
    assert_eq!(
        ran.lines()[..5],
        ["visit 0 0", "visit 1 1", "visit 2 4", "visit 3 9", "Ok(4)"]
    );
}

fn main_of(body: &str) -> Vec<Module> {
    cb_modules(&format!("fn main() uses io {{\n{body}\n}}\n"))
}

fn supervised(body: &str) -> Vec<Module> {
    cb_modules(&format!(
        "fn main() uses io {{\n    match supervise {{\n{body}\n    }} {{\n        Ok(value) => print(\"ok {{value}}\")\n        Err(fault) => print(\"contained {{fault.message()}}\")\n    }}\n}}\n"
    ))
}

fn cause(ran: &Ran) -> &FailureCause {
    &ran.outcome
        .failure_detail
        .as_ref()
        .unwrap_or_else(|| panic!("expected a typed failure, got {:?}", ran.outcome.failure))
        .cause
}

#[test]
fn every_scalar_class_crosses_at_its_declared_width_and_a_handle_closes_once() {
    let ran = run(
        &main_of(
            r#"
    print("{cb.len("héllo")}")
    print("{cb.wide(10, -3)}")
    print("{cb.scale(1.5, 2.0)}")
    print("{cb.live()}")
    match cb.open(41) {
        Some(cell) => {
            print("{cb.value(cell)}")
            print("{cb.live()}")
            cell.close()
        }
        None => print("none")
    }
    print("{cb.live()}")
    match cb.open(-1) {
        Some(cell) => cell.close()
        None => print("null is none")
    }
"#,
        ),
        cb_lock(),
    );
    ok(&ran);
    assert_eq!(
        ran.lines(),
        ["6", "2", "3.0", "0", "41", "1", "0", "null is none"]
    );
}

const PARITY: &[(&str, &str, &str)] = &[
    ("value", "cbt.add(40, 2)", "42"),
    ("size within the bound", "cbt.half(9)", "Ok(4)"),
    ("error code", "cbt.half(-1)", "Err(TooSmall)"),
];

#[test]
fn the_parity_table_runs_through_the_library_and_through_its_twin() {
    let calls = PARITY.iter().fold(String::new(), |mut text, (_, call, _)| {
        let _ = writeln!(text, "    print(\"{{{call}}}\")");
        text
    });
    let modules = main_of(&calls);
    let expected: Vec<&str> = PARITY.iter().map(|(_, _, expect)| *expect).collect();
    let native = run(&modules, cb_lock());
    ok(&native);
    assert_eq!(native.lines(), expected, "the library");
    let twin = simulate(&modules, cb_lock());
    ok(&twin);
    assert_eq!(twin.lines(), expected, "the twin");
}

#[test]
fn a_c_error_is_an_err_and_a_wrapper_refusal_is_a_panic() {
    let errors = run(
        &main_of(
            r#"
    var small = Bytes()
    small.push(0)
    small.push(0)
    print("{cb.fill(&small, 9, 5)}")
    print("{cb.fill(&small, 9, 2)}")
    print("{small}")
    print("{cb.status(0)}")
    print("{cb.status(5)}")
"#,
        ),
        cb_lock(),
    );
    ok(&errors);
    assert_eq!(
        errors.lines(),
        [
            "Err(TooSmall)",
            "Ok(2)",
            "Bytes[09 09]",
            "Ok(())",
            "Err(Other(5))"
        ]
    );
    let refused = |body: &str, wanted: &str| {
        let ran = run(&main_of(body), cb_lock());
        assert_eq!(cause(&ran), &FailureCause::Panic);
        assert!(
            ran.failure().contains("native contract violated:"),
            "{}",
            ran.failure()
        );
        assert!(ran.failure().contains(wanted), "{}", ran.failure());
    };
    refused(
        "    var region = Bytes()\n    region.push(0)\n    print(\"{cb.lie(&region)}\")",
        "reports 2 bytes in a region of 1",
    );
    refused(
        "    let bad: List<Uint8> = [97, 0, 98]\n    match bad.to_bytes().decode_utf8() {\n        Ok(text) => print(\"{cb.len(text)}\")\n        Err(_) => print(\"utf8\")\n    }",
        "NUL at byte 1",
    );
    refused(
        "    print(\"{cb.value(Cell(handle: 0))}\")",
        "null or closed",
    );
}

#[test]
fn a_callback_panic_is_raised_at_the_call_site_with_its_chain() {
    let ran = run(
        &main_of(
            r#"
    let seen = cb.each(5, fn(index: Int, value: Int) -> Int {
        print("visit {index}")
        if index == 2 { panic("boom at {index}") }
        0
    })
    print("unreachable {seen}")
"#,
        ),
        cb_lock(),
    );
    assert_eq!(cause(&ran), &FailureCause::Panic);
    assert!(ran.failure().contains("boom at 2"), "{}", ran.failure());
    assert!(ran.failure().contains("main"), "{}", ran.failure());
    assert_eq!(
        ran.lines(),
        ["visit 0", "visit 1", "visit 2"],
        "C was told to stop and the callback never ran again"
    );
}

#[test]
fn a_callback_resource_limit_is_raised_as_itself() {
    let profile = wizc::execution::ExecutionOptions { max_call_depth: 12 }
        .validate()
        .unwrap();
    let ran = run_with(
        &cb_modules(
            r#"
fn deep(n: Int) -> Int {
    if n == 0 { 0 } else { deep(n - 1) + 1 }
}

fn main() uses io {
    print("{cb.each(2, fn(index: Int, value: Int) -> Int { deep(500) })}")
}
"#,
        ),
        cb_lock(),
        profile,
        false,
    );
    assert!(
        matches!(cause(&ran), FailureCause::ResourceLimit(_)),
        "{:?}",
        cause(&ran)
    );
}

#[test]
fn a_nested_binding_call_is_refused_by_reentrancy_none() {
    let ran = run(
        &main_of(
            r#"
    print("{cb.each(2, fn(index: Int, value: Int) -> Int { cb.len("x") })}")
"#,
        ),
        cb_lock(),
    );
    assert_eq!(cause(&ran), &FailureCause::Panic);
    assert!(
        ran.failure().contains("reentrancy none"),
        "{}",
        ran.failure()
    );
}

#[test]
fn a_loader_affine_binding_belongs_to_the_launch_that_linked_it() {
    let source = CB.replace(
        "affinity any\n    twin none",
        "affinity loader\n    twin none",
    );
    let modules = vec![
        (
            "main",
            format!("{source}\nfn main() uses io {{\n    print(\"{{cb.len(\"abc\")}}\")\n}}\n"),
        ),
        ("cb_types", TYPES.to_string()),
        ("cb_twin", TWIN.to_string()),
    ];
    for _ in 0..2 {
        let ran = run(&modules, cb_lock());
        ok(&ran);
        assert_eq!(ran.lines(), ["3"], "each launch binds to its own thread");
    }
}

#[test]
fn a_replaced_library_is_refused_before_any_native_code_or_wizzy_runs() {
    let mut lock = cb_lock();
    lock[0].sha256[0] ^= 1;
    let ran = run(
        &main_of("    print(\"started\")\n    print(\"{cb.len(\"x\")}\")"),
        lock,
    );
    assert!(
        ran.failure().contains("native-digest-mismatch"),
        "{}",
        ran.failure()
    );
    assert!(ran.failure().contains("cbx"), "{}", ran.failure());
    assert_eq!(ran.stdout, "");
    let unlocked = run(&main_of("    print(\"started\")"), Vec::new());
    assert!(
        unlocked.failure().contains("native-unlocked"),
        "{}",
        unlocked.failure()
    );
    let gone = LockedLibrary {
        library: "cbx".into(),
        triple: host_triple(),
        sha256: [0; 32],
        path: scratch().join("nowhere.so"),
    };
    let missing = run(&main_of("    print(\"started\")"), vec![gone]);
    assert!(
        missing.failure().contains("native-library-invalid"),
        "{}",
        missing.failure()
    );
    let symbol = CB.replace("cb_len", "cb_missing");
    let absent = run(
        &[
            ("main", format!("{symbol}\nfn main() {{\n}}\n")),
            ("cb_types", TYPES.to_string()),
            ("cb_twin", TWIN.to_string()),
        ],
        cb_lock(),
    );
    assert!(
        absent.failure().contains("native-symbol-missing"),
        "{}",
        absent.failure()
    );
}

#[test]
fn a_twin_with_another_signature_is_refused_at_check() {
    let skewed = TWIN
        .replace(
            "pub fn add(a: Int, b: Int) -> Int",
            "pub fn add(a: Int) -> Int",
        )
        .replace("a + b", "a");
    let modules = vec![
        ("main", format!("{CB}\nfn main() {{\n}}\n")),
        ("cb_types", TYPES.to_string()),
        ("cb_twin", skewed),
    ];
    assert!(!diagnostics(&modules).is_empty());
    assert_eq!(diagnostics(&cb_modules("fn main() {\n}\n")), []);
}

#[test]
fn a_binding_with_twin_none_is_refused_under_simulation() {
    let ran = simulate(&main_of("    print(\"{cb.len(\"x\")}\")"), cb_lock());
    assert_eq!(cause(&ran), &FailureCause::Panic);
    assert!(
        ran.failure().contains("native-twin-none"),
        "{}",
        ran.failure()
    );
}

#[test]
fn a_scripted_fault_on_a_native_call_is_a_panic() {
    use wizc::runtime::ScriptedFault;
    let modules = main_of("    print(\"{cbt.add(1, 2)}\")");
    let sources = sources(cb_lock());
    let ran = std::thread::spawn(move || {
        let modules = analyzed(&modules);
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let launch = Launch::unflagged(&checked).with_components(sources);
        let mut driver = SimulationDriver::new(7);
        driver.script_fault(ScriptedFault::new(
            "native:cbt.add",
            1,
            std::io::ErrorKind::Other,
            "injected",
        ));
        let outcome = vm::run_main_with_profile(
            &checked,
            &units,
            &launch,
            &mut driver,
            ExecutionProfile::default(),
        );
        (outcome, driver.host_occurrences().to_vec())
    })
    .join()
    .unwrap();
    assert!(
        ran.0.failure.as_deref().unwrap().contains("injected"),
        "{:?}",
        ran.0.failure
    );
    assert!(ran.1.iter().any(
        |occurrence| occurrence.operation.starts_with("native:cbt.add:") && occurrence.injected
    ));
}

#[test]
fn a_callable_that_may_park_is_refused_where_it_is_passed() {
    let closure = main_of(
        "    let ch: Channel<Int> = channel(0)\n    print(\"{cb.each(1, fn(index: Int, value: Int) -> Int { ch.send(1)\n 0 })}\")",
    );
    let found = diagnostics(&closure);
    assert!(
        found.iter().any(|(code, _)| code == "callback-suspends"),
        "{found:?}"
    );
    let named = cb_modules(
        r#"
fn waits(index: Int, value: Int) -> Int {
    let ch: Channel<Int> = channel(0)
    match ch.receive() {
        Some(got) => got
        None => 0
    }
}

fn main() uses io {
    print("{cb.each(1, waits)}")
}
"#,
    );
    let found = diagnostics(&named);
    assert!(
        found.iter().any(|(code, _)| code == "callback-suspends"),
        "{found:?}"
    );
}

#[test]
fn the_primitives_are_only_for_the_generated_wrappers() {
    let found = diagnostics(&main_of(
        "    let forged: Int = native_call((4, 9))\n    print(\"{forged}\")",
    ));
    assert!(
        found.iter().any(|(code, _)| code == "native-primitive"),
        "{found:?}"
    );
}

#[test]
fn each_abnormal_exit_is_contained_by_supervise() {
    let contained = |body: &str, wanted: &str| {
        let ran = run(&supervised(body), cb_lock());
        ok(&ran);
        let line = ran.lines().into_iter().last().unwrap().to_string();
        assert!(
            line.starts_with("contained ") && line.contains(wanted),
            "{line}"
        );
    };
    contained(
        "        match cb.each(3, fn(index: Int, value: Int) -> Int { panic(\"boom {index}\") }) {\n            Ok(count) => count\n            Err(_) => -1\n        }",
        "boom 0",
    );
    contained(
        "        var region = Bytes()\n        region.push(0)\n        match cb.lie(&region) {\n            Ok(count) => count\n            Err(_) => -1\n        }",
        "native contract violated:",
    );
    contained(
        "        match cb.each(2, fn(index: Int, value: Int) -> Int { cb.len(\"x\") }) {\n            Ok(count) => count\n            Err(_) => -1\n        }",
        "reentrancy none",
    );
    let handled = run(
        &supervised(
            "        match cb.status(5) {\n            Ok(_) => 0\n            Err(_) => 1\n        }",
        ),
        cb_lock(),
    );
    ok(&handled);
    assert_eq!(
        handled.lines(),
        ["ok 1"],
        "a C error is an Err the body handles, so nothing is contained"
    );
    let profile = wizc::execution::ExecutionOptions { max_call_depth: 12 }
        .validate()
        .unwrap();
    let limited = run_with(
        &cb_modules(
            r#"
fn deep(n: Int) -> Int {
    if n == 0 { 0 } else { deep(n - 1) + 1 }
}

fn main() uses io {
    match supervise {
        match cb.each(2, fn(index: Int, value: Int) -> Int { deep(500) }) {
            Ok(count) => count
            Err(_) => -1
        }
    } {
        Ok(value) => print("ok {value}")
        Err(fault) => print("contained {fault.kind()}")
    }
}
"#,
        ),
        cb_lock(),
        profile,
        false,
    );
    ok(&limited);
    assert_eq!(limited.lines().len(), 1);
    assert!(
        limited.lines()[0].starts_with("contained"),
        "{:?}",
        limited.lines()
    );
    let twin_none = simulate(&supervised("        cb.len(\"x\")"), cb_lock());
    ok(&twin_none);
    assert!(
        twin_none.lines()[0].contains("native-twin-none"),
        "{:?}",
        twin_none.lines()
    );
}

#[test]
fn a_callback_kept_past_its_call_is_a_violation() {
    let ran = run(
        &main_of(
            r#"
    cb.retain(fn(index: Int, value: Int) -> Int { 0 })
    print("{cb.fire(3)}")
"#,
        ),
        cb_lock(),
    );
    assert_eq!(cause(&ran), &FailureCause::Panic);
    assert!(
        ran.failure().contains("callback duration"),
        "{}",
        ran.failure()
    );
}

const ZSTD: &str = "
import zstd_errors
import zstd_errors.ZstdError

binding zstd from \"libzstd\" {
    abi c
    trust trusted-native
    affinity any
    twin none
    error ZstdError

    fn compress(dst: inout Bytes, src: read Bytes, level: Int32) -> Result<Int, ZstdError>
        symbol \"ZSTD_compress\"
        returns size-or-error
        blocking bounded
        callbacks none
        reentrancy none
        cleanup none

    fn decompress(dst: inout Bytes, src: read Bytes) -> Result<Int, ZstdError>
        symbol \"ZSTD_decompress\"
        returns size-or-error
        blocking bounded
        callbacks none
        reentrancy none
        cleanup none
}

fn zeroes(n: Int) -> Bytes {
    var region = Bytes()
    var at = 0
    while at < n {
        region.push(0)
        at += 1
    }
    region
}
";

const ZSTD_ERRORS: &str = "
pub enum ZstdError {
    DstTooSmall
    Other(Int)
}

pub fn from_code(code: Int64) -> ZstdError {
    if code == -70 { DstTooSmall } else { Other(code) }
}
";

fn zstd_modules(main: &str) -> Vec<Module> {
    vec![
        ("main", format!("{ZSTD}\n{main}")),
        ("zstd_errors", ZSTD_ERRORS.to_string()),
    ]
}

#[test]
fn zstd_compresses_and_restores_bytes_within_the_size_or_error_bound() {
    let ran = run(
        &zstd_modules(
            r#"
fn main() uses io {
    var text = ""
    var at = 0
    while at < 200 {
        text = "{text}wizzy "
        at += 1
    }
    let body = text.encode_utf8()
    var packed = zeroes(body.len())
    match zstd.compress(&packed, body, 3) {
        Ok(size) => {
            print("smaller {size < body.len()}")
            var back = zeroes(body.len())
            match zstd.decompress(&back, packed[0..size]) {
                Ok(count) => print("restored {count == body.len()} {back == body}")
                Err(error) => print("decompress {error}")
            }
        }
        Err(error) => print("compress {error}")
    }
    var tiny = zeroes(4)
    print("{zstd.compress(&tiny, body, 3)}")
}
"#,
        ),
        vec![locked("libzstd", zstd())],
    );
    ok(&ran);
    assert_eq!(
        ran.lines(),
        ["smaller true", "restored true true", "Err(DstTooSmall)"]
    );
}

const SQLITE_LOCAL: &str = "
enum SqliteError {
    Failed(Int)
}

fn from_code(code: Int64) -> SqliteError {
    Failed(code)
}
";

const SQLITE_ERRORS: &str = "
pub enum SqliteError {
    Failed(Int)
}

pub fn from_code(code: Int64) -> SqliteError {
    Failed(code)
}
";

const SQLITE: &str = "
import sqlite_errors
import sqlite_errors.SqliteError

binding sqlite from \"libwzk_sqlite\" {
    abi c
    trust trusted-native
    affinity any
    twin none
    error SqliteError
    resource Db cleanup \"sqlite3_close_v2\"

    fn version() -> Int32
        symbol \"sqlite3_libversion_number\"
        returns value
        blocking none
        callbacks none
        reentrancy none
        cleanup none

    fn open(path: read String) -> Option<Db>
        symbol \"wzk_open\"
        returns nullable-handle
        blocking bounded
        callbacks none
        reentrancy none
        cleanup none

    fn run(db: read Db, sql: read String) -> Result<(), SqliteError>
        symbol \"wzk_exec\"
        returns status
        blocking bounded
        callbacks none
        reentrancy none
        cleanup none

    fn rows(db: read Db, sql: read String, on_row: fn(Int) -> Int uses io) -> Result<(), SqliteError>
        symbol \"wzk_query_int\"
        returns status
        blocking bounded
        callbacks on_row via 3 abort 1
        reentrancy none
        cleanup none
}
";

const SQLITE_MAIN_BODY: &str = r"
fn reach(db: read Db) -> Int32 {
    sqlite.version()
}

fn through(db: read Db) -> Int32 {
    reach(db)
}

fn alone(n: Int) -> Int {
    n + 1
}

fn version_of() -> Int32 {
    sqlite.version()
}

fn main() {
    let _version = version_of()
}
";

fn sqlite_modules(main: &str) -> Vec<Module> {
    vec![
        ("main", format!("{SQLITE}\n{main}")),
        ("sqlite_errors", SQLITE_ERRORS.to_string()),
    ]
}

#[test]
fn sqlite_opens_executes_with_a_row_callback_and_closes() {
    let ran = run(
        &sqlite_modules(
            r#"
fn main() uses io {
    print("{sqlite.version() >= 3000000}")
    match sqlite.open(":memory:") {
        Some(db) => {
            print("{sqlite.run(db, "create table t(x integer)")}")
            print("{sqlite.run(db, "insert into t values (3), (1), (2)")}")
            let result = sqlite.rows(db, "select x from t order by x", fn(value: Int) -> Int {
                print("row {value}")
                0
            })
            print("{result}")
            print("{sqlite.run(db, "bogus")}")
            let stopped = sqlite.rows(db, "select x from t order by x", fn(value: Int) -> Int {
                print("first {value}")
                1
            })
            print("{stopped}")
            db.close()
        }
        None => print("no database")
    }
}
"#,
        ),
        vec![locked("libwzk_sqlite", sqlite())],
    );
    ok(&ran);
    assert_eq!(
        ran.lines(),
        [
            "true",
            "Ok(())",
            "Ok(())",
            "row 1",
            "row 2",
            "row 3",
            "Ok(())",
            "Err(Failed(1))",
            "first 1",
            "Err(Failed(4))"
        ]
    );
}

#[test]
fn the_evidence_of_a_wrapper_is_on_the_query_json_capabilities_and_doc() {
    let modules = analyzed(&sqlite_modules(SQLITE_MAIN_BODY));

    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let evidence = |name: &str| {
        let id = checked
            .world()
            .fns
            .iter()
            .position(|info| info.name == name)
            .unwrap();
        checked.effects().fns[id]
            .evidence
            .iter()
            .map(|entry| (entry.class.name(), entry.via.member))
            .collect::<Vec<_>>()
    };
    assert_eq!(evidence("reach"), [("trusted-native", 0)]);
    assert_eq!(evidence("through"), [("trusted-native", 0)]);
    assert_eq!(evidence("close"), [("trusted-native", 4)]);
    assert!(evidence("alone").is_empty());

    let session = single_session(&format!(
        "{}
{SQLITE_MAIN_BODY}",
        sqlite_local()
    ));
    let json = serde_json::to_string(&wizc::authority::manifest(&session).unwrap()).unwrap();
    assert!(
        json.contains("\"class\":\"trusted-native\"") && json.contains("binding sqlite.version"),
        "{json}"
    );
    let page = wizc::docgen::render(&session, wizc::docgen::Visibility::IncludingPrivate);
    assert!(
        page.contains("trusted-native (binding sqlite.version)"),
        "{page}"
    );
    assert!(
        page.contains("trusted-native (binding sqlite.Db.close)"),
        "{page}"
    );
}

#[test]
fn an_opaque_native_binding_is_reported_as_full_authority() {
    let manifest = |trust: &str| {
        let source = format!(
            "{}
fn main() {{
    let _version = sqlite.version()
}}
",
            sqlite_local().replace("trust trusted-native", trust)
        );
        let session = single_session(&source);
        wizc::authority::manifest(&session).unwrap()
    };
    assert!(!manifest("trust trusted-native").full_authority);
    assert!(manifest("trust opaque-native").full_authority);
}

fn sqlite_local() -> String {
    let imports = "import sqlite_errors
import sqlite_errors.SqliteError
";
    format!("{SQLITE_LOCAL}{}", SQLITE.replace(imports, ""))
}

fn single_session(source: &str) -> wizc::api::Session {
    let module = project::analyze_source("main", "main.wzi", source.to_string()).unwrap();
    wizc::api::Session::from_modules(vec![module], 0).unwrap()
}

const THREAD: &str = "
    fn thread(visit: fn(Int, Int) -> Int) -> Int
        symbol \"cb_thread\"
        returns value
        blocking bounded
        callbacks visit via 1 abort 7
        reentrancy none
        cleanup none
";

#[test]
fn a_callback_used_from_another_thread_gets_its_abort_value_and_is_a_violation() {
    let modules = vec![
        (
            "main",
            format!(
                "{}\nfn main() uses io {{\n    print(\"{{cb.thread(fn(index: Int, value: Int) -> Int {{ 0 }})}}\")\n}}\n",
                CB.replace(
                    "    fn live() -> Int",
                    &format!("{THREAD}\n    fn live() -> Int")
                )
            ),
        ),
        ("cb_types", TYPES.to_string()),
        ("cb_twin", TWIN.to_string()),
    ];
    let ran = run(&modules, cb_lock());
    assert_eq!(cause(&ran), &FailureCause::Panic);
    assert!(
        ran.failure().contains("another thread"),
        "{}",
        ran.failure()
    );
}

#[test]
fn each_resource_cleanup_is_traced_and_audited_under_its_own_name() {
    let modules = main_of(
        "    match cb.open(1) {
        Some(cell) => cell.close()
        None => print(\"none\")
    }",
    );
    let sources = sources(cb_lock());
    let (trace, report) = std::thread::spawn(move || {
        use wizc::authority::audit::{Mode, audited};
        let modules = analyzed(&modules);
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let launch = Launch::unflagged(&checked).with_components(sources);
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut driver = ProductionDriver::new(Vec::new(), 7, &mut out, &mut err);
        let mut log = wizc::authority::AuditLog::new(Mode::Open, &units);
        let outcome = audited(&mut driver, Some(&mut log), |driver| {
            vm::run_main_with_profile(
                &checked,
                &units,
                &launch,
                driver,
                ExecutionProfile::default(),
            )
        });
        assert_eq!(outcome.failure, None);
        let category = || wizc::authority::ManifestCategory {
            inferred: Vec::new(),
            declarations: Vec::new(),
        };
        let manifest = wizc::authority::Manifest {
            program: category(),
            package: category(),
            tests: category(),
            full_authority: false,
            unsound: None,
        };
        (
            wizc::runtime::RuntimeDriver::effect_trace(&driver)
                .iter()
                .map(|event| format!("{:?}", event.operation))
                .collect::<Vec<_>>(),
            serde_json::to_value(log.report(manifest)).unwrap(),
        )
    })
    .join()
    .unwrap();
    assert!(
        trace
            .iter()
            .any(|event| event.contains("native:cb.Cell.close:")),
        "{trace:?}"
    );
    let native: Vec<(&str, &str, &str, &str)> = report["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["boundary"] == "native")
        .map(|event| {
            (
                event["kind"].as_str().unwrap(),
                event["effect"].as_str().unwrap(),
                event["operation"].as_str().unwrap(),
                event["enforcer"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        native,
        [
            ("exercised", "native", "cb.open", "trusted-native"),
            ("exercised", "native", "cb.Cell.close", "trusted-native"),
        ]
    );
}
