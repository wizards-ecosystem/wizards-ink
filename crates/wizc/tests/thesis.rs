use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn block<'text>(text: &'text str, name: &str) -> &'text str {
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

fn read_path(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// Every page a reader reaches without opening the evidence trail: the
/// top-level pages, the law and its designs, the launch documents, and the
/// authored site. `docs/research/` keeps history as it was written, and the
/// staged site copies are generated from these files.
fn public_surfaces() -> Vec<PathBuf> {
    let root = root();
    let mut out = vec![
        root.join("README.md"),
        root.join("STATUS.md"),
        root.join("ROADMAP.md"),
        root.join("GOVERNANCE.md"),
        root.join("CONTRIBUTING.md"),
        root.join("SUPPORT.md"),
        root.join("SECURITY.md"),
        root.join("site/src/pages/index.astro"),
    ];
    let mut stack = vec![root.join("docs"), root.join("site/src/content/docs")];
    while let Some(dir) = stack.pop() {
        let name = dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        if matches!(name.as_deref(), Some("research" | "canonical")) {
            continue;
        }
        let entries =
            std::fs::read_dir(&dir).unwrap_or_else(|error| panic!("{}: {error}", dir.display()));
        for entry in entries {
            let path = entry.expect("directory entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|extension| extension == "md") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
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

/// The block is one source, and it is the source of these facts in
/// particular (G-008): dropping a row would keep the copies equal and lose
/// the fact.
#[test]
fn the_status_block_states_every_single_sourced_fact() {
    let status = read("STATUS.md");
    let block = block(&status, "status");
    for row in [
        "| Program milestone |",
        "| Root capability |",
        "| Self-hosting |",
        "| Packages |",
        "| WebAssembly and native |",
        "| Multicore |",
        "| Graph domains |",
        "| Proofs |",
        "| Release |",
    ] {
        assert!(block.contains(row), "the status block lost its {row} row");
    }
}

/// G-006: the root fact is stated exactly, and the wording it replaced is
/// gone from every public surface. ROADMAP.md names the ban and is skipped.
#[test]
fn the_root_capability_fact_is_stated_exactly() {
    let status = read("STATUS.md");
    let row = block(&status, "status")
        .lines()
        .find(|line| line.starts_with("| Root capability |"))
        .expect("root capability row");
    for fact in [
        "unforgeable root",
        "nothing narrows it below the entry",
        "no standard-library operation takes one",
    ] {
        assert!(
            row.contains(fact),
            "the root capability row no longer says {fact:?}"
        );
    }
    let stale = "capability values do not exist";
    for path in public_surfaces() {
        if path.ends_with("ROADMAP.md") {
            continue;
        }
        let text = read_path(&path).to_ascii_lowercase();
        assert!(
            !text.contains(stale),
            "{} retains the stale wording {stale:?}",
            path.display()
        );
    }
}

/// The claims matrix lists the sentences no public surface may state until
/// the evidence changes (G-001, G-005, G-006). A paragraph that names one of
/// them only to deny it is the caveat the matrix asks for, so a paragraph
/// that negates is allowed; a human claim review still reads the rest.
#[test]
fn forbidden_claims_are_absent_from_public_surfaces() {
    let claims = read("docs/launch/claims.md");
    let (_, section) = claims
        .split_once("## Claims forbidden until evidence changes")
        .expect("forbidden claims");
    let section = section
        .split_once("\n## ")
        .map_or(section, |(section, _)| section);
    let mut phrases = Vec::new();
    for line in section.lines().filter(|line| line.starts_with("- ")) {
        let mut rest = line;
        while let Some(start) = rest.find('"') {
            let after = &rest[start + 1..];
            let Some(end) = after.find('"') else {
                break;
            };
            phrases.push(after[..end].trim_end_matches('.').to_ascii_lowercase());
            rest = &after[end + 1..];
        }
    }
    assert!(
        phrases.len() >= 12,
        "the forbidden list shrank to {phrases:?}"
    );
    let negations = [" not ", "never", " no ", "n't", "forbid", "cannot"];
    let root = root();
    let mut claimed = Vec::new();
    for path in public_surfaces() {
        if path.ends_with("launch/claims.md") {
            continue;
        }
        let text = read_path(&path).to_ascii_lowercase();
        for paragraph in text.split("\n\n") {
            for phrase in &phrases {
                if paragraph.contains(phrase.as_str())
                    && !negations.iter().any(|word| paragraph.contains(word))
                {
                    let shown = path.strip_prefix(&root).unwrap_or(&path);
                    claimed.push(format!("{}: {phrase:?}", shown.display()));
                }
            }
        }
    }
    assert!(
        claimed.is_empty(),
        "a forbidden claim is stated without its caveat:\n{}",
        claimed.join("\n")
    );
}

/// STATUS says which milestone is held, and the program map says the same
/// thing, or one of them is wrong.
#[test]
fn the_status_milestone_row_agrees_with_the_program_map() {
    let roadmap = read("ROADMAP.md");
    let (_, map) = roadmap.split_once("## Program map").expect("program map");
    let map = map.split_once("\n## ").map_or(map, |(map, _)| map);
    let mut held_in_map = std::collections::BTreeMap::new();
    for line in map.lines().filter(|line| line.starts_with("| M")) {
        let fields: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
        let milestone = fields[0]
            .strip_prefix('M')
            .is_some_and(|rest| rest.len() == 1 && rest.bytes().all(|b| b.is_ascii_digit()));
        if !milestone {
            continue;
        }
        assert_eq!(
            fields.len(),
            4,
            "program map row has the wrong shape: {line}"
        );
        held_in_map.insert(fields[0].to_owned(), fields[3].contains("held"));
    }
    assert_eq!(held_in_map.len(), 8, "the program map has eight milestones");

    let status = read("STATUS.md");
    let row = block(&status, "status")
        .lines()
        .find(|line| line.starts_with("| Program milestone |"))
        .expect("milestone row");
    let cell = row
        .trim_matches('|')
        .split('|')
        .nth(1)
        .expect("state cell")
        .trim();
    let mut held_in_status = std::collections::BTreeMap::new();
    for segment in cell.split(';').map(str::trim) {
        let id = segment
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .next()
            .unwrap_or_default();
        if held_in_map.contains_key(id) {
            held_in_status.insert(id.to_owned(), segment.contains("held"));
        }
    }
    for (id, held) in &held_in_map {
        let status_says = held_in_status.get(id).copied().unwrap_or(false);
        assert_eq!(
            *held, status_says,
            "{id}: the program map says held={held} and the status row says held={status_says}"
        );
    }
}
