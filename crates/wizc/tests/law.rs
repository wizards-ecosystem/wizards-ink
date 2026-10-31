use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The sections CONTRIBUTING's template requires of every record from
/// ADR-0125 on, in the template's order. Earlier records predate the template
/// and are exempt by that same rule.
const REQUIRED_SECTIONS: [&str; 9] = [
    "Problem",
    "Program",
    "Decision",
    "Rejected",
    "Interactions",
    "Migration status",
    "Acceptance",
    "Rationale",
    "Revisit if",
];
const TEMPLATE_FROM: u32 = 125;

/// The closed set of lifecycle labels the research index defines in its legend.
const LIFECYCLES: &[&str] = &[
    "study",
    "audit",
    "proposal",
    "implementation record",
    "measurement",
    "declaration",
    "reconciliation",
    "historical handoff",
    "retired plan",
    "archive",
    "index",
];

/// Lifecycles that describe a closed record.
const ARCHIVED: &[&str] = &["historical handoff", "retired plan", "archive"];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The pages a reader reaches without the evidence trail, plus the trail's
/// own prose: root pages, everything under `docs/` except raw artifacts, and
/// the authored site. Staged copies are generated from these and skipped.
fn reference_surfaces() -> Vec<PathBuf> {
    let root = root();
    let mut out: Vec<PathBuf> = [
        "README.md",
        "STATUS.md",
        "ROADMAP.md",
        "GOVERNANCE.md",
        "CONTRIBUTING.md",
        "SUPPORT.md",
        "SECURITY.md",
        "site/src/pages/index.astro",
    ]
    .into_iter()
    .map(|name| root.join(name))
    .collect();
    let mut stack = vec![root.join("docs"), root.join("site/src/content/docs")];
    while let Some(dir) = stack.pop() {
        let name = dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        if matches!(name.as_deref(), Some("artifacts" | "canonical")) {
            continue;
        }
        for entry in std::fs::read_dir(&dir).expect("documentation directory") {
            let path = entry.expect("directory entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "md" || extension == "mdx")
            {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// The number each record filename claims, paired with the filename, for the
/// names shaped like a record: four digits, a dash, and the Markdown suffix.
/// The index and any other file are ignored.
fn decision_records<'names>(names: impl IntoIterator<Item = &'names str>) -> Vec<(String, String)> {
    let mut records: Vec<(String, String)> = names
        .into_iter()
        .filter(|name| {
            name.len() > 5
                && name.as_bytes()[..4].iter().all(u8::is_ascii_digit)
                && name.as_bytes()[4] == b'-'
                && name.ends_with(".md")
        })
        .map(|name| (name[..4].to_owned(), name.to_owned()))
        .collect();
    records.sort();
    records
}

/// The required sections `text` lacks, and whether the ones it carries follow
/// the template's order; extra sections between them are allowed.
fn required_section_problems(text: &str) -> (Vec<&'static str>, bool) {
    let headings: Vec<&str> = text
        .lines()
        .filter_map(|line| line.strip_prefix("## "))
        .map(str::trim)
        .collect();
    let mut missing = Vec::new();
    let mut positions = Vec::new();
    for required in REQUIRED_SECTIONS {
        match headings.iter().position(|heading| *heading == required) {
            None => missing.push(required),
            Some(at) => positions.push(at),
        }
    }
    let in_order = positions.windows(2).all(|pair| pair[0] < pair[1]);
    (missing, in_order)
}

/// A record opens with the identity its filename claims, or it is not the
/// record the filename says it is.
fn record_identity_problem(name: &str, text: &str) -> Option<String> {
    let expected = format!("# ADR-{}: ", &name[..4]);
    (!text
        .lines()
        .next()
        .is_some_and(|first| first.starts_with(&expected)))
    .then(|| format!("{name} does not open with {expected:?}"))
}

/// Every number claimed by more than one record, with the records claiming it.
fn duplicated_decision_numbers(records: &[(String, String)]) -> Vec<(String, Vec<String>)> {
    let mut by_number: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (number, name) in records {
        by_number.entry(number).or_default().push(name.clone());
    }
    by_number
        .into_iter()
        .filter(|(_, names)| names.len() > 1)
        .map(|(number, names)| (number.to_owned(), names))
        .collect()
}

/// The record numbers on disk. Two records with one number is a broken
/// chain, so it fails here, before any reference check trusts the set.
fn decision_numbers() -> BTreeSet<String> {
    let names: Vec<String> = std::fs::read_dir(root().join("docs/decisions"))
        .expect("decision directory")
        .map(|entry| {
            entry
                .expect("decision entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let records = decision_records(names.iter().map(String::as_str));
    let duplicates = duplicated_decision_numbers(&records);
    assert!(
        duplicates.is_empty(),
        "a decision number names more than one record: {duplicates:?}"
    );
    records.into_iter().map(|(number, _)| number).collect()
}

fn roadmap_rows() -> BTreeSet<String> {
    std::fs::read_to_string(root().join("ROADMAP.md"))
        .expect("roadmap")
        .lines()
        .filter_map(|line| line.strip_prefix("| G-"))
        .filter_map(|rest| rest.split(' ').next())
        .map(|number| format!("G-{number}"))
        .collect()
}

/// Every `ADR-NNNN` written in `text` that names no record in `decisions`.
fn missing_decision_references(text: &str, decisions: &BTreeSet<String>) -> Vec<String> {
    let mut missing = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find("ADR-") {
        let start = from + at + "ADR-".len();
        let digits: String = text[start..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        from = start;
        if digits.len() == 4 && !decisions.contains(&digits) && !missing.contains(&digits) {
            missing.push(digits);
        }
    }
    missing
}

/// Every `G-NNN` ledger id written in `text` that has no row in `rows`.
fn missing_ledger_references(text: &str, rows: &BTreeSet<String>) -> Vec<String> {
    let mut missing = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find("G-") {
        let start = from + at;
        let digits: String = text[start + 2..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        from = start + 2;
        let preceded_by_word = text[..start]
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_alphanumeric() || ch == '-');
        let followed_by_word = text[start + 2 + digits.len()..]
            .chars()
            .next()
            .is_some_and(|ch| ch.is_alphanumeric());
        if digits.len() != 3 || preceded_by_word || followed_by_word {
            continue;
        }
        let id = format!("G-{digits}");
        if !rows.contains(&id) && !missing.contains(&id) {
            missing.push(id);
        }
    }
    missing
}

/// Every Markdown link target in `index` that names a `.md` file which does
/// not exist relative to `dir`.
fn dangling_index_targets(index: &str, dir: &Path) -> Vec<String> {
    let mut dangling = Vec::new();
    let mut rest = index;
    while let Some(at) = rest.find("](") {
        rest = &rest[at + 2..];
        let Some(end) = rest.find(')') else {
            break;
        };
        let target = rest[..end].split('#').next().unwrap_or_default();
        if target.ends_with(".md")
            && !target.contains("://")
            && !target.starts_with("..")
            && !dir.join(target).is_file()
            && !dangling.iter().any(|seen| seen == target)
        {
            dangling.push(target.to_owned());
        }
    }
    dangling
}

/// The body of one `## ` section, whitespace-normalized so a phrase may wrap.
fn section_words(text: &str, heading: &str) -> Option<String> {
    let (_, section) = text.split_once(&format!("\n## {heading}"))?;
    let section = section.split("\n## ").next()?;
    Some(section.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// What CONTRIBUTING.md and GOVERNANCE.md must say for the hand-off path
/// [ADR-0150] decides, or `main` quietly regains several writers.
fn hand_off_defects(contributing: &str, governance: &str) -> Vec<String> {
    let record = "0150-work-reaches-main-daily-by-reviewed-pull-request.md";
    let mut defects = Vec::new();
    let mut require = |file: &str, heading: &str, text: &str, phrases: &[&str]| {
        let Some(section) = section_words(text, heading) else {
            defects.push(format!("{file} has no section {heading:?}"));
            return;
        };
        for phrase in phrases {
            if !section.contains(phrase) {
                defects.push(format!("{file} {heading:?} does not state {phrase:?}"));
            }
        }
    };
    require(
        "CONTRIBUTING.md",
        "Handing work to main",
        contributing,
        &[
            record,
            "their own worktree or clone",
            "their own build directory",
            "pull request against `main`",
            "Someone other than the author reviews",
            "Once a day the integrator merges",
            "--tier merge",
        ],
    );
    require(
        "GOVERNANCE.md",
        "Delegation",
        governance,
        &[
            "One integrator owns `main`",
            "Only the integrator updates `main`",
        ],
    );
    require(
        "GOVERNANCE.md",
        "Proposals",
        governance,
        &[record, "at the weekly sitting"],
    );
    defects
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

/// A decision that is named must exist: a typo or a renamed record is a
/// broken supersession chain, not a style problem.
#[test]
fn every_named_decision_exists() {
    let root = root();
    let decisions = decision_numbers();
    let mut broken = Vec::new();
    for path in reference_surfaces() {
        let text = std::fs::read_to_string(&path).expect("documentation page");
        for number in missing_decision_references(&text, &decisions) {
            let shown = path.strip_prefix(&root).unwrap_or(&path);
            broken.push(format!("{}: ADR-{number}", shown.display()));
        }
    }
    assert!(
        broken.is_empty(),
        "a decision is named that has no record:\n{}",
        broken.join("\n")
    );
}

/// A ledger id that is named must have a roadmap row, so an item cannot be
/// renumbered or dropped while prose keeps promising it.
#[test]
fn every_named_ledger_item_has_a_roadmap_row() {
    let root = root();
    let rows = roadmap_rows();
    assert!(rows.len() >= 75, "the roadmap lost its ledger rows");
    let mut orphaned = Vec::new();
    for path in reference_surfaces() {
        let text = std::fs::read_to_string(&path).expect("documentation page");
        for id in missing_ledger_references(&text, &rows) {
            let shown = path.strip_prefix(&root).unwrap_or(&path);
            orphaned.push(format!("{}: {id}", shown.display()));
        }
    }
    assert!(
        orphaned.is_empty(),
        "a ledger item is named that has no roadmap row:\n{}",
        orphaned.join("\n")
    );
}

/// The research index may not point at a report that is gone.
#[test]
fn every_indexed_research_report_exists() {
    let research = root().join("docs/research");
    let index = std::fs::read_to_string(research.join("README.md")).expect("research index");
    let dangling = dangling_index_targets(&index, &research);
    assert!(
        dangling.is_empty(),
        "the research index names reports that do not exist: {dangling:?}"
    );
}

/// The three scanners above are only worth having if they fire.
#[test]
fn the_reference_scanners_catch_what_they_exist_to_catch() {
    let decisions: BTreeSet<String> = ["0001".to_owned(), "0137".to_owned()].into_iter().collect();
    assert_eq!(
        missing_decision_references("see ADR-0001, ADR-0137, and ADR-9999", &decisions),
        vec!["9999".to_owned()]
    );
    assert!(missing_decision_references("ADR-01 is not a record id", &decisions).is_empty());

    let rows: BTreeSet<String> = ["G-001".to_owned()].into_iter().collect();
    assert_eq!(
        missing_ledger_references("G-001 holds; G-999 was renumbered; WZA-G-001x", &rows),
        vec!["G-999".to_owned()]
    );

    let dir = root().join("docs/research");
    assert_eq!(
        dangling_index_targets("[a](README.md) [b](missing-report.md#x)", &dir),
        vec!["missing-report.md".to_owned()]
    );
}

/// Every record on disk claims a number of its own.
#[test]
fn every_decision_number_names_one_record() {
    assert!(
        !decision_numbers().is_empty(),
        "the decision directory has no numbered records"
    );
}

/// Every governed record carries the template's nine sections in its order,
/// and every record opens with the identity its filename claims.
#[test]
fn every_governed_record_has_the_template_shape_and_its_own_identity() {
    let decisions = root().join("docs/decisions");
    let names: Vec<String> = std::fs::read_dir(&decisions)
        .expect("decision directory")
        .map(|entry| {
            entry
                .expect("decision entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let records = decision_records(names.iter().map(String::as_str));
    assert!(
        records.len() > 100,
        "the decision directory has {} records",
        records.len()
    );
    let mut problems = Vec::new();
    for (number, name) in &records {
        let text = std::fs::read_to_string(decisions.join(name)).expect("decision record");
        problems.extend(record_identity_problem(name, &text));
        if number.parse::<u32>().expect("four digits") < TEMPLATE_FROM {
            continue;
        }
        let (missing, in_order) = required_section_problems(&text);
        if !missing.is_empty() || !in_order {
            problems.push(format!(
                "{name} lacks the required sections {missing:?}{}",
                if in_order {
                    ""
                } else {
                    " and has required sections out of the template's order"
                }
            ));
        }
    }
    assert!(
        problems.is_empty(),
        "decision records off the template or their identity:\n{}",
        problems.join("\n")
    );
}

/// The shape scanner names each missing section, accepts extra sections, and
/// reports a required section that comes out of order.
#[test]
fn the_shape_scanner_names_what_a_record_lacks() {
    let complete = REQUIRED_SECTIONS
        .iter()
        .map(|section| format!("## {section}\n"))
        .collect::<String>();
    let none: Vec<&str> = Vec::new();
    assert_eq!(required_section_problems(&complete), (none.clone(), true));
    let with_extras = complete.replace("## Rejected\n", "## Owner decisions\n## Rejected\n");
    assert_eq!(
        required_section_problems(&with_extras),
        (none.clone(), true)
    );
    let (missing, in_order) = required_section_problems(
        "## Problem\n## Decision\n## Alternatives refused\n## Acceptance\n",
    );
    assert_eq!(
        missing,
        [
            "Program",
            "Rejected",
            "Interactions",
            "Migration status",
            "Rationale",
            "Revisit if"
        ]
    );
    assert!(in_order);
    let reordered = complete
        .replace("## Program\n", "")
        .replace("## Revisit if\n", "## Revisit if\n## Program\n");
    assert_eq!(required_section_problems(&reordered), (none, false));
    assert!(record_identity_problem("0140-teardown.md", "# ADR-0140: Teardown\n").is_none());
    assert!(record_identity_problem("0140-teardown.md", "# ADR-0141: Teardown\n").is_some());
    assert!(record_identity_problem("0140-teardown.md", "Teardown\n").is_some());
}

/// The duplicate scanner fires on a shared number, ignores the index, stray
/// files, and non-Markdown files, and hands the reference check the same
/// numbers it always had.
#[test]
fn the_decision_scanner_catches_a_number_claimed_twice() {
    let records = decision_records([
        "0002-third.md",
        "0001-second.md",
        "README.md",
        "notes.txt",
        "0003.md",
        "0004-not-a-record.txt",
        "0001-first.md",
    ]);
    assert_eq!(
        records,
        vec![
            ("0001".to_owned(), "0001-first.md".to_owned()),
            ("0001".to_owned(), "0001-second.md".to_owned()),
            ("0002".to_owned(), "0002-third.md".to_owned()),
        ]
    );
    assert_eq!(
        duplicated_decision_numbers(&records),
        vec![(
            "0001".to_owned(),
            vec!["0001-first.md".to_owned(), "0001-second.md".to_owned()]
        )]
    );

    let distinct = decision_records(["0001-first.md", "0002-second.md", "README.md"]);
    assert!(duplicated_decision_numbers(&distinct).is_empty());
    let numbers: BTreeSet<String> = distinct.into_iter().map(|(number, _)| number).collect();
    assert_eq!(
        missing_decision_references("ADR-0001 and ADR-0002 exist; ADR-0003 does not", &numbers),
        vec!["0003".to_owned()]
    );
}

/// Every indexed report says how it is to be read, so a closed handoff or a
/// retired plan can never pass for current guidance by omission.
#[test]
fn every_indexed_research_report_carries_a_lifecycle() {
    let index =
        std::fs::read_to_string(root().join("docs/research/README.md")).expect("research index");
    let mut rows = 0;
    for line in index.lines().filter(|line| line.starts_with("| [")) {
        let cells: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
        assert_eq!(cells.len(), 4, "index row has the wrong shape: {line}");
        assert!(
            LIFECYCLES.contains(&cells[1]),
            "unknown lifecycle {:?} in {line}",
            cells[1]
        );
        rows += 1;
    }
    assert!(rows >= 50, "the research index shrank to {rows} rows");
    for label in LIFECYCLES {
        assert!(
            index.contains(&format!("`{label}`")),
            "the legend does not define {label:?}"
        );
    }
}

/// A report the index cannot reach is not an evidence trail.
#[test]
fn every_research_report_is_listed_by_its_index() {
    let root = root();
    let research = root.join("docs/research");
    let index = std::fs::read_to_string(research.join("README.md")).expect("research index");
    let mut missing = Vec::new();
    for (dir, prefix) in [
        (research.clone(), ""),
        (research.join("archive"), "archive/"),
    ] {
        for entry in std::fs::read_dir(&dir).expect("research directory") {
            let name = entry.expect("research entry").file_name();
            let name = name.to_string_lossy();
            if name == "README.md" || !name.ends_with(".md") {
                continue;
            }
            if !index.contains(&format!("({prefix}{name})")) {
                missing.push(format!("{prefix}{name}"));
            }
        }
    }
    missing.sort();
    assert!(
        missing.is_empty(),
        "reports absent from the index: {missing:?}"
    );
}

/// A closed record lives in `archive/` and opens by saying so; a live record
/// does not live there. The split is what lets a reader skip the trail.
#[test]
fn an_archived_report_lives_in_the_archive_and_says_so() {
    let research = root().join("docs/research");
    let index = std::fs::read_to_string(research.join("README.md")).expect("research index");
    for row in index.lines().filter(|line| line.starts_with("| [")) {
        let cells: Vec<&str> = row.trim_matches('|').split(" | ").collect();
        let target = cells[0]
            .split("](")
            .nth(1)
            .and_then(|rest| rest.strip_suffix(')'))
            .unwrap_or_default();
        let lifecycle = cells[1].trim();
        let archived = target.starts_with("archive/");
        if ARCHIVED.contains(&lifecycle) {
            assert!(
                archived,
                "{target} is a closed {lifecycle} outside archive/"
            );
        }
        if archived {
            assert!(
                ARCHIVED.contains(&lifecycle) || lifecycle == "audit",
                "{target} is a live {lifecycle} inside archive/"
            );
            let text = std::fs::read_to_string(research.join(target)).expect("archived report");
            assert!(
                text.lines()
                    .take(6)
                    .any(|line| line.starts_with("> **Archived ")),
                "{target} does not open with its archive banner"
            );
        }
    }
}

/// The check tiers in CONTRIBUTING.md and AGENTS.md are the ones [ADR-0148]
/// records, or the full suite quietly returns to every commit.
#[test]
fn the_check_tiers_agree_with_their_record() {
    let record = "0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md";
    let contributing =
        std::fs::read_to_string(root().join("CONTRIBUTING.md")).expect("CONTRIBUTING.md");
    let (_, section) = contributing
        .split_once("## Checks run in tiers")
        .expect("the tier section");
    let section = section.split("\n## ").next().expect("the section body");
    for required in [
        record,
        "0173-the-merge-tier-runs-the-checks-the-changed-paths-need.md",
        "| Writing |",
        "| Commit |",
        "| Merge |",
        "| Nightly |",
        "cargo test --locked",
    ] {
        assert!(
            section.contains(required),
            "the tier section does not state {required:?}"
        );
    }
    let agents = std::fs::read_to_string(root().join("AGENTS.md")).expect("AGENTS.md");
    assert!(agents.contains("CONTRIBUTING.md#checks-run-in-tiers"));
    assert!(agents.contains(record));
    assert!(!agents.contains("Before any commit"));
}

/// The published sign-off rule and [ADR-0142] decide the same scope, or a
/// contributor reads a requirement the project does not hold them to.
#[test]
fn the_sign_off_rule_names_who_it_binds() {
    let text = std::fs::read_to_string(root().join("CONTRIBUTING.md")).expect("CONTRIBUTING.md");
    let (_, section) = text
        .split_once("## License and sign-off")
        .expect("the sign-off section");
    let section = section.split("\n## ").next().expect("the section body");
    let section = section.split_whitespace().collect::<Vec<_>>().join(" ");
    for required in [
        "Developer Certificate of Origin",
        "Signed-off-by:",
        "every contribution the repository owner did not write",
        "The owner's own commits, machine-assisted work the owner directs included, do not carry the trailer",
        "0142-sign-off-certifies-what-the-owner-did-not-write.md",
    ] {
        assert!(
            section.contains(required),
            "the sign-off section does not state {required:?}"
        );
    }
}

#[test]
fn the_hand_off_path_agrees_with_its_record() {
    let contributing =
        std::fs::read_to_string(root().join("CONTRIBUTING.md")).expect("CONTRIBUTING.md");
    let governance = std::fs::read_to_string(root().join("GOVERNANCE.md")).expect("GOVERNANCE.md");
    assert_eq!(
        hand_off_defects(&contributing, &governance),
        Vec::<String>::new()
    );
}

#[test]
fn the_hand_off_checker_names_what_a_page_lacks() {
    let contributing =
        std::fs::read_to_string(root().join("CONTRIBUTING.md")).expect("CONTRIBUTING.md");
    let governance = std::fs::read_to_string(root().join("GOVERNANCE.md")).expect("GOVERNANCE.md");
    let reviewless = contributing.replace(
        "Someone other than the author reviews",
        "The author reviews",
    );
    let found = hand_off_defects(&reviewless, &governance);
    assert!(
        found
            .iter()
            .any(|defect| defect.contains("other than the author")),
        "{found:?}"
    );
    let shared = governance.replace("Only the integrator updates", "Any contributor updates");
    let found = hand_off_defects(&contributing, &shared);
    assert!(
        found
            .iter()
            .any(|defect| defect.contains("Only the integrator")),
        "{found:?}"
    );
    let unsectioned = contributing.replace("## Handing work to main", "## Handing over");
    assert!(
        hand_off_defects(&unsectioned, &governance)
            .iter()
            .any(|defect| defect.contains("has no section"))
    );
}
