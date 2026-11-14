use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

fn corpus(target: &str) -> BTreeMap<String, Vec<u8>> {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("corpus")
        .join(target);
    std::fs::read_dir(&directory)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", directory.display()))
        .map(|entry| {
            let entry = entry.expect("corpus entry");
            let name = entry
                .file_name()
                .into_string()
                .expect("seed names are UTF-8");
            let bytes = std::fs::read(entry.path()).expect("corpus seed");
            (name, bytes)
        })
        .collect()
}

fn bytes<'corpus>(corpus: &'corpus BTreeMap<String, Vec<u8>>, name: &str) -> &'corpus [u8] {
    corpus
        .get(name)
        .unwrap_or_else(|| panic!("missing seed {name}"))
}

#[test]
fn backend_seeds_select_every_generator_statement_shape() {
    let corpus = corpus("backend_differential");
    assert_eq!(corpus.len(), 7);
    let selectors: BTreeSet<_> = corpus
        .iter()
        .map(|(name, seed)| {
            assert_eq!(seed.len(), 1, "backend seed {name} must be one choice byte");
            assert!(super::generated_source(seed).is_some());
            seed[0] % 8
        })
        .collect();
    assert_eq!(selectors, BTreeSet::from([0, 2, 3, 4, 5, 6, 7]));
}

#[test]
fn package_seeds_hold_the_parser_and_resolver_invariants() {
    let files = corpus("package_file_parser");
    assert_eq!(files.len(), 6);
    let request = wizc::compiler_control::CompilerRequest::new(
        wizc::compiler_control::CompilerProfile::default(),
    );
    for (name, seed) in &files {
        super::check_package_file(seed);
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
    let universes = corpus("package_resolver");
    assert_eq!(universes.len(), 4);
    for seed in universes.values() {
        super::check_package_resolution(seed);
    }
}
