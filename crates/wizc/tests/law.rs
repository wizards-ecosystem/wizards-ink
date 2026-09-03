use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn every_decision_is_indexed_by_the_foundation_matrix() {
    let root = root();
    let matrix = std::fs::read_to_string(root.join("docs/research/foundation-law-matrix.md"))
        .expect("foundation law matrix");
    let decisions = root.join("docs/decisions");
    let mut missing = Vec::new();
    for entry in std::fs::read_dir(decisions).expect("decision directory") {
        let name = entry.expect("decision entry").file_name();
        let name = name.to_string_lossy();
        if name.len() >= 5
            && name.as_bytes()[..4].iter().all(u8::is_ascii_digit)
            && name.ends_with(".md")
            && !matrix.contains(&format!("../decisions/{name}"))
        {
            missing.push(name.into_owned());
        }
    }
    assert!(
        missing.is_empty(),
        "decisions absent from matrix: {missing:?}"
    );
}

#[test]
fn every_matrix_row_is_complete_and_uniquely_indexed() {
    let matrix = std::fs::read_to_string(root().join("docs/research/foundation-law-matrix.md"))
        .expect("foundation law matrix");
    let mut ids = BTreeSet::new();
    let mut rows = 0;
    for line in matrix.lines().filter(|line| line.starts_with("| F")) {
        let fields: Vec<_> = line.split('|').map(str::trim).collect();
        assert_eq!(
            fields.len(),
            11,
            "matrix row has the wrong column count: {line}"
        );
        assert!(ids.insert(fields[1]), "duplicate matrix id: {}", fields[1]);
        for field in &fields[1..10] {
            assert!(!field.is_empty(), "empty matrix field: {line}");
            assert!(!field.contains("TBD"), "unsettled matrix field: {line}");
        }
        rows += 1;
    }
    assert!(
        rows >= 34,
        "foundation matrix unexpectedly shrank to {rows} rows"
    );
}

/// The research directory is the evidence trail, and a report nobody can find
/// from the index is not a trail. This is the same rule the site applies to
/// every Markdown file it stages: routed or excluded, never neither.
#[test]
fn every_research_report_is_listed_by_its_index() {
    let root = root();
    let research = root.join("docs/research");
    let index = std::fs::read_to_string(research.join("README.md")).expect("research index");
    let mut missing = Vec::new();
    for entry in std::fs::read_dir(&research).expect("research directory") {
        let name = entry.expect("research entry").file_name();
        let name = name.to_string_lossy();
        if name == "README.md" || !name.ends_with(".md") {
            continue;
        }
        if !index.contains(&format!("({name})")) {
            missing.push(name.into_owned());
        }
    }
    missing.sort();
    assert!(
        missing.is_empty(),
        "reports absent from the index: {missing:?}"
    );
}
