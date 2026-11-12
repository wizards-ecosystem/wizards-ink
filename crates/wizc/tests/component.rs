//! The component boundary end to end: WAT and WIT assembled at test time, declared in Wizzy, instantiated with Wizzy callables.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;

use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

use wizc::authority::Launch;
use wizc::execution::{ExecutionOptions, ExecutionProfile, FailureCause};
use wizc::foreign::component::Sources;
use wizc::interp::RunOutcome;
use wizc::project;
use wizc::runtime::ProductionDriver;
use wizc::vm;

const FORMATTER_WIT: &str = include_str!("fixtures/component/formatter.wit");
const FORMATTER_WAT: &str = include_str!("fixtures/component/formatter.wat");
const WASI_FILESYSTEM_WIT: &str = include_str!("fixtures/component/wasi-filesystem.wit");
const WASI_SOCKETS_WIT: &str = include_str!("fixtures/component/wasi-sockets.wit");
const SNOOP_FS_WIT: &str = include_str!("fixtures/component/snoop-fs.wit");
const SNOOP_NET_WIT: &str = include_str!("fixtures/component/snoop-net.wit");
const SNOOP_FS_WAT: &str = include_str!("fixtures/component/snoop-fs.wat");
const SNOOP_NET_WAT: &str = include_str!("fixtures/component/snoop-net.wat");
const ASYNC_WAT: &str = include_str!("fixtures/component/async.wat");

fn assemble(wits: &[&str], wat: &str, world: &str) -> Vec<u8> {
    let mut resolve = Resolve::default();
    let mut package = None;
    for wit in wits {
        package = Some(resolve.push_str("fixture.wit", wit).unwrap());
    }
    let package = package.expect("a package");
    let world = resolve.select_world(&[package], Some(world)).unwrap();
    let mut module = wat::parse_str(wat).unwrap();
    embed_component_metadata(&mut module, &resolve, world, StringEncoding::UTF8).unwrap();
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
        digests.insert((*name).to_string(), Sources::digest_of(bytes));
    }
    Artifacts { root, digests }
}

fn run(source: &str, artifacts: &Artifacts) -> Ran {
    run_with(source, artifacts, ExecutionProfile::default())
}

fn run_with(source: &str, artifacts: &Artifacts, profile: ExecutionProfile) -> Ran {
    let source = source.to_string();
    let sources = Sources {
        root: artifacts.root.clone(),
        digests: artifacts.digests.clone(),
        locations: std::collections::BTreeMap::new(),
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
        let launch = Launch::unflagged(&checked).with_components(sources);
        let mut printed = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = ProductionDriver::new(Vec::new(), 7, &mut printed, &mut stderr);
        let outcome = vm::run_main_with_profile(&checked, &units, &launch, &mut driver, profile);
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
    fn explode()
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

struct Operation {
    name: &'static str,
    wizzy: &'static str,
    expect: &'static str,
}

const OPERATIONS: &[Operation] = &[
    Operation {
        name: "string",
        wizzy: "plugin.echo(\"héllo\")",
        expect: "héllo",
    },
    Operation {
        name: "bytes",
        wizzy: "plugin.echo_bytes(raw.to_bytes()).len()",
        expect: "3",
    },
    Operation {
        name: "list of numbers",
        wizzy: "plugin.sum([1, 2, 3, 4000000000])",
        expect: "4000000006",
    },
    Operation {
        name: "option some",
        wizzy: "plugin.half(Some(9))",
        expect: "Some(4)",
    },
    Operation {
        name: "option none",
        wizzy: "plugin.half(None)",
        expect: "None",
    },
];

#[test]
fn the_parity_table_runs_through_the_component_half() {
    let calls = OPERATIONS
        .iter()
        .fold(String::new(), |mut text, operation| {
            let _ = writeln!(text, "    print(\"{{{}}}\")", operation.wizzy);
            text
        });
    let ran = run(
        &program(&format!(
            "fn main() uses io {{\n    let plugin = formatter.instantiate(log: say)\n    let raw: List<Uint8> = [1, 2, 3]\n{calls}}}\n"
        )),
        &formatter_files(),
    );
    assert_eq!(ran.outcome.failure, None, "{:?}", ran.outcome.failure);
    let lines = ran.lines();
    assert_eq!(lines.len(), OPERATIONS.len());
    for (line, operation) in lines.iter().zip(OPERATIONS) {
        assert_eq!(*line, operation.expect, "{}", operation.name);
    }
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
        ],
        "one close for each session: the finished one inside `finish`, the other at scope end"
    );
}

#[test]
fn a_trap_ends_its_instance_as_a_component_trap() {
    let ran = run(
        &program(
            r#"
fn main() uses io {
    let plugin = formatter.instantiate(log: say)
    print(plugin.echo("before"))
    plugin.explode()
    print("unreachable")
}
"#,
        ),
        &formatter_files(),
    );
    assert_eq!(ran.lines(), ["before"]);
    let FailureCause::ComponentTrap(fault) = ran.cause() else {
        panic!("{:?}", ran.cause());
    };
    assert_eq!(fault.component, "formatter");
    assert_eq!(fault.code, "unreachable-code-reached");
    assert!(
        ran.failure().contains("component trap"),
        "{}",
        ran.failure()
    );
}

#[test]
fn a_panic_inside_an_import_traps_the_instance_and_the_original_is_raised() {
    let ran = run(
        &program(
            r#"
fn main() uses io {
    let plugin = formatter.instantiate(log: fn(line: String) { panic("boom {line}") })
    let session = plugin.open(1)
    print(session.feed("x").unwrap())
}
"#,
        ),
        &formatter_files(),
    );
    assert_eq!(ran.cause(), &FailureCause::Panic);
    assert!(ran.failure().contains("boom x"), "{}", ran.failure());
}

#[test]
fn a_resource_limit_inside_an_import_is_raised_as_itself() {
    let profile = ExecutionOptions { max_call_depth: 12 }.validate().unwrap();
    let ran = run_with(
        &program(
            r#"
fn deep(n: Int) -> Int {
    if n == 0 { 0 } else { deep(n - 1) + 1 }
}

fn main() uses io {
    let plugin = formatter.instantiate(log: fn(line: String) { print("{deep(500)}") })
    let session = plugin.open(1)
    print(session.feed("x").unwrap())
}
"#,
        ),
        &formatter_files(),
        profile,
    );
    assert!(
        matches!(ran.cause(), FailureCause::ResourceLimit(_)),
        "{:?}",
        ran.cause()
    );
}

fn probe(world: &str) -> String {
    format!(
        "component probe from \"probe.wasm\" {{\n    world \"wizzy:plugin/{world}\"\n    fn run() -> String\n}}\nfn main() uses io {{\n    let plugin = probe.instantiate()\n    print(plugin.run())\n}}\n"
    )
}

fn refused(wasm: &[u8], world: &str, expect: &str) {
    let ran = run(&probe(world), &artifacts(&[("probe.wasm", wasm)]));
    assert_eq!(ran.cause(), &FailureCause::Panic);
    assert!(ran.failure().contains(expect), "{}", ran.failure());
    assert_eq!(ran.stdout, "", "no guest code ran");
}

#[test]
fn a_plugin_importing_the_filesystem_or_sockets_is_refused_by_name() {
    refused(
        &assemble(
            &[WASI_FILESYSTEM_WIT, SNOOP_FS_WIT],
            SNOOP_FS_WAT,
            "snoop-fs",
        ),
        "snoop-fs",
        "error[component-import-denied]: component `probe` imports `wasi:filesystem/types@0.2.0`",
    );
    refused(
        &assemble(
            &[WASI_SOCKETS_WIT, SNOOP_NET_WIT],
            SNOOP_NET_WAT,
            "snoop-net",
        ),
        "snoop-net",
        "error[component-import-denied]: component `probe` imports `wasi:sockets/tcp@0.2.0`",
    );
}

#[test]
fn an_artifact_of_another_world_is_a_mismatch() {
    let ran = run(
        &program("fn main() uses io {\n    let plugin = formatter.instantiate(log: say)\n    print(plugin.echo(5))\n}\n")
            .replace("fn echo(text: String) -> String", "fn echo(text: Int32) -> String"),
        &formatter_files(),
    );
    assert!(
        ran.failure().contains("error[component-world-mismatch]"),
        "{}",
        ran.failure()
    );
    assert_eq!(ran.stdout, "");
}

#[test]
fn an_artifact_that_is_not_the_locked_one_is_refused_before_it_compiles() {
    let mut files = formatter_files();
    files.digests.insert("formatter.wasm".to_string(), [7; 32]);
    let ran = run(
        &program(
            "fn main() uses io {\n    let plugin = formatter.instantiate(log: say)\n    print(plugin.echo(\"x\"))\n}\n",
        ),
        &files,
    );
    assert!(
        ran.failure().contains("error[component-digest-mismatch]"),
        "{}",
        ran.failure()
    );
    assert_eq!(ran.stdout, "");
}

#[test]
fn an_asynchronous_canonical_option_is_refused_with_its_reason() {
    refused(
        &wat::parse_str(ASYNC_WAT).unwrap(),
        "anything",
        "reason `async-canonical-abi`",
    );
}

fn checked_codes(source: &str) -> Vec<String> {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    checked.module_tables()[0]
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.to_string())
        .collect()
}

#[test]
fn a_callable_that_may_park_is_refused_where_it_is_handed_over() {
    let closure = program(
        r#"
fn main() uses io {
    let ch: Channel<Int> = channel(0)
    let plugin = formatter.instantiate(log: fn(line: String) { ch.send(1) })
    print(plugin.echo("x"))
}
"#,
    );
    assert_eq!(checked_codes(&closure), ["callback-suspends"]);
    let named = program(
        r#"
fn waits(line: String) uses io {
    let ch: Channel<Int> = channel(0)
    match ch.receive() {
        Some(value) => print("{value}")
        None => print(line)
    }
}

fn main() uses io {
    let plugin = formatter.instantiate(log: waits)
    print(plugin.echo("x"))
}
"#,
    );
    assert_eq!(checked_codes(&named), ["callback-suspends"]);
}

#[test]
fn a_handed_callable_stays_under_its_imports_row() {
    let wide = program(
        r#"
fn main() uses io, time {
    let plugin = formatter.instantiate(log: fn(line: String) { time.sleep_ms(1) })
    print(plugin.echo("x"))
}
"#,
    );
    assert!(!checked_codes(&wide).is_empty());
}

#[test]
fn a_call_into_a_component_exercises_what_its_imports_declare() {
    let quiet = program(
        r#"
fn quiet(plugin: read FormatterInstance) -> String {
    plugin.echo("x")
}
"#,
    );
    assert_eq!(checked_codes(&quiet), ["missing-effect"]);
}

#[test]
fn the_primitives_are_only_for_the_generated_wrappers() {
    for call in [
        "let id: Int = component_instantiate((0, 1))",
        "let id: Int = component_call((0, 0, 0, 1))",
        "let f: fn((Int, Int)) -> Int = component_call",
    ] {
        let source = format!(
            "{DECLARATION}
fn main() {{
    {call}
}}
"
        );
        assert!(
            checked_codes(&source).contains(&"component-primitive".to_string()),
            "{call}"
        );
    }
}

#[test]
fn a_function_reaching_an_export_carries_component_enforced_evidence() {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            program(
                r#"
fn reach(plugin: read FormatterInstance) -> String uses io {
    plugin.echo("x")
}

fn through(plugin: read FormatterInstance) -> String uses io {
    reach(plugin)
}

fn alone(n: Int) -> Int {
    n + 1
}

fn main() {
}
"#,
            ),
        )
        .unwrap(),
    ])
    .unwrap();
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
    assert_eq!(evidence("reach"), [("component-enforced", 1)]);
    assert_eq!(evidence("through"), [("component-enforced", 1)]);
    assert!(evidence("alone").is_empty());
}

#[test]
fn a_trap_is_contained_and_the_next_instance_works() {
    use wizc::interp::value::{FnValue, Value};
    use wizc::runtime::SimulationDriver;

    let files = formatter_files();
    let sources = Sources {
        root: files.root.clone(),
        digests: files.digests.clone(),
        locations: std::collections::BTreeMap::new(),
        libraries: Vec::new(),
    };
    std::thread::spawn(move || {
        let source = program(
            r#"
fn trapped() -> Int32 uses io {
    let plugin = formatter.instantiate(log: say)
    let session = plugin.open(3)
    plugin.explode()
    session.width()
}

fn again() -> String uses io {
    let plugin = formatter.instantiate(log: say)
    plugin.echo("again")
}

fn main() {
}
"#,
        );
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            !checked.has_errors(),
            "{:?}",
            checked.module_tables()[0].diagnostics
        );
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = vm::compile(&checked, &units).unwrap();
        let mut driver = SimulationDriver::new(7);
        let mut machine = vm::Vm::new(&program, &checked, &mut driver).unwrap();
        machine.set_components(sources);
        let function = |name: &str| {
            let id = checked
                .world()
                .fns
                .iter()
                .position(|info| info.name == name)
                .unwrap();
            let info = &checked.world().fns[id];
            Value::Fn(FnValue {
                module: info.module,
                site: info.site,
            })
        };
        let failure = machine
            .enter_dirty(function("trapped"), Vec::new())
            .expect_err("the guest traps");
        let FailureCause::ComponentTrap(fault) = &failure.cause else {
            panic!("{failure:?}");
        };
        assert_eq!((fault.component.as_str(), fault.instance), ("formatter", 1));
        let next = machine.enter_dirty(function("again"), Vec::new()).unwrap();
        assert!(matches!(&next, Value::Str(text) if text.as_str() == "again"));
    })
    .join()
    .unwrap();
}

#[test]
fn a_component_call_and_the_dirty_entry_under_it_are_observed() {
    use wizc::runtime::observations::{Backend, Collector, Limits, ObservedDriver, Timing};

    let files = formatter_files();
    let sources = Sources {
        root: files.root.clone(),
        digests: files.digests.clone(),
        locations: std::collections::BTreeMap::new(),
        libraries: Vec::new(),
    };
    let json = std::thread::spawn(move || {
        let modules = project::with_prelude(vec![
            project::analyze_source(
                "main",
                "main.wzi",
                program(
                    "fn main() uses io {
    let plugin = formatter.instantiate(log: say)
    let session = plugin.open(1)
    print(\"{session.feed(\"x\").unwrap()}\")
}
",
                ),
            )
            .unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let launch = Launch::unflagged(&checked).with_components(sources);
        let mut printed = Vec::new();
        let mut stderr = Vec::new();
        let mut inner = ProductionDriver::new(Vec::new(), 7, &mut printed, &mut stderr);
        let collector = Collector::new(
            &units,
            Backend::Vm,
            7,
            ExecutionProfile::default(),
            Timing::Logical,
            Limits::default(),
        );
        let mut driver = ObservedDriver::new(&mut inner, collector);
        let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut driver);
        assert_eq!(outcome.failure, None);
        serde_json::to_string(&driver.collector).unwrap()
    })
    .join()
    .unwrap();
    for boundary in ["component", "dirty"] {
        for edge in ["foreignBegin", "foreignEnd"] {
            assert!(
                json.contains(&format!("\"kind\":\"{edge}\",\"boundary\":\"{boundary}\"")),
                "{edge} {boundary}: {json}"
            );
        }
    }
}

fn checked_messages(modules: Vec<(&str, &str, String)>) -> Vec<(String, String)> {
    let modules = project::with_prelude(
        modules
            .into_iter()
            .map(|(name, path, source)| project::analyze_source(name, path, source).unwrap())
            .collect(),
    )
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    checked.module_tables()[0]
        .diagnostics
        .iter()
        .map(|diagnostic| (diagnostic.code.to_string(), diagnostic.message.clone()))
        .collect()
}

const WHY: &str = "stays on the task that created it (ADR-0196)";

#[test]
fn task_bound_resources_cannot_cross_to_another_task() {
    for (ty, send) in [
        ("FormatterInstance", "ch.send(plugin)"),
        ("Session", "ch.send(plugin.open(1))"),
    ] {
        let found = checked_messages(vec![(
            "main",
            "main.wzi",
            program(&format!(
                "fn main() uses io {{
    let plugin = formatter.instantiate(log: say)
    let ch: Channel<{ty}> = channel(1)
    {send}
}}
"
            )),
        )]);
        assert!(!found.is_empty());
        for (code, message) in &found {
            assert_eq!(code, "missing-bound");
            assert!(message.contains(WHY), "{message}");
        }
    }
    let spawned = program(
        r"
fn main() uses io {
    let plugin = formatter.instantiate(log: say)
    let session = plugin.open(1)
    scope {
        let task = spawn { session.width() }
        print(task.join())
    }
}
",
    );
    assert!(!checked_codes(&spawned).is_empty());
}

#[test]
fn a_public_component_is_sealed_and_task_bound_in_another_module() {
    let plugin = DECLARATION
        .replace("component formatter", "pub component formatter")
        .replace("fn say", "pub fn say");
    let main = r"
import plugin

fn main() uses io {
    let instance = plugin.formatter.instantiate(log: plugin.say)
    let ch: Channel<plugin.FormatterInstance> = channel(1)
    ch.send(instance)
    let forged = plugin.FormatterInstance(id: 9)
}
";
    let found = checked_messages(vec![
        ("main", "main.wzi", main.to_string()),
        ("plugin", "plugin.wzi", plugin),
    ]);
    assert!(
        found
            .iter()
            .any(|(code, message)| code == "missing-bound" && message.contains(WHY)),
        "{found:?}"
    );
    assert!(
        found.iter().any(|(code, _)| code != "missing-bound"),
        "an opaque resource cannot be built by hand: {found:?}"
    );
}

#[test]
fn an_import_without_a_row_is_an_empty_ceiling() {
    let rowless = |main: &str| {
        program(main).replace(
            "import log(line: String) uses io",
            "import log(line: String)",
        )
    };
    let loud = rowless(
        "fn main() uses io {
    let plugin = formatter.instantiate(log: say)
}
",
    );
    assert!(
        !checked_codes(&loud).is_empty(),
        "a callable that prints does not fit an empty row"
    );
    let quiet = rowless(
        "fn main() {
    let plugin = formatter.instantiate(log: fn(line: String) {})
    let again = plugin
}
",
    );
    assert!(checked_codes(&quiet).is_empty());
}
