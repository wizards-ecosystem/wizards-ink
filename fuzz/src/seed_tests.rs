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
fn bytecode_seeds_are_valid_canonical_images() {
    let corpus = corpus("bytecode_validator");
    assert_eq!(corpus.len(), 4);
    for (name, bytes) in corpus {
        let image = wizrt::decode(&bytes)
            .unwrap_or_else(|error| panic!("bytecode seed {name} does not decode: {error}"));
        image
            .validate()
            .unwrap_or_else(|error| panic!("bytecode seed {name} is invalid: {error}"));
        assert_eq!(
            wizrt::encode(&image).expect("validated image encodes"),
            bytes,
            "bytecode seed {name} is not canonical"
        );
    }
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
fn rollback_seeds_cover_cancelled_and_budget_boundaries() {
    let corpus = corpus("checker_rollback");
    assert_eq!(corpus.len(), 7);
    let work = |name| {
        let seed = bytes(&corpus, name);
        u16::from_le_bytes(seed[..2].try_into().expect("two-byte work header"))
    };
    assert_eq!(work("cancelled"), 1);
    assert_eq!(work("zero-work"), 0);
    assert_eq!(work("partial-work"), 64);
    for name in [
        "interface-conformance",
        "recovery",
        "success-change",
        "success-unchanged",
    ] {
        assert_eq!(work(name), u16::MAX - 1);
    }
}

#[test]
fn budget_seeds_cover_distinct_profiles_and_source_presence() {
    let corpus = corpus("compiler_budgets");
    assert_eq!(corpus.len(), 7);
    let choices = |name| {
        let seed = bytes(&corpus, name);
        seed[..9]
            .iter()
            .map(|choice| choice % 6)
            .collect::<Vec<_>>()
    };
    assert_eq!(choices("max-empty-source"), [5; 9]);
    assert_eq!(bytes(&corpus, "max-empty-source").len(), 9);
    assert_eq!(choices("max-profile"), [5; 9]);
    assert!(bytes(&corpus, "max-profile").len() > 9);
    assert_eq!(choices("recovery-profile"), [5; 9]);
    assert_eq!(choices("interface-conformance"), [5; 9]);
    assert_eq!(choices("zero-profile"), [0; 9]);
    assert_eq!(
        choices("mixed-structural-limits"),
        [5, 5, 1, 2, 3, 5, 5, 4, 5]
    );
    assert_eq!(
        choices("tight-materialization"),
        [5, 5, 5, 5, 5, 3, 3, 3, 3]
    );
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
