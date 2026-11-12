//! The M2 crucible: a content-addressed note store over packages from one registry, run under simulation twins,
//! under single faults at the native twins and the plugin, and once against real zstd and `SQLite`.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

use wizc::api::Session;
use wizc::authority::audit::{AuditLog, EventKind, Mode, audited};
use wizc::authority::{Enforcer, Launch};
use wizc::compiler_control::{CompilerProfile, CompilerRequest};
use wizc::execution::ExecutionProfile;
use wizc::foreign::component::Sources;
use wizc::interp::RunOutcome;
use wizc::package::{self, Outcome, Project};
use wizc::runtime::{HostOccurrence, ProductionDriver, ScriptedFault, SimulationDriver};
use wizc::vm;

const INTEROP: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../evals/package-interop");
const PLUGIN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../examples/v0.3/packages/wizzy_native_build"
);
const NATIVE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/native");
const ASYNC_WAT: &str = include_str!("fixtures/component/async.wat");
const SQLITE_FILES: [&str; 2] = ["sqlite3.c", "sqlite3.h"];

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

struct World {
    scratch: PathBuf,
    app: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.scratch);
    }
}

fn request() -> CompilerRequest {
    CompilerRequest::new(CompilerProfile::default())
}

fn scratch(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!("wizc-interop-{}-{label}", std::process::id()))
}

fn assemble_world(scratch: &Path) -> PathBuf {
    let base = scratch.join("evals/package-interop");
    let app = base.join("notes");
    copy(&Path::new(INTEROP).join("notes"), &app);
    copy(&Path::new(INTEROP).join("registry"), &base.join("registry"));
    copy(
        Path::new(PLUGIN),
        &scratch.join("examples/v0.3/packages/wizzy_native_build"),
    );
    std::fs::create_dir_all(app.join("out")).unwrap();
    app
}

extern "C" fn remove_template() {
    let _ = std::fs::remove_dir_all(scratch("template"));
}

// The lock holds the host's compiler and library digests, so the committed lock gains its trust rows here once per run.
fn template() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        let root = scratch("template");
        let _ = std::fs::remove_dir_all(&root);
        let app = assemble_world(&root);
        let native = app.join("native");
        std::fs::create_dir_all(native.join("sqlite")).unwrap();
        for file in SQLITE_FILES {
            std::fs::copy(
                Path::new(NATIVE).join("sqlite").join(file),
                native.join("sqlite").join(file),
            )
            .unwrap();
        }
        copy(&Path::new(NATIVE).join("zstd"), &native.join("zstd"));
        let request = request();
        package::prepare(&request, &Project::ambient(&app).unwrap()).unwrap();
        assert_eq!(package::trust(&request, &app).unwrap().len(), 2);
        // SAFETY: the handler only removes a directory.
        unsafe { libc::atexit(remove_template) };
        root
    })
}

fn world(label: &str) -> World {
    let scratch = scratch(label);
    let _ = std::fs::remove_dir_all(&scratch);
    copy(template(), &scratch);
    let app = scratch.join("evals/package-interop/notes");
    World { scratch, app }
}

fn open(world: &World) -> Session {
    package::prepare(&request(), &Project::ambient(&world.app).unwrap()).unwrap();
    let session = Session::open_project(&world.app).unwrap();
    assert!(!session.checked.has_errors(), "{:?}", diagnostics(&session));
    session
}

fn diagnostics(session: &Session) -> Vec<(String, String)> {
    wizc::api::diagnostics_of(&session.modules, &session.checked)
        .unwrap()
        .into_iter()
        .map(|entry| (entry.diagnostic.code.to_string(), entry.diagnostic.message))
        .collect()
}

fn plugin_path(world: &World, extension: &str) -> PathBuf {
    std::fs::read_dir(world.app.join(".wzi/cache"))
        .unwrap()
        .flatten()
        .map(|entry| entry.path().join(format!("src/formatter.{extension}")))
        .find(|path| path.is_file())
        .expect("the formatter plugin is in the cache")
}

fn plugin_text(world: &World, extension: &str) -> String {
    std::fs::read_to_string(plugin_path(world, extension)).unwrap()
}

fn assemble(wit: &str, wat: &str) -> Vec<u8> {
    let mut resolve = Resolve::default();
    let package = resolve.push_str("formatter.wit", wit).unwrap();
    let world = resolve.select_world(&[package], Some("formatter")).unwrap();
    let mut module = wat::parse_str(wat).unwrap();
    embed_component_metadata(&mut module, &resolve, world, StringEncoding::UTF8).unwrap();
    ComponentEncoder::default()
        .module(&module)
        .unwrap()
        .validate(true)
        .encode()
        .unwrap()
}

fn shipped() -> Vec<u8> {
    std::fs::read(Path::new(INTEROP).join("packages/formatter_plugin/src/formatter.wasm")).unwrap()
}

// The same plugin with `wasi:filesystem` imported beside `log`.
fn snooping_formatter(world: &World) -> Vec<u8> {
    let wit = plugin_text(world, "wit").replace(
        "import log:",
        "import wasi:filesystem/types@0.2.0;\n    import log:",
    );
    let wat = plugin_text(world, "wat").replace(
        "(memory (export",
        "(import \"wasi:filesystem/types@0.2.0\" \"read-file\" (func $read (param i32 i32 i32)))\n  (memory (export",
    );
    let wasi = include_str!("fixtures/component/wasi-filesystem.wit");
    let mut resolve = Resolve::default();
    resolve.push_str("wasi.wit", wasi).unwrap();
    let package = resolve.push_str("formatter.wit", &wit).unwrap();
    let selected = resolve.select_world(&[package], Some("formatter")).unwrap();
    let mut module = wat::parse_str(&wat).unwrap();
    embed_component_metadata(&mut module, &resolve, selected, StringEncoding::UTF8).unwrap();
    ComponentEncoder::default()
        .module(&module)
        .unwrap()
        .validate(true)
        .encode()
        .unwrap()
}

fn asynchronous_formatter() -> Vec<u8> {
    wat::parse_str(ASYNC_WAT).unwrap()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

fn key(text: &str) -> String {
    hex(&wizc::sha256::sha256(text.as_bytes()))
}

// What `wzi run` hands a launch: the lock's libraries and component digests, with the cached artifact swapped for `variant` when a test needs another plugin.
fn locked(world: &World, variant: Option<&[u8]>) -> Sources {
    let mut held = package::launch_sources(&request(), &world.app)
        .unwrap()
        .expect("the lock holds the libraries and the component");
    let artifact = variant.map_or_else(shipped, <[u8]>::to_vec);
    let at = world.app.join(&held.locations["formatter.wasm"]);
    std::fs::write(at, &artifact).unwrap();
    if variant.is_some() {
        held.digests
            .insert("formatter.wasm".to_string(), Sources::digest_of(&artifact));
    }
    held
}

enum Host<'path> {
    Simulated(Option<ScriptedFault>),
    Real(&'path Path),
}

struct Ran {
    stdout: String,
    outcome: RunOutcome,
    occurrences: Vec<HostOccurrence>,
    events: Vec<(EventKind, String, Enforcer)>,
}

impl Ran {
    fn answers(&self, count: usize) -> Vec<String> {
        let lines: Vec<&str> = self.stdout.lines().collect();
        lines[lines.len() - count..]
            .iter()
            .map(ToString::to_string)
            .collect()
    }
}

fn serve(session: &Session, sources: Sources, host: Host<'_>, requests: &[String]) -> Ran {
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let launch = Launch::unflagged(&session.checked).with_components(sources);
    let (database, out) = match &host {
        Host::Real(dir) => (
            dir.join("notes.db").display().to_string(),
            dir.join("out").display().to_string(),
        ),
        Host::Simulated(_) => ("/notes.db".to_string(), "/out".to_string()),
    };
    let mut args = vec!["notes".to_string(), database, out];
    args.extend(requests.iter().cloned());
    let mut log = AuditLog::new(Mode::Open, &units);
    let (stdout, outcome, occurrences) = match host {
        Host::Simulated(fault) => {
            let mut driver = SimulationDriver::new(7);
            driver.args = args;
            driver.directories.insert("/out".to_string());
            driver.roots.insert("/".to_string());
            if let Some(fault) = fault {
                driver.script_fault(fault);
            }
            let outcome = audited(&mut driver, Some(&mut log), |driver| {
                vm::run_main_with_profile(
                    &session.checked,
                    &units,
                    &launch,
                    driver,
                    ExecutionProfile::default(),
                )
            });
            (
                driver.stdout.clone(),
                outcome,
                driver.host_occurrences().to_vec(),
            )
        }
        Host::Real(dir) => {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let outcome = {
                let mut driver = ProductionDriver::new(args, 7, &mut stdout, &mut stderr)
                    .below(dir.to_path_buf());
                audited(&mut driver, Some(&mut log), |driver| {
                    vm::run_main_with_profile(
                        &session.checked,
                        &units,
                        &launch,
                        driver,
                        ExecutionProfile::default(),
                    )
                })
            };
            (String::from_utf8(stdout).unwrap(), outcome, Vec::new())
        }
    };
    let manifest = wizc::authority::manifest(session).unwrap();
    let events = log
        .report(manifest)
        .events
        .into_iter()
        .map(|event| (event.kind, event.operation, event.enforcer))
        .collect();
    Ran {
        stdout,
        outcome,
        occurrences,
        events,
    }
}

fn strings(requests: &[&str]) -> Vec<String> {
    requests.iter().map(ToString::to_string).collect()
}

fn on_thread<T: Send + 'static>(body: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(body)
        .unwrap()
        .join()
        .unwrap()
}

fn flow() -> (Vec<String>, Vec<String>) {
    let tidy = key("a b");
    let requests = strings(&[
        "put:alpha",
        "put:a\tb",
        &format!("get:{}", key("alpha")),
        &format!("get:{tidy}"),
        &format!("get:{}", key("absent")),
    ]);
    let answers = [
        format!("stored {}", key("alpha")),
        format!("stored {tidy}"),
        "read alpha".to_string(),
        "read a b".to_string(),
        "refused: no note: Missing".to_string(),
    ]
    .to_vec();
    (requests, answers)
}

#[test]
fn the_note_store_runs_under_the_simulation_twins() {
    on_thread(|| {
        let world = world("twins");
        let session = open(&world);
        let sources = locked(&world, None);
        let (requests, answers) = flow();
        let ran = serve(&session, sources, Host::Simulated(None), &requests);
        assert_eq!(ran.outcome.failure, None, "{}", ran.stdout);
        assert_eq!(ran.answers(requests.len()), answers);
        assert!(
            ran.stdout.contains("formatter: tidied"),
            "the plugin logged through the callable it was handed: {}",
            ran.stdout
        );
        assert!(
            ran.events.iter().any(|(kind, operation, enforcer)| {
                *kind == EventKind::Exercised
                    && operation == "formatter.tidy"
                    && *enforcer == Enforcer::ComponentIsolation
            }),
            "the plugin call is audited: {:?}",
            ran.events
        );
        for call in ["zstd.compress", "sqlite.put", "sqlite.get"] {
            assert!(
                ran.events
                    .iter()
                    .any(|(_, operation, enforcer)| operation == call
                        && *enforcer == Enforcer::TrustedNative),
                "{call} is audited as trusted native: {:?}",
                ran.events
            );
        }
    });
}

// Faults at the twins' native calls, the twins' files and the plugin's log callable, one at a time.
#[test]
fn one_fault_at_a_native_call_or_the_plugin_costs_one_request_and_the_service_answers_the_rest() {
    on_thread(|| {
        let world = world("matrix");
        let session = open(&world);
        let (requests, baseline_answers) = flow();
        let baseline = serve(
            &session,
            locked(&world, None),
            Host::Simulated(None),
            &requests,
        );
        assert_eq!(baseline.answers(requests.len()), baseline_answers);
        let served = baseline.occurrences.len() - requests.len();
        let targets: Vec<&HostOccurrence> = baseline.occurrences[..served]
            .iter()
            .filter(|occurrence| {
                occurrence.operation.starts_with("native:")
                    || occurrence.operation.contains("formatter:")
                    || occurrence.operation.contains("notes.db.")
            })
            .collect();
        for family in ["native:zstd.", "native:sqlite.", "formatter:"] {
            assert!(
                targets
                    .iter()
                    .any(|target| target.operation.contains(family)),
                "the baseline reaches {family}"
            );
        }
        for target in targets {
            let fault = ScriptedFault::for_occurrence(target).unwrap();
            let ran = serve(
                &session,
                locked(&world, None),
                Host::Simulated(Some(fault)),
                &requests,
            );
            let at = &target.operation;
            assert_eq!(ran.outcome.failure, None, "{at}: {}", ran.stdout);
            assert!(ran.occurrences.iter().any(|seen| seen.injected), "{at}");
            let answers = ran.answers(requests.len());
            let differing = answers
                .iter()
                .zip(&baseline_answers)
                .filter(|(left, right)| left != right)
                .count();
            assert!(
                (1..=2).contains(&differing) || at.contains("formatter:"),
                "{at}: {answers:?}"
            );
            let contained = answers
                .iter()
                .filter(|answer| answer.starts_with("contained"))
                .count();
            assert!(contained <= 1, "{at}: {answers:?}");
        }
    });
}

struct Stop {
    operation: &'static str,
    request: &'static str,
    artifact: Artifact,
    class: Enforcer,
    shows: &'static str,
}

#[derive(Clone, Copy)]
enum Artifact {
    Plugin,
    Snooping,
    Asynchronous,
}

fn stops() -> Vec<Stop> {
    vec![
        Stop {
            operation: "a note that traps the plugin",
            request: "put:a\u{c}b",
            artifact: Artifact::Plugin,
            class: Enforcer::ComponentIsolation,
            shows: "component trap",
        },
        Stop {
            operation: "a plugin that imports wasi:filesystem",
            request: "put:alpha",
            artifact: Artifact::Snooping,
            class: Enforcer::ComponentIsolation,
            shows: "wasi:filesystem/types@0.2.0",
        },
        Stop {
            operation: "a key that breaks the native contract",
            request: "get:ab\u{0}cd",
            artifact: Artifact::Plugin,
            class: Enforcer::TrustedNative,
            shows: "native contract violated",
        },
        Stop {
            operation: "an export outside the granted directory",
            request: "export:00 ../escape.txt",
            artifact: Artifact::Plugin,
            class: Enforcer::HostEnforcement,
            shows: "refused by HostEnforcement",
        },
        Stop {
            operation: "a plugin on the asynchronous canonical ABI",
            request: "put:alpha",
            artifact: Artifact::Asynchronous,
            class: Enforcer::Unsupported,
            shows: "async-canonical-abi",
        },
    ]
}

fn artifact(world: &World, which: Artifact) -> Option<Vec<u8>> {
    match which {
        Artifact::Plugin => None,
        Artifact::Snooping => Some(snooping_formatter(world)),
        Artifact::Asynchronous => Some(asynchronous_formatter()),
    }
}

fn check_stop(stop: &Stop, ran: &Ran, answers: &[String]) {
    let label = stop.operation;
    let answer = answers
        .iter()
        .find(|answer| answer.contains(stop.shows))
        .unwrap_or_else(|| panic!("{label}: {answers:?}"));
    match stop.class {
        Enforcer::HostEnforcement => assert!(
            ran.events
                .iter()
                .any(|(kind, _, enforcer)| *kind == EventKind::Denied
                    && *enforcer == Enforcer::HostEnforcement),
            "{label}: {:?}",
            ran.events
        ),
        Enforcer::TrustedNative => {
            assert!(answer.starts_with("contained Panic"), "{label}: {answer}");
            assert!(
                ran.events
                    .iter()
                    .any(|(_, operation, enforcer)| operation.starts_with("sqlite.")
                        && *enforcer == Enforcer::TrustedNative),
                "{label}: {:?}",
                ran.events
            );
        }
        Enforcer::ComponentIsolation | Enforcer::Unsupported => {
            assert!(
                answer.starts_with("contained"),
                "{label}: the request was contained: {answer}"
            );
            assert!(
                ran.events.iter().any(|(kind, operation, enforcer)| {
                    *kind == EventKind::Denied
                        && operation.starts_with("formatter.")
                        && *enforcer == stop.class
                }),
                "{label}: {:?}",
                ran.events
            );
        }
        Enforcer::LanguageCheck => unreachable!("a language check stops before a request exists"),
    }
}

fn run_stops(world: &World, session: &Session, host: impl Fn() -> Host<'static>) {
    let good = key("alpha");
    for stop in stops() {
        let request = if stop.request.starts_with("export:") {
            format!("export:{good} ../escape.txt")
        } else {
            stop.request.to_string()
        };
        let requests = vec!["put:alpha".to_string(), request, "put:after".to_string()];
        let ran = serve(
            session,
            locked(world, artifact(world, stop.artifact).as_deref()),
            host(),
            &requests,
        );
        assert_eq!(
            ran.outcome.failure, None,
            "{}: {}",
            stop.operation, ran.stdout
        );
        let answers = ran.answers(requests.len());
        check_stop(&stop, &ran, &answers[1..2]);
        if stop.artifact == Artifact::Plugin {
            assert!(
                answers[2].starts_with("stored "),
                "{}: the next request works: {answers:?}",
                stop.operation
            );
        }
    }
}

impl PartialEq for Artifact {
    fn eq(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

#[test]
fn each_misbehaving_request_is_stopped_by_the_class_that_owns_it_under_the_twins() {
    on_thread(|| {
        let world = world("stops");
        let session = open(&world);
        run_stops(&world, &session, || Host::Simulated(None));
    });
}

#[test]
fn an_effect_the_declaration_omits_is_stopped_by_the_language_check() {
    on_thread(|| {
        let world = world("check");
        let main = world.app.join("src/main.wzi");
        let source = std::fs::read_to_string(&main).unwrap();
        let narrowed = source.replace(
            "fn store(database: String, body: String) -> Result<String, String> uses ambient, fs, io",
            "fn store(database: String, body: String) -> Result<String, String> uses ambient, io",
        );
        assert_ne!(source, narrowed);
        std::fs::write(&main, narrowed).unwrap();
        package::prepare(&request(), &Project::ambient(&world.app).unwrap()).unwrap();
        let session = Session::open_project(&world.app).unwrap();
        assert!(
            diagnostics(&session)
                .iter()
                .any(|(code, message)| code == "missing-effect" && message.contains("fs")),
            "{:?}",
            diagnostics(&session)
        );
    });
}

#[test]
fn every_foreign_reach_carries_its_evidence_class() {
    on_thread(|| {
        let world = world("evidence");
        let session = open(&world);
        let checked = &session.checked;
        let classes = |name: &str| {
            let id = checked
                .world()
                .fns
                .iter()
                .position(|info| info.name == name)
                .unwrap();
            let mut found: Vec<&str> = checked.effects().fns[id]
                .evidence
                .iter()
                .map(|entry| entry.class.name())
                .collect();
            found.sort_unstable();
            found.dedup();
            found
        };
        assert_eq!(
            classes("store"),
            ["component-enforced", "opaque-native", "trusted-native"]
        );
        assert_eq!(classes("fetch"), ["opaque-native", "trusted-native"]);
        assert!(classes("hex").is_empty());
        assert!(wizc::authority::manifest(&session).unwrap().full_authority);
    });
}

#[test]
fn the_lock_pins_the_graph_and_a_denied_native_fact_needs_its_acknowledgment() {
    on_thread(|| {
        let world = world("lock");
        let committed = std::fs::read_to_string(Path::new(INTEROP).join("notes/wzi.lock")).unwrap();
        for package in ["formatter_plugin", "sqlite_sys", "zstd_sys"] {
            assert!(
                committed.contains(&format!("name = \"{package}\"")),
                "{package}"
            );
        }
        assert!(committed.contains("opaque-native binding sqlite libwzk_notes"));
        assert!(committed.contains("provenance = { registry = "));
        std::fs::remove_file(world.app.join("wzi.lock")).unwrap();
        match package::update(&request(), &world.app, false, &[]).unwrap() {
            Outcome::Denied(report) => {
                let sqlite = report
                    .changes
                    .iter()
                    .find(|change| change.package == "sqlite_sys")
                    .unwrap();
                assert!(sqlite.deltas.iter().any(|delta| {
                    delta.fact == package::Fact::Native
                        && !delta.acknowledged
                        && delta
                            .added
                            .iter()
                            .any(|item| item.starts_with("opaque-native"))
                }));
            }
            Outcome::Locked(_) => panic!("deny without an acknowledgment must refuse"),
        }
        assert!(
            !world.app.join("wzi.lock").exists(),
            "a refused install writes no lock"
        );
        std::fs::write(world.app.join("wzi.lock"), &committed).unwrap();
        assert!(matches!(
            package::update(&request(), &world.app, false, &[]).unwrap(),
            Outcome::Locked(_)
        ));
        assert_eq!(
            std::fs::read_to_string(world.app.join("wzi.lock")).unwrap(),
            committed,
            "an update over the committed lock changes nothing"
        );
    });
}

#[test]
fn the_note_store_runs_against_real_zstd_and_sqlite_and_agrees_with_the_twins() {
    on_thread(|| {
        let world = world("production");
        let session = open(&world);
        let (requests, answers) = flow();
        let databases = world.app.clone();
        let real = serve(
            &session,
            locked(&world, None),
            Host::Real(&databases),
            &requests,
        );
        assert_eq!(real.outcome.failure, None, "{}", real.stdout);
        assert_eq!(real.answers(requests.len()), answers);
        let twin = serve(
            &session,
            locked(&world, None),
            Host::Simulated(None),
            &requests,
        );
        assert_eq!(twin.answers(requests.len()), real.answers(requests.len()));
        assert!(
            databases.join("notes.db").is_file(),
            "SQLite wrote its database where the request said"
        );
        let scratch = databases.clone();
        let leaked: &'static Path = Box::leak(scratch.into_boxed_path());
        run_stops(&world, &session, || Host::Real(leaked));
    });
}

#[test]
fn the_shipped_artifact_is_what_its_text_assembles_to() {
    on_thread(|| {
        let world = world("artifact");
        open(&world);
        let assembled = assemble(&plugin_text(&world, "wit"), &plugin_text(&world, "wat"));
        assert_eq!(shipped(), assembled);
        assert_eq!(
            std::fs::read(plugin_path(&world, "wasm")).unwrap(),
            assembled
        );
    });
}
