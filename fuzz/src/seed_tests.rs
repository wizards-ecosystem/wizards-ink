use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The inputs kept under `kind/target`, by their path below it; a dot file only keeps a directory in Git.
fn inputs(kind: &str, target: &str) -> BTreeMap<String, Vec<u8>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(kind)
        .join(target);
    let mut found = BTreeMap::new();
    let mut pending = vec![root.clone()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", directory.display()))
        {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if !path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('.'))
            {
                let name = path
                    .strip_prefix(&root)
                    .expect("below its root")
                    .display()
                    .to_string();
                found.insert(name, std::fs::read(&path).expect("a kept input"));
            }
        }
    }
    found
}

/// A target's seeds: the kept corpus, or for `wirm_image` the images this toolchain makes.
fn corpus(target: &str) -> BTreeMap<String, Vec<u8>> {
    if target == "wirm_image" {
        return super::image_seeds().into_iter().collect();
    }
    inputs("corpus", target)
}

/// The `[[bin]]` targets the crate's manifest declares.
fn targets() -> Vec<String> {
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .expect("the fuzz manifest");
    let mut targets = Vec::new();
    let mut in_bin = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            in_bin = line == "[[bin]]";
        } else if in_bin && let Some(name) = line.strip_prefix("name = ") {
            targets.push(name.trim_matches('"').to_string());
        }
    }
    targets
}

/// Every retained seed and every regression input of every fuzz target holds that target's invariant, on every
/// change and not only in the nightly campaign.
#[test]
fn every_target_holds_its_invariant_on_its_seeds_and_regressions() {
    let targets = targets();
    assert!(
        !targets.is_empty(),
        "the fuzz manifest declares its targets"
    );
    for target in &targets {
        let check = super::target(target)
            .unwrap_or_else(|| panic!("fuzz target {target} has no invariant in the library"));
        let seeds = corpus(target);
        assert!(!seeds.is_empty(), "fuzz target {target} keeps no seed");
        for (kind, inputs) in [
            ("corpus", seeds),
            ("regressions", inputs("regressions", target)),
        ] {
            for (name, data) in &inputs {
                let held = std::panic::catch_unwind(|| check(data));
                assert!(
                    held.is_ok(),
                    "{kind}/{target}/{name} breaks the invariant of {target}"
                );
            }
        }
    }
}

fn bytes<'corpus>(corpus: &'corpus BTreeMap<String, Vec<u8>>, name: &str) -> &'corpus [u8] {
    corpus
        .get(name)
        .unwrap_or_else(|| panic!("missing seed {name}"))
}

#[test]
fn package_seeds_are_documents_and_an_unknown_key_is_refused() {
    let files = corpus("package_file_parser");
    let request = wizc::compiler_control::CompilerRequest::new(
        wizc::compiler_control::CompilerProfile::default(),
    );
    for (name, seed) in &files {
        let text = String::from_utf8_lossy(seed);
        let doc = wizc::package::parse_doc(&request, name, &text);
        assert!(
            doc.is_ok(),
            "package seed {name} is a document: {:?}",
            doc.err()
        );
    }
    let refused = wizc::package::parse_package_file(
        &request,
        "wzi.toml",
        &String::from_utf8_lossy(bytes(&files, "unknown-field.toml")),
        true,
    )
    .expect_err("the unknown key is refused");
    assert_eq!(refused.code(), "unknown-package-field");
}
