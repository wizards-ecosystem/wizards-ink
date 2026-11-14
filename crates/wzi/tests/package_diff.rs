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
