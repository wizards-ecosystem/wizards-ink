//! The install diff, driven the way a person drives it: policy, acknowledgment and audit.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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
