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
fn the_program_identity_is_stable_on_a_rebuild_and_follows_a_source_change() {
    let world = world("identity");
    let first = identity(&world.app, &[]);
    std::fs::remove_dir_all(world.app.join(".wzi")).expect("cache gone");
    assert_eq!(identity(&world.app, &[]), first, "a clean rebuild");

    let main = world.app.join("src/main.wzi");
    let source = std::fs::read_to_string(&main).expect("main");
    std::fs::write(
        &main,
        source.replace("banner.tripled(2)", "banner.tripled(3)"),
    )
    .expect("edit");
    assert_ne!(identity(&world.app, &[]), first, "a changed source file");
}

enum Edit {
    Keep,
    Append(String),
    Replace(&'static str, &'static str),
}

/// A lock row the package files and the verified sources do not account for is refused by every load, and policy is judged on what the sources declare.
#[test]
fn every_load_holds_the_lock_to_the_package_files_and_judges_policy_on_the_sources() {
    let digest = "ab".repeat(32);
    let ghost = format!(
        "\n[[trust]]\nstep = \"ghost\"\nplugin = \"nothing@0.0.0\"\nartifact = \"{digest}\"\ninputs = \"{digest}\"\ntools = []\noutputs = \"{digest}\"\n\n[[library]]\nstep = \"ghost\"\nlibrary = \"libtouch\"\ntriple = \"{}-{}\"\nsha256 = \"{digest}\"\npath = \"native/libtouch.so\"\n",
        std::env::consts::ARCH,
        std::env::consts::OS
    );
    let fact = (
        "native = [\"opaque-native binding toucher libtouch\"]",
        "native = []",
    );
    let policy = "\n[policy]\nmax_evidence = \"checked\"\n";
    for (label, manifest, edit, refused) in [
        ("faithful", "", Edit::Keep, None),
        (
            "ghost",
            "",
            Edit::Append(ghost),
            Some(("lockfile-stale", "`ghost`")),
        ),
        (
            "fact",
            "",
            Edit::Replace(fact.0, fact.1),
            Some(("lockfile-stale", "`native`")),
        ),
        (
            "policy",
            policy,
            Edit::Keep,
            Some(("evidence-exceeds-policy", "opaque-native binding toucher")),
        ),
        (
            "policy-on-a-tampered-fact",
            policy,
            Edit::Replace(fact.0, fact.1),
            Some(("lockfile-stale", "`native`")),
        ),
    ] {
        let parent = std::env::temp_dir().join(format!(
            "wizzy-wzi-native-lock-{}-{label}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&parent);
        copy_tree(&Path::new(FIXTURES).join("native"), &parent);
        let app = parent.join("app");
        let updated = wzi(&app, &["update"]);
        assert!(updated.status.success(), "{label}: {}", text(&updated));
        let mut manifest_text = std::fs::read_to_string(app.join("wzi.toml")).expect("manifest");
        manifest_text.push_str(manifest);
        std::fs::write(app.join("wzi.toml"), manifest_text).expect("manifest");
        let lock = std::fs::read_to_string(app.join("wzi.lock")).expect("lock");
        let lock = match edit {
            Edit::Keep => lock,
            Edit::Append(rows) => lock + &rows,
            Edit::Replace(from, to) => {
                assert!(lock.contains(from), "{label}: {lock}");
                lock.replacen(from, to, 1)
            }
        };
        std::fs::write(app.join("wzi.lock"), lock).expect("lock");
        for command in [
            &["check"][..],
            &["audit"],
            &["run", "--deny-all", "--allow", "io"],
        ] {
            let output = wzi(&app, command);
            let shown = text(&output);
            match refused {
                None => assert!(output.status.success(), "{label} {command:?}: {shown}"),
                Some((code, needle)) => {
                    assert!(!output.status.success(), "{label} {command:?}: {shown}");
                    assert!(
                        shown.contains(code) && shown.contains(needle),
                        "{label} {command:?}: {shown}"
                    );
                }
            }
        }
        let _ = std::fs::remove_dir_all(&parent);
    }
}
