//! The incident drills of ADR-0192: each compromise a registry can suffer, driven the way a person meets it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use wizc::compiler_control::{CompilerLimits, CompilerProfile, CompilerRequest};
use wizc::package::{Keys, Signer};

const SAY: &str = "pub fn say(text: String) uses io {\n    print(text)\n}\n";
const SAY_TWICE: &str = "pub fn say(text: String) uses io {\n    print(text)\n    print(text)\n}\n";
const ROOT: &str = "fn main() uses io {\n    print(\"inventory\")\n}\n";
const PUBLISHER: &str = "ed25519-seed:AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";
const SUCCESSOR: &str = "ed25519-seed:AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=";
const REGISTRY: &str = "ed25519-seed:AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM=";
const IMPOSTOR: &str = "ed25519-seed:BAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQ=";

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
    public: String,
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

fn seed(world: &World, name: &str, contents: &str) -> Seed {
    let file = world.parent.join(format!("{name}.key"));
    std::fs::write(&file, contents).expect("seed");
    let public = Signer::parse(contents).expect("a seed").public();
    Seed { file, public }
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

fn configure(world: &World, registry_key: Option<&str>, policy: &str) {
    std::fs::write(
        world.app.join("wzi.toml"),
        package_file(registry_key, policy),
    )
    .expect("policy");
    let _ = std::fs::remove_file(world.app.join("wzi.lock"));
    let _ = std::fs::remove_dir_all(world.app.join(".wzi"));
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

fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, into: &mut Vec<(String, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).expect("directory").flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, into);
            } else {
                let name = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .to_string();
                into.push((name, std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, dir, &mut files);
    files.sort();
    files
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

fn refused_with(output: &Output, code: &str) {
    assert!(!output.status.success(), "{}", text(output));
    assert!(text(output).contains(code), "{code} in:\n{}", text(output));
}

#[test]
fn a_yank_never_introduces_and_a_locked_version_still_builds() {
    let world = world("yank", None, "");
    published(&world, "kit", "1.0.0", SAY, None, None);
    published(&world, "kit", "1.0.1", SAY, None, None);
    let added = wzi(&world.app, &["add", "kit", "--version", "1.0.0"]);
    assert!(added.status.success(), "{}", text(&added));

    let registry = path_text(&world.registry);
    let yanked = wzi(
        &world.app,
        &["yank", "kit", "1.0.0", "--registry", &registry],
    );
    assert!(yanked.status.success(), "{}", text(&yanked));
    let updated = wzi(&world.app, &["update"]);
    assert!(updated.status.success(), "{}", text(&updated));
    assert!(text(&wzi(&world.app, &["audit"])).contains("yanked kit@1.0.0"));

    let _ = std::fs::remove_file(world.app.join("wzi.lock"));
    refused_with(
        &wzi(&world.app, &["add", "kit", "--version", "1.0.0"]),
        "yanked-version",
    );
    let latest = wzi(&world.app, &["add", "kit"]);
    assert!(latest.status.success(), "{}", text(&latest));
    assert!(lock_text(&world).unwrap().contains("version = \"1.0.1\""));

    let before = snapshot(&world.registry);
    refused_with(
        &wzi(
            &world.app,
            &["yank", "kit", "9.9.9", "--registry", &registry],
        ),
        "unknown-version",
    );
    assert_eq!(snapshot(&world.registry), before);
}

struct Seeds {
    publisher: Seed,
    successor: Seed,
    operator: Seed,
}

fn signed_world(label: &str, policy: &str) -> (World, Seeds) {
    let world = world(label, None, policy);
    let seeds = Seeds {
        publisher: seed(&world, "publisher", PUBLISHER),
        successor: seed(&world, "successor", SUCCESSOR),
        operator: seed(&world, "operator", REGISTRY),
    };
    configure(&world, Some(&seeds.operator.public), policy);
    (world, seeds)
}

fn append_policy(world: &World, line: &str) {
    let path = world.app.join("wzi.toml");
    let mut file = std::fs::read_to_string(&path).expect("package file");
    let _ = write!(file, "\n[policy]\n{line}\n");
    std::fs::write(path, file).expect("policy");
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
fn a_pinned_registry_key_records_who_published_and_policy_can_require_it() {
    let (world, seeds) = signed_world("provenance", "require_provenance = \"signed\"\n");
    published(
        &world,
        "kit",
        "1.0.0",
        SAY,
        Some(&seeds.publisher),
        Some(&seeds.operator),
    );
    let added = wzi(&world.app, &["add", "kit"]);
    assert!(added.status.success(), "{}", text(&added));
    let shown = text(&added);
    assert!(
        shown.contains(&format!("+registry-key {}", seeds.operator.public)),
        "{shown}"
    );
    assert!(
        shown.contains(&format!("+publisher {}", seeds.publisher.public)),
        "{shown}"
    );
    let lock = lock_text(&world).unwrap();
    assert!(
        lock.contains(&format!(
            "provenance = {{ registry = \"{}\", publisher = \"{}\"",
            seeds.operator.public, seeds.publisher.public
        )),
        "{lock}"
    );
    assert!(wzi(&world.app, &["audit"]).status.success());

    let forged = lock.replace(&seeds.publisher.public, &seeds.successor.public);
    std::fs::write(world.app.join("wzi.lock"), forged).unwrap();
    refused_with(&wzi(&world.app, &["audit"]), "signature-invalid");

    let toml = std::fs::read_to_string(world.app.join("wzi.toml")).unwrap();
    std::fs::write(
        world.app.join("wzi.toml"),
        toml.replace(&seeds.operator.public, &seeds.successor.public),
    )
    .unwrap();
    std::fs::write(world.app.join("wzi.lock"), &lock).unwrap();
    refused_with(&wzi(&world.app, &["--offline", "audit"]), "lockfile-stale");

    configure(&world, None, "require_provenance = \"signed\"\n");
    refused_with(&wzi(&world.app, &["add", "kit"]), "provenance-required");
    configure(&world, None, "");
    assert!(wzi(&world.app, &["add", "kit"]).status.success());
    assert!(!lock_text(&world).unwrap().contains("provenance ="));
}

#[test]
fn a_pinned_registry_refuses_what_it_cannot_verify() {
    let (world, seeds) = signed_world("unverified", "");
    published(&world, "plain", "1.0.0", SAY, None, None);
    refused_with(&wzi(&world.app, &["add", "plain"]), "owners-missing");

    published(
        &world,
        "kit",
        "1.0.0",
        SAY,
        Some(&seeds.publisher),
        Some(&seeds.operator),
    );
    let index = world.registry.join("index/kit/versions.toml");
    let rows = std::fs::read_to_string(&index).unwrap();
    let signature = rows
        .lines()
        .find_map(|line| line.strip_prefix("signature = \""))
        .unwrap()
        .trim_end_matches('"')
        .to_string();
    let mut flipped = signature.clone().into_bytes();
    flipped[10] = if flipped[10] == b'A' { b'B' } else { b'A' };
    std::fs::write(
        &index,
        rows.replace(&signature, &String::from_utf8(flipped).unwrap()),
    )
    .unwrap();
    refused_with(&wzi(&world.app, &["add", "kit"]), "signature-invalid");
    std::fs::write(&index, &rows).unwrap();
    assert!(wzi(&world.app, &["add", "kit"]).status.success());

    let stripped = rows
        .lines()
        .filter(|line| !line.starts_with("publisher") && !line.starts_with("signature"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&index, stripped).unwrap();
    refused_with(&wzi(&world.app, &["update"]), "unsigned-release");
}

#[test]
fn the_policy_keys_are_validated_and_each_bounds_the_graph() {
    let world = world("policy-keys", None, "");
    for (line, code) in [
        ("require_provenance = \"maybe\"", "invalid-package-field"),
        ("max_evidence = \"loud\"", "invalid-package-field"),
        ("build_from_source = \"yes\"", "invalid-package-field"),
        ("licence = \"mit\"", "unknown-package-field"),
    ] {
        configure(&world, None, &format!("{line}\n"));
        refused_with(&wzi(&world.app, &["update"]), code);
    }

    published(&world, "kit", "1.0.0", SAY, None, None);
    let blob = package_dir(&world, "bin", "1.0.0", SAY);
    std::fs::write(blob.join("src/native.bin"), [0u8, 1, 2]).unwrap();
    assert!(
        publish_to(&world.registry, &blob, None, None)
            .status
            .success()
    );

    configure(&world, None, "build_from_source = true\n");
    assert!(wzi(&world.app, &["add", "kit"]).status.success());
    refused_with(&wzi(&world.app, &["add", "bin"]), "prebuilt-artifact");
    configure(&world, None, "build_from_source = false\n");
    assert!(wzi(&world.app, &["add", "bin"]).status.success());

    configure(&world, None, "");
    assert!(wzi(&world.app, &["add", "kit"]).status.success());
    let lock = lock_text(&world).unwrap();
    assert!(lock.contains("native = []"));
    std::fs::write(
        world.app.join("wzi.lock"),
        lock.replace("native = []", "native = [\"trusted-native\"]"),
    )
    .unwrap();
    append_policy(&world, "max_evidence = \"component-enforced\"");
    refused_with(&wzi(&world.app, &["audit"]), "evidence-exceeds-policy");
    let tolerated = std::fs::read_to_string(world.app.join("wzi.toml"))
        .unwrap()
        .replace("component-enforced", "trusted-native");
    std::fs::write(world.app.join("wzi.toml"), tolerated).unwrap();
    refused_with(&wzi(&world.app, &["audit"]), "lockfile-stale");
}

fn publish_forged(registry: &Path, seeds: &Seed) {
    let dir = registry.with_extension("source");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("wzi.toml"),
        "[package]\nname = \"kit\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("src/api.wzi"), SAY).unwrap();
    let output = publish_to(registry, &dir, Some(seeds), Some(seeds));
    assert!(output.status.success(), "{}", text(&output));
}

#[test]
fn a_namespace_transfer_is_a_provenance_change_that_needs_an_acknowledgment() {
    let (world, seeds) = signed_world("transfer", "provenance = \"deny\"\n");
    published(
        &world,
        "kit",
        "1.0.0",
        SAY,
        Some(&seeds.publisher),
        Some(&seeds.operator),
    );
    let first = wzi(&world.app, &["add", "kit"]);
    assert_eq!(first.status.code(), Some(1), "{}", text(&first));
    assert!(run(&world, &accept_command(&first)).status.success());
    let added = wzi(&world.app, &["add", "kit"]);
    assert!(added.status.success(), "{}", text(&added));

    published(
        &world,
        "kit",
        "1.1.0",
        SAY,
        Some(&seeds.successor),
        Some(&seeds.operator),
    );
    let before = lock_text(&world);
    let transfer = wzi(&world.app, &["update", "kit"]);
    assert_eq!(transfer.status.code(), Some(1), "{}", text(&transfer));
    let shown = text(&transfer);
    assert!(
        shown.contains(&format!("+publisher {}", seeds.successor.public)),
        "{shown}"
    );
    assert!(
        shown.contains(&format!("-publisher {}", seeds.publisher.public)),
        "{shown}"
    );
    assert_eq!(lock_text(&world), before, "a refused update writes nothing");
    let command = accept_command(&transfer);
    assert_eq!(command[3], "provenance");
    assert!(run(&world, &command).status.success());
    let updated = wzi(&world.app, &["update", "kit"]);
    assert!(updated.status.success(), "{}", text(&updated));
    assert!(lock_text(&world).unwrap().contains(&seeds.successor.public));

    let listed = snapshot(&world.registry);
    let impostor = seed(&world, "impostor", IMPOSTOR);
    refused_with(
        &publish(&world, "kit", "1.2.0", SAY, Some(&impostor), None),
        "owner-not-listed",
    );
    refused_with(
        &publish(
            &world,
            "kit",
            "1.2.0",
            SAY,
            Some(&impostor),
            Some(&impostor),
        ),
        "registry-key-mismatch",
    );
    assert_eq!(
        snapshot(&world.registry),
        listed,
        "a refused publish writes nothing"
    );

    publish_forged(&world.parent.join("forged"), &impostor);
    registry_path(&world, "../forged");
    refused_with(&wzi(&world.app, &["update"]), "owners-signature-invalid");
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

#[test]
fn a_name_one_edit_from_a_held_one_is_refused_at_publish_and_warned_at_add() {
    let world = world("typosquat", None, "");
    published(&world, "mailer", "1.0.0", SAY, None, None);
    let held = snapshot(&world.registry);
    for squat in [
        "mailar", "mailr", "maailer", "mialer", "mailers", "Mailer", "mai1er", "ma_iler",
    ] {
        refused_with(
            &publish(&world, squat, "1.0.0", SAY, None, None),
            "confusable-name",
        );
    }
    assert_eq!(
        snapshot(&world.registry),
        held,
        "a refused publish writes nothing"
    );
    published(&world, "mailxx", "1.0.0", SAY, None, None);

    let neighbour = world.parent.join("neighbour");
    std::fs::create_dir_all(&neighbour).unwrap();
    let dir = package_dir(&world, "mailar", "1.0.0", SAY);
    assert!(publish_to(&neighbour, &dir, None, None).status.success());
    copy_dir(
        &neighbour.join("index/mailar"),
        &world.registry.join("index/mailar"),
    );
    copy_dir(
        &neighbour.join("artifacts"),
        &world.registry.join("artifacts"),
    );

    let added = wzi(&world.app, &["add", "mailar"]);
    assert!(added.status.success(), "{}", text(&added));
    let warned = String::from_utf8_lossy(&added.stderr);
    assert!(
        warned.contains("warning[near-name]") && warned.contains("`mailer`"),
        "{warned}"
    );
    let quiet = wzi(&world.app, &["add", "mailxx"]);
    assert!(quiet.status.success(), "{}", text(&quiet));
    assert!(!String::from_utf8_lossy(&quiet.stderr).contains("near-name"));
}

#[test]
fn a_malicious_update_with_unchanged_authority_still_changes_facts_five_and_six() {
    let (world, seeds) = signed_world("malicious", "artifacts = \"deny\"\n");
    published(
        &world,
        "kit",
        "1.0.0",
        SAY,
        Some(&seeds.publisher),
        Some(&seeds.operator),
    );
    let first = wzi(&world.app, &["add", "kit"]);
    assert_eq!(first.status.code(), Some(1), "{}", text(&first));
    assert!(run(&world, &accept_command(&first)).status.success());
    assert!(wzi(&world.app, &["add", "kit"]).status.success());

    published(
        &world,
        "kit",
        "1.0.1",
        SAY_TWICE,
        Some(&seeds.publisher),
        None,
    );
    let before = lock_text(&world);
    let update = wzi(&world.app, &["update", "kit"]);
    assert_eq!(update.status.code(), Some(1), "{}", text(&update));
    let shown = text(&update);
    assert!(shown.contains("kit 1.0.1 (was 1.0.0)"), "{shown}");
    assert!(shown.contains("  artifacts  +tree "), "{shown}");
    assert!(shown.contains("-tree "), "{shown}");
    for unchanged in ["declared", "inferred", "native", "provenance"] {
        assert!(
            !shown.contains(&format!("  {unchanged:<10} ")),
            "{unchanged} in:\n{shown}"
        );
    }
    assert!(shown.contains("unchanged permissions never imply benign behavior"));
    assert_eq!(lock_text(&world), before, "a refused update writes nothing");

    assert!(run(&world, &accept_command(&update)).status.success());
    let accepted = wzi(&world.app, &["update", "kit"]);
    assert!(accepted.status.success(), "{}", text(&accepted));
    assert!(lock_text(&world).unwrap().contains("version = \"1.0.1\""));
}

#[test]
fn an_interrupted_publish_leaves_an_index_that_never_names_a_missing_tree() {
    let world = world("interrupted", None, "");
    let publisher = Signer::parse(PUBLISHER).expect("a seed");
    let operator = Signer::parse(REGISTRY).expect("a seed");
    let keys = Keys {
        publisher: &publisher,
        registry: Some(&operator),
    };
    let dir = package_dir(&world, "kit", "1.0.0", SAY);

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    let registry = world.parent.join("registry-cancelled");
    let error = wizc::package::publish_signed(&cancelled, &dir, &registry, &keys)
        .expect_err("a cancelled publish writes no index");
    assert_eq!(error.code(), "compiler-cancelled");
    assert!(!registry.join("index/kit/versions.toml").exists());

    let mut stopped = 0;
    for work in 0..160 {
        let registry = world.parent.join(format!("registry-{work}"));
        let limits = CompilerLimits {
            work,
            ..CompilerLimits::V1
        };
        let request = CompilerRequest::new(limits.validate().expect("profile"));
        let outcome = wizc::package::publish_signed(&request, &dir, &registry, &keys);
        let index = registry.join("index/kit/versions.toml");
        if outcome.is_err() {
            stopped += 1;
            assert!(
                !index.exists(),
                "the index named a version whose publish stopped (work {work})"
            );
        }
        if index.exists() {
            let rows = std::fs::read_to_string(&index).unwrap();
            let tree = rows
                .lines()
                .find_map(|line| line.strip_prefix("tree = \""))
                .unwrap()
                .trim_end_matches('"');
            assert!(registry.join("artifacts").join(tree).is_dir());
            assert!(registry.join("index/kit/owners.toml").is_file());
        }
        let artifacts = std::fs::read_dir(registry.join("artifacts"));
        assert!(
            artifacts.map_or(true, |entries| entries
                .flatten()
                .all(|entry| !entry.file_name().to_string_lossy().starts_with('.'))),
            "a partial artifact survived (work {work})"
        );
        let retry = CompilerRequest::new(CompilerProfile::default());
        wizc::package::publish_signed(&retry, &dir, &registry, &keys).expect("a retry finishes");
        assert!(index.is_file() && registry.join("index/kit/owners.toml").is_file());
    }
    assert!(stopped > 0);
}

#[test]
fn a_key_file_is_validated_and_never_echoed() {
    let world = world("key-file", None, "");
    let dir = package_dir(&world, "kit", "1.0.0", SAY);
    let bad = world.parent.join("bad.key");
    std::fs::write(&bad, "ed25519-seed:topsecretvalue").unwrap();
    let registry = path_text(&world.registry);
    let bad_path = path_text(&bad);
    let refused = wzi(
        &dir,
        &["publish", "--registry", &registry, "--key", &bad_path],
    );
    refused_with(&refused, "invalid-key");
    assert!(!text(&refused).contains("topsecretvalue"));
    let lonely = wzi(
        &dir,
        &[
            "publish",
            "--registry",
            &registry,
            "--registry-key",
            &bad_path,
        ],
    );
    assert!(!lonely.status.success());
    assert!(!world.registry.join("index").exists());
}

#[test]
fn a_new_key_is_random_owner_only_usable_and_never_replaced() {
    let world = world("new-key", None, "");
    let file = world.parent.join("fresh.key");
    let path = path_text(&file);
    let made = wzi(&world.parent, &["key", &path]);
    assert!(made.status.success(), "{}", text(&made));
    let contents = std::fs::read_to_string(&file).unwrap();
    let public = Signer::parse(&contents).expect("a seed").public();
    assert!(text(&made).contains(&public), "{}", text(&made));
    assert!(!text(&made).contains(contents.trim()));
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions())
            & 0o777,
        0o600
    );
    let other = world.parent.join("other.key");
    wzi(&world.parent, &["key", &path_text(&other)]);
    assert_ne!(std::fs::read_to_string(&other).unwrap(), contents);

    let again = wzi(&world.parent, &["key", &path]);
    refused_with(&again, "cannot-write-key");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), contents);
}
