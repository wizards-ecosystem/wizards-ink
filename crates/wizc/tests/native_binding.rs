//! The native boundary end to end: vendored C built with `cc`, declared in Wizzy, called through the shape table.
#![cfg(target_os = "linux")]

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
