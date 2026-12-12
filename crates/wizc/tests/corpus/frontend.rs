use super::*;

#[path = "bootstrap.rs"]
mod bootstrap;
#[path = "mutated_self_images.rs"]
mod mutated_self_images;

/// Every source the Wizzy frontend is compared on, by label: the corpus programs and project modules, the
/// standard sources, and the lexer and parser fuzz seeds read as those targets read them.
fn frontend_inputs() -> Vec<(String, String)> {
    let mut inputs = BTreeMap::new();
    // Both front ends read the current level, so a program pinned to another level is not an input.
    let current = format!("tests/programs/levels/{}/", Level::CURRENT);
    for case in cases().into_iter().filter(|case| {
        !case.label.contains("tests/programs/levels/") || case.label.contains(&current)
    }) {
        match &case.project {
            Some(root) => {
                for dir in ["src", "tests"] {
                    let dir = root.join(dir);
                    if dir.is_dir() {
                        for path in wzi_files(&dir, true) {
                            inputs.insert(label_of(&path), read(&path));
                        }
                    }
                }
                if let Ok((modules, _)) = project::load_project(root) {
                    for module in modules.into_iter().filter(|module| {
                        !module.is_standard()
                            && !module.in_root_package()
                            && module.level() == Level::CURRENT
                    }) {
                        inputs.insert(
                            label_of(Path::new(&module.path)),
                            module.source.replace("\r\n", "\n"),
                        );
                    }
                }
            }
            None => {
                inputs.insert(case.label.clone(), case.source.clone());
            }
        }
    }
    let standard = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    inputs.insert(
        label_of(&standard.join("prelude.wzi")),
        read(&standard.join("prelude.wzi")),
    );
    for path in wzi_files(&standard.join("standard"), false) {
        inputs.insert(label_of(&path), read(&path));
    }
    for target in ["lexer", "parser"] {
        let dir = repo().join("fuzz/corpus").join(target);
        let mut seeds: Vec<_> = std::fs::read_dir(&dir)
            .expect("the fuzz seeds")
            .map(|entry| entry.expect("a seed").path())
            .collect();
        seeds.sort();
        for path in seeds {
            let bytes = std::fs::read(&path).expect("a seed's bytes");
            let source = String::from_utf8_lossy(&bytes[..bytes.len().min(64 * 1024)]).into_owned();
            inputs.insert(label_of(&path), source);
        }
    }
    inputs.into_iter().collect()
}

/// The Wizzy frontend, compiled once for every input: `compiler/`, or the copy `WIZZY_COMPILER` names, so a
/// built test binary compares a changed compiler without a rebuild.
fn frontend() -> &'static Program {
    static FRONTEND: OnceLock<Program> = OnceLock::new();
    FRONTEND.get_or_init(|| {
        let root = std::env::var_os("WIZZY_COMPILER")
            .map_or_else(|| repo().join("compiler"), PathBuf::from);
        let (modules, entry) = project::load_project(&root).expect("the compiler project loads");
        let checked = project::check_modules(&modules, entry).expect("the compiler checks");
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        vm::compile(&checked, &units).expect("the compiler compiles")
    })
}

/// What the Wizzy frontend writes for `source`, or why it did not finish.
fn frontend_dump(source: &str) -> Result<String, String> {
    frontend_run(&[], &Host::default(), source)
}

/// What the simulated host holds, by path from the repository root under `/`: files, symbolic
/// links with their targets, and entries that are neither, such as a pipe.
#[derive(Clone, Default)]
struct Host {
    files: BTreeMap<String, Vec<u8>>,
    links: BTreeMap<String, String>,
    others: BTreeSet<String>,
}

/// The design sketches of `examples/future`, which only have to lex: they are parse errors by
/// design.
fn sketches() -> Vec<(String, String)> {
    wzi_files(&repo().join("examples/future"), false)
        .into_iter()
        .map(|path| (label_of(&path), read(&path)))
        .collect()
}

/// What the Wizzy compiler writes for `source` on standard input, run with `args` over `host`.
fn frontend_run(args: &[&str], host: &Host, source: &str) -> Result<String, String> {
    frontend_output(args, host, source.as_bytes())
        .map(|stdout| String::from_utf8_lossy(&stdout).into_owned())
}

/// The bytes the Wizzy compiler writes for `stdin`, run with `args` over `host`.
fn frontend_output(args: &[&str], host: &Host, stdin: &[u8]) -> Result<Vec<u8>, String> {
    dump_output(frontend_driver(args, host, stdin))
}

fn dump_output(mut driver: SimulationDriver) -> Result<Vec<u8>, String> {
    let outcome = run_frontend(&mut driver);
    match outcome.failure.or(outcome.entry_error) {
        Some(failure) => Err(failure),
        None if outcome.code == 0 && driver.stderr.is_empty() => Ok(driver.stdout),
        None if driver.stderr.is_empty() => Err(format!("Wizzy compiler exited {}", outcome.code)),
        None => Err(driver.stderr),
    }
}

fn frontend_driver(args: &[&str], host: &Host, stdin: &[u8]) -> SimulationDriver {
    let profile = ExecutionProfile::default();
    let mut driver = SimulationDriver::with_profile(interp::eval::TEST_SEED, profile);
    driver.strategy = ScheduleStrategy::Fifo;
    driver.roots.insert("/".to_string());
    driver.args = std::iter::once("wizc")
        .chain(args.iter().copied())
        .map(ToString::to_string)
        .collect();
    driver.files.clone_from(&host.files);
    driver.links.clone_from(&host.links);
    driver.others.clone_from(&host.others);
    for path in host
        .files
        .keys()
        .chain(host.links.keys())
        .chain(&host.others)
    {
        let mut parent = Path::new(path).parent();
        while let Some(directory) = parent.filter(|directory| !directory.as_os_str().is_empty()) {
            driver
                .directories
                .insert(directory.to_string_lossy().into_owned());
            parent = directory.parent();
        }
    }
    driver.stdin = stdin.iter().copied().collect();
    driver
}

fn run_frontend(driver: &mut SimulationDriver) -> wizexec::interp::RunOutcome {
    let program = frontend();
    vm::run_compiled_main(
        program,
        &Launch::unflagged_for(program),
        driver,
        ExecutionProfile::default(),
    )
}

#[test]
fn the_wizzy_formatter_uses_stdin_only_for_valid_commands() {
    use std::io::ErrorKind;
    use wizexec::runtime::ScriptedFault;

    let host = Host::default();
    let source = "fn main(){print(\"café\")}\r\n";
    let expected = wizc::fmt::format(source).expect("stage 0 formats");
    let actual = frontend_run(&["fmt"], &host, source).expect("fmt formats");
    assert_eq!(actual, expected);

    let mut check = frontend_driver(&["fmt", "--check"], &host, source.as_bytes());
    assert_eq!(run_frontend(&mut check).code, 1);
    assert!(check.stdout.is_empty());
    let mut clean = frontend_driver(&["fmt", "--check"], &host, expected.as_bytes());
    assert_eq!(run_frontend(&mut clean).code, 0);
    assert!(clean.stdout.is_empty());

    let source = b"fn main(){print(1);}";
    let mut invalid = frontend_driver(&["fmt"], &host, source);
    assert_eq!(run_frontend(&mut invalid).code, 1);
    assert!(invalid.stdout.is_empty());
    assert!(invalid.stderr.contains("no-semicolons"));

    let mut non_utf8 = frontend_driver(&["fmt"], &host, b"\xff");
    let outcome = run_frontend(&mut non_utf8);
    assert_eq!(outcome.code, 1);
    assert!(outcome.failure.is_none());
    assert!(non_utf8.stdout.is_empty());

    for args in [["fomt", "--check"], ["fmt", "--unknown"]] {
        let mut malformed = frontend_driver(&args, &host, source);
        assert_eq!(run_frontend(&mut malformed).code, 2);
        assert!(malformed.stdout.is_empty());
        assert_eq!(malformed.stdin.make_contiguous(), source);
    }

    let mut broken = frontend_driver(&["fmt"], &host, source);
    broken.script_fault(ScriptedFault::new(
        "stdin.read_bytes",
        1,
        ErrorKind::BrokenPipe,
        "test input failure",
    ));
    let failure = run_frontend(&mut broken);
    assert_eq!(broken.applied_faults(), 1);
    assert_eq!(failure.code, 1);
    assert!(failure.failure.is_some());
    assert!(broken.stdout.is_empty());
}

#[test]
fn the_wizzy_check_reports_stdin_diagnostics_and_refuses_unchecked_input() {
    let standard = standard_files();
    let args = ["check", "/std"];
    let source =
        b"import std.json\nfn keep(value: json.Value) -> json.Value { value }\nfn main() {}\n";
    let mut clean = frontend_driver(&args, &standard, source);
    assert_eq!(run_frontend(&mut clean).code, 0, "{}", clean.stderr);
    assert!(clean.stdout.is_empty() && clean.stderr.is_empty());

    let source = "fn main() {\n    let _: Int = \"café\"\n}\n";
    let mut mismatch = frontend_driver(&args, &standard, source.as_bytes());
    assert_eq!(run_frontend(&mut mismatch).code, 1);
    assert!(mismatch.stdout.is_empty());
    assert!(mismatch.stderr.contains("error[type-mismatch]"));
    assert!(mismatch.stderr.contains("<stdin>:2:18"));

    // The multibyte character distinguishes byte offsets from source columns.
    let mut json = frontend_driver(
        &["check", "/std", "--deny-warnings", "--format", "json"],
        &standard,
        UNICODE_HOLE.as_bytes(),
    );
    let result = run_frontend(&mut json);
    assert_eq!(result.code, 1);
    assert!(result.failure.is_none() && result.entry_error.is_none());
    assert!(json.stderr.is_empty(), "{}", json.stderr);
    let messages: Vec<Value> = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["file"], "<stdin>");
    assert_eq!(messages[0]["start"]["column"], 41);
    assert_eq!(messages[0]["span"]["start"], 42);
    assert_eq!(messages[0]["severity"], "warning");

    let mut hole = frontend_driver(&args, &standard, b"fn answer() -> Int uses io { ??? }");
    assert_eq!(run_frontend(&mut hole).code, 0, "{}", hole.stderr);
    assert!(hole.stdout.is_empty());
    assert!(
        hole.stderr.contains("warning[hole]: `???` here is Int"),
        "{}",
        hole.stderr
    );
    assert!(hole.stderr.contains("wzi query fits"));

    let case = typed_hole_example();
    match runs_alike_from_its_image(&case) {
        ImageRun::Compared(errors) => assert!(errors.is_empty(), "{}", errors.join("\n")),
        ImageRun::Outside(reason) => panic!("typed hole: {reason}"),
    }

    for (source, message) in [
        (
            "fn main() { let _ = ??? }\n",
            "nothing here says what `???` should be",
        ),
        (
            "fn main() { let _: Int = ???(7) }\n",
            "`???` here is fn(Int) -> Int",
        ),
        (
            "fn main() { let _: Int = ???.len() }\n",
            "`???` here is Arena<_>",
        ),
        (
            "fn main() { for _ in ??? {} }\n",
            "nothing here says what `???` should be",
        ),
        (
            "fn main() { for x in ??? { let _: Int = x } }\n",
            "nothing here says what `???` should be",
        ),
    ] {
        let mut checked = frontend_driver(&args, &standard, source.as_bytes());
        let outcome = run_frontend(&mut checked);
        assert_eq!(outcome.code, 0, "{}", checked.stderr);
        assert!(outcome.failure.is_none());
        assert!(checked.stdout.is_empty());
        assert!(checked.stderr.contains(message), "{}", checked.stderr);
        assert!(!checked.stderr.contains("error["), "{}", checked.stderr);

        let mut case = typed_hole_example();
        case.source = source.to_owned();
        match runs_alike_from_its_image(&case) {
            ImageRun::Compared(errors) => assert!(errors.is_empty(), "{}", errors.join("\n")),
            ImageRun::Outside(reason) => panic!("{source}: {reason}"),
        }
    }

    let source = b"fn main() { let _: fn() uses io = ??? }\n";
    let mut unknown_row = frontend_driver(&args, &standard, source);
    let outcome = run_frontend(&mut unknown_row);
    assert_eq!(outcome.code, 1, "{}", unknown_row.stderr);
    assert!(outcome.failure.is_none());
    assert!(unknown_row.stdout.is_empty());
    assert!(unknown_row.stderr.contains("warning[hole]"));
    assert!(unknown_row.stderr.contains("error[unknown-authority]"));
    assert!(!unknown_row.stderr.contains("not-yet"));

    let mut unknown = frontend_driver(&args, &standard, b"fn main() { let _ = [] }\n");
    assert_eq!(run_frontend(&mut unknown).code, 1);
    assert!(unknown.stderr.contains("error[cannot-infer]"));
    assert!(!unknown.stderr.contains("warning[hole]"));

    let source = b"fn main() { let x = ???\n for _ in x {}\n let _: Int = x }\n";
    let mut inferred_iterable = frontend_driver(&args, &standard, source);
    assert_eq!(run_frontend(&mut inferred_iterable).code, 1);
    assert!(
        inferred_iterable.stderr.contains("error[cannot-infer]"),
        "{}",
        inferred_iterable.stderr
    );
    assert!(inferred_iterable.stderr.contains("warning[hole]"));

    let source =
        b"fn consume(callback: fn()) { callback() }\nfn main() { consume(fn() { Some(1) }) }\n";
    let mut closure = frontend_driver(&args, &standard, source);
    assert_eq!(run_frontend(&mut closure).code, 1);
    assert!(
        closure.stderr.contains("error[type-mismatch]: this closure's body has type Option<Int>, but () is required here"),
        "{}",
        closure.stderr
    );
    assert!(!closure.stderr.contains("unused-result"));

    let config = std::fs::read(repo().join("examples/v0.3/config_loader.wzi"))
        .expect("the JSON config example");
    let mut json = frontend_driver(&args, &standard, &config);
    let outcome = run_frontend(&mut json);
    assert_eq!(outcome.code, 0, "{}", json.stderr);
    assert!(outcome.failure.is_none());
    assert!(json.stdout.is_empty() && json.stderr.is_empty());

    let mut unavailable = frontend_driver(&args, &Host::default(), b"fn main() {}\n");
    let outcome = run_frontend(&mut unavailable);
    assert_eq!(outcome.code, 1);
    assert!(outcome.failure.is_none());
    assert!(unavailable.stdout.is_empty() && !unavailable.stderr.is_empty());
}

/// What the Wizzy compiler writes for the project at `root` in project `mode`, beside the standard sources in
/// `standard`.
fn project_output(mode: &str, root: &Path, standard: &Host) -> Result<Vec<u8>, String> {
    dump_output(project_driver(mode, root, standard))
}

fn project_driver(mode: &str, root: &Path, standard: &Host) -> SimulationDriver {
    let mut seeded = standard.clone();
    let project = project_files(root);
    seeded.files.extend(project.files);
    seeded.links.extend(project.links);
    seeded.others.extend(project.others);
    let levels = supported_levels();
    let label = label_of(root);
    let args = [mode, &label, "/std", env!("CARGO_PKG_VERSION"), &levels];
    frontend_driver(&args, &seeded, b"")
}

const UNICODE_HOLE: &str = "fn main() { let _: (String, Int) = (\"é\", ???) }\n";
const HELPER: &str = "/project/src/helper.wzi";
const HOLE_HELPER: &[u8] = b"pub fn number() -> Int { ??? }\n";

fn project_fixture() -> Host {
    let mut host = standard_files();
    host.files.insert(
        "/project/wzi.toml".into(),
        b"[package]\nname = \"check_probe\"\nversion = \"0.1.0\"\nlevel = \"2026\"\n".to_vec(),
    );
    host.files.insert(
        "/project/src/main.wzi".into(),
        b"import helper\nfn main() { let _ = helper.number() }\n".to_vec(),
    );
    host.files.insert(HELPER.into(), HOLE_HELPER.to_vec());
    host
}

#[test]
fn project_check_reports_every_module_and_honors_warning_policy() {
    let mut host = project_fixture();
    let helper = HELPER.to_string();
    let levels = supported_levels();
    let args = [
        "project-check",
        "project",
        "/std",
        env!("CARGO_PKG_VERSION"),
        &levels,
    ];
    let run = |host: &Host, args: &[&str]| {
        let mut driver = frontend_driver(args, host, b"");
        let outcome = run_frontend(&mut driver);
        assert!(outcome.failure.is_none(), "{}", driver.stderr);
        assert!(outcome.entry_error.is_none(), "{}", driver.stderr);
        (
            outcome.code,
            String::from_utf8(driver.stdout).unwrap(),
            driver.stderr,
        )
    };

    host.files
        .insert(helper.clone(), b"pub fn number() -> Int { 1 }\n".to_vec());
    let (code, stdout, stderr) = run(&host, &args);
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (0, "project: ok\n", "")
    );

    host.files.insert(
        "/project/src/main.wzi".into(),
        b"import helper\npub fn work() uses helper.cache {}\nfn main() {}\n".to_vec(),
    );
    for declarations in [
        "pub effect cache.read\neffect cache.secret\n",
        "effect cache.secret\npub effect cache.read\n",
        "pub effect cache.layer.read\neffect cache.layer.secret\n",
    ] {
        host.files
            .insert(helper.clone(), declarations.as_bytes().to_vec());
        let (code, stdout, _) = run(&host, &args);
        assert_eq!(code, 1, "{stdout}");
        assert!(stdout.contains("error[private-effect]"), "{stdout}");
    }
    for declarations in [
        "pub effect cache.read\npub effect cache.write\n",
        "effect cache.secret\npub effect cache\n",
        "effect cache.layer.secret\npub effect cache.layer\n",
    ] {
        host.files
            .insert(helper.clone(), declarations.as_bytes().to_vec());
        let (code, stdout, _) = run(&host, &args);
        assert_eq!(code, 0, "{stdout}");
        assert!(!stdout.contains("error[private-effect]"), "{stdout}");
    }
    host.files.insert(
        "/project/src/main.wzi".into(),
        b"import helper\nfn main() { let _ = helper.number() }\n".to_vec(),
    );

    host.files.insert(
        helper.clone(),
        b"pub fn number() -> Int { true }\n".to_vec(),
    );
    let (code, stdout, stderr) = run(&host, &args);
    assert_eq!(code, 1);
    assert!(stderr.is_empty(), "{stderr}");
    assert!(stdout.contains("error[type-mismatch]"), "{stdout}");
    assert!(stdout.contains("project/src/helper.wzi:1:"), "{stdout}");

    host.files.insert(helper.clone(), HOLE_HELPER.to_vec());
    let (code, stdout, stderr) = run(&host, &args);
    assert_eq!(code, 0, "{stdout} {stderr}");
    assert!(stdout.contains("warning[hole]"), "{stdout}");
    assert!(stdout.contains("project/src/helper.wzi:1:"), "{stdout}");
    let mut denied = args.to_vec();
    denied.push("--deny-warnings");
    let (code, stdout, stderr) = run(&host, &denied);
    assert_eq!(code, 1, "{stdout} {stderr}");
    assert!(stdout.contains("warning[hole]"), "{stdout}");
    assert!(!stdout.contains("project: ok"), "{stdout}");

    // Stage 0 checks names on disk. Compare the same real path on both sides,
    // rather than giving its file loader the stdin display name as a filename.
    let mut file = host.clone();
    let path = "project/src/main.wzi";
    file.files.remove(HELPER);
    file.files
        .insert(format!("/{path}"), UNICODE_HOLE.as_bytes().to_vec());
    let mut formatted = denied.clone();
    formatted.extend(["--format", "json"]);
    let (code, stdout, stderr) = run(&file, &formatted);
    assert_eq!(code, 1);
    assert!(stderr.is_empty(), "{stderr}");
    let module = analyzed_at("main", path, UNICODE_HOLE.to_owned(), Level::CURRENT);
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let expected = wizc::api::diagnostics_of(&modules, &checked).unwrap();
    assert_eq!(expected.len(), 1);
    assert_eq!(
        serde_json::from_str::<Value>(&stdout).unwrap(),
        serde_json::to_value(expected).unwrap()
    );

    let mut multiple_errors = host.clone();
    multiple_errors.files.insert(
        helper.clone(),
        b"pub fn number() -> Int { let _: Int = \"wrong\"\n let _ = 1.never_existing_method()\n 1 }\n".to_vec(),
    );
    let (code, stdout, stderr) = run(&multiple_errors, &args);
    assert_eq!(code, 1, "{stdout} {stderr}");
    assert!(stdout.contains("error[type-mismatch]"), "{stdout}");
    assert!(stdout.contains("project/src/helper.wzi"), "{stdout}");
    assert!(stdout.contains("error[unknown-method]"), "{stdout}");
    assert!(stderr.is_empty(), "{stderr}");
    assert!(!stdout.contains("project: ok"), "{stdout}");

    let mut malformed = host.clone();
    malformed
        .files
        .insert("/project/src/main.wzi".into(), b"fn main( {\n".to_vec());
    let (code, stdout, stderr) = run(&malformed, &args);
    assert_eq!(code, 1, "{stdout} {stderr}");
    assert!(stdout.contains("error[expected-pattern]"), "{stdout}");
    assert!(stdout.contains("warning[hole]"), "{stdout}");
    assert!(stderr.contains("not-yet"), "{stderr}");
    assert!(!stdout.contains("project: ok"), "{stdout}");

    let mut standard_error = host.clone();
    standard_error.files.insert(
        "/project/src/main.wzi".into(),
        b"import std.json\nfn main() { let _: Int = \"wrong\" }\n".to_vec(),
    );
    let json = standard_error
        .files
        .get_mut("/std/json.wzi")
        .expect("the Wizzy source of std.json");
    json.extend_from_slice(b"\nfn uncalled_probe() { let _ = 1.never_existing_method() }\n");
    let (code, stdout, stderr) = run(&standard_error, &args);
    assert_eq!(code, 1, "{stdout} {stderr}");
    assert!(stdout.contains("error[type-mismatch]"), "{stdout}");
    assert!(stdout.contains("project/src/main.wzi:2:"), "{stdout}");
    assert!(stdout.contains("warning[hole]"), "{stdout}");
    assert!(
        stderr.contains("std/json.wzi: error[unknown-method]"),
        "{stderr}"
    );
    assert!(!stderr.contains("not-yet"), "{stderr}");
    assert!(!stdout.contains("project: ok"), "{stdout}");

    let mut missing = args;
    missing[1] = "missing";
    let (code, stdout, stderr) = run(&host, &missing);
    assert_eq!(code, 1);
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.contains("no-sources"), "{stderr}");
    assert!(stderr.contains("missing"), "{stderr}");
}

#[test]
fn project_checks_use_the_declared_language_level() {
    let main = "fn main() {\n    let _ = \"é\".byte_count()\n    let _ = byte_count\n}\n";
    let helper = "pub fn count() -> Int {\n    var total = 1\n    total += 2\n    total\n}\n";
    let main_path = "project/src/main.wzi";
    let mut host = project_fixture();
    host.files.insert(
        "/project/wzi.toml".into(),
        b"[package]\nname = \"check_probe\"\nversion = \"0.1.0\"\nlevel = \"rehearsal\"\n".to_vec(),
    );
    host.files
        .insert(format!("/{main_path}"), main.as_bytes().to_vec());
    host.files.insert(HELPER.into(), helper.as_bytes().to_vec());
    let mut args = [
        "project-check",
        "project",
        "/std",
        env!("CARGO_PKG_VERSION"),
        "2026",
        "--format=json",
    ];
    let mut denied = frontend_driver(&args, &host, b"");
    assert_eq!(run_frontend(&mut denied).code, 1);
    assert!(denied.stdout.is_empty());
    assert!(
        denied.stderr.contains("error unsupported-level"),
        "{}",
        denied.stderr
    );
    assert!(denied.stderr.contains("reads `2026`"), "{}", denied.stderr);

    let Some(level) = Level::parse("rehearsal") else {
        return;
    };
    let levels = supported_levels();
    args[4] = &levels;
    let mut driver = frontend_driver(&args, &host, b"");
    assert_eq!(run_frontend(&mut driver).code, 1);
    assert!(driver.stderr.is_empty(), "{}", driver.stderr);

    let modules = project::with_prelude(vec![
        analyzed_at("helper", &HELPER[1..], helper.into(), level),
        analyzed_at("main", main_path, main.into(), level),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 1).unwrap();
    let expected = wizc::api::diagnostics_of(&modules, &checked).unwrap();
    assert_eq!(expected.len(), 3);
    assert_eq!(
        serde_json::from_slice::<Value>(&driver.stdout).unwrap(),
        serde_json::to_value(expected).unwrap()
    );

    let mut reserved = host.clone();
    reserved.files.insert(
        "/project/wzi.toml".into(),
        b"[package]\nname = \"cell\"\nversion = \"0.1.0\"\nlevel = \"2026\"\n".to_vec(),
    );
    let mut driver = frontend_driver(&args, &reserved, b"");
    assert_eq!(run_frontend(&mut driver).code, 1);
    assert!(driver.stdout.is_empty());
    assert!(driver.stderr.contains("it is a Wizzy keyword"));

    let written = "fn main() {\ncell count=1\ncount += 2\nlet _ = count\n}\n";
    let file = format!("/{main_path}");
    host.files.insert(file.clone(), written.as_bytes().to_vec());
    let query = |name, options: &[&str]| {
        let mut args = vec!["query", "--standard-sources", "/std", name, "--file", &file];
        args.extend_from_slice(options);
        let mut driver = frontend_driver(&args, &host, b"");
        driver.env.insert("WZI_LEVELS".into(), levels.clone());
        driver
            .env
            .insert("WZI_RELEASE".into(), env!("CARGO_PKG_VERSION").into());
        let output = dump_output(driver).unwrap();
        serde_json::from_slice::<Value>(&output).unwrap()
    };
    let formatted = wizc::fmt::format_at(written, level).unwrap();
    assert_eq!(query("format", &[])["text"], formatted);
    let answer = query("prefixTypability", &["--line", "3", "--column", "1"]);
    assert_eq!(answer["verdict"], "possible", "{answer}");

    let projects = cases();
    for label in [
        "crates/wizc/tests/programs/levels/rehearsal/older_root",
        "crates/wizc/tests/programs/levels/rehearsal/newer_root",
    ] {
        let case = projects
            .iter()
            .find(|case| case.label == label)
            .unwrap_or_else(|| panic!("missing cross-level project: {label}"));
        assert!(case.project.is_some(), "{label}");
        match runs_alike_from_its_image(case) {
            ImageRun::Compared(failures) => {
                assert!(failures.is_empty(), "{label}: {}", failures.join("\n"));
            }
            ImageRun::Outside(reason) => panic!("{label}: {reason}"),
        }
    }
}

#[test]
fn closures_in_constants_and_defaults_are_refused_during_checking() {
    let source = r"fn increment(x: Int) -> Int { x + 1 }
let saved: fn(Int) -> Int = increment
let forbidden: fn(Int) -> Int = fn(x: Int) { x + 1 }
let nested: List<fn(Int) -> Int> = [fn(x: Int) { x + 2 }]
fn apply(x: Int, f: fn(Int) -> Int = fn(n: Int) { n + 3 }) -> Int { f(x) }
fn main() { assert saved(1) == 2 }
";
    let main = "project/src/main.wzi";
    let mut host = project_fixture();
    host.files
        .insert(format!("/{main}"), source.as_bytes().to_vec());
    host.files.remove(HELPER);
    let levels = supported_levels();
    let args = [
        "project-check",
        "project",
        "/std",
        env!("CARGO_PKG_VERSION"),
        &levels,
        "--format=json",
    ];
    let mut driver = frontend_driver(&args, &host, b"");
    assert_eq!(run_frontend(&mut driver).code, 1);
    assert!(driver.stderr.is_empty(), "{}", driver.stderr);

    let modules = project::with_prelude(vec![analyzed_at(
        "main",
        main,
        source.into(),
        Level::CURRENT,
    )])
    .unwrap();
    let checked = project::check_modules(&modules, 1).unwrap();
    let expected = wizc::api::diagnostics_of(&modules, &checked).unwrap();
    assert_eq!(expected.len(), 3);
    assert_eq!(
        serde_json::from_slice::<Value>(&driver.stdout).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
}

#[test]
fn project_qualifier_diagnostics_match_stage_0() {
    let main = r#"import helper as alias
import missing
fn main() {
    let _ = alias.overload(1)
    let _ = alias.overload("public")
    {
        let alias = alias.Record(unknown: 1)
        let _ = alias.unknown
    }
    let _ = alias.unknown
    let _ = alias.unknown(no_such_argument)
    let _ = alias.secret
    let _ = alias.secret_fn
    let _ = alias.secret_fn()
    let _ = alias.Private
    let _ = alias.Private(value: 1)
    let _ = alias.Flag
    let _ = alias.Flag()
    let _ = alias.Hidden.First
    let _ = alias.Flag.Unknown
    let _ = alias.Flag.Unknown(no_such_variant_argument)
    let _ = alias.number()
    let _ = alias.overload
    let _ = missing.name
    let _ = missing.name(no_argument)
    let _ = missing.Enum.Member(no_nested)
    let _ = 1.never_existing_method(no_method_argument)
}
"#;
    let helper = r"pub struct Record { unknown: Int }
struct Private { value: Int }
pub enum Flag { On }
enum Hidden { First }
pub let number = 1
let secret = 1
pub fn overload(a: Int) -> Int { a }
pub fn overload(a: String) -> String { a }
fn overload(a: Bool) -> Bool { a }
fn secret_fn() -> Int { 42 }
";
    assert_eq!(qualified_project_diagnostics(main, helper).len(), 21);
}

#[test]
fn project_constructor_and_map_method_diagnostics_match_stage_0() {
    let main = r"import helper as api
fn main() {
    var value = 1
    api.bump(&value)
    let _ = api.inspect(value)
    let _ = api.bump
    let _ = api.inspect
    let _ = api.make()
    let _ = api.Opaque
    let _ = api.Opaque(value: 1)
    let _ = api.Sealed.On
    let _ = api.Sealed.With(1)
    let _ = api.Sealed.Missing(unknown_arg)
    let entries = Map<Int, api.Record>()
    let _ = entries[0].never_existing_method()
    let _ = entries[0].member.never_existing_method()
}
";
    let helper = r"pub struct Record { member: Int }
pub opaque struct Opaque { value: Int }
pub opaque enum Sealed { On, With(Int) }
pub fn make() -> Opaque { Opaque(value: 1) }
pub fn maybe() -> Opaque? { Some(make()) }
pub fn bump(value: inout Int) { value = value + 1 }
pub fn inspect(value: read Int) -> Int { value }
";
    let expected = qualified_project_diagnostics(main, helper);
    let codes: Vec<_> = expected.iter().map(|row| row.diagnostic.code).collect();
    assert_eq!(
        codes,
        [
            "inout-fn-value",
            "read-fn-value",
            "sealed-representation",
            "sealed-representation",
            "sealed-representation",
            "sealed-representation",
            "unknown-variant",
            "unknown-name",
            "unknown-method",
            "unknown-method",
        ]
    );
}

#[test]
fn project_opaque_fields_and_patterns_match_stage_0() {
    let main = r"import helper as api
fn main() {
    var held = api.make()
    let _ = held.read()
    let _ = held.value
    let _ = Some(held)?.value
    let _ = held.callback()
    held.value = 2
    let api.Opaque(value: inner, ..) = held
    let _ = inner
    let Opaque(value: other, ..) = held
    let _ = other
    let _ = match api.enumeration() {
        api.Sealed.With(payload) => payload
        api.Sealed.Unknown => 2
        _ => 0
    }
}
";
    let helper = r"pub opaque struct Opaque {
    value: Int
    callback: fn() -> Int
}
pub opaque enum Sealed { On, With(Int) }
pub fn make() -> Opaque { Opaque(value: 1, callback: fn() { 2 }) }
pub fn read(held: Opaque) -> Int { held.value }
pub fn enumeration() -> Sealed { Sealed.With(1) }
";
    let expected = qualified_project_diagnostics(main, helper);
    assert_eq!(expected.len(), 8);
    assert!(
        expected
            .iter()
            .all(|row| row.diagnostic.code == "sealed-representation"),
        "{expected:?}"
    );
}

#[test]
fn a_foreign_callback_must_finish_without_parking() {
    let source = r#"
import std.time

enum CbError {
    Other(Int)
}

fn from_code(code: Int64) -> CbError {
    Other(code)
}

binding cb from "cbx" {
    abi c
    trust trusted-native
    affinity any
    twin none
    error CbError

    fn each(n: Int, visit: fn(Int, Int) -> Int uses time) -> Result<Int, CbError>
        symbol "cb_each"
        returns size-or-error
        callbacks visit via 2 abort 1
        reentrancy none
}

component isolated from "isolated.wasm" {
    world "wizzy:test/isolated"
    import visit(line: Int) -> Int uses time
}

fn pause(value: Int) -> Int uses time {
    time.sleep_ms(1)
    value
}

fn main() uses time {
    let parked = fn(index: Int, value: Int) -> Int {
        time.sleep_ms(1)
        index + value
    }
    let _ = cb.each(4, parked)
    let _ = isolated.instantiate(visit: pause)
}
"#;
    let diagnostics = qualified_project_diagnostics(source, "");
    let codes: Vec<_> = diagnostics.iter().map(|row| row.diagnostic.code).collect();
    assert_eq!(codes, ["callback-suspends", "callback-suspends"]);

    // Even a pure callback crosses the foreign boundary under its written row.
    let (declarations, _) = source.split_once("\nfn main()").unwrap();
    let pure = r"
fn main() {
    let _ = cb.each(4, fn(index: Int, value: Int) -> Int { index + value })
}
";
    let denied = qualified_project_diagnostics(&format!("{declarations}{pure}"), "");
    assert_eq!(denied.len(), 1, "{denied:?}");
    assert_eq!(denied[0].diagnostic.code, "missing-effect");
    let allowed = pure.replace("fn main()", "fn main() uses time");
    assert!(qualified_project_diagnostics(&format!("{declarations}{allowed}"), "").is_empty());
}

#[test]
fn generated_foreign_types_keep_their_task_transfer_contracts() {
    let component = r#"
component counter from "counter.wasm" {
    world "wizzy:counts/counter"
    resource Session {}
    fn open() -> Session
}
"#;
    let captures = r"
fn on_a_task(instance: CounterInstance) {
    scope {
        let _ = spawn { let _ = instance }
    }
}
fn main() {}
";
    let channel = r"
fn channel_value(session: Session) {
    let ch = channel(1)
    ch.send(session)
}
fn main() {}
";
    for (body, code) in [(captures, "resource-captured"), (channel, "missing-bound")] {
        let expected = qualified_project_diagnostics(&format!("{component}{body}"), "");
        assert_eq!(expected.len(), 1, "{expected:?}");
        assert_eq!(expected[0].diagnostic.code, code);
    }

    let fixture =
        include_str!("../programs/laws/a_binding_handle_crosses_tasks_only_with_transfer_yes.wzi");
    let (binding, _) = fixture.split_once("\nfn main()").unwrap();
    let binding = binding.replace("binding cells", "pub binding cells");
    let imported = r"
import helper as cells

fn transfers(moving: cells.Moving) {
    let tags: Channel<cells.Cells> = channel(1)
    tags.send(cells.cells)
    let ch: Channel<cells.Moving> = channel(1)
    scope { let _ = spawn { ch.send(moving) } }
}

fn stays(bound: cells.Bound) {
    scope { let _ = spawn { let _ = bound } }
}
fn main() {}
";
    let expected = qualified_project_diagnostics(imported, &binding);
    assert_eq!(expected.len(), 1, "{expected:?}");
    assert_eq!(expected[0].diagnostic.code, "resource-captured");
}

fn qualified_project_diagnostics(main: &str, helper: &str) -> Vec<wizc::api::FileDiagnostic> {
    let mut host = project_fixture();
    let main_path = "project/src/main.wzi";
    host.files
        .insert(format!("/{main_path}"), main.as_bytes().to_vec());
    host.files.insert(HELPER.into(), helper.as_bytes().to_vec());
    let levels = supported_levels();
    let args = [
        "project-check",
        "project",
        "/std",
        env!("CARGO_PKG_VERSION"),
        &levels,
        "--format=json",
    ];
    let modules = project::with_prelude(vec![
        analyzed_at("helper", &HELPER[1..], helper.into(), Level::CURRENT),
        analyzed_at("main", main_path, main.into(), Level::CURRENT),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 1).unwrap();
    let expected = wizc::api::diagnostics_of(&modules, &checked).unwrap();
    let failed = expected
        .iter()
        .any(|row| row.diagnostic.severity == Severity::Error);
    let mut driver = frontend_driver(&args, &host, b"");
    assert_eq!(run_frontend(&mut driver).code, u8::from(failed));
    assert!(driver.stderr.is_empty(), "{}", driver.stderr);
    assert_eq!(
        serde_json::from_slice::<Value>(&driver.stdout).unwrap(),
        serde_json::to_value(&expected).unwrap()
    );
    expected
}

#[test]
fn a_locked_sibling_dependency_stays_within_project_read_authority() {
    let mut host = standard_files();
    let app = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nhelper = { path = \"../helper\" }\n";
    let lock = r#"lock = "wizzy.lock-v1"
toolchain = { version = "0.3.0" }
root = { name = "app" }

[[package]]
name = "helper"
version = "0.1.0"
source = "path:../helper"
tree = "b411e91e237005070010521b3b293976a316ed13da3d70bd1c67a74265b31031"
dependencies = []
authority = { declared = [], inferred = [] }
native = []
plugins = []
"#;
    for (path, source) in [
        ("/app/wzi.toml", app),
        ("/app/wzi.lock", lock),
        (
            "/app/src/main.wzi",
            "import helper.tools\nfn main() { assert tools.answer() == 42 }\n",
        ),
        (
            "/helper/wzi.toml",
            "[package]\nname = \"helper\"\nversion = \"0.1.0\"\n",
        ),
        ("/helper/src/tools.wzi", "pub fn answer() -> Int { 42 }\n"),
    ] {
        host.files.insert(path.into(), source.as_bytes().to_vec());
    }

    let levels = supported_levels();
    let args = [
        "project-check",
        "app",
        "/std",
        env!("CARGO_PKG_VERSION"),
        &levels,
    ];
    let mut driver = frontend_driver(&args, &host, b"");
    assert_eq!(run_frontend(&mut driver).code, 0, "{}", driver.stderr);
    assert_eq!(driver.stdout, b"app: ok\n");

    let mut formatted = args.to_vec();
    formatted.push("--format=sarif");
    let mut driver = frontend_driver(&formatted, &host, b"");
    assert_eq!(run_frontend(&mut driver).code, 0, "{}", driver.stderr);
    let sarif: Value = serde_json::from_slice(&driver.stdout).unwrap();
    assert_eq!(sarif["runs"][0]["results"], serde_json::json!([]));

    let mut confined = args;
    confined[1] = "/app";
    let mut driver = frontend_driver(&confined, &host, b"");
    assert_eq!(run_frontend(&mut driver).code, 1);
    assert!(
        driver.stderr.contains("permission denied"),
        "{}",
        driver.stderr
    );
    formatted[1] = "/app";
    let mut driver = frontend_driver(&formatted, &host, b"");
    assert_eq!(run_frontend(&mut driver).code, 1);
    let sarif: Value = serde_json::from_slice(&driver.stdout).unwrap();
    let failure = &sarif["runs"][0]["invocations"][0]["toolExecutionNotifications"][0];
    assert_eq!(failure["descriptor"]["id"], "cannot-read");
    let message = failure["message"]["text"].as_str().unwrap();
    assert!(
        message.contains("../helper") && message.contains("permission denied"),
        "{message}"
    );

    let mut absolute = host.clone();
    absolute.files.insert(
        "/app/wzi.toml".into(),
        app.replace("../helper", "/helper").into_bytes(),
    );
    absolute.files.insert(
        "/app/wzi.lock".into(),
        lock.replace("../helper", "/helper").into_bytes(),
    );
    let mut driver = frontend_driver(&args, &absolute, b"");
    assert_eq!(run_frontend(&mut driver).code, 1);
    assert!(
        driver.stderr.contains("permission denied"),
        "{}",
        driver.stderr
    );

    host.files.insert(
        "/app/wzi.lock".into(),
        lock.replace("path:../helper", "path:../other").into_bytes(),
    );
    let mut driver = frontend_driver(&args, &host, b"");
    assert_eq!(run_frontend(&mut driver).code, 1);
    assert!(
        driver.stderr.contains("lockfile-stale"),
        "{}",
        driver.stderr
    );
}

#[test]
fn a_locked_registry_graph_uses_only_verified_cached_trees() {
    fn graph(plugin_version: Option<&str>) -> (Host, String) {
        let mut host = standard_files();
        let mut app = String::from(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nhelper = { version = \"1.0.0\" }\n",
        );
        if plugin_version.is_some() {
            app.push_str(
                r#"builder = { version = "2.0.0" }
[build.prepare]
plugin = "builder"
inputs = ["input.txt"]
outputs = ["output.txt"]
"#,
            );
        }
        host.files.insert("/app/wzi.toml".into(), app.into_bytes());
        host.files.insert(
            "/app/src/main.wzi".into(),
            b"import helper.tools\nfn main() { assert tools.answer() == 42 }\n".to_vec(),
        );
        let mut lock = String::from(
            "lock = \"wizzy.lock-v1\"\ntoolchain = { version = \"0.3.0\" }\nroot = { name = \"app\" }\n",
        );
        let mut cached = String::new();
        for (name, version) in [("builder", "1.1.0"), ("builder", "2.0.0"), ("helper", "1.1.0")] {
            if version == "2.0.0" && plugin_version.is_none() {
                continue;
            }
            let mut manifest = format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\n");
            let mut dependencies = "[]";
            let mut facts = "[]";
            let mut file = "src/tools.wzi";
            let source = if name == "helper" {
                manifest.push_str("[dependencies]\nbuilder = { version = \"1.0.0\" }\n");
                dependencies = "[\"builder@1.1.0\"]";
                if plugin_version.is_none() {
                    "import builder.tools as source\npub fn answer() -> Int { source.answer() }\n"
                } else {
                    "pub fn answer() -> Int { 42 }\n"
                }
            } else if plugin_version == Some(version) {
                manifest.push_str(
                    "[plugin]\nentry = \"main\"\nreads = \"inputs\"\nwrites = \"outputs\"\ndeterminism = \"reproducible\"\n",
                );
                file = "src/main.wzi";
                facts = "[\"determinism:reproducible\", \"entry:main\"]";
                "pub fn marker() -> Int { 1 }\n"
            } else {
                "pub fn answer() -> Int { 42 }\n"
            };
            let files = [
                (file.to_string(), source.as_bytes().to_vec()),
                ("wzi.toml".to_string(), manifest.into_bytes()),
            ];
            let tree = wizc::package::tree_digest(&files);
            let root = format!("/app/.wzi/cache/{tree}");
            for (path, bytes) in files {
                host.files.insert(format!("{root}/{path}"), bytes);
            }
            if name == "builder" && version == "1.1.0" {
                cached = root;
            }
            lock.push_str(&format!(
                r#"
[[package]]
name = "{name}"
version = "{version}"
source = "registry:main"
tree = "{tree}"
dependencies = {dependencies}
authority = {{ declared = [], inferred = [] }}
native = []
plugins = {facts}
"#
            ));
        }
        host.files.insert("/app/wzi.lock".into(), lock.into_bytes());
        (host, cached)
    }
    let levels = supported_levels();
    let args = [
        "project-check",
        "app",
        "/std",
        env!("CARGO_PKG_VERSION"),
        &levels,
    ];
    let run = |host: &Host, reason: Option<&str>| {
        let mut driver = frontend_driver(&args, host, b"");
        let code = run_frontend(&mut driver).code;
        if let Some(reason) = reason {
            assert_eq!(code, 1);
            assert!(driver.stderr.contains(reason), "{}", driver.stderr);
        } else {
            assert_eq!(code, 0, "{}", driver.stderr);
            assert_eq!(driver.stdout, b"app: ok\n");
        }
    };
    let (mut host, cached) = graph(None);
    run(&host, None);
    let mut signed = host.clone();
    signed
        .files
        .get_mut("/app/wzi.toml")
        .unwrap()
        .extend_from_slice(b"[policy]\nrequire_provenance = \"signed\"\n");
    run(&signed, Some("provenance-required"));
    host.files
        .insert(format!("{cached}/src/tools.wzi"), Vec::new());
    run(&host, Some("artifact-mismatch"));
    run(&graph(Some("2.0.0")).0, Some("missing-trust"));
    run(&graph(Some("1.1.0")).0, Some("not-a-plugin"));
}

#[test]
fn stdin_check_refuses_implicit_copies_discards_and_unacknowledged_cleanup() {
    let host = standard_files();
    let source = r#"struct Pair { x: Int }
fn work(pair: Pair) -> Int uses io {
    print("{pair.x}")
    pair.x
}
fn main() uses io {
    let pair = Some(Pair(x: 7))
    let empty: Pair? = None
    empty?.work()
    pair?.work()
}
"#;
    let refusals = repo().join("crates/wizc/tests/programs/refusals");
    let read_case = |name: &str| read(&refusals.join(name));
    for (source, code, occurrences) in [
        (source.to_string(), "unused-result", 2),
        (
            read_case("a_live_resource_is_not_overwritten.wzi"),
            "resource-overwritten",
            2,
        ),
        (
            read_case("optional_access_does_not_copy_a_resource.wzi"),
            "linear-element-copy",
            1,
        ),
        (
            read_case("unwinding_cleans_earlier_operands_and_owned_receivers.wzi"),
            "missing-effect",
            4,
        ),
        (
            read_case("a_generic_close_forwards_cleanup_at_the_resource_argument.wzi"),
            "missing-effect",
            2,
        ),
        (
            read_case("tuple_writes_respect_active_read_loans.wzi"),
            "resource-borrow-conflict",
            1,
        ),
    ] {
        let mut driver = frontend_driver(&["check", "/std"], &host, source.as_bytes());
        let outcome = run_frontend(&mut driver);
        assert_eq!(outcome.code, 1, "{}", driver.stderr);
        assert!(outcome.failure.is_none() && outcome.entry_error.is_none());
        assert!(driver.stdout.is_empty());
        assert_eq!(
            driver.stderr.matches(&format!("error[{code}]")).count(),
            occurrences,
            "{}",
            driver.stderr
        );
        assert!(driver.stderr.contains("<stdin>:"), "{}", driver.stderr);
    }
}

fn supported_levels() -> String {
    Level::SUPPORTED
        .iter()
        .map(|level| level.name())
        .collect::<Vec<_>>()
        .join(",")
}

/// Every `sample`th input's tokens, syntax tree, syntax diagnostics and canonical format from the Wizzy
/// frontend are stage 0's, byte for byte, and so are every design sketch's tokens; the Wizzy frontend
/// itself fails an input whose tree does not give back its source or whose canonical text formats
/// differently.
fn frontend_agrees(sample: usize) {
    let inputs: Vec<_> = frontend_inputs()
        .into_iter()
        .filter(|(label, _)| selected(label))
        .collect();
    let sketches: Vec<_> = sketches()
        .into_iter()
        .filter(|(label, _)| selected(label))
        .collect();
    require_selection(inputs.len() + sketches.len());
    let started = std::time::Instant::now();
    let mut tokens = 0;
    let mut nodes = 0;
    let mut compared = 0;
    let mut failures = Vec::new();
    for (label, source) in inputs.iter().step_by(sample) {
        let lexed = syntax::lex(source).expect("stage 0 lexes");
        let parsed = syntax::parse(source).expect("stage 0 parses");
        let mut expected = syntax::dump::lexed(&lexed);
        expected.push_str(&syntax::dump::parsed(
            &parsed.tree,
            &syntax::diagnostics(&lexed, &parsed),
        ));
        let canonical = wizc::fmt::format(source).ok();
        expected.push_str(&syntax::dump::formatted(canonical.as_deref()));
        tokens += lexed.tokens.len();
        nodes += parsed.tree.nodes.len();
        compared += 1;
        compare_dumps(label, &expected, frontend_dump(source), &mut failures);
    }
    for (label, source) in &sketches {
        let lexed = syntax::lex(source).expect("stage 0 lexes");
        tokens += lexed.tokens.len();
        compared += 1;
        let actual = frontend_run(&["lex"], &Host::default(), source);
        compare_dumps(label, &syntax::dump::lexed(&lexed), actual, &mut failures);
    }
    let elapsed = started.elapsed();
    eprintln!(
        "frontend: {compared} of {} inputs, {tokens} tokens, {nodes} nodes, {:.1} s, {:.1} us a token",
        inputs.len() + sketches.len(),
        elapsed.as_secs_f64(),
        elapsed.as_secs_f64() * 1e6 / tokens.max(1) as f64
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_sample_of_inputs_lexes_parses_and_formats_alike_in_wizzy_and_stage_0() {
    frontend_agrees(64);
}

#[test]
#[ignore = "every input, run by the nightly soak"]
fn every_input_lexes_parses_and_formats_alike_in_wizzy_and_stage_0() {
    frontend_agrees(1);
}

/// Sources and compiler-owned data the Wizzy compiler reads under `/std/<name>`.
fn standard_files() -> Host {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut paths = wzi_files(&source.join("standard"), false);
    paths.push(source.join("prelude.wzi"));
    paths.push(source.join("standard/explanations.md"));
    paths.push(repo().join(wizir::language::PATH));
    paths.push(repo().join("crates/wizir/src/instructions.toml"));
    let files = paths
        .into_iter()
        .map(|path| {
            let name = path.file_name().expect("a file name").to_string_lossy();
            (
                format!("/std/{name}"),
                std::fs::read(&path).expect("a standard source"),
            )
        })
        .collect();
    Host {
        files,
        ..Host::default()
    }
}

/// A stage both compilers dump: the outline, the resolved signatures, or the typed bodies.
#[derive(Clone, Copy)]
enum Stage {
    Outline,
    Signatures,
    Bodies,
}

impl Stage {
    fn stage_0(self, modules: &[project::ModuleData], root: &str, entry: usize) -> String {
        match self {
            Self::Outline => syntax::dump::outline(modules, root),
            Self::Signatures => syntax::dump::signatures(modules),
            Self::Bodies => syntax::dump::bodies(modules, entry),
        }
        .expect("stage 0 checks the program")
    }

    fn source_mode(self) -> &'static str {
        match self {
            Self::Outline => "outline",
            Self::Signatures => "signatures",
            Self::Bodies => "bodies",
        }
    }

    fn project_mode(self) -> &'static str {
        match self {
            Self::Outline => "project",
            Self::Signatures => "project-signatures",
            Self::Bodies => "project-bodies",
        }
    }

    /// Why an input is outside the subset this stage compares: stage 0's dump carries every diagnostic
    /// of its whole check, so a program is compared once the Wizzy passes emit each code stage 0
    /// reports for it, and until then it is counted by the first code they do not.
    fn outside(self, expected: &str, emitted: &BTreeSet<&str>) -> Option<String> {
        match self {
            Self::Outline | Self::Signatures => None,
            Self::Bodies => codes(expected)
                .find(|code| !emitted.contains(code))
                .map(|code| format!("stage 0 reports {code}")),
        }
    }
}

/// The code of every diagnostic a dump shows.
fn codes(dump: &str) -> impl Iterator<Item = &str> {
    dump.lines()
        .filter_map(|line| line.strip_prefix("diagnostic "))
        .filter_map(|line| line.split(' ').nth(1))
}

/// The construct a Wizzy dump says its pass does not handle yet.
fn not_yet(actual: &Result<String, String>) -> Option<String> {
    let text = actual.as_ref().ok()?;
    let what = text.strip_prefix("not-yet ")?;
    Some(format!("not yet: {}", what.trim_end()))
}

/// Every `sample`th input's `stage` dump from the Wizzy compiler is stage 0's, each input read as
/// module `main` of a program of its own with the standard modules it imports, and so is every
/// `sample`th project's; an input outside the stage's subset is counted by why. The codes the Wizzy
/// passes emit are the ones their dumps of these inputs show.
fn declarations_agree(sample: usize, stage: Stage) {
    let inputs: Vec<_> = frontend_inputs()
        .into_iter()
        .filter(|(label, _)| selected(label))
        .collect();
    let files = standard_files();
    let started = std::time::Instant::now();
    let mut runs = Vec::new();
    for (label, source) in inputs.iter().step_by(sample) {
        let module = project::analyze_source("main", "main.wzi", source.clone())
            .expect("stage 0 analyzes the input");
        let modules = project::with_prelude(vec![module]).expect("stage 0 adds the prelude");
        let expected = stage.stage_0(&modules, "", 0);
        let actual = frontend_run(&[stage.source_mode(), "/std"], &files, source);
        let read = modules[0].lexed.tokens.len();
        runs.push((label.clone(), expected, actual, read, false));
    }
    let roots: Vec<_> = package_roots()
        .into_iter()
        .filter(|root| selected(&label_of(root)))
        .collect();
    require_selection(inputs.len() + roots.len());
    for root in roots.iter().step_by(sample) {
        let label = label_of(root);
        let mut read = 0;
        let Some(disk) = materialized(root) else {
            continue;
        };
        let loaded = project::load_project(&disk);
        if disk != *root {
            let _ = std::fs::remove_dir_all(&disk);
        }
        let expected = match loaded {
            Ok((modules, entry)) => {
                read = modules
                    .iter()
                    .filter(|module| !module.is_standard())
                    .map(|module| module.lexed.tokens.len())
                    .sum::<usize>();
                stage.stage_0(&modules, repo().to_str().expect("a UTF-8 path"), entry)
            }
            // Stage 0 names a file by its path on this host; the Wizzy loader by its path from the repository.
            Err(wizc::compiler_control::CompilerError::Load(mut error)) => {
                let label = label_of(Path::new(&error.path));
                error.message = error.message.replace(&error.path, &label);
                error.path = label;
                syntax::dump::load_error(&error)
            }
            Err(error) => panic!("{label}: stage 0 stopped: {error:?}"),
        };
        let actual = project_output(stage.project_mode(), root, &files)
            .map(|stdout| String::from_utf8_lossy(&stdout).into_owned());
        runs.push((label, expected, actual, read, true));
    }
    let emitted: BTreeSet<&str> = runs
        .iter()
        .filter_map(|(_, _, actual, _, _)| actual.as_deref().ok())
        .flat_map(codes)
        .collect();
    let (mut compared, mut projects, mut items, mut tokens) = (0, 0, 0, 0);
    let mut failures = Vec::new();
    let mut outside = BTreeMap::<String, usize>::new();
    for (label, expected, actual, read, project) in &runs {
        if let Some(why) = stage
            .outside(expected, &emitted)
            .or_else(|| not_yet(actual))
        {
            *outside.entry(why).or_default() += 1;
            continue;
        }
        tokens += read;
        items += declared_lines(expected);
        compared += 1;
        projects += usize::from(*project);
        compare_dumps(label, expected, actual.clone(), &mut failures);
    }
    let elapsed = started.elapsed();
    eprintln!(
        "{}: {compared} of {} inputs and projects ({projects} projects), {tokens} tokens, {items} lines, {:.1} s, {:.1} us a token",
        stage.source_mode(),
        inputs.len() + roots.len(),
        elapsed.as_secs_f64(),
        elapsed.as_secs_f64() * 1e6 / tokens.max(1) as f64
    );
    let mut reasons: Vec<_> = outside.into_iter().collect();
    reasons.sort_by(|(one, many), (other, more)| more.cmp(many).then(one.cmp(other)));
    for (why, count) in reasons {
        eprintln!("  outside the subset: {count} {why}");
    }
    assert!(
        failures.is_empty(),
        "{} of {compared} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// How many lines of a dump state something: an item, an import, a signature or a typed node.
fn declared_lines(dump: &str) -> usize {
    dump.lines()
        .filter(|line| {
            !line.starts_with(' ')
                && !line.starts_with("module ")
                && !line.starts_with("binds ")
                && !line.starts_with("diagnostic ")
                && !line.starts_with("label ")
                && !line.starts_with("fixit ")
                && !line.starts_with("edit ")
        })
        .count()
}

/// Every directory of the repository with a `wzi.toml`, nested ones too, outside hidden and build
/// directories.
fn package_roots() -> Vec<PathBuf> {
    fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()))
            .map(|entry| entry.expect("directory entry").path())
            .filter(|path| path.is_dir())
            .collect();
        entries.sort();
        for path in entries {
            let name = path.file_name().expect("a name").to_string_lossy();
            if name.starts_with('.') || name == "target" || name == "node_modules" {
                continue;
            }
            if path.join("wzi.toml").is_file() {
                found.push(path.clone());
            }
            walk(&path, found);
        }
    }
    let mut found = Vec::new();
    walk(repo(), &mut found);
    found
}

/// What a project's loader may read, keyed by its path from the repository root under `/`:
/// everything under the project, and under each directory its `wzi.toml` names by `path`, each
/// entry as what it is, a link never followed; a manifest stage 0 cannot read names no
/// dependency, since both compilers refuse that package.
fn project_files(root: &Path) -> Host {
    fn walk(dir: &Path, host: &mut Host) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries {
            let entry = entry.expect("directory entry");
            let path = entry.path();
            let Ok(relative) = path.strip_prefix(repo()) else {
                continue;
            };
            let key = format!("/{}", relative.to_string_lossy().replace('\\', "/"));
            let kind = entry.file_type().expect("an entry's kind");
            if kind.is_symlink() {
                let target = std::fs::read_link(&path).expect("a link's target");
                host.links
                    .insert(key, target.to_string_lossy().replace('\\', "/"));
            } else if kind.is_dir() {
                walk(&path, host);
            } else if kind.is_file() {
                host.files
                    .insert(key, std::fs::read(&path).expect("a project file"));
            } else {
                host.others.insert(key);
            }
        }
    }
    let mut files = Host::default();
    walk(root, &mut files);
    let label = label_of(root);
    for entry in world_entries(root) {
        match entry {
            WorldEntry::Link(path, target) => {
                files.links.insert(format!("/{label}/{path}"), target);
            }
            WorldEntry::Pipe(path) => {
                files.others.insert(format!("/{label}/{path}"));
            }
            WorldEntry::File(path) => {
                files.files.insert(format!("/{label}/{path}"), Vec::new());
            }
        }
    }
    let manifest =
        std::fs::read_to_string(root.join("wzi.toml")).expect("a package root's manifest");
    let request = CompilerRequest::new(CompilerProfile::default());
    let Ok(doc) = wizc::package::parse_doc(&request, "wzi.toml", &manifest) else {
        return files;
    };
    for relative in dependency_paths(&doc) {
        if let Ok(target) = root.join(relative).canonicalize() {
            walk(&target, &mut files);
        }
    }
    files
}

/// The `path` of every dependency a manifest's `[dependencies]` names, `name = { path = "..." }`.
fn dependency_paths(doc: &wizc::package::Doc) -> Vec<&str> {
    doc.sections
        .iter()
        .filter(|section| section.name == "dependencies" && !section.array)
        .flat_map(|section| &section.entries)
        .filter_map(|entry| match &entry.value {
            wizir::toml::Value::Inline(fields) => {
                fields.iter().find_map(|field| match &field.value {
                    wizir::toml::Value::Str(path) if field.key == "path" => Some(path.as_str()),
                    _ => None,
                })
            }
            _ => None,
        })
        .collect()
}

fn compare_dumps(
    label: &str,
    expected: &str,
    actual: Result<String, String>,
    failures: &mut Vec<String>,
) {
    match actual {
        Ok(actual) if actual == expected => {}
        Ok(actual) => {
            let line = expected
                .lines()
                .zip(actual.lines())
                .position(|(want, got)| want != got)
                .unwrap_or_else(|| expected.lines().count().min(actual.lines().count()));
            failures.push(format!(
                "{label}: line {}\n  stage 0: {:?}\n  wizzy:   {:?}",
                line + 1,
                expected.lines().nth(line),
                actual.lines().nth(line)
            ));
        }
        Err(failure) => failures.push(format!("{label}: {failure}")),
    }
}

#[test]
fn a_sample_of_inputs_outlines_alike_in_wizzy_and_stage_0() {
    declarations_agree(64, Stage::Outline);
}

#[test]
#[ignore = "every input, run by the nightly soak"]
fn every_input_outlines_alike_in_wizzy_and_stage_0() {
    declarations_agree(1, Stage::Outline);
}

#[test]
fn a_sample_of_inputs_declares_alike_in_wizzy_and_stage_0() {
    declarations_agree(64, Stage::Signatures);
}

#[test]
#[ignore = "every input, run by the nightly soak"]
fn every_input_declares_alike_in_wizzy_and_stage_0() {
    declarations_agree(1, Stage::Signatures);
}

#[test]
fn a_sample_of_inputs_types_its_bodies_alike_in_wizzy_and_stage_0() {
    declarations_agree(64, Stage::Bodies);
}

#[test]
fn the_wizzy_compiler_checks_generic_call_bounds() {
    let source = r#"
interface Measure {
    fn measure(value: Self) -> Int
}

struct Bundle<T> {
    item: T
}

conform Bundle<T: Measure> to Measure {
    fn measure(value: Bundle<T>) -> Int {
        value.item.measure()
    }
}

fn amount<T: Measure>(value: T) -> Int {
    value.measure()
}

fn copyable<T>(value: T) -> T {
    value
}

fn forward<resource T>(value: T) -> T {
    copyable(value)
}

fn main() uses io {
    print("{amount(Bundle(item: 4))}")
}
"#;
    let dump = frontend_run(&["bodies", "/std"], &standard_files(), source)
        .expect("the body pass reports diagnostics");
    assert!(
        dump.lines()
            .any(|line| line.starts_with("diagnostic error missing-bound ")
                && line.contains("`Bundle<Int>`")),
        "{dump}"
    );
    assert!(
        dump.lines()
            .any(|line| line.starts_with("diagnostic error copyable-type-argument ")),
        "{dump}"
    );
}

#[test]
#[ignore = "every input, run by the nightly soak"]
fn every_input_types_its_bodies_alike_in_wizzy_and_stage_0() {
    declarations_agree(1, Stage::Bodies);
}

#[test]
fn the_image_writer_refuses_moved_values_and_escaping_tasks() {
    let mut standard = standard_files();
    for (file, code) in [
        ("a_resource_is_closed_once.wzi", "use-after-move"),
        (
            "a_task_handle_does_not_outlive_its_scope.wzi",
            "task-escapes-scope",
        ),
    ] {
        let source = read(
            &repo()
                .join("crates/wizc/tests/programs/refusals")
                .join(file),
        );
        let mut driver = frontend_driver(&["image", "/std", file], &standard, source.as_bytes());
        let outcome = run_frontend(&mut driver);
        assert_eq!(outcome.code, 1, "{file}: {outcome:?}");
        assert!(outcome.failure.is_none(), "{file}: {outcome:?}");
        assert!(driver.stdout.is_empty(), "{file}: emitted an image");
        assert!(
            driver.stderr.starts_with(&format!("error[{code}]:")),
            "{file}: {}",
            driver.stderr
        );
    }

    let source = b"fn main() { let _ = ??? }\n";
    let stdin = frontend_driver(&["image", "/std", "main.wzi"], &standard, source);
    standard.files.insert(
        "/limited/wzi.toml".into(),
        b"[package]\nname = \"limited\"\nversion = \"0.1.0\"\nlevel = \"2026\"\n".to_vec(),
    );
    standard
        .files
        .insert("/limited/src/main.wzi".into(), source.to_vec());
    let levels = supported_levels();
    let project = frontend_driver(
        &[
            "project-image",
            "limited",
            "/std",
            env!("CARGO_PKG_VERSION"),
            &levels,
        ],
        &standard,
        b"",
    );
    for driver in [stdin, project] {
        match image_output(driver) {
            Ok(image) => assert!(!image.is_empty()),
            Err(
                ImageFailure::Failed(why)
                | ImageFailure::Refused(why)
                | ImageFailure::Unsupported(why),
            ) => panic!("hole image: {why}"),
        }
    }

    for (release, levels) in [("bad-release", "2026"), ("0.3.0", "2026,")] {
        let mut driver = frontend_driver(
            &["project-image", "limited", "/missing", release, levels],
            &Host::default(),
            b"unread",
        );
        let outcome = run_frontend(&mut driver);
        assert_eq!(outcome.code, 2, "{outcome:?}");
        assert!(outcome.failure.is_none());
        assert!(driver.stdout.is_empty());
        assert_eq!(driver.stdin.make_contiguous(), b"unread");
    }
}

/// The image the Wizzy compiler builds by hand for `fn main() {}`, a body of three instructions,
/// decodes and verifies in stage 0.
#[test]
fn the_wirm_self_test_image_decodes_and_verifies() {
    let bytes = frontend_output(
        &["wirm-sample-image", "/std"],
        &standard_files(),
        b"fn main() {}\n",
    )
    .expect("the self-test writes an image");
    if let Err(error) = wizir::image::decode(&bytes) {
        panic!("stage 0 refuses the Wizzy-written image: {error}");
    }
}

/// Run programs the Wizzy compiler's images must run, by label, whether or not the sample reaches them: a sample
/// whose every program is outside the compared subset would otherwise pass comparing nothing.
fn typed_hole_example() -> Case {
    let source = repo().join("examples/site/diagnostics/typed_hole.wzi");
    program_case(
        &source,
        Some(Mode::Run),
        Golden::Beside(source.with_extension("")),
        Vec::new(),
    )
}

const INDEX_IMAGE: &str = "crates/wizc/tests/programs/core/a_list_read_raises_at_the_index.wzi";
const COMPOUND_IMAGE: &str =
    "crates/wizc/tests/programs/core/compound_reads_keep_lookup_semantics.wzi";
const RUN_FROM_WIZZY_IMAGES: &[&str] = &[
    "crates/wizc/tests/programs/core/a_while_let_binding_in_a_spawned_argument_ends_with_its_round.wzi",
    "benchmarks/are-we-fast-yet/nbody.wzi",
    "benchmarks/benchmarks-game/fannkuchredux.wzi",
    "benchmarks/benchmarks-game/nbody.wzi",
    INDEX_IMAGE,
    COMPOUND_IMAGE,
    mutated_self_images::CASE,
    "crates/wizc/tests/programs/core/a_failed_default_leaves_pending_arguments_with_its_caller.wzi",
    "crates/wizc/tests/programs/core/a_binding_with_no_twin_is_refused_under_simulation.wzi",
    "crates/wizc/tests/programs/core/a_component_with_no_lock_is_refused_at_instantiate.wzi",
    "crates/wizc/tests/programs/core/a_timer_wakes_and_can_be_abandoned_at_its_wait.wzi",
    "crates/wizc/tests/programs/core/an_inout_function_slot_keeps_its_row.wzi",
    "crates/wizc/tests/programs/core/polymorphic_recursion_that_grows_its_type_argument_runs.wzi",
    "crates/wizc/tests/programs/core/a_callable_field_keeps_its_temporary_receiver_through_the_call.wzi",
    "crates/wizc/tests/programs/core/optional_members_short_circuit.wzi",
    "crates/wizc/tests/programs/core/try_converts_when_the_written_error_types_differ.wzi",
    "crates/wizc/tests/programs/laws/a_constant_callee_frees_its_arguments_in_the_callee_order.wzi",
    "crates/wizc/tests/programs/laws/a_temporary_goes_with_what_consumes_it.wzi",
    "crates/wizc/tests/programs/laws/a_guard_and_index_unwind_their_temporary_owners.wzi",
    "crates/wizc/tests/programs/laws/a_callable_in_an_indexed_resource_borrows_its_receiver.wzi",
    "crates/wizc/tests/programs/laws/a_lent_closure_captures_guard_bindings.wzi",
    "crates/wizc/tests/programs/strings/parse_float32_rounds_once.wzi",
    "crates/wizc/tests/programs/laws/a_guarded_or_pattern_lends_the_selected_resource.wzi",
    "crates/wizc/tests/programs/laws/a_linear_loop_moves_each_element_and_releases_its_remainder.wzi",
    "crates/wizc/tests/programs/laws/an_or_pattern_discards_only_the_selected_resources.wzi",
    "evals/exercism/house.wzi",
    "examples/site/query_target.wzi",
    "examples/v0.1/errors.wzi",
    "examples/v0.1/hello.wzi",
    "examples/v0.1/structs.wzi",
    "examples/v0.2/resources.wzi",
    "examples/v0.3/config_loader.wzi",
    "examples/v0.3/pipeline.wzi",
    "examples/v0.3/router.wzi",
    "examples/v0.3/session_token.wzi",
    "examples/v0.3/root_capability.wzi",
];

fn required_image(label: &str) -> bool {
    RUN_FROM_WIZZY_IMAGES.contains(&label)
        || matches!(
            label,
            "crates/wizc/tests/programs/projects/wrapper_names"
                | "crates/wizc/tests/programs/laws/a_native_handle_moves_between_tasks"
        )
}

enum ImageFailure {
    Unsupported(String),
    Refused(String),
    Failed(String),
}

fn wizzy_image(case: &Case) -> Result<Vec<u8>, ImageFailure> {
    let standard = standard_files();
    let driver = match &case.project {
        Some(root) => project_driver("project-image", root, &standard),
        None => frontend_driver(
            &["image", "/std", &case.file],
            &standard,
            case.source.as_bytes(),
        ),
    };
    image_output(driver)
}

fn image_output(mut driver: SimulationDriver) -> Result<Vec<u8>, ImageFailure> {
    let outcome = run_frontend(&mut driver);
    if let Some(failure) = outcome.failure.or(outcome.entry_error) {
        return Err(ImageFailure::Failed(failure));
    }
    if outcome.code == 0 && driver.stderr.is_empty() && !driver.stdout.is_empty() {
        return Ok(driver.stdout);
    }
    let message = driver.stderr.trim_end();
    if outcome.code != 1 || !driver.stdout.is_empty() || message.is_empty() {
        return Err(ImageFailure::Failed(format!(
            "image command exited {} with {} stdout bytes: {message}",
            outcome.code,
            driver.stdout.len()
        )));
    }
    if let Some(what) = message.strip_prefix("not-yet ") {
        return Err(ImageFailure::Unsupported(what.to_string()));
    }
    if message.starts_with("error[") || message.starts_with("error ") {
        return Err(ImageFailure::Refused(message.to_string()));
    }
    Err(ImageFailure::Failed(message.to_string()))
}

/// How a case's run from the Wizzy compiler's image went: compared, with what differed, or outside the subset and why.
enum ImageRun {
    Compared(Vec<String>),
    Outside(String),
}

/// A case stage 0 refuses to build has no image to run: the Wizzy compiler refuses it too.
fn refused_alike(case: &Case, refusal: &str) -> ImageRun {
    match wizzy_image(case) {
        Err(ImageFailure::Refused(_)) => ImageRun::Compared(Vec::new()),
        Err(ImageFailure::Unsupported(what)) => ImageRun::Outside(format!("not yet: {what}")),
        Err(ImageFailure::Failed(error)) => ImageRun::Compared(vec![error]),
        Ok(_) => ImageRun::Compared(vec![format!(
            "stage 0 refuses it and the Wizzy compiler writes an image: {refusal}"
        )]),
    }
}

/// A case's image from the Wizzy compiler, presented with its checked source and run under the launch computed from
/// that source, runs as the VM runs the source: the same output and exit code, and the counter laws optimisation
/// does not change.
fn runs_alike_from_its_image(case: &Case) -> ImageRun {
    let built = match built_of(case, case.project.as_deref()) {
        Ok(built) => built,
        Err(refusal) => return refused_alike(case, &refusal),
    };
    if built.checked.main_entry().is_none() {
        return ImageRun::Outside("no main".to_string());
    }
    let bytes = match wizzy_image(case) {
        Ok(bytes) => bytes,
        Err(ImageFailure::Unsupported(what)) => {
            return ImageRun::Outside(format!("not yet: {what}"));
        }
        Err(ImageFailure::Refused(error) | ImageFailure::Failed(error)) => {
            return ImageRun::Compared(vec![error]);
        }
    };
    let units: Vec<_> = built.modules.iter().map(ModuleData::unit).collect();
    let program = match vm::decode_for(&bytes, &built.checked, &units) {
        Ok(program) => program,
        Err(error) => return ImageRun::Compared(vec![error.to_string()]),
    };
    if case.label == mutated_self_images::CASE {
        mutated_self_images::check(case, &built, &bytes);
    } else if case.label == "examples/v0.1/hello.wzi" {
        mutated_self_images::terminal(case, &built, &bytes);
    }
    let (_, failures) = compare_image(case, &built, &program);
    ImageRun::Compared(failures)
}

fn compare_image(case: &Case, built: &Built, program: &Program) -> (Observed, Vec<String>) {
    let image = observe(built, case, Engine::Compiled(program));
    let units: Vec<_> = built.modules.iter().map(ModuleData::unit).collect();
    let mono = match vm::compile_mono(&built.checked, &units) {
        Ok(program) => program,
        Err(error) => return (image, vec![format!("stage 0 mono: {error}")]),
    };
    let reference = observe(built, case, Engine::Compiled(&mono));
    let alike = image.stdout == reference.stdout
        && image.stderr == reference.stderr
        && image.exit == reference.exit
        && image.counted.allocations == image.counted.logical_frees
        && image.counted.unpaired_releases == reference.counted.unpaired_releases;
    let mut failures = Vec::new();
    if !alike {
        failures.push(format!(
            "the run from its image diverged\n  stage 0 mono: {reference:?}\n  Wizzy image:  {image:?}"
        ));
    }
    match wizgen::compile(program) {
        Ok(native) => {
            let run = observe(built, case, Engine::CompiledNative(program, &native));
            if run != image {
                failures.push(format!(
                    "the Wizzy image diverged on the native tier\n  VM: {image:?}\n  native: {run:?}"
                ));
            }
        }
        Err(error) => failures.push(format!(
            "native lowering of the Wizzy image failed: {error}"
        )),
    }
    (image, failures)
}

/// Every `sample`th run program and project, and each of `RUN_FROM_WIZZY_IMAGES`, among those `WIZZY_CASES` selects,
/// runs alike from the Wizzy compiler's image; a case outside the subset is counted by why, and a named one never is.
fn images_run_alike(sample: usize) {
    let cases = cases();
    let eligible: Vec<&Case> = cases
        .iter()
        .filter(|case| selected(&case.label) && runs(case))
        .collect();
    require_selection(eligible.len());
    let chosen: BTreeSet<&str> = eligible
        .iter()
        .enumerate()
        .filter(|(at, case)| at % sample == 0 || required_image(&case.label))
        .map(|(_, case)| case.label.as_str())
        .collect();
    let compared = AtomicUsize::new(0);
    let outside = Mutex::new(BTreeMap::<String, Vec<String>>::new());
    let mut failures = on_workers_where(
        &cases,
        1,
        |case| chosen.contains(case.label.as_str()),
        |case| match runs_alike_from_its_image(case) {
            ImageRun::Compared(failures) => {
                compared.fetch_add(1, Ordering::Relaxed);
                failures
            }
            ImageRun::Outside(why) => {
                let mut outside = outside.lock().expect("the outside counts");
                outside.entry(why).or_default().push(case.label.clone());
                Vec::new()
            }
        },
    );
    let outside = outside.into_inner().expect("the outside counts");
    eprintln!(
        "images: {} of {} programs and projects compared",
        compared.into_inner(),
        chosen.len()
    );
    let mut reasons: Vec<_> = outside.iter().collect();
    reasons.sort_by(|(one, many), (other, more)| more.len().cmp(&many.len()).then(one.cmp(other)));
    for (why, labels) in reasons {
        eprintln!("  outside the subset: {} {why}", labels.len());
        for label in labels.iter().filter(|label| required_image(label)) {
            failures.push(format!("{label}: must run from the Wizzy compiler's image, but is outside the subset: {why}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_sample_of_programs_runs_alike_from_their_images() {
    images_run_alike(64);
}

#[test]
#[ignore = "every program, run by the nightly soak"]
fn every_program_runs_alike_from_its_image() {
    images_run_alike(1);
}
