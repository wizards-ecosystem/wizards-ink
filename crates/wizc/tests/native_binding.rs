//! The native boundary end to end: vendored C built on the host, declared in Wizzy, called through the shape table.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

#[path = "support/image_source.rs"]
mod image_source;

use wizc::project;
use wizc::vm;
use wizexec::authority::Allowance;
use wizexec::authority::Launch;
use wizexec::execution::{ExecutionProfile, FailureCause};
use wizexec::foreign::native::libraries::host_triple;
use wizexec::foreign::sources::{LockedLibrary, Sources};
use wizexec::interp::RunOutcome;
use wizexec::runtime::ProductionDriver;
use wizir::code::Program;
use wizvm::testing::Tests;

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
    let out = scratch().join(format!("{name}{}", std::env::consts::DLL_SUFFIX));
    // A loaded DLL finds only what lies beside it or in System32, so it links MinGW's own libraries statically.
    let (compiler, host): (_, &[&str]) = if cfg!(windows) {
        ("gcc", &["-static", "-Wl,--export-all-symbols"])
    } else {
        ("cc", &[])
    };
    let status = Command::new(compiler)
        .args(["-shared", "-fPIC", "-w"])
        .args(host)
        .args(flags)
        .args(sources)
        .arg("-o")
        .arg(&out)
        .status()
        .unwrap_or_else(|error| {
            panic!("the native fixtures need a C compiler named `{compiler}`: {error}")
        });
    assert!(status.success(), "{compiler} failed building {name}");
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

fn sqlite() -> &'static Path {
    static LIB: OnceLock<PathBuf> = OnceLock::new();
    LIB.get_or_init(|| sqlite_built("sqlite", "-O1"))
}

fn sqlite_built(name: &str, level: &str) -> PathBuf {
    let dir = Path::new(FIXTURES).join("sqlite");
    let flags = [
        level,
        "-DSQLITE_THREADSAFE=0",
        "-DSQLITE_OMIT_LOAD_EXTENSION",
    ]
    .map(String::from)
    .into_iter()
    .chain([format!("-I{}", dir.display())])
    .collect::<Vec<_>>();
    build(name, &c_files(&dir), &flags)
}
fn locked(library: &str, path: &Path) -> LockedLibrary {
    LockedLibrary {
        library: library.to_string(),
        triple: host_triple(),
        sha256: wizexec::sha256::sha256(&std::fs::read(path).unwrap()),
        path: path.strip_prefix(scratch()).unwrap().to_path_buf(),
    }
}

fn sources(libraries: Vec<LockedLibrary>) -> Sources {
    Sources {
        root: scratch().to_path_buf(),
        components: Vec::new(),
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
    run_with(modules, libraries, None)
}

fn checked_modules(modules: &[Module]) -> (Vec<project::ModuleData>, wizc::check::Checked) {
    let modules = analyzed(modules);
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
    (modules, checked)
}

/// What the compiler under test makes of `modules`, the Wizzy frontend reading them as a project.
fn compiled(modules: &[Module]) -> Program {
    static PROJECTS: AtomicUsize = AtomicUsize::new(0);
    let (loaded, checked) = checked_modules(modules);
    let units: Vec<_> = loaded.iter().map(|module| module.unit()).collect();
    let project = scratch().join(format!(
        "project-{}",
        PROJECTS.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(
        project.join("wzi.toml"),
        "[package]\nname = \"native\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    for (name, source) in modules {
        std::fs::write(project.join(format!("src/{name}.wzi")), source).unwrap();
    }
    image_source::program(image_source::of_project(&project), || {
        vm::compile(&checked, &units)
    })
    .unwrap()
}

/// `main` on a production driver: unflagged, or with `--deny-all` and an `--allow` for each of `allow`.
fn run_with(modules: &[Module], libraries: Vec<LockedLibrary>, allow: Option<&[&str]>) -> Ran {
    let modules = modules.to_vec();
    let sources = sources(libraries);
    let allow: Option<Vec<String>> =
        allow.map(|flags| flags.iter().map(ToString::to_string).collect());
    std::thread::spawn(move || {
        let program = compiled(&modules);
        let launch = match &allow {
            None => Launch::unflagged_for(&program),
            Some(flags) => {
                Launch::derive(&program, &Allowance::parse(flags, true).unwrap()).unwrap()
            }
        }
        .with_components(sources);
        let mut printed = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = ProductionDriver::new(Vec::new(), 7, &mut printed, &mut stderr);
        let outcome =
            vm::run_compiled_main(&program, &launch, &mut driver, ExecutionProfile::default());
        drop(driver);
        Ran {
            stdout: String::from_utf8(printed).unwrap(),
            outcome,
        }
    })
    .join()
    .unwrap()
}

/// Every `test` block under `--deny-all`, as `wzi test` launches each one; the failures, by test name.
fn test_denied(modules: &[Module], libraries: Vec<LockedLibrary>) -> Vec<(String, Option<String>)> {
    let modules = modules.to_vec();
    let sources = sources(libraries);
    std::thread::spawn(move || {
        let program = compiled(&modules);
        let allowance = Allowance::parse(&[], true)
            .unwrap()
            .with_locked(Some(sources));
        Tests::select(&program, None)
            .run_bounded(7, ExecutionProfile::default(), &allowance, None)
            .unwrap()
            .tests
            .into_iter()
            .map(|test| (test.name, test.failure))
            .collect()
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
        callbacks none
        reentrancy none

    fn half(n: Int) -> Result<Int, CbError>
        symbol \"cb_half\"
        returns size-or-error
        callbacks none
        reentrancy none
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
        callbacks visit via 2 abort 1
        reentrancy none

    fn len(text: read String) -> Int
        symbol \"cb_len\"
        returns value
        callbacks none
        reentrancy none

    fn fill(dst: inout Bytes, byte: Uint8, count: Uint64) -> Result<Int, CbError>
        symbol \"cb_fill\"
        returns size-or-error
        callbacks none
        reentrancy none

    fn lie(dst: inout Bytes) -> Result<Int, CbError>
        symbol \"cb_lie\"
        returns size-or-error
        callbacks none
        reentrancy none

    fn status(code: Int32) -> Result<(), CbError>
        symbol \"cb_status\"
        returns status
        callbacks none
        reentrancy none

    fn wide(a: Uint32, b: Int8) -> Int32
        symbol \"cb_wide\"
        returns value
        callbacks none
        reentrancy none

    fn scale(x: Float, f: Float32) -> Float
        symbol \"cb_scale\"
        returns value
        callbacks none
        reentrancy none

    fn open(n: Int) -> Option<Cell>
        symbol \"cb_open\"
        returns nullable-handle
        callbacks none
        reentrancy none

    fn value(cell: read Cell) -> Int
        symbol \"cb_value\"
        returns value
        callbacks none
        reentrancy none

    fn live() -> Int
        symbol \"cb_live\"
        returns value
        callbacks none
        reentrancy none

    fn retain(visit: fn(Int, Int) -> Int)
        symbol \"cb_retain\"
        returns value
        callbacks visit via 1 abort 1
        reentrancy none

    fn fire(n: Int) -> Int
        symbol \"cb_fire\"
        returns value
        callbacks none
        reentrancy none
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
        ran.lines(),
        [
            "visit 0 0",
            "visit 1 1",
            "visit 2 4",
            "visit 3 9",
            "Ok(4)",
            "6",
            "2",
            "3.0"
        ]
    );
}

#[test]
fn a_callback_completes_nonparking_channel_operations() {
    let modules = cb_modules(
        r#"
fn forward(visit: fn(Int, Int) -> Int uses io) -> Result<Int, CbError> uses io {
    cb.each(1, visit)
}

fn main() uses io {
    let messages: Channel<Int> = channel(1)
    let total = forward(fn(_index: Int, _value: Int) -> Int {
        messages.send(7)
        print("{messages.receive()}")
        messages.close()
        print("{messages.receive()}")
        0
    })
    print("{total}")
    let empty: Channel<Int> = channel(0)
    let _ = forward(fn(_index: Int, _value: Int) -> Int {
        let _ = empty.receive()
        0
    })
    print("unreachable")
}
"#,
    );
    let (modules, checked) = checked_modules(&modules);
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile_mono(&checked, &units).unwrap();
    let record = wizexec::authority::record::LaunchRecord {
        launch: Launch::unflagged_for(&program).with_components(sources(cb_lock())),
        profile: ExecutionProfile::default(),
    };
    for native in [false, true] {
        let mut printed = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = ProductionDriver::new(Vec::new(), 7, &mut printed, &mut stderr);
        let outcome = if native {
            wizgen::load(&program, &record).unwrap().run(&mut driver)
        } else {
            vm::run_compiled_main(&program, &record.launch, &mut driver, record.profile)
        };
        drop(driver);
        assert!(
            outcome
                .failure
                .as_deref()
                .is_some_and(|failure| failure.contains("callback-suspends")),
            "native: {native}, {outcome:?}"
        );
        assert_eq!(
            String::from_utf8(printed).unwrap(),
            "Some(7)\nNone\nOk(1)\n"
        );
    }
}

#[test]
fn a_foreign_callback_accepts_a_builtin_function_value() {
    let modules = cb_modules(
        r#"
binding measurement from "cbx" {
    abi c
    trust trusted-native
    affinity any
    twin none
    error CbError

    fn measure(value: Float, measure: fn(Float) -> Float) -> Float
        symbol "cb_measure"
        returns value
        callbacks measure via 2 abort 1
        reentrancy none
}

fn main() uses io {
    print("{measurement.measure(9.0, sqrt)}")
    print("{measurement.measure(-1.0, sqrt)}")
}
"#,
    );
    let (modules, checked) = checked_modules(&modules);
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile_mono(&checked, &units).unwrap();
    let record = wizexec::authority::record::LaunchRecord {
        launch: Launch::unflagged_for(&program).with_components(sources(cb_lock())),
        profile: ExecutionProfile::default(),
    };
    for native in [false, true] {
        let mut printed = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = ProductionDriver::new(Vec::new(), 7, &mut printed, &mut stderr);
        let outcome = if native {
            wizgen::load(&program, &record).unwrap().run(&mut driver)
        } else {
            vm::run_compiled_main(&program, &record.launch, &mut driver, record.profile)
        };
        drop(driver);
        assert!(
            outcome
                .failure
                .as_deref()
                .is_some_and(|failure| failure.contains("sqrt has no real result")),
            "native: {native}, {outcome:?}"
        );
        assert_eq!(String::from_utf8(printed).unwrap(), "3.0\n");
    }
}

fn main_of(body: &str) -> Vec<Module> {
    cb_modules(&format!("fn main() uses io {{\n{body}\n}}\n"))
}

fn cause(ran: &Ran) -> &FailureCause {
    &ran.outcome
        .failure_detail
        .as_ref()
        .unwrap_or_else(|| panic!("expected a typed failure, got {:?}", ran.outcome.failure))
        .cause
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
        callbacks none
        reentrancy none

    fn open(path: read String) -> Option<Db>
        symbol \"wzk_open\"
        returns nullable-handle
        callbacks none
        reentrancy none

    fn run(db: read Db, sql: read String) -> Result<(), SqliteError>
        symbol \"wzk_exec\"
        returns status
        callbacks none
        reentrancy none

    fn rows(db: read Db, sql: read String, on_row: fn(Int) -> Int uses io) -> Result<(), SqliteError>
        symbol \"wzk_query_int\"
        returns status
        callbacks on_row via 3 abort 1
        reentrancy none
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
fn a_foreign_resource_handle_is_closed_exactly_once() {
    let ran = run(
        &main_of(
            r#"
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
"#,
        ),
        cb_lock(),
    );
    ok(&ran);
    assert_eq!(ran.lines(), ["0", "41", "1", "0"]);
}

#[test]
fn the_parity_operations_give_their_results_through_the_native_boundary() {
    let ran = run(
        &main_of(
            "    print(\"{cbt.half(9).unwrap()}\")
    print(\"{cbt.add(4000000000, 6)}\")",
        ),
        cb_lock(),
    );
    ok(&ran);
    assert_eq!(ran.lines(), ["4", "4000000006"]);
}

/// Two libraries no other test loads, opened at once by several programs: each binding resolves its own library.
#[test]
fn libraries_loaded_at_once_from_many_threads_each_resolve_their_own_symbols() {
    let cb = build(
        "cbx_at_once",
        &c_files(&Path::new(FIXTURES).join("cb_export")),
        &["-O0".into(), "-pthread".into()],
    );
    let db = sqlite_built("sqlite_at_once", "-O0");
    let start = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        let programs: Vec<_> = (0..8)
            .map(|index| {
                let (start, cb, db) = (&start, &cb, &db);
                scope.spawn(move || {
                    let (modules, libraries, expected) = if index % 2 == 0 {
                        (
                            main_of("    print(\"{cbt.add(2, 3)}\")"),
                            vec![locked("cbx", cb)],
                            "5",
                        )
                    } else {
                        (
                            sqlite_modules(
                                "fn main() uses io {
    print(\"{sqlite.version() >= 3000000}\")
}
",
                            ),
                            vec![locked("libwzk_sqlite", db)],
                            "true",
                        )
                    };
                    start.wait();
                    let ran = run(&modules, libraries);
                    ok(&ran);
                    assert_eq!(ran.lines(), [expected]);
                })
            })
            .collect();
        for program in programs {
            program.join().unwrap();
        }
    });
}

const TOUCH: &str = "
pub enum TouchError {
    Other(Int)
}

pub fn from_code(code: Int64) -> TouchError {
    Other(code)
}

binding toucher from \"libtouch\" {
    abi c
    trust opaque-native
    affinity any
    twin none
    error TouchError

    fn touch() -> Int
        symbol \"wzk_touch\"
        returns value
        callbacks none
        reentrancy none
}

pub fn wrapped() -> Int {
    toucher.touch()
}
";

const PID: &str = "
pub enum PidError {
    Other(Int)
}

pub fn from_code(code: Int64) -> PidError {
    Other(code)
}

binding host from \"cbx\" {
    abi c
    trust opaque-native
    affinity any
    twin none
    error PidError

    fn pid() -> Int32
        symbol \"getpid\"
        returns value
        callbacks none
        reentrancy none
}

fn main() uses io {
    print(\"pid {host.pid()}\")
}
";

/// A library's initializers are native code: only a binding the launch runs, and a restricted launch grants, loads its library,
/// and a binding takes only symbols its verified library defines itself.
#[test]
fn a_library_loads_only_for_a_binding_the_launch_runs_and_binds_only_its_own_symbols() {
    let marker = scratch().join("touched");
    let touch = build(
        "touch",
        &c_files(&Path::new(FIXTURES).join("touch")),
        &[format!(
            "-DTOUCH_PATH=\"{}\"",
            marker.display().to_string().replace('\\', "/")
        )],
    );
    let lock = || vec![locked("libtouch", &touch)];
    let idle = [(
        "main",
        format!(
            "{TOUCH}\nfn main() uses io {{\n    print(\"idle\")\n}}\n\ntest \"plain\" {{\n    assert 1 == 1\n}}\n"
        ),
    )];
    for allow in [None, Some(&["io"][..])] {
        let ran = run_with(&idle, lock(), allow);
        ok(&ran);
        assert_eq!(ran.lines(), ["idle"]);
    }
    assert_eq!(test_denied(&idle, lock()), [("plain".to_string(), None)]);
    assert!(
        !marker.exists(),
        "the library of a binding nothing runs was loaded"
    );
    let reached = [(
        "main",
        format!("{TOUCH}\nfn main() uses io {{\n    print(\"{{wrapped()}}\")\n}}\n"),
    )];
    let ran = run_with(&reached, lock(), Some(&["io", "native:main.toucher"]));
    ok(&ran);
    assert_eq!(ran.lines(), ["7"]);
    assert!(marker.exists(), "the granted binding's library was loaded");

    let ran = run(&[("main", PID.to_string())], cb_lock());
    // Windows looks a name up in the library alone; elsewhere the lookup reaches the C library it links.
    let refusal = if cfg!(windows) {
        "has no symbol"
    } else {
        "does not define"
    };
    assert!(
        ran.failure().contains(&format!(
            "error[native-symbol-missing]: `cbx` {refusal} `getpid`"
        )),
        "{}",
        ran.failure()
    );
    assert_eq!(ran.stdout, "", "main never ran");
}
