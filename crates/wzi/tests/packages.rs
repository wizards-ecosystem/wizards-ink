//! The package commands, driven the way a person drives them.

use std::path::{Path, PathBuf};

use wizc::compiler_control::{CompilerProfile, CompilerRequest};
use wizc::package::{self, Version};

mod support;

use support::{copy_tree, text, wzi};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../wizc/tests/fixtures/packages"
);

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
    let mut args = vec!["capabilities", "--json"];
    args.extend(extra);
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
    let offline = wzi(&world.app, &["run", "--offline"]);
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
    let offline = wzi(&world.app, &["run", "--offline"]);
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

/// ADR-0034's rule at the one place that can enforce it: a release is held to the interface of the release before it.
#[test]
fn a_mislabelled_version_is_refused_at_publish() {
    let world = world("versions");
    let registry = world.parent.join("fresh");
    let shown = registry.display().to_string();
    let index = registry.join("index/kit/versions.toml");
    let release = |version: &str, source: &str| {
        let dir = world.parent.join(format!("kit-{version}"));
        std::fs::create_dir_all(dir.join("src")).expect("source");
        let file = format!("[package]\nname = \"kit\"\nversion = \"{version}\"\n");
        std::fs::write(dir.join("wzi.toml"), file).expect("package file");
        std::fs::write(dir.join("src/kit.wzi"), source).expect("module");
        dir
    };
    let publish = |dir: &Path| wzi(dir, &["publish", "--registry", &shown]);
    let quiet = "pub fn load() -> Int { 1 }\n";
    let loud = "pub fn load() -> Int uses io {\n    print(\"loaded\")\n    1\n}\n";
    let more = "pub fn load() -> Int { 1 }\n\npub fn unload() {}\n";
    for (version, source, refused) in [
        ("1.2.3", quiet, None),
        (
            "1.2.4",
            loud,
            Some("error[mislabelled-version]: 1.2.4 over 1.2.3 widens a public clause"),
        ),
        ("1.2.4", more, Some("required: a new minor version (1.3.0)")),
        ("1.3.0", more, None),
        ("2.0.0", loud, None),
        ("1.2.5", quiet, None),
        (
            "2.0.1",
            "pub fn load() -> Int { missing() }\n",
            Some("incomparable-release"),
        ),
        ("3.0.0", "pub fn load() -> Int { missing() }\n", None),
        ("3.0.1", quiet, Some("the base has 1 error diagnostics")),
    ] {
        let before = std::fs::read(&index).ok();
        let output = publish(&release(version, source));
        let said = text(&output);
        match refused {
            None => assert!(output.status.success(), "{version}: {said}"),
            Some(needle) => {
                assert!(!output.status.success(), "{version}: {said}");
                assert!(said.contains(needle), "{version}: {said}");
                assert_eq!(std::fs::read(&index).ok(), before, "{version}");
            }
        }
    }

    // A yank withdraws a release from new resolutions, not from what the next one is held to.
    let yanked = wzi(
        &world.parent,
        &["yank", "kit", "1.2.5", "--registry", &shown],
    );
    assert!(yanked.status.success(), "{}", text(&yanked));
    let next = release("1.2.6", loud);
    assert!(text(&publish(&next)).contains("1.2.6 over 1.2.5"));
    let again = publish(&release("1.2.5", quiet));
    assert!(
        text(&again).contains("already published"),
        "{}",
        text(&again)
    );

    // What a publish racing another one holds: a judgment made before 1.2.5 was listed.
    let request = CompilerRequest::new(CompilerProfile::default());
    let mut judged = package::judge(&request, &release("1.2.6", quiet), &registry).expect("judged");
    judged.after.as_mut().expect("a predecessor").version =
        Version::parse("1.2.3").expect("a version");
    let error = package::publish_judged(&request, &next, &registry, None, &judged)
        .expect_err("a stale judgment");
    assert_eq!(error.code(), "registry-changed", "{error}");
}

#[test]
fn a_wire_key_change_requires_a_major_version() {
    let world = world("wire-keys");
    let registry = world.parent.join("wire-registry");
    let shown = registry.display().to_string();
    let index = registry.join("index/kit/versions.toml");
    let release = |version: &str, field_key: &str, label_key: &str| {
        let field_alias = if field_key.is_empty() {
            String::new()
        } else {
            format!(" as \"{field_key}\"")
        };
        let label_alias = if label_key.is_empty() {
            String::new()
        } else {
            format!(" as \"{label_key}\"")
        };
        let dir = world
            .parent
            .join(format!("wire-{version}-{field_key}-{label_key}"));
        std::fs::create_dir_all(dir.join("src")).expect("source");
        std::fs::write(
            dir.join("wzi.toml"),
            format!("[package]\nname = \"kit\"\nversion = \"{version}\"\n"),
        )
        .expect("package file");
        std::fs::write(
            dir.join("src/kit.wzi"),
            format!(
                r#"pub struct User {{
    name: String{field_alias}
}}

pub enum Message {{
    Greeting(name: String{label_alias})
}}
"#
            ),
        )
        .expect("module");
        dir
    };
    let publish = |dir: &Path| wzi(dir, &["publish", "--registry", &shown]);
    let first = publish(&release("1.0.0", "name", "name"));
    assert!(first.status.success(), "{}", text(&first));
    let same = publish(&release("1.0.1", "", ""));
    assert!(same.status.success(), "{}", text(&same));
    let before = std::fs::read(&index).expect("registry index");
    for (field_key, label_key) in [("user_name", ""), ("", "sender_name")] {
        let output = publish(&release("1.0.2", field_key, label_key));
        let said = text(&output);
        assert!(!output.status.success(), "{said}");
        assert!(said.contains("breaks a public signature"), "{said}");
        assert_eq!(std::fs::read(&index).expect("registry index"), before);
    }
    let major = publish(&release("2.0.0", "user_name", "sender_name"));
    assert!(major.status.success(), "{}", text(&major));
}
