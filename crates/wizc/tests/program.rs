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

/// A heading's anchor the way GitHub and the site derive it: lowercase,
/// punctuation dropped, spaces to hyphens.
fn slug(heading: &str) -> String {
    let mut out = String::new();
    for ch in heading.trim().chars() {
        if ch == ' ' {
            out.push('-');
        } else if ch.is_alphanumeric() || ch == '-' || ch == '_' {
            out.extend(ch.to_lowercase());
        }
    }
    out
}

/// The pages that may link into the readiness checklist: the top-level pages
/// and every document one level under `docs/`, so retained artifacts keep
/// their historical anchors.
fn linking_pages() -> Vec<PathBuf> {
    let root = root();
    let mut out: Vec<PathBuf> = [
        "README.md",
        "STATUS.md",
        "ROADMAP.md",
        "GOVERNANCE.md",
        "CONTRIBUTING.md",
        "SUPPORT.md",
        "SECURITY.md",
    ]
    .into_iter()
    .map(|name| root.join(name))
    .collect();
    let docs = root.join("docs");
    let mut dirs = vec![docs.clone()];
    for entry in std::fs::read_dir(&docs).expect("docs") {
        let path = entry.expect("docs entry").path();
        if path.is_dir() {
            dirs.push(path);
        }
    }
    for dir in dirs {
        for entry in std::fs::read_dir(&dir).expect("docs directory") {
            let path = entry.expect("docs entry").path();
            if path.extension().is_some_and(|extension| extension == "md") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// ADR-0126: readiness has three gates, and every anchor written against it
/// resolves to a heading it still has.
#[test]
fn readiness_has_three_gates_and_keeps_its_linked_anchors() {
    let root = root();
    let readiness =
        std::fs::read_to_string(root.join("docs/launch/readiness.md")).expect("readiness");
    let headings: Vec<&str> = readiness
        .lines()
        .filter(|line| line.starts_with('#'))
        .map(|line| line.trim_start_matches('#').trim())
        .collect();
    let gates: Vec<&&str> = headings
        .iter()
        .filter(|heading| heading.starts_with("Gate "))
        .collect();
    assert_eq!(gates.len(), 3, "readiness has three gates: {gates:?}");
    for (index, gate) in gates.iter().enumerate() {
        assert!(
            gate.starts_with(&format!("Gate {}:", index + 1)),
            "gates are numbered in order: {gate}"
        );
    }
    let slugs: BTreeSet<String> = headings.iter().map(|heading| slug(heading)).collect();
    let anchors = [
        "gate-1-foundation-and-bootstrap-baseline",
        "gate-2-public-preview",
        "gate-3-10-stability",
    ];
    let roadmap = std::fs::read_to_string(root.join("ROADMAP.md")).expect("roadmap");
    for anchor in anchors {
        assert!(
            slugs.contains(anchor),
            "readiness lost the {anchor} heading"
        );
        assert!(
            roadmap.contains(&format!("readiness.md#{anchor}")),
            "the program map no longer links {anchor}"
        );
    }

    let needle = "readiness.md#";
    let mut dangling = Vec::new();
    let mut checked = 0;
    for path in linking_pages() {
        let text = std::fs::read_to_string(&path).expect("linking page");
        let mut rest = text.as_str();
        while let Some(at) = rest.find(needle) {
            rest = &rest[at + needle.len()..];
            let end = rest
                .find(|ch: char| ch == ')' || ch.is_whitespace())
                .unwrap_or(rest.len());
            let anchor = &rest[..end];
            checked += 1;
            if !slugs.contains(anchor) {
                let shown = path.strip_prefix(&root).unwrap_or(&path);
                dangling.push(format!("{}: #{anchor}", shown.display()));
            }
        }
    }
    assert!(checked >= 3, "only {checked} readiness anchors found");
    assert!(
        dangling.is_empty(),
        "a readiness anchor names a heading that is gone:\n{}",
        dangling.join("\n")
    );
}
