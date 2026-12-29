use std::path::{Path, PathBuf};

use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};
use wizc::package::{self, Project, Target, Version};
use wizc::project;

mod support;

use support::copy_tree;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/packages");

fn locked(outcome: package::Outcome) -> package::Locks {
    match outcome {
        package::Outcome::Locked(locks) => locks,
        package::Outcome::Denied(report) => panic!("the policy denied: {report:?}"),
    }
}

fn update(
    request: &CompilerRequest,
    root: &Path,
    offline: bool,
) -> Result<package::Locks, CompilerError> {
    package::update(request, root, offline, &[]).map(locked)
}

fn request() -> CompilerRequest {
    CompilerRequest::new(CompilerProfile::default())
}

fn code(error: &CompilerError) -> &'static str {
    error.code()
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "wizzy-packages-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("scratch");
        Self(path)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct World {
    scratch: Scratch,
    app: PathBuf,
}

fn world(label: &str) -> World {
    let scratch = Scratch::new(label);
    let registry = scratch.path("registry");
    let app = scratch.path("app");
    copy_tree(&Path::new(FIXTURES).join("registry"), &registry);
    copy_tree(&Path::new(FIXTURES).join("app"), &app);
    World { scratch, app }
}

fn load(root: &Path) -> Result<Vec<project::ModuleData>, CompilerError> {
    project::load_project(root).map(|(modules, _)| modules)
}

fn module_names(modules: &[project::ModuleData]) -> Vec<String> {
    modules
        .iter()
        .filter(|module| !module.is_standard())
        .map(|module| module.name.clone())
        .collect()
}

#[test]
fn the_parser_and_emitter_meet_at_a_fixpoint() {
    let request = request();
    let text = "# a comment\nlock = \"x\"\nflag = true\nn = \"12\"\n\n[[row]]\nname = 'literal \\ path'\nlist = [\"a\", \"b\\n\"]\ninline = { k = \"v\", more = [\"1\"] }\n\n[[row]]\nname = \"second\"\n";
    let doc = package::parse_doc(&request, "test.toml", text).expect("parses");
    let emitted = package::emit(&doc);
    let again =
        package::parse_doc(&request, "test.toml", &emitted).expect("the emitted text parses");
    assert_eq!(package::emit(&again), emitted);
    assert_eq!(doc.sections.len(), again.sections.len());
}

#[test]
fn a_project_resolves_locks_loads_and_names_dependency_modules_by_package() {
    let world = world("flow");
    let lock = std::fs::read_to_string(world.app.join("wzi.lock")).expect("lock");
    std::fs::remove_file(world.app.join("wzi.lock")).expect("remove");
    let locks = update(&request(), &world.app, false).expect("update resolves and pins");
    assert_eq!(
        locks.members,
        vec![
            ("mathx".to_string(), Version::parse("1.1.0").unwrap()),
            ("shapes".to_string(), Version::parse("1.0.0").unwrap()),
            ("textutil".to_string(), Version::parse("1.2.0").unwrap()),
        ]
    );
    assert_eq!(
        std::fs::read_to_string(world.app.join("wzi.lock")).expect("lock"),
        lock,
        "the lock is the same bytes the fixture holds"
    );
    assert!(world.app.join(".wzi/cache").is_dir());
    let modules = load(&world.app).expect("loads offline from the cache");
    assert_eq!(
        module_names(&modules),
        ["main", "mathx.arith", "shapes.area", "textutil.banner"]
    );
    let checked = project::check_modules(&modules, 0).expect("checks");
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|table| table.diagnostics.is_empty()),
        "{:?}",
        checked
            .module_tables()
            .iter()
            .map(|table| &table.diagnostics)
            .collect::<Vec<_>>()
    );
}

#[test]
fn the_lock_is_the_same_bytes_whatever_order_the_requirements_come_in() {
    let world = world("order");
    let original = std::fs::read_to_string(world.app.join("wzi.lock")).expect("lock");
    let file = std::fs::read_to_string(world.app.join("wzi.toml")).expect("file");
    let swapped = file.replace(
        "shapes = { version = \"1.0.0\" }\ntextutil = { version = \"1.2.0\" }",
        "textutil = { version = \"1.2.0\" }\nshapes = { version = \"1.0.0\" }",
    );
    assert_ne!(file, swapped);
    std::fs::write(world.app.join("wzi.toml"), swapped).expect("write");
    package::prepare(&request(), &Project::ambient(&world.app).expect("project")).expect("cache");
    load(&world.app).expect("a reordered package file is still fresh");
    std::fs::remove_file(world.app.join("wzi.lock")).expect("remove");
    update(&request(), &world.app, false).expect("update");
    assert_eq!(
        std::fs::read_to_string(world.app.join("wzi.lock")).unwrap(),
        original
    );
}

fn cache_entries_are_whole(app: &Path) {
    let cache = app.join(".wzi/cache");
    let Ok(entries) = std::fs::read_dir(&cache) else {
        return;
    };
    for entry in entries {
        let entry = entry.expect("entry");
        let name = entry.file_name().into_string().expect("name");
        assert!(!name.starts_with('.'), "a partial entry survived: {name}");
        let mut files = Vec::new();
        collect(&entry.path(), &entry.path(), &mut files);
        files.sort();
        assert_eq!(
            wizexec::package::tree_digest(&files),
            name,
            "{name} holds other bytes than it is named for"
        );
    }
}

fn collect(root: &Path, directory: &Path, files: &mut Vec<(String, Vec<u8>)>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(root, &path, files);
        } else {
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            files.push((relative, std::fs::read(&path).unwrap()));
        }
    }
}

#[test]
fn a_resolution_stopped_midway_leaves_no_cache_entry() {
    let world = world("stopped");
    std::fs::remove_file(world.app.join("wzi.lock")).expect("remove");
    let cancelled = request();
    assert!(cancelled.cancel_handle().cancel());
    let error = update(&cancelled, &world.app, false).expect_err("cancelled");
    assert_eq!(code(&error), "compiler-cancelled");
    assert!(!world.app.join("wzi.lock").exists());
    cache_entries_are_whole(&world.app);
    let mut stopped_at_least_once = false;
    for work in (0..3_000).step_by(7) {
        let limits = CompilerLimits {
            work,
            ..CompilerLimits::V1
        };
        let request = CompilerRequest::new(limits.validate().expect("profile"));
        match update(&request, &world.app, false) {
            Ok(_) => {}
            Err(error) => {
                stopped_at_least_once = true;
                assert_eq!(code(&error), "compiler-budget-exceeded");
            }
        }
        cache_entries_are_whole(&world.app);
    }
    assert!(stopped_at_least_once);
    update(&request(), &world.app, false).expect("an unbounded request finishes");
    load(&world.app).expect("loads");
}

#[test]
fn an_unknown_key_is_refused_where_it_is_written() {
    let text = "[package]
name = \"inventory\"
version = \"0.3.0\"
license = \"MIT\"
";
    let error =
        package::parse_package_file(&request(), "wzi.toml", text, true).expect_err("refused");
    assert_eq!(code(&error), "unknown-package-field");
    assert!(
        error.to_string().contains("wzi.toml:4:1: unknown"),
        "{error}"
    );
}

#[test]
fn a_dependency_cycle_is_refused() {
    let world = world("cycle");
    let registry = world.scratch.path("registry");
    for (name, other) in [("left", "right"), ("right", "left")] {
        let dir = world.scratch.path(&format!("source-{name}"));
        std::fs::create_dir_all(dir.join("src")).expect("src");
        std::fs::write(
            dir.join("wzi.toml"),
            format!(
                "[package]
name = \"{name}\"
version = \"1.0.0\"

[dependencies]
{other} = {{ version = \"1.0.0\" }}
"
            ),
        )
        .expect("package file");
        std::fs::write(
            dir.join("src/one.wzi"),
            "pub fn one() -> Int {
    1
}
",
        )
        .expect("module");
        package::publish(&request(), &dir, &registry, None).expect("published");
    }
    std::fs::write(
        world.app.join("wzi.toml"),
        "[package]
name = \"inventory\"
version = \"0.3.0\"

[registries]
main = { path = \"../registry\" }

[dependencies]
left = { version = \"1.0.0\" }
",
    )
    .expect("package file");
    std::fs::remove_file(world.app.join("wzi.lock")).expect("remove");
    let error = update(&request(), &world.app, false).expect_err("cycle");
    assert_eq!(code(&error), "dependency-cycle");
}

#[test]
fn a_targets_dependency_is_active_only_on_a_matching_host() {
    let host = Target::host().expect("a supported host");
    let other = Target::ALL
        .into_iter()
        .find(|target| *target != host)
        .expect("another target");
    let main = "import mathx.arith
import shapes.area
import textutil.banner

fn main() uses io {
    let total = area.perimeter(4) + banner.tripled(2) + arith.double(1)
    print(\"total {total}\")
}
";
    let builds_clean = |target: Target| {
        let world = world("targets");
        let file = std::fs::read_to_string(world.app.join("wzi.toml")).expect("file");
        let narrowed = file.replace(
            "targets = [\"windows\", \"linux\", \"macos\"]",
            &format!("targets = [\"{}\"]", target.name()),
        );
        assert_ne!(file, narrowed);
        std::fs::write(world.app.join("wzi.toml"), narrowed).expect("write");
        std::fs::write(world.app.join("src/main.wzi"), main).expect("main");
        package::prepare(&request(), &Project::ambient(&world.app).expect("project"))
            .expect("cache");
        load(&world.app)
            .and_then(|modules| project::check_modules(&modules, 0))
            .is_ok_and(|checked| {
                checked
                    .module_tables()
                    .iter()
                    .all(|table| table.diagnostics.is_empty())
            })
    };
    assert!(builds_clean(host), "the host's own target activates it");
    assert!(!builds_clean(other), "another host's target leaves it out");
}

#[test]
fn an_exported_conformance_declares_ambient_authority_in_the_lock() {
    let scratch = Scratch::new("conformance-authority");
    let app = scratch.path("app");
    let dependency = app.join("vendor/probe");
    std::fs::create_dir_all(app.join("src")).expect("app source");
    std::fs::create_dir_all(dependency.join("src")).expect("dependency source");
    std::fs::write(
        app.join("wzi.toml"),
        r#"[package]
name = "app"
version = "0.1.0"

[dependencies]
probe = { path = "vendor/probe" }
"#,
    )
    .expect("app package");
    std::fs::write(
        dependency.join("wzi.toml"),
        r#"[package]
name = "probe"
version = "0.1.0"
"#,
    )
    .expect("dependency package");
    std::fs::write(
        app.join("src/main.wzi"),
        r#"import probe.files

fn see<T: files.Exists>(value: T) -> Bool uses fs.read, ambient {
    value.exists()
}

fn main() uses fs.read, ambient {
    let _ = see(files.Reader(value: true))
}
"#,
    )
    .expect("app module");
    let source = |declared: &str| {
        format!(
            r#"import std.fs

pub struct Reader {{
    value: Bool
}}

pub interface Exists {{
    fn exists(value: Self) -> Bool uses fs.read, ambient
}}

conform Reader to Exists {{
    fn exists(value: Reader) -> Bool uses fs.read{declared} {{
        fs.exists("config.txt")
    }}
}}
"#
        )
    };
    std::fs::write(dependency.join("src/files.wzi"), source(", ambient"))
        .expect("declared implementation");
    update(&request(), &app, false).expect("honest package installs");
    let modules = load(&app).expect("load honest project");
    let checked = project::check_modules(&modules, 0).expect("check honest project");
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|table| table.diagnostics.is_empty()),
        "{:?}",
        checked
            .module_tables()
            .iter()
            .map(|table| &table.diagnostics)
            .collect::<Vec<_>>()
    );
    let lock = std::fs::read_to_string(app.join("wzi.lock")).expect("lock");
    assert!(
        lock.contains(
            "authority = { declared = [\"ambient\", \"fs.read\"], inferred = [\"ambient\", \"fs.read\"] }"
        ),
        "{lock}"
    );
    std::fs::write(dependency.join("src/files.wzi"), source(""))
        .expect("undeclared implementation");
    update(&request(), &app, false).expect("refresh lock");
    let modules = load(&app).expect("load project");
    let checked = project::check_modules(&modules, 0).expect("check project");
    let codes: Vec<_> = checked
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter().map(|diagnostic| diagnostic.code))
        .collect();
    assert!(codes.contains(&"ambient-across-boundary"), "{codes:?}");
}
