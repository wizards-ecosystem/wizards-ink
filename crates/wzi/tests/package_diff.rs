//! The install diff, driven the way a person drives it: policy, acknowledgment and audit.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use wizc::compiler_control::{CompilerProfile, CompilerRequest};
use wizc::package::Acknowledgment;

const SAY: &str = "pub fn say(text: String) uses io {\n    print(text)\n}\n";
const SAY_AND_ARGC: &str = "import std.env\n\npub fn say(text: String) uses io {\n    print(text)\n}\n\npub fn argc() -> Int uses env {\n    env.args().len()\n}\n";
const ROOT: &str = "fn main() uses io {\n    print(\"inventory\")\n}\n";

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

fn app_file(policy: &str, dependencies: &[(&str, &str)]) -> String {
    let mut file = "[package]\nname = \"inventory\"\nversion = \"0.3.0\"\n\n[registries]\nmain = { path = \"../registry\" }\n".to_string();
    if !dependencies.is_empty() {
        file.push_str("\n[dependencies]\n");
        for (name, version) in dependencies {
            let _ = writeln!(file, "{name} = {{ version = \"{version}\" }}");
        }
    }
    if !policy.is_empty() {
        let _ = write!(file, "\n[policy]\n{policy}");
    }
    file
}

fn world(label: &str, policy: &str) -> World {
    let parent =
        std::env::temp_dir().join(format!("wizzy-wzi-diff-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    let (registry, app) = (parent.join("registry"), parent.join("app"));
    std::fs::create_dir_all(app.join("src")).expect("app");
    std::fs::create_dir_all(&registry).expect("registry");
    std::fs::write(app.join("wzi.toml"), app_file(policy, &[])).expect("package file");
    std::fs::write(app.join("src/main.wzi"), ROOT).expect("main");
    World {
        parent,
        registry,
        app,
    }
}

fn publish(world: &World, name: &str, version: &str, needs: &[(&str, &str)], source: &str) {
    let dir = world.parent.join(format!("source-{name}-{version}"));
    std::fs::create_dir_all(dir.join("src")).expect("source");
    let mut file = format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\n");
    if !needs.is_empty() {
        file.push_str("\n[dependencies]\n");
        for (need, minimum) in needs {
            let _ = writeln!(file, "{need} = {{ version = \"{minimum}\" }}");
        }
    }
    std::fs::write(dir.join("wzi.toml"), file).expect("package file");
    std::fs::write(dir.join("src/api.wzi"), source).expect("module");
    let registry = world.registry.to_string_lossy().to_string();
    let published = wzi(&dir, &["publish", "--registry", &registry]);
    assert!(published.status.success(), "{}", text(&published));
}

fn lock_text(world: &World) -> Option<String> {
    std::fs::read_to_string(world.app.join("wzi.lock")).ok()
}

fn accept_command(output: &Output) -> Vec<String> {
    let shown = text(output);
    let line = shown
        .lines()
        .find(|line| line.trim_start().starts_with("wzi audit --acknowledge"))
        .unwrap_or_else(|| panic!("no accept command in:\n{shown}"));
    line.split_whitespace()
        .skip(1)
        .map(str::to_string)
        .collect()
}

fn run(world: &World, args: &[String]) -> Output {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    wzi(&world.app, &args)
}

#[test]
fn each_policy_decides_each_fact_it_keys() {
    let world = world("policies", "");
    publish(&world, "kit", "1.0.0", &[], SAY);
    for fact in ["declared", "inferred", "provenance", "artifacts"] {
        for disposition in ["allow", "warn", "deny"] {
            let mut policy = String::new();
            for key in ["declared", "inferred", "native", "provenance", "artifacts"] {
                let chosen = if key == fact { disposition } else { "allow" };
                let _ = writeln!(policy, "{key} = \"{chosen}\"");
            }
            let file = app_file(&policy, &[]);
            std::fs::write(world.app.join("wzi.toml"), &file).expect("policy");
            let _ = std::fs::remove_file(world.app.join("wzi.lock"));

            let added = wzi(&world.app, &["add", "kit"]);
            let shown = text(&added);
            let marked = shown
                .lines()
                .find(|line| line.trim_start().starts_with(fact) && line.contains("  "))
                .unwrap_or_else(|| panic!("{fact} has no line:\n{shown}"));
            match disposition {
                "allow" => {
                    assert!(added.status.success(), "{shown}");
                    assert!(
                        !marked.contains("WARN") && !marked.contains("DENY"),
                        "{shown}"
                    );
                }
                "warn" => {
                    assert!(added.status.success(), "{shown}");
                    assert!(marked.contains("WARN"), "{shown}");
                }
                _ => {
                    assert_eq!(added.status.code(), Some(1), "{shown}");
                    assert!(marked.contains("DENY"), "{shown}");
                    assert_eq!(accept_command(&added)[3], fact, "{shown}");
                    assert!(lock_text(&world).is_none(), "a refused add writes no lock");
                    assert_eq!(
                        std::fs::read_to_string(world.app.join("wzi.toml")).unwrap(),
                        file,
                        "a refused add edits nothing"
                    );
                }
            }
        }
    }
}

#[test]
fn no_terminal_and_non_interactive_behave_the_same() {
    let world = world("tty", "inferred = \"deny\"\n");
    publish(&world, "kit", "1.0.0", &[], SAY);
    let plain = wzi(&world.app, &["add", "kit"]);
    let flagged = wzi(&world.app, &["add", "kit", "--non-interactive"]);
    assert_eq!(plain.status.code(), Some(1), "{}", text(&plain));
    assert_eq!(plain.status, flagged.status);
    assert_eq!(plain.stdout, flagged.stdout);
    assert_eq!(plain.stderr, flagged.stderr);
    assert!(text(&plain).contains("wzi audit --acknowledge kit@1.0.0 inferred "));
}

#[test]
fn attribution_names_the_path_three_deep() {
    let world = world("deep", "");
    publish(&world, "gamma", "1.0.0", &[], SAY);
    publish(
        &world,
        "beta",
        "1.0.0",
        &[("gamma", "1.0.0")],
        "pub fn two() -> Int { 2 }\n",
    );
    publish(
        &world,
        "alpha",
        "1.0.0",
        &[("beta", "1.0.0")],
        "pub fn one() -> Int { 1 }\n",
    );
    let added = wzi(&world.app, &["add", "alpha"]);
    assert!(added.status.success(), "{}", text(&added));
    let shown = text(&added);
    assert!(
        shown.contains("gamma 1.0.0 (new)  required by: inventory -> alpha -> beta -> gamma"),
        "{shown}"
    );
    assert!(shown.contains("inferred   +io"), "{shown}");
}

#[test]
fn a_first_install_shows_the_full_set_and_an_upgrade_shows_deltas() {
    let world = world("upgrade", "");
    publish(&world, "kit", "1.0.0", &[], SAY);
    let added = wzi(&world.app, &["add", "kit"]);
    assert!(added.status.success(), "{}", text(&added));
    let first = text(&added);
    for fact in [
        "declared",
        "inferred",
        "native",
        "build",
        "provenance",
        "artifacts",
    ] {
        assert!(
            first.contains(&format!("  {fact:<10} ")),
            "{fact} in:\n{first}"
        );
    }
    assert!(first.contains("native     none"), "{first}");
    assert!(first.contains("provenance +registry main"), "{first}");
    assert!(first.contains("unchanged permissions never imply benign behavior"));

    let unchanged = wzi(&world.app, &["update"]);
    assert!(
        text(&unchanged).contains("no dependency fact changed"),
        "{}",
        text(&unchanged)
    );

    publish(&world, "kit", "1.1.0", &[], SAY_AND_ARGC);
    let updated = wzi(&world.app, &["update", "kit"]);
    assert!(updated.status.success(), "{}", text(&updated));
    let second = text(&updated);
    assert!(second.contains("kit 1.1.0 (was 1.0.0)"), "{second}");
    assert!(second.contains("inferred   +env"), "{second}");
    assert!(
        !second.contains("build"),
        "an upgrade shows the facts that changed:\n{second}"
    );
    assert!(!second.contains("native"), "{second}");
}

#[test]
fn a_changed_fact_invalidates_its_acknowledgment_and_a_narrowing_needs_none() {
    let world = world("acknowledged", "declared = \"deny\"\ninferred = \"deny\"\n");
    publish(&world, "kit", "1.0.0", &[], SAY);
    let refused = wzi(&world.app, &["add", "kit"]);
    assert_eq!(refused.status.code(), Some(1), "{}", text(&refused));
    let declared = run(&world, &accept_command(&refused));
    assert!(declared.status.success(), "{}", text(&declared));
    let still = wzi(&world.app, &["add", "kit"]);
    let inferred_command = accept_command(&still);
    assert_eq!(
        inferred_command[3], "inferred",
        "declared is covered; inferred is not"
    );
    assert!(run(&world, &inferred_command).status.success());
    let added = wzi(&world.app, &["add", "kit"]);
    assert!(added.status.success(), "{}", text(&added));
    assert!(
        text(&added).contains("DENY (acknowledged)"),
        "{}",
        text(&added)
    );
    assert_eq!(
        lock_text(&world)
            .unwrap()
            .matches("[[acknowledgment]]")
            .count(),
        2
    );

    publish(&world, "kit", "1.1.0", &[], SAY_AND_ARGC);
    let widened = wzi(&world.app, &["update", "kit"]);
    assert_eq!(widened.status.code(), Some(1), "{}", text(&widened));
    let lock_before = lock_text(&world);
    let command = accept_command(&widened);
    assert_eq!(command[2], "kit@1.1.0", "{}", text(&widened));
    assert_ne!(
        command[4], inferred_command[4],
        "a new value is a new digest"
    );
    assert_eq!(
        lock_text(&world),
        lock_before,
        "a refused update writes nothing"
    );
    assert!(run(&world, &command).status.success());
    let second = accept_command(&wzi(&world.app, &["update", "kit"]));
    assert!(run(&world, &second).status.success());
    let updated = wzi(&world.app, &["update", "kit"]);
    assert!(updated.status.success(), "{}", text(&updated));
    let lock = lock_text(&world).unwrap();
    assert_eq!(lock.matches("[[acknowledgment]]").count(), 2, "{lock}");
    assert!(
        !lock.contains("version = \"1.0.0\"\nfact"),
        "the old rows are dropped:\n{lock}"
    );

    publish(&world, "kit", "1.2.0", &[], SAY);
    let narrowed = wzi(&world.app, &["update", "kit"]);
    assert!(
        narrowed.status.success(),
        "a narrowing is allowed: {}",
        text(&narrowed)
    );
}

#[test]
fn an_interrupted_acknowledgment_leaves_the_old_lock() {
    let world = world("interrupted", "");
    publish(&world, "kit", "1.0.0", &[], SAY);
    assert!(wzi(&world.app, &["add", "kit"]).status.success());
    let before = lock_text(&world).unwrap();
    let digest = {
        let audited = wzi(&world.app, &["audit", "--json"]);
        let report: serde_json::Value = serde_json::from_slice(&audited.stdout).expect("JSON");
        report["report"]["changes"][0]["deltas"]
            .as_array()
            .unwrap()
            .iter()
            .find(|delta| delta["fact"] == "inferred")
            .unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let row = Acknowledgment::parse("kit@1.0.0", "inferred", &digest).expect("row");
    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    let error = wizc::package::acknowledge(&cancelled, &world.app, row.clone())
        .expect_err("a cancelled request writes nothing");
    assert_eq!(error.code(), "compiler-cancelled");
    assert_eq!(lock_text(&world).unwrap(), before);
    let strays: Vec<_> = std::fs::read_dir(&world.app)
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.contains("partial"))
        .collect();
    assert!(strays.is_empty(), "{strays:?}");

    let finished = CompilerRequest::new(CompilerProfile::default());
    let wrong = Acknowledgment::parse("kit@1.0.0", "inferred", &"ab".repeat(32)).expect("row");
    let mismatch = wizc::package::acknowledge(&finished, &world.app, wrong)
        .expect_err("a digest the lock does not hold");
    assert_eq!(mismatch.code(), "acknowledgment-mismatch");
    assert!(wizc::package::acknowledge(&finished, &world.app, row).expect("acknowledged"));
    assert!(lock_text(&world).unwrap().contains("[[acknowledgment]]"));
}

#[test]
fn a_policy_names_the_keys_the_schema_holds() {
    let world = world("schema", "speed = \"warn\"\n");
    let refused = wzi(&world.app, &["update"]);
    assert!(!refused.status.success());
    assert!(
        text(&refused).contains("unknown-package-field"),
        "{}",
        text(&refused)
    );
    std::fs::write(
        world.app.join("wzi.toml"),
        app_file("build = \"allow\"\n", &[]),
    )
    .unwrap();
    assert!(text(&wzi(&world.app, &["update"])).contains("unknown-package-field"));
    std::fs::write(
        world.app.join("wzi.toml"),
        app_file("inferred = \"maybe\"\n", &[]),
    )
    .unwrap();
    assert!(text(&wzi(&world.app, &["update"])).contains("invalid-package-field"));
    std::fs::write(
        world.app.join("wzi.toml"),
        app_file("inferred = \"deny\"\n", &[]),
    )
    .unwrap();
    assert!(wzi(&world.app, &["update"]).status.success());
}

#[test]
fn audit_reports_the_lock_and_refuses_one_that_hides_authority() {
    let world = world("audit", "");
    publish(&world, "kit", "1.0.0", &[], SAY);
    assert!(wzi(&world.app, &["add", "kit"]).status.success());
    let audited = wzi(&world.app, &["audit"]);
    assert!(audited.status.success(), "{}", text(&audited));
    assert!(text(&audited).contains("kit 1.0.0 (new)  required by: inventory -> kit"));
    assert!(text(&audited).contains("program identity "));
    let json = wzi(&world.app, &["audit", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&json.stdout).expect("JSON");
    assert_eq!(report["identity"].as_str().map(str::len), Some(64));

    let registry = world.registry.to_string_lossy().to_string();
    assert!(
        wzi(
            &world.app,
            &["yank", "kit", "1.0.0", "--registry", &registry]
        )
        .status
        .success()
    );
    assert!(wzi(&world.app, &["update"]).status.success());
    assert!(text(&wzi(&world.app, &["audit"])).contains("yanked kit@1.0.0"));

    let lock = lock_text(&world).unwrap();
    std::fs::write(
        world.app.join("wzi.lock"),
        lock.replace("inferred = [\"io\"]", "inferred = []"),
    )
    .unwrap();
    let stale = wzi(&world.app, &["audit"]);
    assert!(!stale.status.success());
    assert!(text(&stale).contains("lockfile-stale"), "{}", text(&stale));

    std::fs::write(world.app.join("wzi.lock"), &lock).unwrap();
    std::fs::write(
        world.app.join("wzi.toml"),
        app_file("inferred = \"deny\"\n", &[("kit", "1.0.0")]),
    )
    .unwrap();
    let denied = wzi(&world.app, &["audit"]);
    assert_eq!(denied.status.code(), Some(1), "{}", text(&denied));
    let accept = accept_command(&denied);
    assert!(run(&world, &accept).status.success());
    assert!(wzi(&world.app, &["audit"]).status.success());
}

#[test]
fn a_dependency_that_does_not_resolve_cannot_be_assessed_but_an_unchecked_root_can() {
    let world = world("unresolved", "");
    publish(
        &world,
        "kit",
        "1.0.0",
        &[],
        "pub fn bad() -> Int {
    missing_function()
}
",
    );
    let refused = wzi(&world.app, &["add", "kit"]);
    assert!(!refused.status.success());
    assert!(
        text(&refused).contains("unassessable-authority"),
        "{}",
        text(&refused)
    );
    assert!(lock_text(&world).is_none());

    publish(&world, "kit", "1.1.0", &[], SAY);
    std::fs::write(
        world.app.join("src/main.wzi"),
        "import kit.api
import nothing.else

fn main() {}
",
    )
    .unwrap();
    let added = wzi(&world.app, &["add", "kit", "--version", "1.1.0"]);
    assert!(added.status.success(), "{}", text(&added));
}
