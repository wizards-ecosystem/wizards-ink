//! The incident drills of ADR-0192: each compromise a registry can suffer, driven the way a person meets it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Output;

use wizc::compiler_control::{CompilerLimits, CompilerProfile, CompilerRequest};
use wizc::package::{Keys, Signer, Version};
use wizir::toml::Value;

mod support;

use support::{copy_tree, text, wzi};

const SAY: &str = "pub fn say(text: String) uses io {\n    print(text)\n}\n";
const SAY_TWICE: &str = "pub fn say(text: String) uses io {\n    print(text)\n    print(text)\n}\n";
const ROOT: &str = "fn main() uses io {\n    print(\"inventory\")\n}\n";
const PUBLISHER: &str = "ed25519-seed:AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";
const SUCCESSOR: &str = "ed25519-seed:AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=";
const REGISTRY: &str = "ed25519-seed:AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM=";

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
    copy_tree(&world.registry, &mirror);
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
    copy_tree(&other, &mirror);
    std::fs::create_dir_all(world.app.join(".wzi")).unwrap();
    copy_tree(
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

fn seed(world: &World, name: &str, contents: &str) -> Seed {
    let file = world.parent.join(format!("{name}.key"));
    std::fs::write(&file, contents).expect("seed");
    Seed { file }
}

fn public(seed: &Seed) -> String {
    let contents = std::fs::read_to_string(&seed.file).expect("seed");
    Signer::parse(&contents).expect("a seed").public()
}

struct Seeds {
    publisher: Seed,
    successor: Seed,
    operator: Seed,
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

fn signed_world(label: &str, policy: &str) -> (World, Seeds) {
    let world = world(label, None, policy);
    let seeds = Seeds {
        publisher: seed(&world, "publisher", PUBLISHER),
        successor: seed(&world, "successor", SUCCESSOR),
        operator: seed(&world, "operator", REGISTRY),
    };
    configure(&world, Some(&public(&seeds.operator)), policy);
    (world, seeds)
}

fn accept(world: &World, refused: &Output) {
    let shown = text(refused);
    let line = shown
        .lines()
        .find(|line| line.trim_start().starts_with("wzi audit --acknowledge"))
        .unwrap_or_else(|| panic!("no accept command in:\n{shown}"));
    let args: Vec<&str> = line.split_whitespace().skip(1).collect();
    let accepted = wzi(&world.app, &args);
    assert!(accepted.status.success(), "{}", text(&accepted));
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

    configure(&world, None, "");
    refused_with(
        &wzi(&world.app, &["add", "kit", "--version", "1.0.0"]),
        "yanked-version",
    );
    let latest = wzi(&world.app, &["add", "kit"]);
    assert!(latest.status.success(), "{}", text(&latest));
    assert!(lock_text(&world).unwrap().contains("version = \"1.0.1\""));
}

#[test]
fn a_pinned_registry_refuses_a_missing_or_altered_signature() {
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
    let added = wzi(&world.app, &["add", "kit"]);
    assert!(added.status.success(), "{}", text(&added));
    assert!(
        lock_text(&world).unwrap().contains(&format!(
            "provenance = {{ registry = \"{}\", publisher = \"{}\"",
            public(&seeds.operator),
            public(&seeds.publisher)
        )),
        "{:?}",
        lock_text(&world)
    );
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
    accept(&world, &first);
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
        shown.contains(&format!("+publisher {}", public(&seeds.successor))),
        "{shown}"
    );
    assert!(
        shown.contains(&format!("-publisher {}", public(&seeds.publisher))),
        "{shown}"
    );
    assert_eq!(lock_text(&world), before, "a refused update writes nothing");
    accept(&world, &transfer);
    let updated = wzi(&world.app, &["update", "kit"]);
    assert!(updated.status.success(), "{}", text(&updated));
    assert!(
        lock_text(&world)
            .unwrap()
            .contains(&public(&seeds.successor))
    );
}

fn dependent_dir(
    world: &World,
    name: &str,
    version: &str,
    source: &str,
    dependencies: &str,
) -> PathBuf {
    let dir = package_dir(world, name, version, source);
    let file = dir.join("wzi.toml");
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str(dependencies);
    std::fs::write(file, text).unwrap();
    dir
}

#[test]
fn a_mirror_that_edits_a_superseded_versions_requirements_is_refused_under_a_pinned_key() {
    let (world, seeds) = signed_world("superseded", "");
    let (publisher, operator) = (Some(&seeds.publisher), Some(&seeds.operator));
    published(&world, "base", "1.0.0", SAY, publisher, operator);
    published(&world, "base", "1.1.0", SAY, publisher, None);
    let uses_base = "\n[dependencies]\nbase = { version = \"1.1.0\" }\n";
    let mid = dependent_dir(
        &world,
        "mid",
        "1.0.0",
        "import base.api\n\npub fn shout(text: String) uses io {\n    api.say(text)\n}\n",
        uses_base,
    );
    let mid = publish_to(&world.registry, &mid, publisher, operator);
    assert!(mid.status.success(), "{}", text(&mid));

    let manifest = world.app.join("wzi.toml");
    let mut app = std::fs::read_to_string(&manifest).unwrap();
    app.push_str("\n[dependencies]\nbase = { version = \"1.0.0\" }\n");
    app.push_str("mid = { version = \"1.0.0\" }\n");
    std::fs::write(&manifest, app).unwrap();
    let resolved = wzi(&world.app, &["update"]);
    assert!(resolved.status.success(), "{}", text(&resolved));
    let lock = lock_text(&world).unwrap();
    assert!(
        lock.contains("name = \"base\"\nversion = \"1.1.0\""),
        "{lock}"
    );
    assert!(
        !lock.contains("name = \"base\"\nversion = \"1.0.0\""),
        "{lock}"
    );

    std::fs::remove_file(world.app.join("wzi.lock")).unwrap();
    std::fs::remove_dir_all(world.app.join(".wzi")).unwrap();
    let mirror = world.parent.join("mirror");
    copy_tree(&world.registry, &mirror);
    let index = std::fs::read_to_string(mirror.join("index/base/versions.toml")).unwrap();
    let superseded = index
        .lines()
        .find_map(|line| line.strip_prefix("tree = \""))
        .unwrap()
        .trim_end_matches('"');
    let edited = mirror.join(format!("artifacts/{superseded}/wzi.toml"));
    let original = std::fs::read_to_string(&edited).unwrap();
    std::fs::write(
        &edited,
        format!("{original}\n[dependencies]\nmid = {{ version = \"1.0.0\" }}\n"),
    )
    .unwrap();
    registry_path(&world, "../mirror");
    refused_with(&wzi(&world.app, &["update"]), "manifest-mismatch");
    assert_eq!(lock_text(&world), None, "a refusal wrote no lock");

    std::fs::write(&edited, original).unwrap();
    let restored = wzi(&world.app, &["update"]);
    assert!(restored.status.success(), "{}", text(&restored));
    assert_eq!(lock_text(&world).unwrap(), lock);
}

#[test]
fn a_name_one_edit_from_a_held_one_is_refused_at_publish() {
    let world = world("typosquat", None, "");
    published(&world, "mailer", "1.0.0", SAY, None, None);
    for squat in ["mailar", "mai1er"] {
        refused_with(
            &publish(&world, squat, "1.0.0", SAY, None, None),
            "confusable-name",
        );
        assert!(!world.registry.join("index").join(squat).exists());
    }
    published(&world, "mailxx", "1.0.0", SAY, None, None);
}

#[test]
fn a_malicious_update_with_unchanged_authority_still_changes_the_artifact_fact() {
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
    accept(&world, &first);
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
    assert!(shown.contains("  artifacts  +tree "), "{shown}");
    for unchanged in ["declared", "inferred", "native", "provenance"] {
        assert!(
            !shown.contains(&format!("  {unchanged:<10} ")),
            "{unchanged} in:\n{shown}"
        );
    }
    assert_eq!(lock_text(&world), before, "a refused update writes nothing");

    accept(&world, &update);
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
    let error = wizc::package::publish(&cancelled, &dir, &registry, Some(&keys))
        .expect_err("a cancelled publish writes no index");
    assert_eq!(error.code(), "compiler-cancelled");
    assert!(!registry.join("index/kit/versions.toml").exists());

    let mut stopped = 0;
    for work in (0..160).step_by(4) {
        let registry = world.parent.join(format!("registry-{work}"));
        let limits = CompilerLimits {
            work,
            ..CompilerLimits::V1
        };
        let request = CompilerRequest::new(limits.validate().expect("profile"));
        let outcome = wizc::package::publish(&request, &dir, &registry, Some(&keys));
        let index = registry.join("index/kit/versions.toml");
        if outcome.is_err() {
            stopped += 1;
            assert!(
                !index.exists(),
                "the index named a version whose publish stopped (work {work})"
            );
        }
        let retry = CompilerRequest::new(CompilerProfile::default());
        wizc::package::publish(&retry, &dir, &registry, Some(&keys)).expect("a retry finishes");
        let rows = std::fs::read_to_string(&index).unwrap();
        let tree = rows
            .lines()
            .find_map(|line| line.strip_prefix("tree = \""))
            .unwrap()
            .trim_end_matches('"');
        assert!(registry.join("artifacts").join(tree).is_dir());
        assert!(registry.join("index/kit/owners.toml").is_file());
    }
    assert!(stopped > 0);
}

/// The registry stops taking writes before the tree is placed, then between the tree and the index.
#[cfg(unix)]
#[test]
fn a_publish_the_registry_stops_part_way_names_no_version_and_a_retry_finishes() {
    use std::os::unix::fs::PermissionsExt;
    let (world, seeds) = signed_world("stopped", "");
    let dir = package_dir(&world, "kit", "1.0.0", SAY);
    let first = package_dir(&world, "first", "1.0.0", SAY);
    let publish = |registry: &Path, dir: &Path| {
        publish_to(
            registry,
            dir,
            Some(&seeds.publisher),
            Some(&seeds.operator),
        )
    };
    for (stopped, placed) in [("artifacts", 1), ("index/kit", 2)] {
        let registry = world.parent.join(stopped.replace('/', "-"));
        let closed = registry.join(stopped);
        let trees = || {
            std::fs::read_dir(registry.join("artifacts"))
                .unwrap()
                .count()
        };
        let opened = publish(&registry, &first);
        assert!(opened.status.success(), "{}", text(&opened));
        std::fs::create_dir_all(&closed).unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o555)).unwrap();
        let refused = publish(&registry, &dir);
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(refused.status.code(), Some(1), "{}", text(&refused));
        assert_eq!(trees(), placed, "{stopped}: {}", text(&refused));
        let index = registry.join("index/kit/versions.toml");
        assert!(!index.exists(), "{stopped}: the index names a version");
        let retried = publish(&registry, &dir);
        assert!(retried.status.success(), "{}", text(&retried));
        assert!(index.is_file() && trees() == 2);
    }
}

#[test]
fn a_policy_that_builds_from_source_refuses_a_prebuilt_artifact() {
    let world = world("from-source", None, "build_from_source = true\n");
    published(&world, "kit", "1.0.0", SAY, None, None);
    let blob = package_dir(&world, "bin", "1.0.0", SAY);
    std::fs::write(blob.join("src/native.bin"), [0u8, 1, 2]).unwrap();
    assert!(
        publish_to(&world.registry, &blob, None, None)
            .status
            .success()
    );
    assert!(wzi(&world.app, &["add", "kit"]).status.success());
    refused_with(&wzi(&world.app, &["add", "bin"]), "prebuilt-artifact");
}

struct Release {
    name: String,
    version: String,
    yanked: bool,
    signed: bool,
    source: PathBuf,
}

fn releases(
    registry: &Path,
    sources: Option<&Path>,
    scratch: &Path,
    publisher: &str,
) -> Vec<Release> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let mut found = Vec::new();
    for entry in std::fs::read_dir(registry.join("index")).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let rows = std::fs::read_to_string(entry.path().join("versions.toml")).unwrap();
        let index = wizc::package::parse_doc(&request, "versions.toml", &rows).unwrap();
        for row in index
            .sections
            .iter()
            .filter(|section| section.name == "version")
        {
            let value = |key: &str| {
                row.entries
                    .iter()
                    .find(|entry| entry.key == key)
                    .map(|entry| &entry.value)
            };
            let field = |key: &str| match value(key) {
                Some(Value::Str(text)) => Some(text.clone()),
                _ => None,
            };
            let version = field("version").unwrap();
            let signer = field("publisher");
            assert!(
                signer.as_deref().is_none_or(|signer| signer == publisher),
                "{name} {version} is signed by a key this test does not hold"
            );
            let packaged = sources
                .map(|root| root.join(&name))
                .filter(|dir| dir.is_dir());
            let from =
                packaged.unwrap_or_else(|| registry.join("artifacts").join(field("tree").unwrap()));
            let source = scratch.join(format!("{name}-{version}"));
            copy_tree(&from, &source);
            found.push(Release {
                name: name.clone(),
                version,
                yanked: value("yanked") == Some(&Value::Bool(true)),
                signed: signer.is_some(),
                source,
            });
        }
    }
    found.sort_by_key(|release| (release.name.clone(), Version::parse(&release.version)));
    found
}

fn republish(registry: &Path, sources: Option<&Path>, keys: &Keys<'_>, label: &str) {
    let scratch =
        std::env::temp_dir().join(format!("wizzy-republish-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let held = releases(registry, sources, &scratch, &keys.publisher.public());
    std::fs::remove_dir_all(registry.join("index")).unwrap();
    std::fs::remove_dir_all(registry.join("artifacts")).unwrap();
    let request = CompilerRequest::new(CompilerProfile::default());
    for release in &held {
        let signing = release.signed.then_some(keys);
        wizc::package::publish(&request, &release.source, registry, signing)
            .unwrap_or_else(|error| panic!("{} {}: {error:?}", release.name, release.version));
        if release.yanked {
            let version = Version::parse(&release.version).expect("a version");
            wizc::package::yank(&request, registry, &release.name, version, false).expect("yanked");
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
#[ignore = "rewrites the committed registries in place; run with WIZZY_BLESS=1 and --ignored"]
fn republish_the_committed_registries() {
    // The soak job runs every ignored test, so without the variable this does nothing.
    if std::env::var("WIZZY_BLESS").as_deref() != Ok("1") {
        return;
    }
    let publisher = Signer::parse(PUBLISHER).expect("a seed");
    let operator = Signer::parse(REGISTRY).expect("a seed");
    let keys = Keys {
        publisher: &publisher,
        registry: Some(&operator),
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let interop = root.join("../../evals/package-interop");
    republish(
        &interop.join("registry"),
        Some(&interop.join("packages")),
        &keys,
        "interop",
    );
    republish(
        &root.join("../wizc/tests/fixtures/packages/registry"),
        None,
        &keys,
        "packages",
    );
}
