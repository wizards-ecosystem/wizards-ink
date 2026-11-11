//! The package commands, driven the way a person drives them.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../wizc/tests/fixtures/packages"
);

fn wzi(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wzi"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("the toolchain runs")
}

fn text(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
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
    parent: PathBuf,
    registry: PathBuf,
    app: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.parent);
    }
}

fn world(label: &str) -> World {
    let parent =
        std::env::temp_dir().join(format!("wizzy-wzi-packages-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    let registry = parent.join("registry");
    let app = parent.join("app");
    copy_tree(&Path::new(FIXTURES).join("registry"), &registry);
    copy_tree(&Path::new(FIXTURES).join("app"), &app);
    World {
        parent,
        registry,
        app,
    }
}

fn identity(dir: &Path, extra: &[&str]) -> String {
    let mut args = extra.to_vec();
    args.extend(["capabilities", "--json"]);
    let output = wzi(dir, &args);
    assert!(output.status.success(), "{}", text(&output));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    report["dependencies"]["identity"]
        .as_str()
        .expect("a program identity")
        .to_string()
}

#[test]
fn new_writes_a_package_file_and_the_project_runs_without_a_lock() {
    let parent =
        std::env::temp_dir().join(format!("wizzy-wzi-packages-{}-new", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    std::fs::create_dir_all(&parent).expect("temp");
    let made = wzi(&parent, &["new", "fresh"]);
    assert!(made.status.success(), "{}", text(&made));
    let file = std::fs::read_to_string(parent.join("fresh/wzi.toml")).expect("package file");
    assert_eq!(file, "[package]\nname = \"fresh\"\nversion = \"0.1.0\"\n");
    let ran = wzi(&parent.join("fresh"), &["run"]);
    assert!(ran.status.success(), "{}", text(&ran));
    assert!(
        !parent.join("fresh/wzi.lock").exists(),
        "only add and update write a lock"
    );
    let reserved = wzi(&parent, &["new", "std"]);
    assert!(!reserved.status.success());
    assert!(text(&reserved).contains("reserved"), "{}", text(&reserved));
    let _ = std::fs::remove_dir_all(&parent);
}

#[test]
fn a_pinned_project_rebuilds_from_the_registry_then_from_the_cache_alone() {
    let world = world("rebuild");
    let offline = wzi(&world.app, &["--offline", "run"]);
    assert!(!offline.status.success());
    assert!(text(&offline).contains("not-cached"), "{}", text(&offline));
    assert!(
        !world.app.join(".wzi/cache").exists(),
        "a miss writes nothing"
    );

    let first = wzi(&world.app, &["run"]);
    assert!(first.status.success(), "{}", text(&first));
    assert_eq!(String::from_utf8_lossy(&first.stdout).trim(), "total 22");
    let identity_first = identity(&world.app, &[]);

    std::fs::remove_dir_all(&world.registry).expect("registry gone");
    let offline = wzi(&world.app, &["--offline", "run"]);
    assert!(offline.status.success(), "{}", text(&offline));
    assert_eq!(String::from_utf8_lossy(&offline.stdout).trim(), "total 22");
    assert_eq!(identity(&world.app, &["--offline"]), identity_first);

    std::fs::remove_dir_all(world.app.join(".wzi")).expect("cache gone");
    let missing = wzi(&world.app, &["run"]);
    assert!(!missing.status.success());
    assert!(text(&missing).contains("not-cached"), "{}", text(&missing));
}

#[test]
fn the_program_identity_is_the_same_on_a_clean_rebuild_and_changes_with_the_program() {
    let world = world("identity");
    let first = wzi(&world.app, &["run"]);
    assert!(first.status.success(), "{}", text(&first));
    let identity_first = identity(&world.app, &[]);
    assert_eq!(identity_first.len(), 64);
    std::fs::remove_dir_all(world.app.join(".wzi")).expect("cache gone");
    assert!(wzi(&world.app, &["run"]).status.success());
    assert_eq!(identity(&world.app, &[]), identity_first);
    let main = world.app.join("src/main.wzi");
    let source = std::fs::read_to_string(&main).expect("source");
    std::fs::write(&main, source.replace("tripled(2)", "tripled(3)")).expect("edit");
    assert_ne!(identity(&world.app, &[]), identity_first);
}

#[test]
fn every_consuming_command_refuses_a_stale_lock_before_it_launches() {
    let world = world("stale");
    assert!(wzi(&world.app, &["run"]).status.success());
    let file = std::fs::read_to_string(world.app.join("wzi.toml")).expect("file");
    std::fs::write(
        world.app.join("wzi.toml"),
        file.replace(
            "[dependencies]",
            "[dependencies]\nmathx = { version = \"1.2.0\" }",
        ),
    )
    .expect("edit");
    for args in [
        &["run"][..],
        &["test"],
        &["check"],
        &["build", "--output", "out.wzb"],
        &["capabilities"],
    ] {
        let output = wzi(&world.app, args);
        assert!(!output.status.success(), "{args:?}");
        let message = text(&output);
        assert!(message.contains("lockfile-stale"), "{args:?}: {message}");
        assert!(message.contains("wzi update"), "{args:?}: {message}");
    }
    assert!(!world.app.join("out.wzb").exists());
    let json = wzi(&world.app, &["check", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&json.stdout).expect("JSON");
    assert_eq!(report["error"]["code"], "lockfile-stale");
    let updated = wzi(&world.app, &["update"]);
    assert!(updated.status.success(), "{}", text(&updated));
    assert!(wzi(&world.app, &["run"]).status.success());
}

#[test]
fn add_update_publish_and_yank_drive_the_registry_and_the_lock() {
    let world = world("commands");
    let lock_before = std::fs::read_to_string(world.app.join("wzi.lock")).expect("lock");
    let added = wzi(&world.app, &["add", "mathx", "--version", "1.2.0"]);
    assert!(added.status.success(), "{}", text(&added));
    assert!(text(&added).contains("mathx 1.2.0"), "{}", text(&added));
    let file = std::fs::read_to_string(world.app.join("wzi.toml")).expect("file");
    assert!(file.contains("mathx = { version = \"1.2.0\" }"), "{file}");
    assert!(
        file.contains("shapes = { version = \"1.0.0\" }"),
        "comments and other lines stay: {file}"
    );
    assert_ne!(
        std::fs::read_to_string(world.app.join("wzi.lock")).unwrap(),
        lock_before
    );
    assert!(wzi(&world.app, &["run"]).status.success());

    let latest = wzi(&world.app, &["update", "mathx"]);
    assert!(latest.status.success(), "{}", text(&latest));
    let file = std::fs::read_to_string(world.app.join("wzi.toml")).expect("file");
    assert!(
        file.contains("mathx = { version = \"1.2.0\" }"),
        "the latest unyanked 1.x is 1.2.0, since 1.3.0 is yanked and 2.0.0 is another major: {file}"
    );
    let unknown = wzi(&world.app, &["update", "nothing"]);
    assert!(!unknown.status.success());
    assert!(
        text(&unknown).contains("unknown-dependency"),
        "{}",
        text(&unknown)
    );

    let yanked = wzi(&world.app, &["add", "mathx", "--version", "1.3.0"]);
    assert!(!yanked.status.success());
    assert!(
        text(&yanked).contains("yanked-version"),
        "{}",
        text(&yanked)
    );
    assert!(
        std::fs::read_to_string(world.app.join("wzi.toml"))
            .unwrap()
            .contains("1.2.0"),
        "a refused add edits nothing"
    );

    let source = world.parent.join("mathx-1.4.0");
    copy_tree(
        &world
            .registry
            .join("artifacts/f68c78a522006632ac531570b56fe2ae895807cf8b43230d9be0dcb11e3191ab"),
        &source,
    );
    let manifest = std::fs::read_to_string(source.join("wzi.toml")).unwrap();
    std::fs::write(source.join("wzi.toml"), manifest.replace("1.2.0", "1.4.0")).unwrap();
    let registry = world.registry.to_string_lossy().to_string();
    let published = wzi(&source, &["publish", "--registry", &registry]);
    assert!(published.status.success(), "{}", text(&published));
    let again = wzi(&source, &["publish", "--registry", &registry]);
    assert!(
        text(&again).contains("already published"),
        "{}",
        text(&again)
    );
    let raised = wzi(&world.app, &["update", "mathx"]);
    assert!(raised.status.success(), "{}", text(&raised));
    assert!(
        std::fs::read_to_string(world.app.join("wzi.toml"))
            .unwrap()
            .contains("mathx = { version = \"1.4.0\" }")
    );

    let yank = wzi(
        &world.app,
        &["yank", "mathx", "1.4.0", "--registry", &registry],
    );
    assert!(yank.status.success(), "{}", text(&yank));
    assert!(
        wzi(&world.app, &["run"]).status.success(),
        "a locked version that was yanked still builds"
    );
    let undone = wzi(
        &world.app,
        &["yank", "mathx", "1.4.0", "--registry", &registry, "--undo"],
    );
    assert!(text(&undone).contains("unyanked"), "{}", text(&undone));

    let offline = wzi(&world.app, &["--offline", "update"]);
    assert!(!offline.status.success());
    assert!(text(&offline).contains("not-cached"), "{}", text(&offline));
    let offline = wzi(&world.app, &["--offline", "add", "mathx"]);
    assert!(text(&offline).contains("not-cached"), "{}", text(&offline));
    let walks = wzi(
        &world.app,
        &["yank", "../x", "1.0.0", "--registry", &registry],
    );
    assert!(!walks.status.success());
    assert!(
        text(&walks).contains("invalid-package-field"),
        "{}",
        text(&walks)
    );
}

#[test]
fn a_dependency_that_shadows_a_module_or_a_name_that_is_reserved_is_refused() {
    let world = world("refusals");
    std::fs::write(
        world.app.join("src/shapes.wzi"),
        "pub fn x() -> Int {\n    1\n}\n",
    )
    .expect("module");
    let shadowed = wzi(&world.app, &["update"]);
    assert!(!shadowed.status.success());
    assert!(
        text(&shadowed).contains("dependency-shadows-module"),
        "{}",
        text(&shadowed)
    );
    std::fs::remove_file(world.app.join("src/shapes.wzi")).expect("remove");
    let file = std::fs::read_to_string(world.app.join("wzi.toml")).expect("file");
    std::fs::write(
        world.app.join("wzi.toml"),
        format!("{file}std = {{ version = \"1.0.0\" }}\n"),
    )
    .expect("edit");
    let reserved = wzi(&world.app, &["update"]);
    assert!(
        text(&reserved).contains("reserved-package-name"),
        "{}",
        text(&reserved)
    );
    let unknown = wzi(&world.app, &["check", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&unknown.stdout).expect("JSON");
    assert_eq!(report["error"]["code"], "reserved-package-name");
}

#[test]
fn two_majors_of_one_package_build_and_run_under_their_importers() {
    let world = world("majors");
    let registry = world.registry.to_string_lossy().to_string();
    for (name, arith, call) in [("old", "double", "1.0.0"), ("fresh", "twice", "2.0.0")] {
        let dir = world.parent.join(name);
        std::fs::create_dir_all(dir.join("src")).expect("src");
        std::fs::write(
            dir.join("wzi.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n\n[dependencies]\nmathx = {{ version = \"{call}\" }}\n"
            ),
        )
        .expect("file");
        std::fs::write(
            dir.join("src/run.wzi"),
            format!("import mathx.arith\n\npub fn go() -> Int {{\n    arith.{arith}(21)\n}}\n"),
        )
        .expect("module");
        let published = wzi(&dir, &["publish", "--registry", &registry]);
        assert!(published.status.success(), "{}", text(&published));
    }
    std::fs::write(
        world.app.join("wzi.toml"),
        "[package]\nname = \"inventory\"\nversion = \"0.3.0\"\n\n[registries]\nmain = { path = \"../registry\" }\n\n[dependencies]\nold = { version = \"1.0.0\" }\nfresh = { version = \"1.0.0\" }\n",
    )
    .expect("file");
    std::fs::write(
        world.app.join("src/main.wzi"),
        "import old.run as before\nimport fresh.run as after\n\nfn main() uses io {\n    print(\"{before.go() + after.go()}\")\n}\n",
    )
    .expect("main");
    let updated = wzi(&world.app, &["update"]);
    assert!(updated.status.success(), "{}", text(&updated));
    let run = wzi(&world.app, &["run"]);
    assert!(run.status.success(), "{}", text(&run));
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "84");
}

const AMBIENT_LIBRARY: &str =
    include_str!("../../wizc/tests/fixtures/packages/programs/ambient_declared.wzi");
const AMBIENT_MAIN: &str =
    include_str!("../../wizc/tests/fixtures/packages/programs/calls_declared.wzi");

#[test]
fn a_root_main_calling_a_declared_ambient_item_needs_allow_ambient_to_launch() {
    let world = world("ambient-launch");
    let registry = world.registry.to_string_lossy().to_string();
    let dir = world.parent.join("lib");
    std::fs::create_dir_all(dir.join("src")).expect("src");
    std::fs::write(
        dir.join("wzi.toml"),
        "[package]\nname = \"lib\"\nversion = \"1.0.0\"\n",
    )
    .expect("file");
    std::fs::write(dir.join("src/cfg.wzi"), AMBIENT_LIBRARY).expect("module");
    let published = wzi(&dir, &["publish", "--registry", &registry]);
    assert!(published.status.success(), "{}", text(&published));
    std::fs::write(
        world.app.join("wzi.toml"),
        "[package]\nname = \"inventory\"\nversion = \"0.3.0\"\n\n[registries]\nmain = { path = \"../registry\" }\n\n[dependencies]\nlib = { version = \"1.0.0\" }\n",
    )
    .expect("file");
    std::fs::write(world.app.join("src/main.wzi"), AMBIENT_MAIN).expect("main");
    let updated = wzi(&world.app, &["update"]);
    assert!(updated.status.success(), "{}", text(&updated));

    for flags in [
        vec!["run"],
        vec![
            "run", "--allow", "ambient", "--allow", "fs.read", "--allow", "io",
        ],
    ] {
        let ran = wzi(&world.app, &flags);
        assert!(ran.status.success(), "{flags:?}: {}", text(&ran));
        assert_eq!(String::from_utf8_lossy(&ran.stdout).trim(), "false");
    }
    for flags in [
        vec!["run", "--allow", "fs.read", "--allow", "io"],
        vec!["run", "--deny-all"],
    ] {
        let refused = wzi(&world.app, &flags);
        assert!(!refused.status.success(), "{flags:?}: {}", text(&refused));
        assert_eq!(
            String::from_utf8_lossy(&refused.stdout),
            "",
            "{flags:?} reached main before refusing"
        );
        let refusal = String::from_utf8_lossy(&refused.stderr);
        assert!(
            refusal.contains("ambient, which you did not allow")
                || refusal.contains("ambient, fs.read, io, which you did not allow"),
            "{flags:?}: {refusal}"
        );
    }

    let manifest = wzi(&world.app, &["capabilities"]);
    assert!(manifest.status.success(), "{}", text(&manifest));
    assert!(
        text(&manifest).contains("ambient (red flag"),
        "{}",
        text(&manifest)
    );
}
