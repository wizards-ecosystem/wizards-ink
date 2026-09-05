use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn matrix_rows(prefix: &str) -> Vec<Vec<String>> {
    std::fs::read_to_string(root().join("docs/design/interactions.md"))
        .expect("interaction matrix")
        .lines()
        .filter(|line| line.starts_with(prefix))
        .map(|line| {
            line.trim_matches('|')
                .split('|')
                .map(str::trim)
                .map(str::to_owned)
                .collect()
        })
        .collect()
}

#[test]
fn failure_domains_have_one_meaning() {
    let rows = matrix_rows("| FD-");
    let mut ids = BTreeSet::new();
    for row in &rows {
        assert_eq!(row.len(), 7, "failure row has the wrong shape: {row:?}");
        assert!(ids.insert(&row[0]), "duplicate failure row: {}", row[0]);
        assert!(row.iter().all(|field| !field.is_empty()));
        assert!(row.iter().all(|field| !field.contains("TBD")));
    }
    assert_eq!(rows.len(), 16, "the failure-domain table must have 16 rows");
}

#[test]
fn mandatory_interactions_are_total() {
    let rows = matrix_rows("| IX-");
    let mut ids = BTreeSet::new();
    let classes = [
        "Prevention",
        "Defined behavior",
        "Trust boundary",
        "Explicit trust boundary",
    ];
    for row in &rows {
        assert_eq!(row.len(), 5, "interaction row has the wrong shape: {row:?}");
        assert!(ids.insert(&row[0]), "duplicate interaction row: {}", row[0]);
        assert!(classes.contains(&row[2].as_str()), "unknown class: {row:?}");
        assert!(row.iter().all(|field| !field.is_empty()));
        assert!(row.iter().all(|field| !field.contains("TBD")));
    }
    assert_eq!(rows.len(), 8, "the interaction matrix must have 8 rows");
}
