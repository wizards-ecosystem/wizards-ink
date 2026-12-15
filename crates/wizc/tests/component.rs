//! The component boundary end to end: WAT and WIT assembled at test time, declared in Wizzy, instantiated with Wizzy callables.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};
use wizc::authority::CheckedLaunch;

use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

use wizc::project;
use wizc::vm;
use wizexec::authority::Launch;
use wizexec::execution::{Budget, ExecutionProfile, FailureCause};
use wizexec::foreign::sources::{LockedComponent, Sources};
use wizexec::interp::RunOutcome;
use wizexec::runtime::ProductionDriver;

const FORMATTER_WIT: &str = include_str!("fixtures/component/formatter.wit");
const FORMATTER_WAT: &str = include_str!("fixtures/component/formatter.wat");
const WASI_SOCKETS_WIT: &str = include_str!("fixtures/component/wasi-sockets.wit");
const SNOOP_NET_WIT: &str = include_str!("fixtures/component/snoop-net.wit");
const SNOOP_NET_WAT: &str = include_str!("fixtures/component/snoop-net.wat");

fn assemble(wits: &[&str], wat: &str, world: &str) -> Vec<u8> {
    let mut resolve = Resolve::default();
    let mut package = None;
    for wit in wits {
        package = Some(resolve.push_str("fixture.wit", wit).unwrap());
    }
    let package = package.expect("a package");
    let world = resolve.select_world(&[package], Some(world)).unwrap();
    let mut module = wat::parse_str(wat).unwrap();
    embed_component_metadata(&mut module, &resolve, world, StringEncoding::UTF8, false).unwrap();
    ComponentEncoder::default()
        .module(&module)
        .unwrap()
        .validate(true)
        .encode()
        .unwrap()
}

fn formatter() -> Vec<u8> {
    assemble(&[FORMATTER_WIT], FORMATTER_WAT, "formatter")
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

    fn cause(&self) -> &FailureCause {
        &self
            .outcome
            .failure_detail
            .as_ref()
            .unwrap_or_else(|| panic!("expected a typed failure, got {:?}", self.outcome.failure))
            .cause
    }

    fn lines(&self) -> Vec<&str> {
        self.stdout.lines().collect()
    }
}

struct Artifacts {
    root: PathBuf,
    digests: BTreeMap<String, [u8; 32]>,
}

fn artifacts(files: &[(&str, &[u8])]) -> Artifacts {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!(
        "wizc-component-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let mut digests = BTreeMap::new();
    for (name, bytes) in files {
        std::fs::write(root.join(name), bytes).unwrap();
        digests.insert((*name).to_string(), wizexec::sha256::sha256(bytes));
    }
    Artifacts { root, digests }
}

fn run(source: &str, artifacts: &Artifacts) -> Ran {
    run_on(source, artifacts, false)
}

/// The program on the VM, or as its executable's code loaded in process with the component runtime.
fn run_on(source: &str, artifacts: &Artifacts, native: bool) -> Ran {
    let source = source.to_string();
    let sources = Sources {
        root: artifacts.root.clone(),
        components: artifacts
            .digests
            .iter()
            .map(|(name, sha256)| LockedComponent {
                package: String::new(),
                major: 0,
                artifact: name.clone(),
                sha256: *sha256,
                path: name.into(),
            })
            .collect(),
        libraries: Vec::new(),
    };
    std::thread::spawn(move || {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let syntax = modules[0].syntax_diagnostics();
        assert!(syntax.is_empty(), "{syntax:?}");
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            checked.module_tables()[0].diagnostics.is_empty(),
            "{:?}",
            checked.module_tables()[0].diagnostics
        );
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let launch = Launch::unflagged(&checked, &units)
            .unwrap()
            .with_components(sources.clone());
        let mut printed = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = ProductionDriver::new(Vec::new(), 7, &mut printed, &mut stderr);
        let outcome = if native {
            let mono = vm::compile_mono(&checked, &units).unwrap();
            let record = wizexec::authority::record::LaunchRecord {
                launch: Launch::unflagged_for(&mono).with_components(sources.clone()),
                profile: ExecutionProfile::default(),
            };
            let loaded = wizgen::load(&mono, &record).unwrap();
            let (program, code, record) = loaded.run_inputs();
            wizbin::run_program::<wizbin_component::Runtime>(program, code, record, &mut driver)
        } else {
            vm::run_main_with_profile(
                &checked,
                &units,
                &launch,
                &mut driver,
                ExecutionProfile::default(),
            )
        };
        drop(driver);
        Ran {
            stdout: String::from_utf8(printed).unwrap(),
            outcome,
        }
    })
    .join()
    .unwrap()
}

const DECLARATION: &str = r#"
component formatter from "formatter.wasm" {
    world "wizzy:plugin/formatter"
    import log(line: String) uses io
    fn echo(text: String) -> String
    fn echo_bytes(data: Bytes) -> Bytes
    fn sum(items: List<Uint32>) -> Uint64
    fn half(value: Option<Int32>) -> Option<Int32>
    resource Session {
        fn feed(s: read Session, text: String) -> Result<String, String>
        fn width(s: read Session) -> Int32
    }
    fn open(width: Int32) -> Session
    fn finish(s: Session) -> Int32
    fn finish_with(s: Session, s_handle: Int32) -> Int32
    fn finish_after_check(s: Session, extra: read Session) -> Int32
    fn explode()
    fn spin()
}

fn say(line: String) uses io {
    print("log {line}")
}
"#;

fn program(main: &str) -> String {
    format!("{DECLARATION}\n{main}")
}

fn formatter_files() -> Artifacts {
    artifacts(&[("formatter.wasm", &formatter())])
}

fn build_standalone(source: String, files: &Artifacts) -> String {
    use wizexec::authority::record::LaunchRecord;

    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let sources = Sources {
        root: files.root.clone(),
        components: vec![LockedComponent {
            package: String::new(),
            major: 0,
            artifact: "formatter.wasm".into(),
            sha256: files.digests["formatter.wasm"],
            path: "formatter.wasm".into(),
        }],
        libraries: Vec::new(),
    };
    let mono = vm::compile_mono(&checked, &units).expect("the source compiles");
    let record = LaunchRecord {
        launch: Launch::unflagged_for(&mono).with_components(sources),
        profile: ExecutionProfile::default(),
    };
    let target = wizgen::Target::host().expect("a supported standalone host");
    let root =
        std::env::var_os("WIZZY_TOOLCHAIN").expect("WIZZY_TOOLCHAIN names a staged toolchain");
    let toolchain = wizgen::Toolchain::at(std::path::Path::new(&root), target)
        .expect("the staged toolchain is complete");
    let object = wizgen::object(&mono, &record, target).expect("the component program lowers");
    let executable = wizgen::link(&toolchain, &object).expect("the component archive links");
    let executable_name = format!("program{}", target.executable_suffix());
    let executable_path = files.root.join(&executable_name);
    std::fs::write(&executable_path, executable).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&executable_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    executable_name
}

fn standalone_command(directory: &Path, executable: &str) -> Command {
    let mut command = Command::new(directory.join(executable));
    command
        .current_dir(std::env::temp_dir())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn standalone_output(mut child: Child) -> Output {
    let deadline = Instant::now() + Duration::from_secs(30);
    while child
        .try_wait()
        .expect("the executable can be waited for")
        .is_none()
    {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the standalone component did not finish within 30 seconds");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child
        .wait_with_output()
        .expect("the executable output is readable")
}

#[test]
#[ignore = "requires a staged WIZZY_TOOLCHAIN with the standalone component archive"]
fn standalone_component_uses_its_locked_artifact() {
    let source = program(
        r#"
fn main() uses io {
    print("main")
    {
        let prefix = "native"
        let plugin = formatter.instantiate(log: fn(line) {
            var n = 0
            while n < 4001 {
                n += 1
            }
            scope { print("{prefix} {line}") }
        })
        let session = plugin.open(5)
        print("{session.feed("abc")}")
        print("{plugin.finish(plugin.open(8))}")
    }
    print("done")
}
"#,
    );
    let files = formatter_files();
    let expected = "main\nnative abc\nOk(\"abc\")\nnative closed\n7\nnative closed\ndone\n";
    let interpreted = run(&source, &files);
    assert_eq!(
        interpreted.outcome.failure, None,
        "{:?}",
        interpreted.outcome.failure
    );
    assert_eq!(interpreted.stdout, expected);

    let executable_name = build_standalone(source, &files);
    let relocated = files.root.with_extension("relocated");
    std::fs::rename(&files.root, &relocated).unwrap();
    let run = || {
        standalone_output(
            standalone_command(&relocated, &executable_name)
                .spawn()
                .expect("the standalone executable starts"),
        )
    };
    let good = run();
    assert!(
        good.status.success(),
        "{}",
        String::from_utf8_lossy(&good.stderr)
    );
    assert_eq!(good.stdout, expected.as_bytes());
    assert!(
        good.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&good.stderr)
    );

    std::fs::write(relocated.join("formatter.wasm"), b"changed component").unwrap();
    let bad = run();
    assert!(!bad.status.success(), "a changed artifact must be refused");
    assert!(
        bad.stdout.is_empty(),
        "main must not run on a digest mismatch"
    );
    assert!(
        String::from_utf8_lossy(&bad.stderr).contains("digest mismatch"),
        "{}",
        String::from_utf8_lossy(&bad.stderr)
    );
    std::fs::remove_dir_all(relocated).unwrap();

    let files = formatter_files();
    let executable = build_standalone(refused_borrow_source(), &files);
    let refused = standalone_output(
        standalone_command(&files.root, &executable)
            .spawn()
            .expect("the standalone executable starts"),
    );
    let failure = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(refused.status.code(), Some(1), "{failure}");
    assert_eq!(refused.stdout, b"first closed\nsecond closed\n");
    let primary = failure
        .find("belongs to another component instance")
        .expect("the refusal stays primary");
    let suppressed = failure
        .find("first close failed")
        .expect("the destructor failure is delivered");
    assert!(primary < suppressed, "{failure}");
    std::fs::remove_dir_all(files.root).unwrap();

    #[cfg(target_os = "linux")]
    standalone_interrupt_shields_component_close();
}

#[cfg(target_os = "linux")]
fn standalone_interrupt_shields_component_close() {
    use std::io::{Read, pipe};
    use std::os::fd::AsRawFd;

    let (mut stdout, writer) = pipe().unwrap();
    // After the readiness line, the import fills its pipe until SIGTERM is sent.
    // This keeps the call suspended in the guest boundary without spending guest fuel.
    // SAFETY: the descriptor belongs to the open pipe and this query takes no pointer.
    let capacity = unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_GETPIPE_SZ) };
    assert!(capacity > 0, "{}", std::io::Error::last_os_error());
    let hold = capacity + 1;
    let source = program(&format!(
        r#"
fn main() uses io {{
    let holder = formatter.instantiate(log: say)
    let session = holder.open(41)
    let spinner = formatter.instantiate(log: fn(line: String) {{
        if line == "spinning" {{
            print(line)
            print("x".repeat({hold}))
        }}
    }})
    spinner.spin()
    print("unreachable")
}}
"#
    ));
    let files = formatter_files();
    let executable = build_standalone(source, &files);
    let mut child = standalone_command(&files.root, &executable)
        .stdout(Stdio::from(writer))
        .spawn()
        .expect("the standalone executable starts");
    let mut readiness = libc::pollfd {
        fd: stdout.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: readiness is an initialized array of one descriptor for the live pipe.
    let events = unsafe { libc::poll(&raw mut readiness, 1, 30_000) };
    let mut marker = [0; b"spinning\n".len()];
    if events <= 0 || stdout.read_exact(&mut marker).is_err() || marker != *b"spinning\n" {
        let _ = child.kill();
        let output = child.wait_with_output().unwrap();
        panic!(
            "the component never entered spin: {:?}\n{}",
            marker,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    // SAFETY: the process is our own child, still blocked on its stdout pipe.
    let delivered = unsafe { libc::kill(i32::try_from(child.id()).unwrap(), libc::SIGTERM) };
    let draining = std::thread::spawn(move || {
        let mut remaining = Vec::new();
        stdout.read_to_end(&mut remaining).unwrap();
        remaining
    });
    let stopped = standalone_output(child);
    let rest = draining.join().unwrap();
    assert_eq!(delivered, 0, "SIGTERM must reach the running guest");
    let failure = String::from_utf8_lossy(&stopped.stderr);
    assert_eq!(stopped.status.code(), Some(1), "{failure}");
    assert!(failure.contains("task cancelled"), "{failure}");
    let payload = "x".repeat(usize::try_from(hold).unwrap());
    assert_eq!(
        rest.strip_prefix(payload.as_bytes()),
        Some(b"\nlog closed\nlog settled\n".as_slice())
    );
    std::fs::remove_dir_all(files.root).unwrap();
}

#[test]
fn a_session_goes_out_owned_comes_in_borrowed_and_back_owned_and_closes_once() {
    let ran = run(
        &program(
            r#"
fn main() uses io {
    let plugin = formatter.instantiate(log: say)
    let session = plugin.open(80)
    print("{session.width()}")
    print("{session.feed("abc")}")
    print("{session.feed("")}")
    print("{plugin.finish(session)}")
    let other = plugin.open(5)
    print("{other.width()}")
    print("{plugin.finish_with(plugin.open(3), 42)}")
    print(plugin.echo("named instance"))
}
"#,
        ),
        &formatter_files(),
    );
    assert_eq!(ran.outcome.failure, None, "{:?}", ran.outcome.failure);
    assert_eq!(
        ran.lines(),
        [
            "80",
            "log abc",
            "Ok(\"abc\")",
            "log ",
            "Err(\"empty\")",
            "log closed",
            "7",
            "5",
            "log closed",
            "42",
            "named instance",
            "log closed",
        ],
        "one close for each session: the finished one inside `finish`, the other at scope end"
    );
}

#[test]
fn an_image_cannot_move_a_component_resource_outside_its_export() {
    use std::sync::Arc;
    use wizir::foreign::declaration::Wit;
    use wizir::image;

    let source = program("fn main() uses io { let _ = formatter.instantiate(log: say) }");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let compiled = vm::compile(&checked, &units).unwrap();
    let bytes = image::encode(&compiled).unwrap();
    for case in 0..4 {
        let mut changed = image::decode(&bytes).unwrap();
        let declaration = Arc::make_mut(&mut changed.components[0].declaration);
        let owned = Wit::Own("Session".into());
        match case {
            0 => declaration.imports[0].params[0] = owned,
            1 => declaration.functions[0].params[0] = Wit::Option(Box::new(owned)),
            2 => declaration.functions[0].result = Wit::Borrow("Session".into()),
            _ => declaration.resources[0].methods[0].params[0] = owned,
        }
        let invalid = image::encode(&changed).unwrap();
        assert!(matches!(
            image::decode(&invalid),
            Err(image::ImageError::Malformed { .. })
        ));
    }
}

fn refused_borrow_source() -> String {
    program(
        r#"
fn main() uses io {
    let first = formatter.instantiate(log: fn(line: String) {
        print("first {line}")
        panic("first close failed")
    })
    let second = formatter.instantiate(log: fn(line: String) { print("second {line}") })
    let other = second.open(9)
    print("{first.finish_after_check(first.open(7), other)}")
}
"#,
    )
}

#[test]
fn a_refused_borrow_closes_the_earlier_owner_and_keeps_the_refusal_primary() {
    let source = refused_borrow_source();
    let files = formatter_files();
    for native in [false, true] {
        let ran = run_on(&source, &files, native);
        assert_eq!(ran.cause(), &FailureCause::Panic);
        let failure = ran.outcome.failure_detail.as_ref().unwrap();
        assert!(
            failure
                .message
                .contains("belongs to another component instance"),
            "{}",
            ran.failure()
        );
        assert_eq!(ran.lines(), ["first closed", "second closed"]);
        assert_eq!(failure.suppressed.len(), 1, "{}", ran.failure());
        assert!(failure.suppressed[0].message.contains("first close failed"));
    }
}

#[test]
fn a_trap_ends_its_instance_as_a_component_trap_and_a_runaway_call_as_a_resource_limit() {
    for (call, shown) in [
        ("explode", "component trap"),
        ("spin", "resource limit reached: component-fuel"),
    ] {
        let ran = run(
            &program(&format!(
                r#"
fn main() uses io {{
    let plugin = formatter.instantiate(log: say)
    print(plugin.echo("before"))
    plugin.{call}()
    print("unreachable")
}}
"#
            )),
            &formatter_files(),
        );
        let expected: &[&str] = if call == "spin" {
            &["before", "log spinning", "log empty"]
        } else {
            &["before"]
        };
        assert_eq!(ran.lines(), expected);
        match ran.cause() {
            FailureCause::ComponentTrap(fault) if call == "explode" => {
                assert_eq!(fault.component, "formatter");
                assert_eq!(fault.code, "unreachable-code-reached");
            }
            FailureCause::ResourceLimit(limit) if call == "spin" => {
                assert_eq!(limit.budget, Budget::ComponentFuel);
                assert_eq!(limit.callee.name, "formatter");
            }
            other => panic!("{call}: {other:?}"),
        }
        assert!(ran.failure().contains(shown), "{}", ran.failure());
    }
}

#[test]
fn a_supervised_trap_is_a_component_trap_fault_and_the_program_goes_on() {
    let source = program(
        r#"
fn kind_of(fault: Fault) -> String {
    match fault.kind() {
        FaultKind.Panic => "panic"
        FaultKind.ResourceLimit => "resource limit"
        FaultKind.ComponentTrap => "component trap"
    }
}

fn main() uses io {
    let outcome = supervise {
        let plugin = formatter.instantiate(log: say)
        print(plugin.echo("inside the body"))
        plugin.explode()
        0
    }
    match outcome {
        Ok(_) => print("no fault")
        Err(fault) => print(kind_of(fault))
    }
    let plugin = formatter.instantiate(log: say)
    print(plugin.echo("after the fault"))
}
"#,
    );
    for native in [false, true] {
        let ran = run_on(&source, &formatter_files(), native);
        assert_eq!(ran.outcome.failure, None, "native {native}");
        assert_eq!(
            ran.lines(),
            ["inside the body", "component trap", "after the fault"],
            "native {native}"
        );
    }
}

#[test]
fn the_parity_operations_give_their_results_through_the_component_boundary() {
    let ran = run(
        &program(
            "fn main() uses io {
    let plugin = formatter.instantiate(log: say)
    print(\"{plugin.half(Some(9)).unwrap()}\")
    print(\"{plugin.sum([1, 2, 3, 4000000000])}\")
}
",
        ),
        &formatter_files(),
    );
    assert_eq!(ran.outcome.failure, None, "{:?}", ran.outcome.failure);
    assert_eq!(ran.lines(), ["4", "4000000006"]);
}

#[test]
fn a_plugin_importing_sockets_is_refused_by_name() {
    let wasm = assemble(
        &[WASI_SOCKETS_WIT, SNOOP_NET_WIT],
        SNOOP_NET_WAT,
        "snoop-net",
    );
    let probe = "component probe from \"probe.wasm\" {
    world \"wizzy:plugin/snoop-net\"
    fn run() -> String
}
fn main() uses io {
    let plugin = probe.instantiate()
    print(plugin.run())
}
";
    let ran = run(probe, &artifacts(&[("probe.wasm", &wasm)]));
    assert_eq!(ran.cause(), &FailureCause::Panic);
    assert!(
        ran.failure().contains(
            "error[component-import-denied]: component `probe` imports `wasi:sockets/tcp@0.2.0`"
        ),
        "{}",
        ran.failure()
    );
    assert_eq!(ran.stdout, "", "no guest code ran");
}
