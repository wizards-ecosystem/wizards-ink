//! A link in a doc comment points at something.
//!
//! These are written as paths from the source file, so a reader following one
//! in an editor or on a forge lands where it says. That makes the number of
//! `../` a fact about how deep the file sits, and thirty-three of them were
//! one level short — three dots from `src/check/` reach `crates/docs`,
//! which has never existed. Nothing checked, so nothing said.

use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every markdown link target in a file that is a relative path, with its line.
///
/// The needle is built rather than written, so that this scanner does not
/// find itself.
fn links(text: &str) -> Vec<(usize, String)> {
    let needle = format!("{}{}", ']', '(');
    let mut out = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let mut rest = line;
        while let Some(at) = rest.find(&needle) {
            rest = &rest[at + needle.len()..];
            let Some(end) = rest.find(')') else {
                break;
            };
            let target = rest[..end].split('#').next().unwrap_or_default();
            if target.starts_with("..") {
                out.push((number + 1, target.to_string()));
            }
            rest = &rest[end..];
        }
    }
    out
}

#[test]
fn a_doc_link_points_at_something() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    sources(&root.join("crates"), &mut files);
    assert!(!files.is_empty(), "no sources found");

    let mut dangling = Vec::new();
    let mut checked = 0;
    for file in &files {
        let text = std::fs::read_to_string(file).expect("readable source");
        let dir = file.parent().expect("a directory");
        for (line, target) in links(&text) {
            checked += 1;
            if !dir.join(&target).exists() {
                let shown = file.strip_prefix(&root).unwrap_or(file);
                dangling.push(format!("{}:{line}  {target}", shown.display()));
            }
        }
    }
    assert!(
        checked > 20,
        "only {checked} links found — is the scan working?"
    );
    assert!(
        dangling.is_empty(),
        "a doc link is a path from the file it is written in:\n{}",
        dangling.join("\n")
    );
}

#[test]
fn the_decision_index_names_every_record() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = root.join("docs/decisions");
    let mut records: Vec<String> = std::fs::read_dir(&dir)
        .expect("decision directory")
        .map(|entry| entry.expect("decision directory entry"))
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let numbered = name.len() > 5
                && name.as_bytes()[..4].iter().all(u8::is_ascii_digit)
                && name.as_bytes()[4] == b'-'
                && name.ends_with(".md");
            numbered.then_some(name)
        })
        .collect();
    records.sort();

    let index = std::fs::read_to_string(dir.join("README.md")).expect("decision index");
    let mut listed: Vec<String> = index
        .lines()
        .filter(|line| line.starts_with("| ["))
        .filter_map(|line| {
            let start = line.find("](")? + 2;
            let end = line[start..].find(')')? + start;
            Some(line[start..end].to_string())
        })
        .collect();
    listed.sort();

    assert_eq!(listed, records, "the ADR index must be complete and exact");
}
