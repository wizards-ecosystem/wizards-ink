use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};
use wizc::package::{
    self, Identity, Lock, PackageFile, Project, Requirement, Target, Version, parse_package_file,
};
use wizc::project;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/packages");
const SELFHOST: &str = include_str!("../../../generated/selfhost/wzi.toml");

const MAIN_HI: &str = include_str!("fixtures/packages/programs/main_hi.wzi");
const MAIN_X: &str = include_str!("fixtures/packages/programs/main_x.wzi");
const ONE: &str = include_str!("fixtures/packages/programs/one.wzi");
const ONE_CHANGED: &str = include_str!("fixtures/packages/programs/one_changed.wzi");
const DOUBLE_TAMPERED: &str = include_str!("fixtures/packages/programs/double_tampered.wzi");
const ONE_WITH_TEST: &str = include_str!("fixtures/packages/programs/one_with_test.wzi");
const EXTRA_TEST: &str = include_str!("fixtures/packages/programs/extra_test.wzi");
const REACHES_TRANSITIVE: &str = include_str!("fixtures/packages/programs/reaches_transitive.wzi");
const SHARES_A_STEM: &str = include_str!("fixtures/packages/programs/shares_a_stem.wzi");
const OWN_AREA: &str = include_str!("fixtures/packages/programs/own_area.wzi");
const UNKNOWN_MODULE: &str = include_str!("fixtures/packages/programs/unknown_module.wzi");
const USES_ONE: &str = include_str!("fixtures/packages/programs/uses_one.wzi");
const KIT: &str = include_str!("fixtures/packages/programs/kit.wzi");
const CONFORMS_OWN_TYPE: &str = include_str!("fixtures/packages/programs/conforms_own_type.wzi");
const CONFORMS_FOREIGN_TYPE: &str =
    include_str!("fixtures/packages/programs/conforms_foreign_type.wzi");

const MATHX_1_0_0: &str = include_str!(
    "fixtures/packages/registry/artifacts/dda40bdb6520ad7966852d574be0bb3f032e146f306965bd279e5f65292f99d8/src/arith.wzi"
);
const MATHX_1_1_0: &str = include_str!(
    "fixtures/packages/registry/artifacts/01572f94e301405ddd760ae2fdb1b00b695b56fe485fba137292a7eb7df50b1e/src/arith.wzi"
);
const MATHX_1_2_0: &str = include_str!(
    "fixtures/packages/registry/artifacts/f68c78a522006632ac531570b56fe2ae895807cf8b43230d9be0dcb11e3191ab/src/arith.wzi"
);
const MATHX_1_3_0: &str = include_str!(
    "fixtures/packages/registry/artifacts/d6db6560495e51115164361e566d5a7ef03a96cca82bd8067e4d90d8bee05608/src/arith.wzi"
);
const MATHX_2_0_0: &str = include_str!(
    "fixtures/packages/registry/artifacts/0ba38b2f81cb513aa4069561d2e9de8b443ac02651a871b321aa2e64be5f8f54/src/arith.wzi"
);
const SHAPES_1_0_0: &str = include_str!(
    "fixtures/packages/registry/artifacts/0c799c9ec3a6d1bdc956fbe3728dae7329cc7204450f9ec64d746c3441e8fdfc/src/area.wzi"
);
const TEXTUTIL_1_2_0: &str = include_str!(
    "fixtures/packages/registry/artifacts/898cced49a63f482a39f82c04979eb671e752e47d3226efec116d470b522fa11/src/banner.wzi"
);
const APP_MAIN: &str = include_str!("fixtures/packages/app/src/main.wzi");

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

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("directory");
    for entry in std::fs::read_dir(from).expect("read") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

struct World {
    _scratch: Scratch,
    registry: PathBuf,
    app: PathBuf,
}

fn world(label: &str) -> World {
    let scratch = Scratch::new(label);
    let registry = scratch.path("registry");
    let app = scratch.path("app");
    copy_tree(&Path::new(FIXTURES).join("registry"), &registry);
    copy_tree(&Path::new(FIXTURES).join("app"), &app);
    World {
        _scratch: scratch,
        registry,
        app,
    }
}

fn write_package(
    dir: &Path,
    name: &str,
    version: &str,
    dependencies: &[(&str, &str)],
    modules: &[(&str, &str)],
) {
    std::fs::create_dir_all(dir.join("src")).expect("src");
    let mut file = format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\n");
    if !dependencies.is_empty() {
        file.push_str("\n[dependencies]\n");
        for (key, minimum) in dependencies {
            writeln!(file, "{key} = {{ version = \"{minimum}\" }}").unwrap();
        }
    }
    std::fs::write(dir.join("wzi.toml"), file).expect("package file");
    for (module, source) in modules {
        std::fs::write(dir.join("src").join(format!("{module}.wzi")), source).expect("module");
    }
}

fn publish(
    scratch: &Scratch,
    registry: &Path,
    name: &str,
    version: &str,
    dependencies: &[(&str, &str)],
    modules: &[(&str, &str)],
) {
    let dir = scratch.path(&format!("source-{name}-{version}"));
    write_package(&dir, name, version, dependencies, modules);
    package::publish(&request(), &dir, registry).expect("published");
}

fn project_with(
    scratch: &Scratch,
    registry: &Path,
    dependencies: &[(&str, &str)],
    main: &str,
) -> PathBuf {
    let root = scratch.path("project");
    let _ = std::fs::remove_dir_all(&root);
    write_package(&root, "inventory", "0.3.0", dependencies, &[("main", main)]);
    let mut file = std::fs::read_to_string(root.join("wzi.toml")).expect("file");
    writeln!(
        file,
        "\n[registries]\nmain = {{ path = \"{}\" }}",
        registry.display().to_string().replace('\\', "\\\\")
    )
    .unwrap();
    std::fs::write(root.join("wzi.toml"), file).expect("registries");
    root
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

fn parse(text: &str, root: bool) -> Result<PackageFile, CompilerError> {
    parse_package_file(&request(), "wzi.toml", text, root)
}

fn refusal(text: &str, root: bool) -> (&'static str, String) {
    let error = parse(text, root).expect_err("refused");
    (code(&error), error.to_string())
}

const MINIMAL: &str = "[package]\nname = \"inventory\"\nversion = \"0.3.0\"\n";

#[test]
fn the_package_file_has_a_closed_schema() {
    let file = parse(
        &format!(
            "{MINIMAL}\n[dependencies]\npng = {{ version = \"1.4.0\" }}\nsqlite = {{ version = \"2.0.1\", registry = \"main\", targets = [\"windows\", \"linux\"] }}\nlocal_util = {{ path = \"../local_util\" }}\n\n[registries]\nmain = {{ path = \"../registry\" }}\n"
        ),
        true,
    )
    .expect("every key of the schema");
    assert_eq!(file.name, "inventory");
    assert_eq!(file.version, Version::parse("0.3.0").unwrap());
    assert_eq!(file.dependencies.len(), 3);
    assert_eq!(
        file.dependencies[1].requirement,
        Requirement::Registry {
            version: Version::parse("2.0.1").unwrap(),
            registry: "main".to_string(),
            targets: vec![Target::Windows, Target::Linux],
        }
    );
    assert_eq!(
        file.dependencies[2].requirement,
        Requirement::Path("../local_util".to_string())
    );
    assert_eq!(file.registries[0].path, "../registry");
    parse(SELFHOST, true).expect("the self-hosted compiler's package file parses");
}

#[test]
fn an_unknown_key_or_table_is_refused_where_it_is_written() {
    for (text, line, column) in [
        (format!("{MINIMAL}license = \"MIT\"\n"), 4, 1),
        (
            "[package]\nname = \"a\"\nversion = \"1.0.0\"\nscripts = \"x\"\n".to_string(),
            4,
            1,
        ),
        (format!("{MINIMAL}\n[scripts]\npost = \"x\"\n"), 5, 1),
        (format!("{MINIMAL}\n[[plugin]]\nentry = \"x\"\n"), 5, 1),
        (format!("top = 1\n{MINIMAL}"), 1, 1),
        (
            format!("{MINIMAL}\n[dependencies]\nx = {{ version = \"1.0.0\", git = \"u\" }}\n"),
            6,
            26,
        ),
        (
            format!("{MINIMAL}\n[registries]\nmain = {{ path = \"p\", key = \"k\" }}\n"),
            6,
            22,
        ),
    ] {
        let (found, message) = refusal(&text, true);
        assert_eq!(found, "unknown-package-field", "{text}");
        assert!(
            message.contains(&format!("wzi.toml:{line}:{column}: unknown")),
            "{message}"
        );
    }
}

#[test]
fn the_schema_validates_each_value_it_reads() {
    let cases: [(&str, &str, bool); 13] = [
        (
            "[package]\nname = \"std\"\nversion = \"1.0.0\"\n",
            "reserved-package-name",
            true,
        ),
        (
            "[package]\nname = \"fn\"\nversion = \"1.0.0\"\n",
            "invalid-package-field",
            true,
        ),
        (
            "[package]\nname = \"a\"\nversion = \"1.0\"\n",
            "invalid-package-field",
            true,
        ),
        (
            "[package]\nname = \"a\"\nversion = \"1.0.0-rc1\"\n",
            "invalid-package-field",
            true,
        ),
        (
            "[package]\nname = \"a\"\nversion = \"01.0.0\"\n",
            "invalid-package-field",
            true,
        ),
        ("[package]\nname = \"a\"\n", "missing-package-field", true),
        ("name = \"a\"\n", "unknown-package-field", true),
        ("[dependencies]\n", "missing-package-field", true),
        (
            "[package]\nname = 3\nversion = \"1.0.0\"\n",
            "invalid-package-field",
            true,
        ),
        (
            "[package]\nname = \"a\"\nversion = \"1.0.0\"\n[package]\n",
            "invalid-package-file",
            true,
        ),
        (
            "[package]\nname = \"a\"\nversion = \"1.0.0\"\n[registries]\nm = {path = \"p\"}\n",
            "root-only-table",
            false,
        ),
        (
            "[package]\nname = \"a\"\nversion = \"1.0.0\"\n[dependencies]\nb = {path = \"../b\"}\n",
            "path-dependency-not-root",
            false,
        ),
        (
            "[package]\nname = \"a\"\nversion = \"1.0.0\"\n[dependencies]\nb = {version = \"1.0.0\", targets = [\"plan9\"]}\n",
            "invalid-package-field",
            true,
        ),
    ];
    for (text, expected, root) in cases {
        assert_eq!(refusal(text, root).0, expected, "{text}");
    }
    let dependencies = |lines: &str| format!("{MINIMAL}\n[dependencies]\n{lines}");
    for (lines, expected) in [
        ("inventory = { version = \"1.0.0\" }\n", "self-dependency"),
        ("std = { version = \"1.0.0\" }\n", "reserved-package-name"),
        (
            "math_x = { version = \"1.0.0\" }\nmathx = { version = \"1.0.0\" }\n",
            "confusable-name",
        ),
        (
            "png = { version = \"1.0.0\" }\npng = { version = \"2.0.0\" }\n",
            "two-majors-in-one-importer",
        ),
        (
            "png = { version = \"1.0.0\" }\npng = { version = \"1.1.0\" }\n",
            "duplicate-package-field",
        ),
        ("png = \"1.0.0\"\n", "invalid-package-field"),
        (
            "png = { path = \"../p\", version = \"1.0.0\" }\n",
            "invalid-package-field",
        ),
    ] {
        assert_eq!(refusal(&dependencies(lines), true).0, expected, "{lines}");
    }
}

#[test]
fn the_parser_and_emitter_meet_at_a_fixpoint() {
    let request = request();
    let text = "# a comment\nlock = \"x\"\nflag = true\nn = 12\n\n[[row]]\nname = 'literal \\ path'\nlist = [\"a\", \"b\\n\"]\ninline = { k = \"v\", more = [\"1\"] }\n\n[[row]]\nname = \"second\"\n";
    let doc = package::parse_doc(&request, "test.toml", text).expect("parses");
    let emitted = package::emit(&doc);
    let again =
        package::parse_doc(&request, "test.toml", &emitted).expect("the emitted text parses");
    assert_eq!(package::emit(&again), emitted);
    assert_eq!(doc.sections.len(), again.sections.len());
}

type Row<'spec> = (&'spec str, u32, &'spec [(&'spec str, u32)]);
type OwnedRow<'spec> = (&'spec str, u32, Vec<(&'spec str, u32)>);

fn universe(spec: &[Row<'_>]) -> BTreeMap<(Identity, Version), Vec<(Identity, Version)>> {
    let id = |name: &str| {
        Identity::of(
            "main",
            name,
            Version {
                major: 1,
                minor: 0,
                patch: 0,
            },
        )
    };
    spec.iter()
        .map(|(name, minor, needs)| {
            (
                (
                    id(name),
                    Version {
                        major: 1,
                        minor: *minor,
                        patch: 0,
                    },
                ),
                needs
                    .iter()
                    .map(|(need, minimum)| {
                        (
                            id(need),
                            Version {
                                major: 1,
                                minor: *minimum,
                                patch: 0,
                            },
                        )
                    })
                    .collect(),
            )
        })
        .collect()
}

fn run_select(
    root: &[(Identity, Version)],
    table: &BTreeMap<(Identity, Version), Vec<(Identity, Version)>>,
) -> Result<Vec<(Identity, Version)>, CompilerError> {
    package::select(&request(), root, &mut |identity, version| {
        table
            .get(&(identity.clone(), version))
            .cloned()
            .ok_or_else(|| panic!("{identity:?} {version} is not in the table"))
    })
}

#[test]
fn selection_is_the_greatest_minimum_to_the_fixpoint() {
    let table = universe(&[
        ("a", 0, &[("c", 0)]),
        ("a", 3, &[("c", 2)]),
        ("b", 1, &[("c", 1)]),
        ("c", 0, &[]),
        ("c", 1, &[("d", 1)]),
        ("c", 2, &[("d", 2)]),
        ("d", 1, &[]),
        ("d", 2, &[]),
        ("d", 3, &[]),
    ]);
    let id = |name: &str| {
        Identity::of(
            "main",
            name,
            Version {
                major: 1,
                minor: 0,
                patch: 0,
            },
        )
    };
    let minor = |minor| Version {
        major: 1,
        minor,
        patch: 0,
    };
    let root = [(id("a"), minor(0)), (id("b"), minor(1))];
    let chosen = run_select(&root, &table).expect("selects");
    assert_eq!(
        chosen,
        vec![
            (id("a"), minor(0)),
            (id("b"), minor(1)),
            (id("c"), minor(1)),
            (id("d"), minor(1)),
        ]
    );
    let raised = [(id("a"), minor(3)), (id("b"), minor(1))];
    let chosen = run_select(&raised, &table).expect("selects");
    assert_eq!(
        chosen,
        vec![
            (id("a"), minor(3)),
            (id("b"), minor(1)),
            (id("c"), minor(2)),
            (id("d"), minor(2)),
        ]
    );
}

#[test]
fn selection_is_deterministic_satisfying_and_minimal_for_random_universes() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move |bound: u32| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % u64::from(bound)) as u32
    };
    let names = ["a", "b", "c", "d", "e"];
    for _ in 0..60 {
        let mut spec: Vec<OwnedRow<'_>> = Vec::new();
        for (index, name) in names.iter().enumerate() {
            let mut floor = vec![0u32; names.len()];
            for minor in 0..3 {
                let mut needs = Vec::new();
                for (offset, dependency) in names.iter().enumerate().skip(index + 1) {
                    if next(3) == 0 {
                        floor[offset] = floor[offset].max(next(3));
                        needs.push((*dependency, floor[offset]));
                    }
                }
                spec.push((name, minor, needs));
            }
        }
        let borrowed: Vec<Row<'_>> = spec
            .iter()
            .map(|(n, m, needs)| (*n, *m, needs.as_slice()))
            .collect();
        let table = universe(&borrowed);
        let id = |name: &str| {
            Identity::of(
                "main",
                name,
                Version {
                    major: 1,
                    minor: 0,
                    patch: 0,
                },
            )
        };
        let version = |minor| Version {
            major: 1,
            minor,
            patch: 0,
        };
        let mut root = Vec::new();
        for name in names {
            if next(2) == 0 {
                root.push((id(name), version(next(3))));
            }
        }
        let chosen = run_select(&root, &table).expect("selects");
        let mut shuffled = root.clone();
        shuffled.reverse();
        let mut reordered = table.clone();
        for needs in reordered.values_mut() {
            needs.reverse();
        }
        assert_eq!(run_select(&shuffled, &reordered).expect("selects"), chosen);
        let held: BTreeMap<_, _> = chosen.iter().cloned().collect();
        for (identity, minimum) in &root {
            assert!(held.get(identity).is_some_and(|version| version >= minimum));
        }
        for (identity, version) in &chosen {
            for (needed, minimum) in &table[&(identity.clone(), *version)] {
                assert!(held[needed] >= *minimum, "satisfaction");
            }
            if version.minor > 0 {
                let lowered = Version {
                    minor: version.minor - 1,
                    ..*version
                };
                let mut trial = held.clone();
                trial.insert(identity.clone(), lowered);
                let still_satisfies = root
                    .iter()
                    .all(|(id, min)| trial.get(id).is_some_and(|v| v >= min))
                    && trial.iter().all(|(id, v)| {
                        table[&(id.clone(), *v)]
                            .iter()
                            .all(|(needed, min)| trial.get(needed).is_some_and(|held| held >= min))
                    });
                assert!(!still_satisfies, "{identity:?} {version} is not minimal");
            }
        }
    }
}

#[test]
fn a_project_resolves_locks_loads_and_names_dependency_modules_by_package() {
    let world = world("flow");
    let lock = std::fs::read_to_string(world.app.join("wzi.lock")).expect("lock");
    std::fs::remove_file(world.app.join("wzi.lock")).expect("remove");
    let locks = package::update(&request(), &world.app).expect("update resolves and pins");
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
    package::update(&request(), &world.app).expect("update");
    assert_eq!(
        std::fs::read_to_string(world.app.join("wzi.lock")).unwrap(),
        original
    );
}

#[test]
fn a_lock_that_disagrees_with_the_package_file_is_stale_and_names_the_fix() {
    let world = world("stale");
    package::update(&request(), &world.app).expect("update");
    let original = std::fs::read_to_string(world.app.join("wzi.toml")).expect("file");
    std::fs::write(
        world.app.join("wzi.toml"),
        original.replace(
            "[dependencies]",
            "[dependencies]\nmathx = { version = \"1.2.0\" }",
        ),
    )
    .expect("write");
    let error = load(&world.app).expect_err("stale");
    assert_eq!(code(&error), "lockfile-stale");
    assert!(error.to_string().contains("wzi update"), "{error}");
    std::fs::remove_file(world.app.join("wzi.lock")).expect("remove");
    let error = load(&world.app).expect_err("no lock");
    assert_eq!(code(&error), "lockfile-stale");
    package::update(&request(), &world.app).expect("update pins the new requirement");
    load(&world.app).expect("fresh again");
    let lock = Lock::parse(
        &request(),
        "wzi.lock",
        &std::fs::read_to_string(world.app.join("wzi.lock")).unwrap(),
    )
    .expect("lock");
    assert!(
        lock.packages
            .iter()
            .any(|row| row.name == "mathx" && row.version.minor == 2)
    );
}

#[test]
fn a_project_without_dependencies_needs_no_lock() {
    let scratch = Scratch::new("plain");
    let root = scratch.path("plain");
    write_package(&root, "plain", "0.1.0", &[], &[("main", MAIN_HI)]);
    load(&root).expect("loads with a package file and no lock");
    std::fs::write(root.join("wzi.lock"), "garbage").expect("write");
    assert_eq!(
        code(&load(&root).expect_err("bad lock")),
        "invalid-package-file"
    );
}

#[test]
fn the_cache_is_filled_once_hashed_on_use_and_serves_an_offline_rebuild() {
    let world = world("cache");
    let project = Project::ambient(&world.app).expect("project");
    assert_eq!(
        code(&load(&world.app).expect_err("empty cache")),
        "not-cached"
    );
    package::prepare(&request(), &project)
        .expect("clean rebuild fills the cache from the registry");
    load(&world.app).expect("loads");
    std::fs::remove_dir_all(&world.registry).expect("registry gone");
    load(&world.app).expect("offline rebuild from the cache alone");
    package::prepare(&request(), &project).expect("nothing is missing, so nothing is fetched");
    let cached = std::fs::read_dir(world.app.join(".wzi/cache"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let module = std::fs::read_dir(cached.join("src"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(&module, DOUBLE_TAMPERED).expect("tamper");
    assert_eq!(
        code(&load(&world.app).expect_err("tampered")),
        "artifact-mismatch"
    );
}

#[test]
fn a_registry_that_is_gone_leaves_a_miss_not_a_guess() {
    let world = world("missing");
    std::fs::remove_dir_all(&world.registry).expect("registry gone");
    let project = Project::ambient(&world.app).expect("project");
    let error = package::prepare(&request(), &project).expect_err("neither cached nor served");
    assert_eq!(code(&error), "not-cached");
    assert!(
        !world
            .app
            .join(".wzi/cache")
            .join("dda40bdb6520ad7966852d574be0bb3f032e146f306965bd279e5f65292f99d8")
            .exists()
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
            package::tree_digest(&files),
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
    let error = package::update(&cancelled, &world.app).expect_err("cancelled");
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
        match package::update(&request, &world.app) {
            Ok(_) => {}
            Err(error) => {
                stopped_at_least_once = true;
                assert_eq!(code(&error), "compiler-budget-exceeded");
            }
        }
        cache_entries_are_whole(&world.app);
    }
    assert!(stopped_at_least_once);
    package::update(&request(), &world.app).expect("an unbounded request finishes");
    load(&world.app).expect("loads");
}

#[test]
fn the_build_list_counts_against_the_program_limits() {
    let world = world("limits");
    let limits = CompilerLimits {
        modules: 2,
        ..CompilerLimits::V1
    };
    let request = CompilerRequest::new(limits.validate().expect("profile"));
    let error =
        package::update(&request, &world.app).expect_err("three packages are over two modules");
    assert_eq!(code(&error), "compiler-program-limit");
}

#[test]
fn registries_refuse_what_the_resolver_must_not_introduce() {
    let scratch = Scratch::new("registry");
    let registry = scratch.path("registry");
    copy_tree(&Path::new(FIXTURES).join("registry"), &registry);
    let main = MAIN_X;
    let root = project_with(&scratch, &registry, &[("mathx", "1.9.0")], main);
    assert_eq!(
        code(&package::update(&request(), &root).expect_err("unknown")),
        "unknown-version"
    );
    refused_under_every_stop(&root, "unknown-version");
    let root = project_with(&scratch, &registry, &[("mathx", "1.3.0")], main);
    assert_eq!(
        code(&package::update(&request(), &root).expect_err("yanked")),
        "yanked-version"
    );
    refused_under_every_stop(&root, "yanked-version");
    let root = project_with(&scratch, &registry, &[("mathx", "1.2.0")], main);
    let locks = package::update(&request(), &root).expect("a published version");
    assert_eq!(
        locks.members,
        vec![("mathx".to_string(), Version::parse("1.2.0").unwrap())]
    );
    assert!(
        package::yank(
            &request(),
            &registry,
            "mathx",
            Version::parse("1.2.0").unwrap(),
            false
        )
        .unwrap()
    );
    load(&root).expect("a locked version that was yanked since still builds");
    package::update(&request(), &root).expect("and a re-lock keeps it");
    let error = package::raise(
        &request(),
        &root,
        "mathx",
        Some(Version::parse("1.3.0").unwrap()),
    )
    .expect_err("yanked");
    assert_eq!(code(&error), "yanked-version");
    assert!(
        package::yank(
            &request(),
            &registry,
            "mathx",
            Version::parse("1.2.0").unwrap(),
            true
        )
        .unwrap()
    );
    assert_eq!(
        code(
            &package::yank(
                &request(),
                &registry,
                "mathx",
                Version::parse("9.0.0").unwrap(),
                true
            )
            .expect_err("unknown")
        ),
        "unknown-version"
    );
}

#[test]
fn a_package_graph_with_a_cycle_a_shadow_or_two_majors_is_refused() {
    let scratch = Scratch::new("shapes");
    let registry = scratch.path("registry");
    let source = ONE;
    publish(
        &scratch,
        &registry,
        "left",
        "1.0.0",
        &[("right", "1.0.0")],
        &[("one", source)],
    );
    publish(
        &scratch,
        &registry,
        "right",
        "1.0.0",
        &[("left", "1.0.0")],
        &[("one", source)],
    );
    let main = MAIN_X;
    let root = project_with(&scratch, &registry, &[("left", "1.0.0")], main);
    let error = package::update(&request(), &root).expect_err("cycle");
    assert_eq!(code(&error), "dependency-cycle");
    assert!(
        error.to_string().contains("left -> right -> left"),
        "{error}"
    );
    refused_under_every_stop(&root, "dependency-cycle");

    publish(
        &scratch,
        &registry,
        "mathx",
        "1.0.0",
        &[],
        &[("arith", source)],
    );
    publish(
        &scratch,
        &registry,
        "mathx",
        "2.0.0",
        &[],
        &[("arith", source)],
    );
    publish(
        &scratch,
        &registry,
        "old",
        "1.0.0",
        &[("mathx", "1.0.0")],
        &[("one", source)],
    );
    publish(
        &scratch,
        &registry,
        "new",
        "1.0.0",
        &[("mathx", "2.0.0")],
        &[("one", source)],
    );
    let root = project_with(
        &scratch,
        &registry,
        &[("old", "1.0.0"), ("new", "1.0.0")],
        main,
    );
    assert_eq!(
        code(&package::update(&request(), &root).expect_err("two majors")),
        "two-majors-in-one-build"
    );
    refused_under_every_stop(&root, "two-majors-in-one-build");

    let root = project_with(&scratch, &registry, &[("mathx", "1.0.0")], main);
    std::fs::write(root.join("src/mathx.wzi"), source).expect("module");
    assert_eq!(
        code(&package::update(&request(), &root).expect_err("shadow")),
        "dependency-shadows-module"
    );
    refused_under_every_stop(&root, "dependency-shadows-module");
    std::fs::remove_file(root.join("src/mathx.wzi")).expect("remove");
    package::update(&request(), &root).expect("without the shadowing module it resolves");
}

#[test]
fn an_artifact_must_be_the_package_the_index_says_it_is() {
    let scratch = Scratch::new("identity");
    let registry = scratch.path("registry");
    let source = ONE;
    publish(
        &scratch,
        &registry,
        "real",
        "1.0.0",
        &[],
        &[("one", source)],
    );
    copy_tree(&registry.join("index/real"), &registry.join("index/alias"));
    let main = MAIN_X;
    let root = project_with(&scratch, &registry, &[("alias", "1.0.0")], main);
    assert_eq!(
        code(&package::update(&request(), &root).expect_err("alias")),
        "package-identity-mismatch"
    );
    refused_under_every_stop(&root, "package-identity-mismatch");
}

#[test]
fn publishing_is_idempotent_ordered_and_refuses_confusable_names() {
    let scratch = Scratch::new("publish");
    let registry = scratch.path("registry");
    let source = ONE;
    let dir = scratch.path("pkg");
    write_package(&dir, "mathx", "1.0.0", &[], &[("arith", source)]);
    let first = package::publish(&request(), &dir, &registry).expect("published");
    assert!(!first.already);
    let again = package::publish(&request(), &dir, &registry).expect("again");
    assert!(again.already);
    assert_eq!(first.tree, again.tree);
    std::fs::write(dir.join("src/arith.wzi"), ONE_CHANGED).expect("edit");
    assert_eq!(
        code(&package::publish(&request(), &dir, &registry).expect_err("changed")),
        "version-exists"
    );
    let other = scratch.path("other");
    write_package(&other, "MathX", "1.0.0", &[], &[("arith", source)]);
    assert_eq!(
        code(&package::publish(&request(), &other, &registry).expect_err("confusable")),
        "confusable-name"
    );
    let rooted = scratch.path("rooted");
    write_package(&rooted, "rooted", "1.0.0", &[], &[("arith", source)]);
    let file = std::fs::read_to_string(rooted.join("wzi.toml")).unwrap();
    std::fs::write(
        rooted.join("wzi.toml"),
        format!("{file}\n[dependencies]\nlocal = {{ path = \"../local\" }}\n"),
    )
    .unwrap();
    assert_eq!(
        code(&package::publish(&request(), &rooted, &registry).expect_err("path")),
        "path-dependency-not-root"
    );
}

#[test]
fn an_interrupted_publish_leaves_no_index_entry_without_its_artifact() {
    let scratch = Scratch::new("interrupted");
    let source = ONE;
    let dir = scratch.path("pkg");
    write_package(&dir, "mathx", "1.0.0", &[], &[("arith", source)]);
    let mut stopped = 0;
    for work in 0..120 {
        let registry = scratch.path(&format!("registry-{work}"));
        let limits = CompilerLimits {
            work,
            ..CompilerLimits::V1
        };
        let request = CompilerRequest::new(limits.validate().expect("profile"));
        let published = package::publish(&request, &dir, &registry);
        let index = registry.join("index/mathx/versions.toml");
        if published.is_err() {
            stopped += 1;
            assert!(
                !index.exists(),
                "the index named a version whose publish stopped (work {work})"
            );
        }
        if index.exists() {
            let text = std::fs::read_to_string(&index).unwrap();
            let tree = text
                .lines()
                .find_map(|line| line.strip_prefix("tree = \""))
                .unwrap()
                .trim_end_matches('"');
            assert!(registry.join("artifacts").join(tree).is_dir());
        }
        assert!(
            std::fs::read_dir(registry.join("artifacts")).map_or(true, |entries| entries
                .flatten()
                .all(|entry| !entry.file_name().to_string_lossy().starts_with('.'))),
            "a partial artifact survived"
        );
    }
    assert!(stopped > 0);
    let cancelled = request();
    cancelled.cancel_handle().cancel();
    let registry = scratch.path("registry-cancelled");
    assert!(package::publish(&cancelled, &dir, &registry).is_err());
    assert!(!registry.join("index/mathx/versions.toml").exists());
}

#[test]
fn the_tree_digest_follows_the_listing_rule() {
    let artifact = Path::new(FIXTURES).join(
        "registry/artifacts/dda40bdb6520ad7966852d574be0bb3f032e146f306965bd279e5f65292f99d8",
    );
    let mut files = Vec::new();
    collect(&artifact, &artifact, &mut files);
    files.sort();
    assert_eq!(
        files
            .iter()
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>(),
        ["src/arith.wzi", "wzi.toml"]
    );
    assert_eq!(
        package::tree_digest(&files),
        "dda40bdb6520ad7966852d574be0bb3f032e146f306965bd279e5f65292f99d8"
    );
}

#[test]
fn imports_resolve_to_this_package_then_a_declared_dependency_and_nothing_else() {
    let scratch = Scratch::new("imports");
    let registry = scratch.path("registry");
    copy_tree(&Path::new(FIXTURES).join("registry"), &registry);
    let shapes_only = &[("shapes", "1.0.0")];
    let reaches_a_transitive = REACHES_TRANSITIVE;
    let root = project_with(&scratch, &registry, shapes_only, reaches_a_transitive);
    package::update(&request(), &root).expect("update");
    let error = load(&root).expect_err("mathx is a dependency of shapes, not of this package");
    assert_eq!(code(&error), "unknown-module");
    assert!(
        error
            .to_string()
            .contains(":1:1: `mathx` is not a dependency of this package"),
        "{error}"
    );

    let own_shadow = SHARES_A_STEM;
    let root = project_with(&scratch, &registry, shapes_only, own_shadow);
    package::update(&request(), &root).expect("update");
    std::fs::write(root.join("src/area.wzi"), OWN_AREA).expect("own module");
    let modules =
        load(&root).expect("a module of this package may share a dependency module's stem");
    assert_eq!(
        module_names(&modules),
        ["area", "main", "mathx.arith", "shapes.area"]
    );

    let unknown = UNKNOWN_MODULE;
    let root = project_with(&scratch, &registry, shapes_only, unknown);
    package::update(&request(), &root).expect("update");
    let modules = load(&root).expect("loads");
    let checked = project::check_modules(&modules, 0).expect("checks");
    let codes: Vec<_> = checked
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter().map(|diagnostic| diagnostic.code))
        .collect();
    assert_eq!(codes, ["unknown-module"]);
}

#[test]
fn a_dependency_loads_its_src_directory_only() {
    let scratch = Scratch::new("src-only");
    let registry = scratch.path("registry");
    let dir = scratch.path("pkg");
    write_package(&dir, "lib", "1.0.0", &[], &[("one", ONE_WITH_TEST)]);
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    std::fs::write(dir.join("tests/extra.wzi"), EXTRA_TEST).unwrap();
    package::publish(&request(), &dir, &registry).expect("published");
    let root = project_with(&scratch, &registry, &[("lib", "1.0.0")], USES_ONE);
    package::update(&request(), &root).expect("update");
    let modules = load(&root).expect("loads");
    assert_eq!(module_names(&modules), ["main", "lib.one"]);
    let checked = project::check_modules(&modules, 0).expect("checks");
    assert!(
        wizc::interp::selected(&checked, None).is_empty(),
        "a dependency's test blocks are not this package's tests"
    );
    let checked = project::check_modules(&modules, 0).expect("checks");
    assert!(
        wizc::interp::selected(&checked, None).is_empty(),
        "a dependency's test blocks are not this package's tests"
    );
}

#[test]
fn a_conformance_belongs_to_the_package_that_owns_its_type_or_its_interface() {
    let scratch = Scratch::new("coherence");
    let registry = scratch.path("registry");
    let lib = KIT;
    publish(&scratch, &registry, "lib", "1.0.0", &[], &[("kit", lib)]);
    let own_type = CONFORMS_OWN_TYPE;
    let root = project_with(&scratch, &registry, &[("lib", "1.0.0")], own_type);
    package::update(&request(), &root).expect("update");
    let codes = |root: &Path| -> Vec<&'static str> {
        let modules = load(root).expect("loads");
        project::check_modules(&modules, 0)
            .expect("checks")
            .module_tables()
            .iter()
            .flat_map(|table| table.diagnostics.iter().map(|diagnostic| diagnostic.code))
            .collect()
    };
    assert!(
        codes(&root).is_empty(),
        "a root type conforming to a dependency's interface is the root's to write"
    );
    let foreign = CONFORMS_FOREIGN_TYPE;
    std::fs::write(root.join("src/main.wzi"), foreign).expect("rewrite");
    assert_eq!(codes(&root), ["foreign-conformance"]);
}

#[test]
fn program_limits_count_the_modules_of_every_package() {
    let world = world("program-limits");
    package::prepare(&request(), &Project::ambient(&world.app).expect("project")).expect("cache");
    let modules = load(&world.app).expect("loads");
    let counted = |limit: u64| {
        let limits = CompilerLimits {
            modules: limit,
            ..CompilerLimits::V1
        };
        let request = CompilerRequest::new(limits.validate().expect("profile"));
        project::check_modules_with_request(&request, &wizc::RootDatabase::default(), &modules, 0)
            .map(|_| ())
    };
    let error = counted(4).expect_err("main, three dependency modules and the prelude are five");
    assert_eq!(code(&error), "compiler-program-limit");
    counted(5).expect("exactly the program's modules fit");
}

fn refused_under_every_stop(root: &Path, expected: &str) {
    let refused = |request: CompilerRequest| {
        let error = package::update(&request, root).expect_err("the project is refused");
        cache_entries_are_whole(root);
        code(&error)
    };
    assert_eq!(refused(request()), expected);
    let cancelled = request();
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(refused(cancelled), "compiler-cancelled");
    for work in (0..400).step_by(3) {
        let limits = CompilerLimits {
            work,
            ..CompilerLimits::V1
        };
        let found = refused(CompilerRequest::new(limits.validate().expect("profile")));
        assert!(
            found == expected || found == "compiler-budget-exceeded",
            "work {work}: {found}"
        );
    }
}

#[test]
fn the_vendored_registry_publishes_the_versions_the_documents_describe() {
    let exports = |source: &str| -> Vec<String> {
        source
            .lines()
            .filter_map(|line| line.strip_prefix("pub fn "))
            .filter_map(|rest| rest.split('(').next())
            .map(str::to_string)
            .collect()
    };
    assert_eq!(exports(MATHX_1_0_0), ["double"]);
    assert_eq!(exports(MATHX_1_1_0), ["double", "triple"]);
    assert_eq!(exports(MATHX_1_2_0), ["double", "triple", "quadruple"]);
    assert_eq!(
        exports(MATHX_1_3_0),
        ["double", "triple", "quadruple", "quintuple"]
    );
    assert_eq!(exports(MATHX_2_0_0), ["twice"]);
    assert_eq!(exports(SHAPES_1_0_0), ["square", "perimeter"]);
    assert_eq!(exports(TEXTUTIL_1_2_0), ["tripled"]);
    assert!(SHAPES_1_0_0.starts_with("import mathx.arith"));
    assert!(TEXTUTIL_1_2_0.starts_with("import mathx.arith"));
    assert!(APP_MAIN.contains("area.perimeter(4) + banner.tripled(2)"));
}
