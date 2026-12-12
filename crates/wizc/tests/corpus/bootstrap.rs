use super::*;
use std::fs;
use std::process::Command;
use wizexec::authority::record::LaunchRecord;
use wizexec::sha256::sha256_hex;
use wizgen::{Target, Toolchain};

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
    let sources = left.join("std");
    fs::create_dir(&sources).unwrap();
    for (name, bytes) in &standard.files {
        fs::write(sources.join(name.strip_prefix("/std/").unwrap()), bytes).unwrap();
    }
    copy_tree(&left, &right);
    let (a, again) = std::thread::scope(|scope| {
        let first = scope.spawn(|| seed(&stage_zero, &left, target));
        let again = seed(&stage_zero, &right, target);
        (first.join().expect("the first seed build"), again)
    });
    compare(
        "A executables",
        &fs::read(&a).unwrap(),
        &fs::read(&again).unwrap(),
    );

    let b = rebuild(&a, &left, "B", &toolchain);
    let c = rebuild(&b.executable, &right, "C", &toolchain);
    compare("B and C images", &b.image, &c.image);
    compare(
        "B and C executables",
        &fs::read(&b.executable).unwrap(),
        &fs::read(&c.executable).unwrap(),
    );
    let host = project_fixture();
    for (path, bytes) in &host.files {
        if let Some(file) = path.strip_prefix("/project/") {
            let target = right.join("project").join(file);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, bytes).unwrap();
        }
    }
    let probe = |input: &Path, args: &[&str], code| {
        let mut driver = frontend_driver(args, &host, &fs::read(input).unwrap());
        let outcome =
            vm::run_compiled_main(&b.program, &b.record.launch, &mut driver, b.record.profile);
        assert_eq!(outcome.code, code, "{args:?}: {}", driver.stderr);
        assert!(outcome.failure.is_none() && outcome.entry_error.is_none());
        for compiler in [&a, &b.executable, &c.executable] {
            let output = Command::new(compiler)
                .current_dir(&right)
                .env_clear()
                .args(args)
                .stdin(fs::File::open(input).unwrap())
                .output()
                .expect("run the compiler on the probe");
            assert_eq!(
                output.status.code(),
                Some(i32::from(code)),
                "{} {args:?}: {}",
                compiler.display(),
                String::from_utf8_lossy(&output.stderr)
            );
            compare("compiler stdout and VM", &driver.stdout, &output.stdout);
            compare(
                "compiler stderr and VM",
                driver.stderr.as_bytes(),
                &output.stderr,
            );
        }
        driver.stdout
    };
    let hello = repo().join("examples/v0.1/hello.wzi");
    probe(&hello, &[], 0);
    probe(&hello, &["fmt"], 0);
    let levels = supported_levels();
    let mut project = vec![
        "project-check",
        "project",
        "std",
        env!("CARGO_PKG_VERSION"),
        &levels,
    ];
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
    probe(&repo().join(&hole.label), &["check", "std"], 0);
    let pinned = RUN_FROM_WIZZY_IMAGES.iter().map(|&label| {
        cases
            .iter()
            .find(|case| case.label == label)
            .unwrap_or_else(|| panic!("missing image case: {label}"))
    });
    for case in pinned.chain([&hole]) {
        let label = &case.label;
        eprintln!("comparing {label}");
        let bytes = probe(&repo().join(label), &["image", "std", &case.file], 0);
        let built = built_of(case, None).expect("stage 0 checks the probe");
        let units: Vec<_> = built.modules.iter().map(ModuleData::unit).collect();
        let program =
            vm::decode_for(&bytes, &built.checked, &units).expect("the probe image verifies");
        let (_, failures) = compare_image(case, &built, &program);
        assert!(failures.is_empty(), "{label}: {}", failures.join("\n"));
        if !matches!(label.as_str(), INDEX_IMAGE | COMPOUND_IMAGE) {
            continue;
        }
        match compiled_against_vm(case, &toolchain, &built, &program) {
            Executable::Ran(failures) => {
                assert!(failures.is_empty(), "{label}: {}", failures.join("\n"));
            }
            Executable::Failed(why) | Executable::Refused(why) => {
                panic!("cannot build {label}: {why}")
            }
            Executable::NoMain => panic!("{label} needs a main function"),
        }
    }
    let invalid = right.join("invalid.wzi");
    fs::write(&invalid, "fn main() { let _: Int = true }\n").unwrap();
    probe(&invalid, &["check", "std"], 1);
    benchmark_pins(cases, &b.executable, &right);
}

/// B must satisfy the recorded answers even if the two frontends agree on a wrong result.
fn benchmark_pins(mut cases: Vec<Case>, b: &Path, dir: &Path) {
    const LEETCODE: &str = "evals/leetcode/comparisons/";
    const AWFY: &str = "benchmarks/are-we-fast-yet/";
    cases.retain(|case| case.label.starts_with(LEETCODE) || case.label.starts_with(AWFY));
    cases.extend(run_cases("benchmarks/are-we-fast-yet/soak"));
    for (prefix, required) in [(LEETCODE, 130), (AWFY, 14)] {
        let mut labels = BTreeSet::new();
        for case in cases.iter().filter(|case| case.label.starts_with(prefix)) {
            assert!(runs(case) && labels.insert(&case.label), "{}", case.label);
            if let Golden::Beside(base) = &case.golden {
                assert!(base.with_extension("stdout").is_file(), "{}", case.label);
            }
        }
        assert_eq!(labels.len(), required, "{prefix} pins");
    }
    let failures = on_workers(&cases, 1, |case| {
        let output = Command::new(b)
            .current_dir(dir)
            .env_clear()
            .args(["image", "std", &case.file])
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
        let units: Vec<_> = built.modules.iter().map(ModuleData::unit).collect();
        let program = match vm::decode_for(&output.stdout, &built.checked, &units) {
            Ok(program) => program,
            Err(error) => return vec![error.to_string()],
        };
        let (run, mut failures) = compare_image(case, &built, &program);
        failures.extend(super::compare(case, &run, false));
        failures
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    eprintln!("B matched the 130 LeetCode and 14 Are We Fast Yet answers on both engines");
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

fn rebuild(parent: &Path, dir: &Path, stage: &str, toolchain: &Toolchain) -> Generation {
    let output = Command::new(parent)
        .current_dir(dir)
        .env_clear()
        .args([
            "project-image",
            "compiler",
            "std",
            env!("CARGO_PKG_VERSION"),
            &supported_levels(),
        ])
        .output()
        .expect("run the previous compiler");
    let bytes = success(parent, output);
    let (modules, entry) = project::load_project(&dir.join("compiler")).expect("load the compiler");
    let checked = project::check_modules(&modules, entry).expect("check the compiler");
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let program = vm::decode_for(&bytes, &checked, &units)
        .unwrap_or_else(|e| panic!("{stage} failed verification: {e}"));
    if stage == "B" {
        let seed = vm::compile_mono(&checked, &units).expect("lower the same source with stage 0");
        report_lowering("stage 0", &seed);
        report_lowering("Wizzy", &program);
    }
    let record = LaunchRecord {
        launch: Launch::authorize(&checked, &modules, &Allowance::default())
            .expect("authorize the compiler"),
        profile: ExecutionProfile::default(),
    };
    let launch = record.encode().expect("encode the launch");
    let path = dir.join(format!("{stage}.wzm"));
    fs::write(&path, &bytes).unwrap();
    fingerprint(&path);

    let target = toolchain.target();
    let object = wizgen::object(&program, &launch, target)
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
