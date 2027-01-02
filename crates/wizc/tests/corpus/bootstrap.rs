use super::*;
use crate::oracle::OracleTally;
use std::fs;
use std::process::Command;
use wizexec::authority::record::LaunchRecord;
use wizexec::sha256::sha256_hex;
use wizgen::{Target, Toolchain};

#[test]
fn a_named_twin_refuses_a_callback_that_parks() {
    let main = r#"
import helper
import std.time

pub enum CbError {
    Other(Int)
}

pub fn from_code(code: Int64) -> CbError {
    Other(code)
}

binding cb from "cbx" {
    abi c
    trust trusted-native
    affinity any
    twin helper
    error CbError

    fn each(visit: fn(Int) -> Int uses time) -> Int
        symbol "cb_each"
        returns value
        callbacks visit via 1 abort 1
        reentrancy none
}

fn main() uses time {
    let visit = fn(value: Int) -> Int {
        time.sleep_ms(1)
        value
    }
    let _ = cb.each(visit)
}
"#;
    let helper = r"
pub fn each(visit: fn(Int) -> Int uses time) -> Int uses time {
    visit(4)
}
";
    let diagnostics = qualified_project_diagnostics(main, helper);
    let codes: Vec<_> = diagnostics.iter().map(|row| row.diagnostic.code).collect();
    assert_eq!(codes, ["callback-suspends"]);
}

#[test]
fn a_native_twin_qualifier_requires_its_import() {
    let source = r#"
pub enum CbError {
    Other(Int)
}

pub fn from_code(code: Int64) -> CbError {
    Other(code)
}

binding cb from "cbx" {
    abi c
    trust trusted-native
    affinity any
    twin fake
    error CbError

    fn add(fake: Int) -> Int
        symbol "cb_add"
        returns value
        callbacks none
        reentrancy none
}

fn main() {
    assert cb.add(41) == 42
}
"#;
    let missing = format!("{source}\nfn add(fake: Int) -> Int {{ fake }}\n");
    let diagnostics = qualified_project_diagnostics(&missing, "");
    let codes: Vec<_> = diagnostics.iter().map(|row| row.diagnostic.code).collect();
    assert_eq!(codes, ["foreign-clause-name", "unknown-name"]);

    let imported = format!("import helper as fake\n{source}");
    let helper = "pub fn add(n: Int) -> Int { n + 1 }\n";
    assert!(qualified_project_diagnostics(&imported, helper).is_empty());
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn both_nullable_native_handle_spellings_run_from_verified_images() {
    let _ = native_core_coverage();
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(crate) fn native_core_coverage() -> &'static BTreeSet<Rule> {
    static COVERAGE: OnceLock<BTreeSet<Rule>> = OnceLock::new();
    COVERAGE.get_or_init(run_native_core_coverage)
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn run_native_core_coverage() -> BTreeSet<Rule> {
    use wizexec::foreign::native::libraries::host_triple;
    use wizexec::foreign::sources::{LockedLibrary, Sources};
    use wizexec::runtime::ProductionDriver;

    let source = r#"
pub enum CbError {
    Other(Int)
}

pub fn from_code(code: Int64) -> CbError {
    Other(code)
}

binding cb from "cbx" {
    abi c
    trust trusted-native
    affinity any
    twin none
    error CbError
    resource Cell cleanup "cb_close"

    fn open_short(n: Int) -> Cell?
        symbol "cb_open"
        returns nullable-handle
        callbacks none
        reentrancy none

    fn open_full(n: Int) -> Option<Cell>
        symbol "cb_open"
        returns nullable-handle
        callbacks none
        reentrancy none

    fn value(owner: read Cell) -> Int
        symbol "cb_value"
        returns value
        callbacks none
        reentrancy none

    fn live() -> Int
        symbol "cb_live"
        returns value
        callbacks none
        reentrancy none
}

fn absent(result: Cell?) {
    match result {
        Some(_) => panic("expected a null handle")
        None => ()
    }
    assert cb.live() == 0
}

fn present(result: Cell?, expected: Int) {
    match result {
        Some(owner) => {
            assert cb.live() == 1
            assert cb.value(owner) == expected
        }
        None => panic("expected a live handle")
    }
    assert cb.live() == 0
}

fn main() {
    absent(cb.open_short(-1))
    present(cb.open_short(17), 17)
    absent(cb.open_full(-1))
    present(cb.open_full(42), 42)
}
"#;
    let file = "nullable_native_handles.wzi";
    let modules = project::with_prelude(vec![analyzed_at(
        "main",
        file,
        source.into(),
        Level::CURRENT,
    )])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let seed = vm::compile_mono(&checked, &units).expect("the seed compiles both spellings");
    let image = frontend_output(
        &["internal", "image", file],
        &standard_files(),
        source.as_bytes(),
    )
    .expect("Wizzy writes an image with both wrappers");
    let wizzy = image::decode(&image).expect("the Wizzy image verifies");

    let root = std::env::temp_dir().join(format!("wizzy-nullable-handles-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let path = PathBuf::from("cb_export.so");
    let library = root.join(&path);
    let fixture = repo().join("crates/wizc/tests/fixtures/native/cb_export/cb_export.c");
    let status = Command::new("cc")
        .args(["-shared", "-fPIC", "-pthread"])
        .arg(fixture)
        .arg("-o")
        .arg(&library)
        .status()
        .expect("compile the native fixture");
    assert!(status.success(), "cc exited with {status}");
    let sha256 = wizexec::sha256::sha256(&fs::read(&library).unwrap());
    let sources = Sources {
        root: root.clone(),
        components: Vec::new(),
        libraries: vec![LockedLibrary {
            library: "cbx".into(),
            triple: host_triple(),
            sha256,
            path,
        }],
    };
    let launch = Launch::unflagged_for(&wizzy).with_components(sources.clone());
    for (name, program) in [("seed", &seed), ("Wizzy", &wizzy)] {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let outcome = {
            let mut driver = ProductionDriver::new(Vec::new(), 7, &mut stdout, &mut stderr);
            vm::run_compiled_main(program, &launch, &mut driver, ExecutionProfile::default())
        };
        assert_eq!(outcome.failure, None, "{name}");
        assert_eq!(outcome.entry_error, None, "{name}");
        assert_eq!(outcome.code, 0, "{name}");
        assert!(
            stdout.is_empty(),
            "{name}: {:?}",
            String::from_utf8_lossy(&stdout)
        );
        assert!(
            stderr.is_empty(),
            "{name}: {:?}",
            String::from_utf8_lossy(&stderr)
        );
    }
    let callback_source = r#"
pub enum CbError {
    Other(Int)
}

pub fn from_code(code: Int64) -> CbError {
    Other(code)
}

binding cb from "cbx" {
    abi c
    trust trusted-native
    affinity any
    twin none
    error CbError

    fn each(n: Int, visit: fn(Int, Int) -> Int uses io) -> Result<Int, CbError>
        symbol "cb_each"
        returns size-or-error
        callbacks visit via 2 abort 1
        reentrancy none
}

fn main() uses io {
    let completed = cb.each(3, fn(index: Int, value: Int) -> Int {
        print("visit {index} {value}")
        0
    })
    print("{completed}")
    let _ = cb.each(3, fn(index: Int, value: Int) -> Int {
        print("stop {index} {value}")
        if index == 1 { panic("callback stopped") }
        0
    })
    print("unreachable")
}
"#;
    let callback_modules = project::with_prelude(vec![analyzed_at(
        "main",
        "native_callback.wzi",
        callback_source.into(),
        Level::CURRENT,
    )])
    .unwrap();
    let callback_checked = project::check_modules(&callback_modules, 0).unwrap();
    let callback_units: Vec<_> = callback_modules.iter().map(ModuleData::unit).collect();
    let callback_image = vm::compile_mono(&callback_checked, &callback_units).unwrap();
    let denied = Allowance::parse(&[], true).unwrap();
    let withheld = Launch::derive(&callback_image, &denied)
        .unwrap_err()
        .withheld;
    assert_eq!(withheld.effects, ["io"]);
    assert_eq!(
        withheld.native,
        [wizexec::authority::NativeReach {
            binding: "main.cb".into(),
            class: wizir::foreign::evidence::EvidenceClass::TrustedNative,
        }]
    );
    let allowed = Allowance::parse(&["io".into(), "native:main.cb".into()], false).unwrap();
    let callback_launch = Launch::derive(&callback_image, &allowed)
        .unwrap()
        .with_components(sources);
    let mut callback_stdout = Vec::new();
    let mut callback_stderr = Vec::new();
    let callback_outcome = {
        let mut driver =
            ProductionDriver::new(Vec::new(), 7, &mut callback_stdout, &mut callback_stderr);
        vm::run_compiled_main(
            &callback_image,
            &callback_launch,
            &mut driver,
            ExecutionProfile::default(),
        )
    };
    assert_eq!(
        String::from_utf8(callback_stdout).unwrap(),
        "visit 0 0\nvisit 1 1\nvisit 2 4\nOk(3)\nstop 0 0\nstop 1 1\n"
    );
    assert!(callback_stderr.is_empty());
    assert!(
        callback_outcome
            .failure
            .as_deref()
            .is_some_and(|failure| failure.contains("callback stopped")),
        "{callback_outcome:?}"
    );
    fs::remove_dir_all(&root).unwrap();
    BTreeSet::from([Rule::GEvidence, Rule::RDirty])
}

#[test]
#[ignore = "requires a staged WIZZY_TOOLCHAIN and a new WIZZY_BOOTSTRAP output directory"]
fn the_compiler_reproduces_its_image_and_executable() {
    let target = Target::host().expect("a native target");
    let root = directory("WIZZY_TOOLCHAIN")
        .canonicalize()
        .expect("the staged toolchain");
    let toolchain = Toolchain::at(&root, target).expect("the runtime and linker");
    let out = directory("WIZZY_BOOTSTRAP");
    fs::create_dir(&out).expect("a fresh directory for this run");
    let out = out.canonicalize().expect("the bootstrap directory");
    let archive = root
        .join("lib/wizzy")
        .join(target.triple())
        .join("libwizbin.a");
    let stage_zero = root
        .join("bin")
        .join(format!("wzi{}", target.executable_suffix()));
    fingerprint(&archive);
    fingerprint(&stage_zero);

    let standard = standard_files();
    let left = out.join("first");
    let right = out.join("second");
    copy_tree(&repo().join("compiler"), &left.join("compiler"));
    for (name, bytes) in &standard.files {
        let path = left.join(name.trim_start_matches('/'));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    copy_tree(&left, &right);
    let a = seed(&stage_zero, &left, target);
    let again = seed(&stage_zero, &right, target);
    compare(
        "A executables",
        &fs::read(&a).unwrap(),
        &fs::read(&again).unwrap(),
    );

    let peaks = GuestPeaks::default();
    let b = rebuild(Parent::A(&a), &left, &toolchain, &peaks);
    let c = rebuild(Parent::B(&b), &right, &toolchain, &peaks);
    compare("B and C images", &b.image, &c.image);
    compare(
        "B and C executables",
        &fs::read(&b.executable).unwrap(),
        &fs::read(&c.executable).unwrap(),
    );
    drop((b.image, c.image, c.program));
    let host = project_fixture();
    for (path, bytes) in &host.files {
        if let Some(file) = path.strip_prefix("/project/") {
            let target = right.join("project").join(file);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, bytes).unwrap();
        }
    }
    let compilers = Generations {
        peaks: &peaks,
        executables: [&a, &b.executable, &c.executable],
        directory: &right,
        program: &b.program,
        record: &b.record,
        host: &host,
        sweep: None,
    };
    let probe = |input: &Path, args: &[&str], code| {
        compilers.compare(&fs::read(input).unwrap(), args, code)
    };
    let hello = repo().join("examples/v0.1/hello.wzi");
    probe(&hello, &["internal", "syntax"], 0);
    probe(&hello, &["internal", "fmt"], 0);
    let mut project = vec!["internal", "project-check", "project"];
    let helper = right.join(HELPER.trim_start_matches('/'));
    probe(&helper, &project, 0);
    project.push("--deny-warnings");
    probe(&helper, &project, 1);
    project.extend(["--format", "json"]);
    let messages = probe(&helper, &project, 1);
    let diagnostics: Vec<Value> = serde_json::from_slice(&messages).unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0]["code"], "hole");
    assert_eq!(diagnostics[0]["file"], HELPER.trim_start_matches('/'));
    let cases = cases();
    let hole = typed_hole_example();
    let (out, warning) =
        compilers.compare_output(hole.source.as_bytes(), &["internal", "check"], 0);
    assert!(out.is_empty());
    assert_eq!(
        warning,
        concat!(
            "warning[hole]: `???` here is Int\n",
            " --> <stdin>:6:21\n",
            "6 |     let port: Int = ???\n",
            "  |                     ^^^\n",
            "  = help: ask what fits with `wzi query fits --file PATH --line LINE --column COLUMN`\n\n",
        )
    );
    let pinned = cases
        .iter()
        .filter(|case| runs(case) && (case.project.is_none() || image_probe(case)))
        .enumerate()
        .filter(|(at, case)| at % 32 == 0 || image_probe(case))
        .map(|(_, case)| case);
    let tally = Mutex::new(OracleTally::new());
    for case in pinned.chain([&hole]) {
        let failures = compilers.case(case, &tally);
        assert!(
            failures.is_empty(),
            "{}: {}",
            case.label,
            failures.join("\n")
        );
    }
    let image = |case: &Case| {
        let bytes = probe(
            &repo().join(&case.label),
            &["internal", "image", &case.file],
            0,
        );
        let built = built_of(case, None).expect("stage 0 checks the probe");
        let program = image::decode(&bytes).expect("the probe image verifies");
        (built, program)
    };
    for label in [INDEX_IMAGE, COMPOUND_IMAGE] {
        let case = cases.iter().find(|case| case.label == label).unwrap();
        let (built, program) = image(case);
        let executable = link_program(&toolchain, &built.launch, &program)
            .unwrap_or_else(|error| panic!("cannot build {label}: {error:?}"));
        compare_executable(
            case,
            &toolchain,
            &built,
            &executable,
            StandaloneWorld::Plain,
        )
        .unwrap_or_else(|error| panic!("{label}: {error:?}"));
    }
    let invalid = right.join("invalid.wzi");
    fs::write(&invalid, "fn main() { let _: Int = true }\n").unwrap();
    probe(&invalid, &["internal", "check"], 1);
    drop(b.program);
    benchmark_pins(cases, &b.executable, &right, &toolchain, &peaks);
    peaks.report();
}

/// B must satisfy the recorded answers even if the two frontends agree on a wrong result.
fn benchmark_pins(
    mut cases: Vec<Case>,
    b: &Path,
    dir: &Path,
    toolchain: &Toolchain,
    peaks: &GuestPeaks,
) {
    const LEETCODE: &str = "evals/leetcode/comparisons/";
    const AWFY: &str = "benchmarks/are-we-fast-yet/";
    cases.retain(|case| case.label.starts_with(LEETCODE) || case.label.starts_with(AWFY));
    cases.extend(run_cases("benchmarks/are-we-fast-yet/soak"));
    for (prefix, required) in [(LEETCODE, 130), (AWFY, 12)] {
        let mut labels = BTreeSet::new();
        for case in cases.iter().filter(|case| case.label.starts_with(prefix)) {
            assert!(runs(case) && labels.insert(&case.label), "{}", case.label);
            if let Golden::Beside(base) = &case.golden {
                assert!(base.with_extension("stdout").is_file(), "{}", case.label);
            }
        }
        assert_eq!(labels.len(), required, "{prefix} pins");
    }
    let verified = Mutex::new(BTreeMap::new());
    let failures = on_workers(&cases, 1, |case| {
        eprintln!("checking B on {}", case.label);
        let output = Command::new(b)
            .current_dir(dir)
            .env_clear()
            .args(["--toolchain", "toolchain", "internal", "image", &case.file])
            .stdin(fs::File::open(repo().join(&case.label)).unwrap())
            .output()
            .expect("run B on the benchmark");
        if !output.status.success() || !output.stderr.is_empty() {
            return vec![format!(
                "B exited with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )];
        }
        let built = built_of(case, None).expect("stage 0 checks the benchmark");
        let program = match image::decode(&output.stdout) {
            Ok(program) => program,
            Err(error) => return vec![error.to_string()],
        };
        let (run, mut failures) = compare_image(case, &built.with_program(program), peaks);
        failures.extend(super::compare(case, &run, false));
        verified
            .lock()
            .unwrap()
            .insert(case.label.clone(), (output.stdout, run));
        failures
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    // Keep executable creation and launch away from concurrent forks. Retain image bytes,
    // not an entire checked program per worker or a second invocation of B.
    let mut images = verified.into_inner().unwrap();
    for case in &cases {
        let label = &case.label;
        eprintln!("linking standalone {label}");
        let (bytes, expected) = images.remove(label).expect("the verified benchmark image");
        let built = built_of(case, None).expect("stage 0 checks the benchmark");
        let program = image::decode(&bytes).expect("the benchmark image verifies");
        let executable = link_program(toolchain, &super::derived(&built, &program), &program)
            .unwrap_or_else(|error| panic!("cannot build {label}: {error:?}"));
        let ran = compare_executable(case, toolchain, &built, &executable, StandaloneWorld::Plain)
            .unwrap_or_else(|error| panic!("{label}: {error:?}"));
        assert_eq!(ran.stdout, expected.stdout, "{label}: executable stdout");
        assert_eq!(ran.stderr, expected.stderr, "{label}: executable stderr");
        assert_eq!(
            ran.exit,
            i32::from(expected.exit),
            "{label}: executable exit"
        );
    }
    eprintln!(
        "B matched the 130 LeetCode and 12 Are We Fast Yet answers on the VM, native tier and standalone executables"
    );
}

fn directory(name: &str) -> PathBuf {
    std::env::var_os(name)
        .unwrap_or_else(|| panic!("set {name}"))
        .into()
}

fn fingerprint(file: &Path) {
    let bytes = fs::read(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    eprintln!("{}  {}", sha256_hex(&bytes), file.display());
}

fn success(command: &Path, output: std::process::Output) -> Vec<u8> {
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{} exited with {}: {}",
        command.display(),
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn seed(wzi: &Path, dir: &Path, target: Target) -> PathBuf {
    let a = dir.join(format!("A{}", target.executable_suffix()));
    let output = Command::new(wzi)
        .current_dir(dir.join("compiler"))
        .env_clear()
        .args(["build", "--output"])
        .arg(&a)
        .output()
        .expect("build the first compiler");
    success(wzi, output);
    fingerprint(&a);
    a
}

/// Report instruction counts on the same input without making either lowering canonical.
fn report_lowering(producer: &str, program: &Program) {
    let mut counts = BTreeMap::new();
    let mut registers = 0_u64;
    let mut instructions = 0_usize;
    for body in &program.bodies {
        registers += u64::from(body.registers);
        instructions += body.code.len();
        for op in &body.code {
            *counts.entry(op.name()).or_insert(0_usize) += 1;
        }
    }
    eprintln!(
        "{producer} WIR-M: {} bodies, {instructions} instructions, {registers} registers",
        program.bodies.len()
    );
    for (name, count) in counts {
        eprintln!("  {name} {count}");
    }
}

struct Generation {
    image: Vec<u8>,
    executable: PathBuf,
    program: Program,
    record: LaunchRecord,
}

#[derive(Clone, Copy)]
enum Parent<'build> {
    A(&'build Path),
    B(&'build Generation),
}

const SELF_BUILD: [&str; 3] = ["internal", "project-image", "compiler"];

fn compare_seeded(
    parent: Parent<'_>,
    dir: &Path,
    child: &Program,
    expected: &[u8],
    peaks: &GuestPeaks,
) {
    let a;
    let (program, seed) = {
        let (modules, entry) =
            project::load_project(&dir.join("compiler")).expect("load the compiler");
        let checked = project::check_modules(&modules, entry).expect("check the compiler");
        match parent {
            Parent::A(_) => {
                let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
                a = vm::compile_mono(&checked, &units).expect("lower the same source with stage 0");
                report_lowering("stage 0", &a);
                report_lowering("Wizzy", child);
                (&a, 0)
            }
            Parent::B(b) => (&b.program, 1),
        }
    };
    let record = LaunchRecord {
        launch: Launch::unflagged_for(program),
        profile: ExecutionProfile::default(),
    };
    let loaded = wizgen::load(program, &record).expect("load the native parent compiler");
    let mut host = Host::default();
    for name in ["toolchain", "compiler"] {
        seed_tree(&dir.join(name), dir, &mut host);
    }
    let mut driver = seeded_frontend_driver(&SELF_BUILD, &host, b"", seed);
    let (outcome, counters) = measured(|| loaded.run(&mut driver));
    let label = format!(
        "native self-build in {} with PCT seed {seed}",
        dir.display()
    );
    if let Some(failure) = outcome.failure.or(outcome.entry_error) {
        panic!("{label}: {failure}");
    }
    assert_eq!(outcome.code, 0, "{label}: {}", driver.stderr);
    assert!(driver.stderr.is_empty(), "{label}: {}", driver.stderr);
    compare(&label, expected, &driver.stdout);
    let compiler = match parent {
        Parent::A(_) => "A-building-B",
        Parent::B(_) => "B-building-C",
    };
    peaks.record("self-build-native", compiler, &counters);
    eprintln!(
        "{label}: {} decisions, image {}",
        driver.decisions().len(),
        sha256_hex(expected)
    );
}

fn rebuild(
    parent: Parent<'_>,
    dir: &Path,
    toolchain: &Toolchain,
    peaks: &GuestPeaks,
) -> Generation {
    let (executable, stage) = match parent {
        Parent::A(path) => (path, "B"),
        Parent::B(b) => (b.executable.as_path(), "C"),
    };
    let output = Command::new(executable)
        .current_dir(dir)
        .env_clear()
        .args(["--toolchain", "toolchain"])
        .args(SELF_BUILD)
        .output()
        .expect("run the previous compiler");
    let bytes = success(executable, output);
    let program =
        image::decode(&bytes).unwrap_or_else(|e| panic!("{stage} failed verification: {e}"));
    compare_seeded(parent, dir, &program, &bytes, peaks);
    let record = LaunchRecord {
        launch: Launch::unflagged_for(&program),
        profile: ExecutionProfile::default(),
    };
    let path = dir.join(format!("{stage}.wzm"));
    fs::write(&path, &bytes).unwrap();
    fingerprint(&path);

    let target = toolchain.target();
    let object = wizgen::object(&program, &record, target)
        .unwrap_or_else(|e| panic!("{stage} did not lower: {e}"));
    let executable = wizgen::link(toolchain, &object).expect("link the compiler");
    let path = dir.join(format!("{stage}{}", target.executable_suffix()));
    fs::write(&path, executable).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fingerprint(&path);
    Generation {
        image: bytes,
        executable: path,
        program,
        record,
    }
}

fn compare(what: &str, first: &[u8], second: &[u8]) {
    if first != second {
        let at = first.iter().zip(second).take_while(|(a, b)| a == b).count();
        panic!(
            "{what} differ at byte {at} (lengths {} and {})",
            first.len(),
            second.len()
        );
    }
}

struct Generations<'run> {
    peaks: &'run GuestPeaks,
    executables: [&'run Path; 3],
    directory: &'run Path,
    program: &'run Program,
    record: &'run LaunchRecord,
    host: &'run Host,
    sweep: Option<&'run crate::schedules::Sweep>,
}

impl Generations<'_> {
    fn compare(&self, source: &[u8], args: &[&str], code: u8) -> Vec<u8> {
        let (out, diagnostics) = self.compare_output(source, args, code);
        if code == 0 {
            assert!(diagnostics.is_empty(), "{args:?}: {diagnostics}");
        }
        out
    }

    fn compare_output(&self, source: &[u8], args: &[&str], code: u8) -> (Vec<u8>, String) {
        use std::io::Write;
        use std::process::Stdio;

        let started = std::time::Instant::now();
        eprintln!("running compiler VM {args:?}");
        let mut driver = frontend_driver(args, self.host, source);
        let result = vm::run_compiled_main(
            self.program,
            &self.record.launch,
            &mut driver,
            self.record.profile,
        );
        if let Some(failure) = result.failure.or(result.entry_error) {
            panic!("{args:?}: {failure}");
        }
        assert_eq!(result.code, code, "{args:?}: {}", driver.stderr);
        eprintln!(
            "ran compiler VM {args:?} in {:.2}s",
            started.elapsed().as_secs_f64()
        );
        let native = |compiler: &Path| {
            let started = std::time::Instant::now();
            eprintln!("running compiler {} {args:?}", compiler.display());
            let mut child = Command::new(compiler)
                .current_dir(self.directory)
                .env_clear()
                .args(["--toolchain", "toolchain"])
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("run the compiler");
            let mut input = child.stdin.take().expect("compiler stdin");
            let output = std::thread::scope(|scope| {
                let writer = scope.spawn(move || input.write_all(source));
                let output = child.wait_with_output().expect("the compiler exits");
                writer.join().unwrap().expect("write the source");
                output
            });
            let name = compiler.display();
            eprintln!(
                "ran compiler {name} {args:?} in {:.2}s",
                started.elapsed().as_secs_f64()
            );
            assert_eq!(
                output.status.code(),
                Some(i32::from(code)),
                "{name} {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            compare(
                &format!("{name} {args:?} stdout and VM"),
                &driver.stdout,
                &output.stdout,
            );
            compare(
                &format!("{name} {args:?} stderr and VM"),
                driver.stderr.as_bytes(),
                &output.stderr,
            );
            output.stdout
        };
        let [a, b, c] = self.executables;
        native(a);
        native(c);
        (native(b), driver.stderr)
    }
}

/// `WIZZY_PART=K/N` selects index K-1 modulo N from ordinary cases and four compiler work units.
fn part() -> Option<(usize, usize)> {
    let wanted = std::env::var("WIZZY_PART").ok()?;
    let (part, parts) = wanted
        .split_once('/')
        .and_then(|(part, parts)| Some((part.parse::<usize>().ok()?, parts.parse::<usize>().ok()?)))
        .filter(|(part, parts)| (1..=*parts).contains(part))
        .unwrap_or_else(|| panic!("WIZZY_PART={wanted} is not K/N"));
    Some((part - 1, parts))
}

#[derive(Clone, Copy, Debug)]
enum CompilerWork {
    Formatting,
    Diagnostics,
    Image,
    Behavior,
}

impl CompilerWork {
    const ALL: [Self; 4] = [
        Self::Formatting,
        Self::Diagnostics,
        Self::Image,
        Self::Behavior,
    ];
}

#[test]
#[ignore = "requires retained bootstrap artifacts; compares all corpus inputs"]
fn retained_generations_compare_corpus() {
    let builds = directory("WIZZY_BOOTSTRAP")
        .canonicalize()
        .expect("the retained builds directory");
    let first = builds.join("first");
    let second = builds.join("second");
    let target = Target::host().expect("a native target");
    let suffix = target.executable_suffix();
    let compilers = [
        first.join(format!("A{suffix}")),
        first.join(format!("B{suffix}")),
        second.join(format!("C{suffix}")),
    ];
    let manifest: Value = serde_json::from_slice(
        &fs::read(builds.parent().unwrap().join("manifest.json"))
            .expect("the bootstrap manifest beside builds"),
    )
    .expect("a bootstrap manifest");
    assert_eq!(manifest["kind"], "wizzy-bootstrap-v1");
    let b_image = first.join("B.wzm");
    for (name, path) in [
        ("first/A", &compilers[0]),
        ("second/A", &second.join(format!("A{suffix}"))),
        ("B", &compilers[1]),
        ("C", &compilers[2]),
        ("B.wzm", &b_image),
        ("C.wzm", &second.join("C.wzm")),
    ] {
        let bytes = fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let expected = manifest["artifacts"][name]["sha256"]
            .as_str()
            .unwrap_or_else(|| panic!("the manifest lacks {name}"));
        assert_eq!(sha256_hex(&bytes), expected, "{}", path.display());
    }
    let source = repo().join("compiler");
    let sources = wzi_files(&source, true);
    for dir in [&first, &second] {
        let compiler = dir.join("compiler");
        let retained = wzi_files(&compiler, true);
        assert_eq!(sources.len(), retained.len(), "compiler source count");
        for path in &sources {
            let relative = path.strip_prefix(&source).unwrap();
            assert_eq!(
                fs::read(path).unwrap(),
                fs::read(compiler.join(relative)).unwrap(),
                "{}",
                relative.display()
            );
        }
        assert_eq!(
            fs::read(source.join("wzi.toml")).unwrap(),
            fs::read(compiler.join("wzi.toml")).unwrap()
        );
        for (name, bytes) in &standard_files().files {
            assert_eq!(
                *bytes,
                fs::read(dir.join(name.trim_start_matches('/'))).unwrap(),
                "{name}"
            );
        }
    }
    let b = image::decode(&fs::read(&b_image).unwrap()).expect("B's image verifies");
    let launch = Launch::unflagged_for(&b);
    let standard = standard_files();
    let record = LaunchRecord {
        launch,
        profile: ExecutionProfile::default(),
    };
    let sweep = crate::schedules::Sweep::full();
    let peaks = GuestPeaks::default();
    let generations = Generations {
        peaks: &peaks,
        executables: compilers.each_ref().map(PathBuf::as_path),
        program: &b,
        host: &standard,
        record: &record,
        directory: &first,
        sweep: Some(&sweep),
    };
    let (skipped, parts) = part().unwrap_or((0, 1));
    let whole = parts == 1 && std::env::var_os("WIZZY_CASES").is_none();
    let mut chosen = Vec::new();
    let mut compiler = None;
    let mut compiler_work = Vec::new();
    let mut index = 0;
    for case in cases().into_iter().filter(|case| selected(&case.label)) {
        if case.label == "compiler" {
            for work in CompilerWork::ALL {
                if index % parts == skipped {
                    compiler_work.push(work);
                }
                index += 1;
            }
            assert!(compiler.replace(case).is_none(), "duplicate compiler case");
        } else {
            if index % parts == skipped {
                chosen.push(case);
            }
            index += 1;
        }
    }
    let work_count = chosen.len() + compiler_work.len();
    require_selection(work_count);
    assert!(work_count != 0, "no corpus work units");
    let tally = Mutex::new(OracleTally::new());
    let mut failures =
        on_workers_where(&chosen, 1, |_| true, |case| generations.case(case, &tally));
    // Give the largest compilation the machine to itself.
    for &work in &compiler_work {
        let case = compiler
            .as_ref()
            .expect("selected compiler work has a case");
        failures.extend(on_workers_where(
            std::slice::from_ref(case),
            1,
            |_| true,
            |case| generations.compiler(case, &sources, &b_image, &tally, work),
        ));
    }
    peaks.report();
    if whole {
        assert!(compiler.is_some());
        assert_eq!(compiler_work.len(), CompilerWork::ALL.len());
        failures.extend(tally.into_inner().unwrap().summary(true));
        sweep.finish(&mut failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let projects = chosen.iter().filter(|case| case.project.is_some()).count();
    eprintln!(
        "compared {} single files and {projects} projects or refusals, plus {} compiler work units{}",
        chosen.len() - projects,
        compiler_work.len(),
        if whole { "" } else { " (filtered)" }
    );
}

impl Generations<'_> {
    fn case(&self, case: &Case, tally: &Mutex<OracleTally>) -> Vec<String> {
        eprintln!("comparing {}", case.label);
        let Some(root) = &case.project else {
            return self.single_file(case, tally);
        };
        for (label, source) in project_sources(root) {
            self.formatting(&label, &source, Level::CURRENT);
        }
        let disk = materialized(root).expect("a host that supports project fixtures");
        let failures = self.project(case, &disk, tally);
        if disk != *root {
            fs::remove_dir_all(disk).unwrap();
        }
        failures
    }

    fn compiler(
        &self,
        case: &Case,
        sources: &[PathBuf],
        retained: &Path,
        tally: &Mutex<OracleTally>,
        work: CompilerWork,
    ) -> Vec<String> {
        eprintln!("comparing compiler {work:?}");
        match work {
            CompilerWork::Formatting => {
                for path in sources {
                    eprintln!("comparing compiler formatting {}", path.display());
                    let source = fs::read_to_string(path).unwrap();
                    let formatted =
                        wizc::fmt::format(&source).expect("stage 0 formats the compiler");
                    let actual = self.compare(source.as_bytes(), &["internal", "fmt"], 0);
                    compare(&path.display().to_string(), formatted.as_bytes(), &actual);
                }
            }
            CompilerWork::Diagnostics | CompilerWork::Image => {
                let mut files = self.host.clone();
                seed_tree(&self.directory.join("compiler"), self.directory, &mut files);
                let compiler = Generations {
                    host: &files,
                    ..*self
                };
                match work {
                    CompilerWork::Diagnostics => {
                        let mut check = SELF_BUILD.to_vec();
                        check[1] = "project-check";
                        check.extend(["--format", "json", "--deny-warnings"]);
                        compiler.diagnostics(b"", &check, &[]);
                    }
                    CompilerWork::Image => {
                        let (image, counters) = measured(|| compiler.compare(b"", &SELF_BUILD, 0));
                        self.peaks
                            .record("self-build-vm", "B-building-C", &counters);
                        compare(
                            "self-compilation and B",
                            &fs::read(retained).unwrap(),
                            &image,
                        );
                    }
                    CompilerWork::Formatting | CompilerWork::Behavior => unreachable!(),
                }
            }
            CompilerWork::Behavior => {
                let built = built_of(case, Some(&self.directory.join("compiler")))
                    .expect("stage 0 builds the compiler");
                let expected = wizc::api::diagnostics_of(&built.modules, &built.checked).unwrap();
                assert!(expected.is_empty(), "stage 0 diagnostics: {expected:?}");
                return self.compare_built(case, built, &fs::read(retained).unwrap(), tally);
            }
        }
        Vec::new()
    }

    fn diagnostics(&self, source: &[u8], args: &[&str], expected: &[wizc::api::FileDiagnostic]) {
        let refused = expected
            .iter()
            .any(|d| d.diagnostic.severity == wizc::diagnostics::Severity::Error);
        let actual = self.compare(source, args, u8::from(refused));
        let entries: Value = serde_json::from_slice(&actual).expect("JSON diagnostics");
        assert_eq!(entries, serde_json::to_value(expected).unwrap(), "{args:?}");
    }

    fn formatting(&self, label: &str, source: &str, level: Level) {
        let args = ["internal", "fmt"];
        match wizc::fmt::format_at(source, level) {
            Ok(expected) => {
                let actual = self.compare(source.as_bytes(), &args, 0);
                compare(label, expected.as_bytes(), &actual);
            }
            Err(wizc::fmt::FormatError::Diagnostics(found)) => {
                let input = wizc::diagnostics::Source::new("<stdin>", source).unwrap();
                let mut expected = String::new();
                for diagnostic in &found {
                    input.render_into(diagnostic, &mut expected).unwrap();
                    expected.push_str("\n\n");
                }
                let (out, error) = self.compare_output(source.as_bytes(), &args, 1);
                assert!(
                    out.is_empty() && !error.is_empty(),
                    "{label}: formatter refusal"
                );
                compare(label, expected.as_bytes(), error.as_bytes());
            }
            Err(wizc::fmt::FormatError::Compiler(error)) => {
                panic!("{label}: stage 0 formatter: {error}")
            }
        }
    }

    fn single_file(&self, case: &Case, tally: &Mutex<OracleTally>) -> Vec<String> {
        let input = case.source.as_bytes();
        self.formatting(&case.label, &case.source, case.level);
        let module = analyzed_at("main", "stdin.wzi", case.source.clone(), case.level);
        let mut expected = if case.mode == Mode::Run {
            let modules = project::with_prelude(vec![module]).expect("load standard sources");
            let checked = project::check_modules(&modules, 0).expect("check source");
            wizc::api::diagnostics_of(&modules, &checked).unwrap()
        } else {
            wizc::api::Session::from_modules(vec![module], 0)
                .expect("open recoverable source")
                .diagnostics()
                .unwrap()
        };
        for diagnostic in &mut expected {
            if diagnostic.file == "stdin.wzi" {
                diagnostic.file = "<stdin>".to_string();
            }
        }
        self.diagnostics(input, &["internal", "check", "--format", "json"], &expected);
        if case.mode != Mode::Run {
            return Vec::new();
        }
        let bytes = self.compare(input, &["internal", "image", &case.file], 0);
        let built = built_of(case, None).expect("stage 0 builds the run case");
        self.compare_built(case, built, &bytes, tally)
    }

    fn project(&self, case: &Case, disk: &Path, tally: &Mutex<OracleTally>) -> Vec<String> {
        let mut files = self.host.clone();
        seed_tree(disk, Path::new("/"), &mut files);
        let project = Generations {
            host: &files,
            ..*self
        };
        let name = disk.to_str().expect("a UTF-8 project path");
        let args = ["internal", "project-image", name];
        let mut check = args.to_vec();
        check[1] = "project-check";
        check.extend(["--format", "json"]);
        if case.mode != Mode::Run {
            let session = wizc::api::Session::open_project(disk).expect("open the project");
            project.diagnostics(b"", &check, &session.diagnostics().unwrap());
            return Vec::new();
        }
        let built = match project::load_project(disk) {
            Ok((modules, entry)) => {
                build_modules(case, modules, entry).expect("stage 0 builds the run project")
            }
            Err(wizc::compiler_control::CompilerError::Load(error)) => {
                let (out, diagnostics) = project.compare_output(b"", &args, 1);
                assert!(out.is_empty(), "an invalid package produced an image");
                assert_eq!(diagnostics, syntax::dump::load_error(&error));
                let refused = Observed {
                    stdout: Vec::new(),
                    stderr: format!("{error}\n"),
                    exit: 1,
                    counted: Counted::default(),
                };
                return super::compare(case, &refused, false);
            }
            Err(error) => panic!("{}: {error}", case.label),
        };
        let expected = wizc::api::diagnostics_of(&built.modules, &built.checked).unwrap();
        project.diagnostics(b"", &check, &expected);
        let bytes = project.compare(b"", &args, 0);
        self.compare_built(case, built, &bytes, tally)
    }

    fn compare_built(
        &self,
        case: &Case,
        built: Built,
        bytes: &[u8],
        tally: &Mutex<OracleTally>,
    ) -> Vec<String> {
        let program = match verified_case_image(case, &built, bytes, self.peaks) {
            Ok(program) => program,
            Err(error) => return vec![error],
        };
        if built.checked.main_entry().is_none() {
            let judgement = crate::oracle::Judgement::NotJudged("it has no main".to_string());
            return tally
                .lock()
                .unwrap()
                .record(case, judgement)
                .into_iter()
                .collect();
        }
        let mut driver = host(case, scheduled_by(ScheduleStrategy::Fifo));
        let built = built.with_program(program);
        let (run, mut failures) =
            compare_image_on(case, &built, &mut driver, self.sweep, self.peaks);
        failures.extend(super::compare(case, &run, false));
        let judgement = crate::oracle::judge(
            &built,
            case,
            &run,
            driver.host_occurrences(),
            wizcore::Schedule::Fifo,
            Some(driver.decisions()),
            true,
        );
        if let Some(failure) = tally.lock().unwrap().record(case, judgement) {
            failures.push(failure);
        }
        if self.sweep.is_some() {
            failures.extend(crate::settings::image_settings(built, case, &run));
        }
        failures
    }
}
