use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn block<'a>(text: &'a str, name: &str) -> &'a str {
    let start = format!("<!-- {name}:start -->");
    let end = format!("<!-- {name}:end -->");
    let (_, tail) = text
        .split_once(&start)
        .unwrap_or_else(|| panic!("missing {start}"));
    let (body, _) = tail
        .split_once(&end)
        .unwrap_or_else(|| panic!("missing {end}"));
    body.trim()
}

#[test]
fn thesis_and_status_have_one_source() {
    let vision = read("docs/vision.md");
    let readme = read("README.md");
    let positioning = read("docs/launch/positioning.md");
    let status = read("STATUS.md");

    assert_eq!(block(&readme, "thesis"), block(&vision, "thesis"));
    assert_eq!(block(&positioning, "thesis"), block(&vision, "thesis"));
    assert_eq!(block(&readme, "status"), block(&status, "status"));
}

#[test]
fn retired_positioning_is_absent_from_reader_entrypoints() {
    let retired = [
        "theory-first",
        "adoption-agnostic",
        "readable systems software",
        "ai-native",
        "ai-first",
    ];
    for path in [
        "README.md",
        "docs/vision.md",
        "site/src/pages/index.astro",
        "site/src/content/docs/learn/index.md",
    ] {
        let text = read(path).to_ascii_lowercase();
        for phrase in retired {
            assert!(!text.contains(phrase), "{path} retains {phrase:?}");
        }
    }
}

#[test]
fn every_identity_choice_has_one_class() {
    let vision = read("docs/vision.md");
    let (_, section) = vision
        .split_once("## Identity register")
        .expect("identity register");
    let section = section
        .split_once("\n## ")
        .map_or(section, |(section, _)| section);
    let classes = [
        "identity",
        "baseline contract",
        "current implementation",
        "experiment",
        "deferred",
    ];
    let mut choices = BTreeSet::new();
    for line in section.lines().filter(|line| line.starts_with("| ")) {
        let fields: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
        if fields.first() == Some(&"Choice") || fields.first() == Some(&"---") {
            continue;
        }
        assert_eq!(fields.len(), 4, "identity row has the wrong shape: {line}");
        assert!(
            choices.insert(fields[0]),
            "duplicate identity choice: {line}"
        );
        assert!(
            classes.contains(&fields[1]),
            "unknown identity class: {line}"
        );
    }
    let expected: BTreeSet<_> = [
        "colorless suspension",
        "value semantics",
        "ordinary-heap acyclicity",
        "progressive self-hosting",
        "dual FFI",
        "authority defaults",
        "panic supervision",
        "interface conformance",
        "concurrency hierarchy",
        "staged stability",
        "evidence vocabulary",
        "owned graph domains",
        "transfer",
        "systems numerics and bytes",
        "queryable compiler",
        "one mechanism per job",
        "owner-led evolution",
    ]
    .into_iter()
    .collect();
    assert_eq!(choices, expected);
}

#[test]
fn evidence_vocabulary_is_closed() {
    let expected: BTreeSet<_> = [
        "`implemented`",
        "`tested`",
        "`specified`",
        "`argued`",
        "`mechanized`",
        "`assumed`",
        "`cited`",
    ]
    .into_iter()
    .collect();
    let formal = read("docs/design/formal.md");
    let (_, section) = formal
        .split_once("## Evidence classes")
        .expect("evidence classes");
    let section = section
        .split_once("\n## ")
        .map_or(section, |(section, _)| section);
    let documented: BTreeSet<_> = section
        .lines()
        .filter(|line| line.starts_with("| `"))
        .filter_map(|line| line.trim_matches('|').split('|').next())
        .map(str::trim)
        .collect();
    assert_eq!(documented, expected);

    let claims = read("crates/wizc/tests/claims.rs");
    let (_, tail) = claims
        .split_once("const CLASSES:")
        .expect("CLASSES constant");
    let (constant, _) = tail.split_once("];").expect("end of CLASSES constant");
    for class in expected {
        assert!(constant.contains(class), "claims checker omits {class}");
    }
}
