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
const UNDECLARED_IMPORTS: &str = include_str!("fixtures/packages/programs/undeclared_imports.wzi");
const OLD_RUN: &str = include_str!("fixtures/packages/programs/old_run.wzi");
const FRESH_RUN: &str = include_str!("fixtures/packages/programs/fresh_run.wzi");
const MAJORS_MAIN: &str = include_str!("fixtures/packages/programs/majors_main.wzi");
const KIT: &str = include_str!("fixtures/packages/programs/kit.wzi");
const CONFORMS_OWN_TYPE: &str = include_str!("fixtures/packages/programs/conforms_own_type.wzi");
const CONFORMS_FOREIGN_TYPE: &str =
    include_str!("fixtures/packages/programs/conforms_foreign_type.wzi");
const AMBIENT_REACH: &str = include_str!("fixtures/packages/programs/ambient_reach.wzi");
const AMBIENT_DECLARED: &str = include_str!("fixtures/packages/programs/ambient_declared.wzi");
const AMBIENT_THROUGH_PRIVATE: &str =
    include_str!("fixtures/packages/programs/ambient_through_private.wzi");
const AMBIENT_CAPABILITY: &str = include_str!("fixtures/packages/programs/ambient_capability.wzi");
const CALLS_REACH: &str = include_str!("fixtures/packages/programs/calls_reach.wzi");
const CALLS_DECLARED: &str = include_str!("fixtures/packages/programs/calls_declared.wzi");
const CALLS_CAPABILITY: &str = include_str!("fixtures/packages/programs/calls_capability.wzi");
const ROOT_REACH: &str = include_str!("fixtures/packages/programs/root_reach.wzi");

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
            format!("{MINIMAL}\n[registries]\nmain = {{ path = \"p\", mirror = \"k\" }}\n"),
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
fn selection_reads_the_requirements_of_every_version_reached_and_settles_on_loops() {
    let table = universe(&[
        ("a", 0, &[("b", 0)]),
        ("a", 1, &[]),
        ("b", 0, &[("d", 1)]),
        ("d", 0, &[]),
        ("d", 1, &[("a", 1)]),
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
    let root = [(id("a"), minor(0)), (id("d"), minor(0))];
    assert_eq!(
        run_select(&root, &table).expect("selects"),
        vec![
            (id("a"), minor(1)),
            (id("b"), minor(0)),
            (id("d"), minor(1))
        ]
    );
}

fn reached_greatest(
    root: &[(Identity, Version)],
    table: &BTreeMap<(Identity, Version), Vec<(Identity, Version)>>,
) -> Vec<(Identity, Version)> {
    let mut reached: std::collections::BTreeSet<_> = root.iter().cloned().collect();
    loop {
        let more: Vec<_> = reached
            .iter()
            .flat_map(|node| table[node].iter().cloned())
            .filter(|node| !reached.contains(node))
            .collect();
        if more.is_empty() {
            break;
        }
        reached.extend(more);
    }
    let mut best: BTreeMap<Identity, Version> = BTreeMap::new();
    for (identity, version) in reached {
        let held = best.entry(identity).or_insert(version);
        *held = (*held).max(version);
    }
    best.into_iter().collect()
}

#[test]
fn selection_is_the_greatest_reachable_minimum_for_random_universes_with_loops() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move |bound: u32| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % u64::from(bound)) as u32
    };
    let names = ["a", "b", "c", "d", "e"];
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
    for _ in 0..200 {
        let mut spec: Vec<OwnedRow<'_>> = Vec::new();
        for name in names {
            for minor in 0..3 {
                let mut needs = Vec::new();
                for dependency in names {
                    if dependency != name && next(4) == 0 {
                        needs.push((dependency, next(3)));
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
        let mut root = Vec::new();
        for name in names {
            if next(2) == 0 {
                root.push((id(name), version(next(3))));
            }
        }
        let chosen = run_select(&root, &table).expect("selects");
        assert_eq!(chosen, reached_greatest(&root, &table));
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
        }
        let kept = package::reachable(&request(), &root, &chosen, &|need| table[need].clone())
            .expect("reachable");
        let members: Vec<_> = kept
            .iter()
            .map(|need| (need.clone(), table[need].clone()))
            .collect();
        assert_eq!(
            package::verify(&request(), &root, &members).expect("verifies"),
            None,
            "the lock the resolver writes holds up from its own members"
        );
    }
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

#[test]
fn a_lock_that_disagrees_with_the_package_file_is_stale_and_names_the_fix() {
    let world = world("stale");
    update(&request(), &world.app, false).expect("update");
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
    update(&request(), &world.app, false).expect("update pins the new requirement");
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
fn the_build_list_counts_against_the_program_limits() {
    let world = world("limits");
    let limits = CompilerLimits {
        modules: 2,
        ..CompilerLimits::V1
    };
    let request = CompilerRequest::new(limits.validate().expect("profile"));
    let error =
        update(&request, &world.app, false).expect_err("three packages are over two modules");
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
        code(&update(&request(), &root, false).expect_err("unknown")),
        "unknown-version"
    );
    refused_under_every_stop(&root, "unknown-version");
    let root = project_with(&scratch, &registry, &[("mathx", "1.3.0")], main);
    assert_eq!(
        code(&update(&request(), &root, false).expect_err("yanked")),
        "yanked-version"
    );
    refused_under_every_stop(&root, "yanked-version");
    let root = project_with(&scratch, &registry, &[("mathx", "1.2.0")], main);
    let locks = update(&request(), &root, false).expect("a published version");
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
    update(&request(), &root, false).expect("and a re-lock keeps it");
    let error = package::raise(
        &request(),
        &root,
        "mathx",
        Some(Version::parse("1.3.0").unwrap()),
        false,
        &[],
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
fn a_package_graph_with_a_cycle_or_a_shadow_is_refused() {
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
    let error = update(&request(), &root, false).expect_err("cycle");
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
    let root = project_with(&scratch, &registry, &[("mathx", "1.0.0")], main);
    std::fs::write(root.join("src/mathx.wzi"), source).expect("module");
    assert_eq!(
        code(&update(&request(), &root, false).expect_err("shadow")),
        "dependency-shadows-module"
    );
    refused_under_every_stop(&root, "dependency-shadows-module");
    std::fs::remove_file(root.join("src/mathx.wzi")).expect("remove");
    update(&request(), &root, false).expect("without the shadowing module it resolves");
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
        code(&update(&request(), &root, false).expect_err("alias")),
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

fn import_diagnostics(modules: &[project::ModuleData]) -> Vec<(&'static str, String)> {
    project::check_modules(modules, 0)
        .expect("checks")
        .module_tables()
        .iter()
        .flat_map(|table| {
            table
                .diagnostics
                .iter()
                .map(|diagnostic| (diagnostic.code, diagnostic.message.clone()))
        })
        .collect()
}

#[test]
fn every_undeclared_import_is_a_diagnostic_and_the_editor_sees_it() {
    let scratch = Scratch::new("undeclared");
    let registry = scratch.path("registry");
    copy_tree(&Path::new(FIXTURES).join("registry"), &registry);
    let root = project_with(&scratch, &registry, &[("shapes", "1.0.0")], MAIN_X);
    update(&request(), &root, false).expect("update");
    let mut session = wizc::api::Session::open_project(&root).expect("opens");
    let clean = |session: &wizc::api::Session| -> Vec<&'static str> {
        session
            .checked
            .module_tables()
            .iter()
            .flat_map(|table| table.diagnostics.iter().map(|diagnostic| diagnostic.code))
            .collect()
    };
    assert!(clean(&session).is_empty());
    let main = root.join("src/main.wzi").display().to_string();
    let source = UNDECLARED_IMPORTS;
    assert!(session.edit(&main, source).expect("edits"));
    assert_eq!(
        clean(&session),
        ["unknown-module", "unknown-module"],
        "one for each undeclared import, in the editor's own check"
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
    update(&request(), &root, false).expect("update");
    let modules = load(&root).expect("the module loads, since shapes needs it");
    let diagnostics = import_diagnostics(&modules);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].0, "unknown-module");
    assert!(
        diagnostics[0]
            .1
            .contains("`mathx` is not a dependency of this package"),
        "{diagnostics:?}"
    );

    let own_shadow = SHARES_A_STEM;
    let root = project_with(&scratch, &registry, shapes_only, own_shadow);
    update(&request(), &root, false).expect("update");
    std::fs::write(root.join("src/area.wzi"), OWN_AREA).expect("own module");
    let modules =
        load(&root).expect("a module of this package may share a dependency module's stem");
    assert_eq!(
        module_names(&modules),
        ["area", "main", "mathx.arith", "shapes.area"]
    );

    let unknown = UNKNOWN_MODULE;
    let root = project_with(&scratch, &registry, shapes_only, unknown);
    update(&request(), &root, false).expect("update");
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
    update(&request(), &root, false).expect("update");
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
    update(&request(), &root, false).expect("update");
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
        let error = update(&request, root, false).expect_err("the project is refused");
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

fn read_lock(app: &Path) -> Lock {
    Lock::parse(
        &request(),
        "wzi.lock",
        &std::fs::read_to_string(app.join("wzi.lock")).expect("lock"),
    )
    .expect("lock parses")
}

#[test]
fn a_lock_whose_direct_minimum_is_below_what_a_dependency_needs_holds_up_offline() {
    let world = world("superseded-minimum");
    let file = std::fs::read_to_string(world.app.join("wzi.toml")).expect("file");
    std::fs::write(
        world.app.join("wzi.toml"),
        file.replace(
            "[dependencies]",
            "[dependencies]\nmathx = { version = \"1.0.0\" }",
        ),
    )
    .expect("write");
    std::fs::remove_file(world.app.join("wzi.lock")).expect("remove");
    let locks = update(&request(), &world.app, false).expect("update");
    assert!(locks.changed);
    assert!(
        read_lock(&world.app)
            .packages
            .iter()
            .any(|row| row.name == "mathx" && row.version.to_string() == "1.1.0")
    );
    std::fs::remove_dir_all(&world.registry).expect("registry gone");
    load(&world.app).expect("the lock holds up from its own artifacts");
}

#[test]
fn a_superseded_version_is_read_for_its_requirements_but_never_judged_or_cached() {
    let scratch = Scratch::new("superseded");
    let registry = scratch.path("registry");
    let one = ONE;
    publish(&scratch, &registry, "b", "1.0.0", &[], &[("one", one)]);
    publish(&scratch, &registry, "b", "1.1.0", &[], &[("one", one)]);
    publish(&scratch, &registry, "c", "1.6.0", &[], &[("one", one)]);
    publish(
        &scratch,
        &registry,
        "a",
        "1.0.0",
        &[("b", "1.0.0")],
        &[("one", one)],
    );
    publish(
        &scratch,
        &registry,
        "a",
        "1.1.0",
        &[("b", "1.0.0"), ("c", "1.5.0")],
        &[("one", one)],
    );
    publish(
        &scratch,
        &registry,
        "z",
        "1.0.0",
        &[("a", "1.1.0")],
        &[("one", one)],
    );
    package::yank(
        &request(),
        &registry,
        "b",
        Version::parse("1.0.0").unwrap(),
        false,
    )
    .expect("yank");
    let index = std::fs::read_to_string(registry.join("index/b/versions.toml")).expect("index");
    let first = index
        .lines()
        .find_map(|line| line.strip_prefix("tree = "))
        .expect("row")
        .trim_matches('"');
    std::fs::write(
        registry.join("artifacts").join(first).join("src/one.wzi"),
        "not even a module",
    )
    .expect("tamper with a version nothing will build");
    let root = project_with(
        &scratch,
        &registry,
        &[
            ("a", "1.0.0"),
            ("b", "1.1.0"),
            ("c", "1.6.0"),
            ("z", "1.0.0"),
        ],
        MAIN_X,
    );
    let locks = update(&request(), &root, false)
        .expect("a yanked or unknown version that another requirement supersedes is not refused");
    let names: Vec<_> = locks
        .members
        .iter()
        .map(|(name, version)| format!("{name} {version}"))
        .collect();
    assert_eq!(names, ["a 1.1.0", "b 1.1.0", "c 1.6.0", "z 1.0.0"]);
    let cached = std::fs::read_dir(root.join(".wzi/cache"))
        .expect("cache")
        .count();
    assert_eq!(cached, 4, "only the build list is cached");
}

#[test]
fn a_package_tree_is_the_package_file_and_src_and_nothing_else() {
    let scratch = Scratch::new("tree");
    let clean = scratch.path("clean");
    write_package(&clean, "mathx", "1.0.0", &[], &[("arith", ONE)]);
    let dirty = scratch.path("dirty");
    write_package(&dirty, "mathx", "1.0.0", &[], &[("arith", ONE)]);
    std::fs::create_dir_all(dirty.join(".git")).expect("git");
    std::fs::write(dirty.join(".git/config"), "[core]").expect("config");
    std::fs::create_dir_all(dirty.join("target")).expect("target");
    std::fs::write(dirty.join("target/out"), "x").expect("out");
    std::fs::create_dir_all(dirty.join("tests")).expect("tests");
    std::fs::write(dirty.join("tests/t.wzi"), ONE).expect("t");
    std::fs::write(dirty.join(".env"), "SECRET=1").expect("env");
    std::fs::write(dirty.join("wzi.lock"), "x").expect("lock");
    let registry = scratch.path("registry");
    let first = package::publish(&request(), &clean, &registry).expect("clean");
    let second = package::publish(&request(), &dirty, &registry).expect("dirty");
    assert_eq!(first.tree, second.tree);
    let artifact = registry.join("artifacts").join(&second.tree);
    let mut listed: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(&artifact).expect("artifact") {
        listed.push(
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned(),
        );
    }
    listed.sort();
    assert_eq!(listed, ["src", "wzi.toml"]);
}

#[test]
fn a_file_over_the_tree_limit_is_refused_before_it_is_read() {
    let scratch = Scratch::new("huge");
    let dir = scratch.path("pkg");
    write_package(&dir, "mathx", "1.0.0", &[], &[("arith", ONE)]);
    let big = std::fs::File::create(dir.join("src/big.wzi")).expect("big");
    big.set_len(80 << 20).expect("length");
    drop(big);
    let request = request();
    let error = package::publish(&request, &dir, &scratch.path("registry")).expect_err("too big");
    assert_eq!(code(&error), "program-limit");
    assert!(
        request.usage().work < 100_000,
        "the file was read before it was refused: {} work",
        request.usage().work
    );
}

#[test]
fn concurrent_publishes_and_yanks_keep_every_row() {
    let scratch = Scratch::new("concurrent");
    for round in 0..6 {
        concurrent_round(&scratch, &scratch.path(&format!("registry-{round}")), round);
    }
}

fn concurrent_round(scratch: &Scratch, registry: &Path, round: u32) {
    publish(scratch, registry, "mathx", "1.0.0", &[], &[("arith", ONE)]);
    std::thread::scope(|scope| {
        for minor in 1..=6 {
            let dir = scratch.path(&format!("source-{round}-{minor}"));
            write_package(
                &dir,
                "mathx",
                &format!("1.{minor}.0"),
                &[],
                &[("arith", ONE)],
            );
            scope.spawn(move || {
                package::publish(&request(), &dir, registry).expect("published");
            });
        }
        scope.spawn(move || {
            package::yank(
                &request(),
                registry,
                "mathx",
                Version::parse("1.0.0").unwrap(),
                false,
            )
            .expect("yanked");
        });
    });
    let text = std::fs::read_to_string(registry.join("index/mathx/versions.toml")).expect("index");
    assert_eq!(text.matches("[[version]]").count(), 7, "{text}");
    assert!(text.contains("yanked = true"));
    let leftovers: Vec<_> = std::fs::read_dir(registry.join("index/mathx"))
        .expect("entry")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(leftovers, ["versions.toml"], "no partial file survives");
    assert!(!registry.join("registry.lock").exists());
}

#[test]
fn a_held_index_lock_stops_a_writer_and_every_exit_releases_it() {
    let scratch = Scratch::new("lock");
    let registry = scratch.path("registry");
    let dir = scratch.path("pkg");
    write_package(&dir, "mathx", "1.0.0", &[], &[("arith", ONE)]);
    package::publish(&request(), &dir, &registry).expect("published");
    let lock = registry.join("registry.lock");
    let one_oh = Version::parse("1.0.0").unwrap();
    std::fs::write(&lock, "").expect("held elsewhere");
    let cancelled = request();
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        code(&package::publish(&cancelled, &dir, &registry).expect_err("cancelled")),
        "compiler-cancelled"
    );
    assert_eq!(
        code(&package::yank(&request(), &registry, "mathx", one_oh, false).expect_err("busy")),
        "registry-busy"
    );
    assert!(lock.exists(), "another writer's lock is never removed");
    std::fs::remove_file(&lock).expect("released");
    std::fs::write(dir.join("src/arith.wzi"), ONE_CHANGED).expect("edit");
    assert_eq!(
        code(&package::publish(&request(), &dir, &registry).expect_err("changed")),
        "version-exists"
    );
    assert!(!lock.exists(), "a refused publish releases the lock");
    let limits = CompilerLimits {
        work: 3,
        ..CompilerLimits::V1
    };
    let stopped = CompilerRequest::new(limits.validate().expect("profile"));
    assert!(package::yank(&stopped, &registry, "mathx", one_oh, true).is_err());
    assert!(!lock.exists(), "a stopped writer releases the lock");
}

#[test]
fn offline_add_and_update_read_no_registry() {
    let world = world("offline");
    for result in [
        update(&request(), &world.app, true),
        package::add(&request(), &world.app, "mathx", None, None, true, &[]).map(locked),
        package::add(
            &request(),
            &world.app,
            "mathx",
            Some(Version::parse("1.0.0").unwrap()),
            None,
            true,
            &[],
        )
        .map(locked),
    ] {
        assert_eq!(code(&result.expect_err("offline")), "not-cached");
    }
    let file = std::fs::read_to_string(world.app.join("wzi.toml")).expect("file");
    assert!(
        !file.contains("mathx"),
        "a refused add leaves the package file alone"
    );
}

#[test]
fn a_yank_names_a_package_and_nothing_that_walks_out_of_the_index() {
    let scratch = Scratch::new("yank-name");
    let registry = scratch.path("registry");
    publish(
        &scratch,
        &registry,
        "mathx",
        "1.0.0",
        &[],
        &[("arith", ONE)],
    );
    for name in ["../registry", "a/b", "", "std", "9x"] {
        let error = package::yank(
            &request(),
            &registry,
            name,
            Version::parse("1.0.0").unwrap(),
            false,
        )
        .expect_err("not a package name");
        assert_eq!(code(&error), "invalid-package-field", "{name}");
    }
    assert!(!registry.join("index/a").exists());
}

#[test]
fn names_that_read_alike_include_i_and_l_and_zero_and_o() {
    for (left, right) in [("Ink", "lnk"), ("l0g", "log"), ("a_b", "AB"), ("x1", "xl")] {
        assert_eq!(
            package::confusable_key(left),
            package::confusable_key(right),
            "{left} {right}"
        );
    }
    for (left, right) in [
        ("mathx", "mathy"),
        ("mail", "mall"),
        ("io", "lo"),
        ("ink", "lnk"),
    ] {
        assert_ne!(
            package::confusable_key(left),
            package::confusable_key(right),
            "{left} {right}"
        );
    }
    let (code, _) = refusal(
        &format!(
            "{MINIMAL}\n[dependencies]\nInbox = {{ version = \"1.0.0\" }}\nlnbox = {{ version = \"1.0.0\" }}\n"
        ),
        true,
    );
    assert_eq!(code, "confusable-name");
}

#[test]
fn a_dependencys_package_file_is_read_as_utf8_or_refused() {
    let scratch = Scratch::new("utf8");
    let registry = scratch.path("registry");
    copy_tree(&Path::new(FIXTURES).join("registry"), &registry);
    let files = vec![
        ("src/one.wzi".to_string(), ONE.as_bytes().to_vec()),
        (
            "wzi.toml".to_string(),
            b"[package]\nname = \"zeta\"\nversion = \"1.0.0\"\n# \xff\n".to_vec(),
        ),
    ];
    let tree = package::tree_digest(&files);
    let artifact = registry.join("artifacts").join(&tree);
    std::fs::create_dir_all(artifact.join("src")).expect("src");
    for (path, content) in &files {
        std::fs::write(artifact.join(path), content).expect("file");
    }
    std::fs::create_dir_all(registry.join("index/zeta")).expect("index");
    std::fs::write(
        registry.join("index/zeta/versions.toml"),
        format!("[[version]]\nversion = \"1.0.0\"\ntree = \"{tree}\"\nyanked = false\n"),
    )
    .expect("row");
    let root = project_with(&scratch, &registry, &[("zeta", "1.0.0")], MAIN_X);
    let error = update(&request(), &root, false).expect_err("not UTF-8");
    assert_eq!(code(&error), "invalid-package-file");
}

#[test]
fn adding_a_name_that_is_a_path_dependency_refuses_and_names_both_forms() {
    let scratch = Scratch::new("path-form");
    let local = scratch.path("local");
    write_package(&local, "local", "0.1.0", &[], &[("one", ONE)]);
    let root = project_with(&scratch, &scratch.path("registry"), &[], MAIN_X);
    let file = std::fs::read_to_string(root.join("wzi.toml")).expect("file");
    let edited = file.replace(
        "[registries]",
        "[dependencies]\nlocal = { path = \"../local\" }\n\n[registries]",
    );
    std::fs::write(root.join("wzi.toml"), &edited).expect("write");
    let error =
        package::add(&request(), &root, "local", None, None, false, &[]).expect_err("refused");
    assert_eq!(code(&error), "dependency-form-conflict");
    let message = error.to_string();
    assert!(
        message.contains("path") && message.contains("version"),
        "{message}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("wzi.toml")).unwrap(),
        edited
    );
}

#[test]
fn a_toolchain_that_changed_does_not_make_a_lock_stale() {
    let world = world("toolchain");
    package::prepare(&request(), &Project::ambient(&world.app).expect("project")).expect("cache");
    let lock = std::fs::read_to_string(world.app.join("wzi.lock")).expect("lock");
    assert!(lock.contains("toolchain = { version = \"0.0.1\" }"));
    std::fs::write(
        world.app.join("wzi.lock"),
        lock.replace("version = \"0.0.1\"", "version = \"9.9.9\""),
    )
    .expect("write");
    std::fs::remove_dir_all(&world.registry).expect("registry gone");
    load(&world.app).expect("a full cache builds under another toolchain");
}

#[test]
fn a_loaded_dependency_carries_the_bytes_its_digest_covered() {
    let world = world("hashed");
    package::prepare(&request(), &Project::ambient(&world.app).expect("project")).expect("cache");
    let loaded = package::load_graph(&request(), &Project::ambient(&world.app).expect("project"))
        .expect("loads")
        .expect("a package");
    let mathx = loaded
        .members
        .iter()
        .find(|member| member.name == "mathx")
        .expect("mathx");
    assert_eq!(
        mathx.sources,
        vec![("arith.wzi".to_string(), MATHX_1_1_0.to_string())]
    );
}

#[test]
fn two_majors_of_one_package_coexist_under_their_importers() {
    let scratch = Scratch::new("majors");
    let registry = scratch.path("registry");
    copy_tree(&Path::new(FIXTURES).join("registry"), &registry);
    publish(
        &scratch,
        &registry,
        "old",
        "1.0.0",
        &[("mathx", "1.0.0")],
        &[("run", OLD_RUN)],
    );
    publish(
        &scratch,
        &registry,
        "fresh",
        "1.0.0",
        &[("mathx", "2.0.0")],
        &[("run", FRESH_RUN)],
    );
    let main = MAJORS_MAIN;
    let root = project_with(
        &scratch,
        &registry,
        &[("old", "1.0.0"), ("fresh", "1.0.0")],
        main,
    );
    let locks = update(&request(), &root, false).expect("two majors resolve");
    let names: Vec<_> = locks
        .members
        .iter()
        .map(|(name, version)| format!("{name} {version}"))
        .collect();
    assert_eq!(
        names,
        ["fresh 1.0.0", "mathx 1.0.0", "mathx 2.0.0", "old 1.0.0"]
    );
    let modules = load(&root).expect("loads");
    assert_eq!(
        module_names(&modules),
        [
            "main",
            "fresh.run",
            "mathx@1.arith",
            "mathx@2.arith",
            "old.run"
        ]
    );
    assert_eq!(import_diagnostics(&modules), []);
    let session = wizc::api::Session::open_project(&root).expect("opens");
    let (modules, entry) = session
        .into_modules_with_request(&request())
        .expect("modules");
    let rebuilt = wizc::api::Session::from_modules_with_request(&request(), modules, entry)
        .expect("rebuilds");
    let codes: Vec<_> = rebuilt
        .checked
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter().map(|diagnostic| diagnostic.code))
        .collect();
    assert!(
        codes.is_empty(),
        "a rebuilt session keeps its packages: {codes:?}"
    );
}

fn artifact_count(registry: &Path) -> usize {
    std::fs::read_dir(registry.join("artifacts")).map_or(0, |entries| entries.count())
}

#[test]
fn a_refused_publish_writes_nothing() {
    let scratch = Scratch::new("refused");
    let registry = scratch.path("registry");
    let dir = scratch.path("pkg");
    write_package(&dir, "mathx", "1.0.0", &[], &[("arith", ONE)]);
    package::publish(&request(), &dir, &registry).expect("published");
    let before = artifact_count(&registry);
    std::fs::write(dir.join("src/arith.wzi"), ONE_CHANGED).expect("edit");
    assert_eq!(
        code(&package::publish(&request(), &dir, &registry).expect_err("changed")),
        "version-exists"
    );
    let other = scratch.path("other");
    write_package(&other, "MathX", "1.0.0", &[], &[("arith", ONE_CHANGED)]);
    assert_eq!(
        code(&package::publish(&request(), &other, &registry).expect_err("confusable")),
        "confusable-name"
    );
    assert_eq!(
        artifact_count(&registry),
        before,
        "a refusal places no artifact"
    );
    assert_eq!(
        std::fs::read_dir(registry.join("index")).unwrap().count(),
        1
    );
    assert!(!registry.join("registry.lock").exists());
}

#[test]
fn names_that_read_alike_cannot_both_land_concurrently() {
    let scratch = Scratch::new("alike");
    for round in 0..6 {
        let registry = scratch.path(&format!("registry-{round}"));
        let outcomes: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = ["l0g", "log"]
                .into_iter()
                .map(|name| {
                    let dir = scratch.path(&format!("alike-{round}-{name}"));
                    write_package(&dir, name, "1.0.0", &[], &[("arith", ONE)]);
                    let registry = &registry;
                    scope.spawn(move || package::publish(&request(), &dir, registry))
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect()
        });
        assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
        let refused = outcomes
            .into_iter()
            .find_map(Result::err)
            .expect("one refused");
        assert_eq!(code(&refused), "confusable-name");
    }
}

#[test]
fn a_busy_registry_names_its_holder() {
    let scratch = Scratch::new("holder");
    let registry = scratch.path("registry");
    let dir = scratch.path("pkg");
    write_package(&dir, "mathx", "1.0.0", &[], &[("arith", ONE)]);
    package::publish(&request(), &dir, &registry).expect("published");
    std::fs::write(registry.join("registry.lock"), "pid 4242 started 99\n").expect("held");
    let one_oh = Version::parse("1.0.0").unwrap();
    let error = package::yank(&request(), &registry, "mathx", one_oh, false).expect_err("busy");
    assert_eq!(code(&error), "registry-busy");
    assert!(error.to_string().contains("pid 4242 started 99"), "{error}");
}

#[test]
fn a_lock_copied_from_another_package_is_stale() {
    let world = world("other-root");
    package::prepare(&request(), &Project::ambient(&world.app).expect("project")).expect("cache");
    let lock = std::fs::read_to_string(world.app.join("wzi.lock")).expect("lock");
    assert!(lock.contains("name = \"inventory\""));
    std::fs::write(
        world.app.join("wzi.lock"),
        lock.replace("name = \"inventory\"", "name = \"elsewhere\""),
    )
    .expect("write");
    let error = load(&world.app).expect_err("another package's lock");
    assert_eq!(code(&error), "lockfile-stale");
}

#[test]
fn a_pin_the_registry_index_contradicts_is_refused_when_the_index_is_there() {
    let world = world("index-row");
    let project = Project::ambient(&world.app).expect("project");
    package::prepare(&request(), &project).expect("cache");
    let index = world.registry.join("index/mathx/versions.toml");
    let text = std::fs::read_to_string(&index).expect("index");
    let forged = "e".repeat(64);
    std::fs::write(
        &index,
        text.replace(
            "01572f94e301405ddd760ae2fdb1b00b695b56fe485fba137292a7eb7df50b1e",
            &forged,
        ),
    )
    .expect("forge");
    let error = package::prepare(&request(), &project).expect_err("contradicted");
    assert_eq!(code(&error), "artifact-mismatch");
    std::fs::remove_dir_all(&world.registry).expect("registry gone");
    package::prepare(&request(), &project)
        .expect("with no index the lock's digest is the identity");
}

fn diagnostics_of(root: &Path) -> Vec<wizc::diagnostics::Diagnostic> {
    let modules = load(root).expect("loads");
    project::check_modules(&modules, 0)
        .expect("checks")
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter().cloned())
        .collect()
}

fn ambient_project(scratch: &Scratch, library: &str, main: &str) -> PathBuf {
    let registry = scratch.path("registry");
    publish(scratch, &registry, "lib", "1.0.0", &[], &[("cfg", library)]);
    let root = project_with(scratch, &registry, &[("lib", "1.0.0")], main);
    package::update(&request(), &root, false, &[]).expect("update");
    root
}

fn applied(source: &str, diagnostic: &wizc::diagnostics::Diagnostic) -> String {
    let [.., fix] = diagnostic.fixits.as_slice() else {
        panic!("{diagnostic:?}");
    };
    assert_eq!(
        fix.applicability,
        wizc::diagnostics::Applicability::MachineApplicable
    );
    wizc::diagnostics::apply(source, &fix.edits)
        .expect("applies")
        .expect("fits")
}

#[test]
fn a_dependencys_pub_fn_that_reaches_ambient_authority_is_refused_with_both_fixes() {
    let scratch = Scratch::new("ambient-refused");
    let root = ambient_project(&scratch, AMBIENT_REACH, CALLS_REACH);
    let found = diagnostics_of(&root);
    let [error] = found.as_slice() else {
        panic!("{found:?}");
    };
    assert_eq!(error.code, "ambient-across-boundary");
    assert!(
        error
            .message
            .contains("`present` reaches ambient authority (fs.read)"),
        "{error:?}"
    );
    let [capability, declare] = error.fixits.as_slice() else {
        panic!("{error:?}");
    };
    assert!(capability.message.contains("`fs.Dir`"), "{capability:?}");
    assert!(capability.edits.is_empty());
    assert_eq!(
        declare.applicability,
        wizc::diagnostics::Applicability::MachineApplicable
    );
    assert!(
        declare.message.contains("uses ambient, fs.read"),
        "{declare:?}"
    );
}

#[test]
fn the_machine_fix_declares_ambient_and_the_root_then_needs_it_too() {
    let scratch = Scratch::new("ambient-fixed");
    let root = ambient_project(&scratch, AMBIENT_REACH, CALLS_REACH);
    let patched = applied(AMBIENT_REACH, &diagnostics_of(&root)[0]);
    assert!(patched.contains("uses ambient, fs.read"), "{patched}");
    let registry = scratch.path("registry");
    publish(
        &scratch,
        &registry,
        "lib",
        "1.1.0",
        &[],
        &[("cfg", &patched)],
    );
    let root = project_with(&scratch, &registry, &[("lib", "1.1.0")], CALLS_REACH);
    package::update(&request(), &root, false, &[]).expect("update");
    let found = diagnostics_of(&root);
    let [needs] = found.as_slice() else {
        panic!("{found:?}");
    };
    assert_eq!(needs.code, "missing-effect");
    assert!(
        needs.message.contains("ambient"),
        "ambient is nominal: {needs:?}"
    );
    let main = applied(CALLS_REACH, needs);
    std::fs::write(root.join("src/main.wzi"), main).expect("rewrite");
    assert_eq!(diagnostics_of(&root), []);
}

#[test]
fn a_declared_ambient_is_accepted_and_the_roots_main_must_say_so() {
    let scratch = Scratch::new("ambient-declared");
    let root = ambient_project(&scratch, AMBIENT_DECLARED, CALLS_DECLARED);
    assert_eq!(diagnostics_of(&root), []);
    std::fs::write(root.join("src/main.wzi"), CALLS_REACH).expect("rewrite");
    let found = diagnostics_of(&root);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].code, "missing-effect");
    assert!(found[0].message.contains("ambient"), "{found:?}");
}

#[test]
fn a_capability_taking_rewrite_checks_without_ambient() {
    let scratch = Scratch::new("ambient-capability");
    let root = ambient_project(&scratch, AMBIENT_CAPABILITY, CALLS_CAPABILITY);
    assert_eq!(diagnostics_of(&root), []);
}

#[test]
fn ambient_reached_through_a_private_callee_is_the_pub_fns_to_declare() {
    let scratch = Scratch::new("ambient-private");
    let root = ambient_project(&scratch, AMBIENT_THROUGH_PRIVATE, CALLS_REACH);
    let found = diagnostics_of(&root);
    let [error] = found.as_slice() else {
        panic!("{found:?}");
    };
    assert_eq!(error.code, "ambient-across-boundary");
    assert!(
        error.message.contains("`present`"),
        "the private `probe` is exempt: {error:?}"
    );
}

#[test]
fn the_root_package_may_reach_ambient_authority() {
    let scratch = Scratch::new("ambient-root");
    let root = project_with(&scratch, &scratch.path("registry"), &[], ROOT_REACH);
    assert_eq!(diagnostics_of(&root), []);
}

#[test]
fn the_ambient_check_stops_cleanly_under_a_budget_or_a_cancel() {
    let scratch = Scratch::new("ambient-stops");
    let root = ambient_project(&scratch, AMBIENT_REACH, CALLS_REACH);
    let modules = load(&root).expect("loads");
    let checked = |request: CompilerRequest| {
        project::check_modules_with_request(&request, &wizc::RootDatabase::default(), &modules, 0)
            .map(|checked| {
                checked
                    .module_tables()
                    .iter()
                    .flat_map(|table| table.diagnostics.iter().map(|d| d.code))
                    .collect::<Vec<_>>()
            })
    };
    let whole = checked(request()).expect("checks");
    assert_eq!(whole, ["ambient-across-boundary"]);
    let cancelled = request();
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        code(&checked(cancelled).expect_err("stopped")),
        "compiler-cancelled"
    );
    for work in (0..40).map(|step| step * step * step * 40) {
        let limits = CompilerLimits {
            work,
            ..CompilerLimits::V1
        };
        match checked(CompilerRequest::new(limits.validate().expect("profile"))) {
            Ok(found) => assert_eq!(found, whole, "work {work}"),
            Err(error) => assert_eq!(code(&error), "compiler-budget-exceeded", "work {work}"),
        }
    }
}
