//! The incident drills of ADR-0192: each compromise a registry can suffer, driven the way a person meets it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SAY: &str = "pub fn say(text: String) uses io {\n    print(text)\n}\n";
const SAY_TWICE: &str = "pub fn say(text: String) uses io {\n    print(text)\n    print(text)\n}\n";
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

struct Seed {
    file: PathBuf,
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

fn path_text(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

fn package_file(registry_key: Option<&str>, policy: &str) -> String {
    let mut file =
        "[package]\nname = \"inventory\"\nversion = \"0.3.0\"\n\n[registries]\n".to_string();
    match registry_key {
        Some(key) => {
            let _ = writeln!(file, "main = {{ path = \"../registry\", key = \"{key}\" }}");
        }
        None => file.push_str("main = { path = \"../registry\" }\n"),
    }
    if !policy.is_empty() {
        let _ = write!(file, "\n[policy]\n{policy}");
    }
    file
}

fn world(label: &str, registry_key: Option<&str>, policy: &str) -> World {
    let parent =
        std::env::temp_dir().join(format!("wizzy-wzi-supply-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    let (registry, app) = (parent.join("registry"), parent.join("app"));
    std::fs::create_dir_all(app.join("src")).expect("app");
    std::fs::create_dir_all(&registry).expect("registry");
    std::fs::write(app.join("wzi.toml"), package_file(registry_key, policy)).expect("package file");
    std::fs::write(app.join("src/main.wzi"), ROOT).expect("main");
    World {
        parent,
        registry,
        app,
    }
}

fn package_dir(world: &World, name: &str, version: &str, source: &str) -> PathBuf {
    let dir = world.parent.join(format!("source-{name}-{version}"));
    std::fs::create_dir_all(dir.join("src")).expect("source");
    std::fs::write(
        dir.join("wzi.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\n"),
    )
    .expect("package file");
    std::fs::write(dir.join("src/api.wzi"), source).expect("module");
    dir
}

fn publish_to(
    registry: &Path,
    dir: &Path,
    publisher: Option<&Seed>,
    operator: Option<&Seed>,
) -> Output {
    let registry = path_text(registry);
    let mut args = vec!["publish", "--registry", registry.as_str()];
    let (key, registry_key);
    if let Some(publisher) = publisher {
        key = path_text(&publisher.file);
        args.extend(["--key", key.as_str()]);
    }
    if let Some(operator) = operator {
        registry_key = path_text(&operator.file);
        args.extend(["--registry-key", registry_key.as_str()]);
    }
    wzi(dir, &args)
}

fn publish(
    world: &World,
    name: &str,
    version: &str,
    source: &str,
    publisher: Option<&Seed>,
    operator: Option<&Seed>,
) -> Output {
    let dir = package_dir(world, name, version, source);
    publish_to(&world.registry, &dir, publisher, operator)
}

fn published(
    world: &World,
    name: &str,
    version: &str,
    source: &str,
    publisher: Option<&Seed>,
    operator: Option<&Seed>,
) {
    let output = publish(world, name, version, source, publisher, operator);
    assert!(output.status.success(), "{}", text(&output));
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("directory");
    for entry in std::fs::read_dir(from).expect("directory").flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

fn lock_text(world: &World) -> Option<String> {
    std::fs::read_to_string(world.app.join("wzi.lock")).ok()
}

fn refused_with(output: &Output, code: &str) {
    assert!(!output.status.success(), "{}", text(output));
    assert!(text(output).contains(code), "{code} in:\n{}", text(output));
}

fn locked_tree(world: &World) -> String {
    let lock = lock_text(world).expect("a lock");
    let line = lock
        .lines()
        .find(|line| line.starts_with("tree = \""))
        .expect("a tree");
    line["tree = \"".len()..line.len() - 1].to_string()
}

fn registry_path(world: &World, to: &str) {
    let path = world.app.join("wzi.toml");
    let toml = std::fs::read_to_string(&path).unwrap();
    let from = if toml.contains("../mirror\"") {
        "../mirror"
    } else if toml.contains("../forged\"") {
        "../forged"
    } else {
        "../registry"
    };
    std::fs::write(path, toml.replace(from, to)).unwrap();
}

#[test]
fn a_mirror_that_serves_other_bytes_is_an_artifact_mismatch() {
    let world = world("mirror", None, "");
    published(&world, "kit", "1.0.0", SAY, None, None);
    assert!(wzi(&world.app, &["add", "kit"]).status.success());
    let lock = lock_text(&world);
    let tree = locked_tree(&world);
    assert!(wzi(&world.app, &["audit"]).status.success());

    let mirror = world.parent.join("mirror");
    copy_dir(&world.registry, &mirror);
    let swapped = format!("{SAY}// swapped\n");
    std::fs::write(
        mirror.join(format!("artifacts/{tree}/src/api.wzi")),
        &swapped,
    )
    .unwrap();
    std::fs::remove_dir_all(world.app.join(".wzi")).unwrap();
    registry_path(&world, "../mirror");
    refused_with(&wzi(&world.app, &["audit"]), "artifact-mismatch");

    std::fs::remove_dir_all(&mirror).unwrap();
    let other = world.parent.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let dir = package_dir(&world, "kit", "1.0.0", SAY_TWICE);
    assert!(publish_to(&other, &dir, None, None).status.success());
    copy_dir(&other, &mirror);
    std::fs::create_dir_all(world.app.join(".wzi")).unwrap();
    copy_dir(
        &world.registry.join(format!("artifacts/{tree}")),
        &world.app.join(format!(".wzi/cache/{tree}")),
    );
    refused_with(&wzi(&world.app, &["audit"]), "artifact-mismatch");

    registry_path(&world, "../registry");
    let cached = world.app.join(format!(".wzi/cache/{tree}/src/api.wzi"));
    std::fs::write(&cached, &swapped).unwrap();
    refused_with(&wzi(&world.app, &["audit"]), "artifact-mismatch");
    std::fs::write(&cached, SAY).unwrap();
    assert!(wzi(&world.app, &["audit"]).status.success());
    assert_eq!(lock_text(&world), lock, "no refusal rewrote the lock");
}
