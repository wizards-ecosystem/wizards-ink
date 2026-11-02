#[path = "support/listed.rs"]
mod listed;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The sections CONTRIBUTING's template requires of every record from [ADR-0125] on, in order; earlier records are exempt by that same rule.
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

/// The only directories under `docs/` ([ADR-0174]); a new one is a decision, not a place for a log.
const DOC_DIRECTORIES: [&str; 7] = [
    "assets",
    "decisions",
    "declarations",
    "design",
    "formal",
    "launch",
    "spec",
];

/// Paths that left the tree for the evidence tag ([ADR-0174]); restored copies stay untracked.
const LEFT_THE_TREE: [&str; 7] = [
    "docs/research/",
    "evals/leetcode/results/",
    "evals/leetcode/findings/",
    "evals/leetcode/REPORT.md",
    "evals/leetcode/FINDINGS.md",
    "evals/leetcode/RESEARCH.md",
    "generated/runs/",
];

/// The only pages directly under `docs/`.
const DOC_ROOT_PAGES: [&str; 5] = [
    "README.md",
    "lanes.md",
    "os-userland.md",
    "vision.md",
    "writing.md",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Root pages, everything under `docs/`, and the authored site; staged copies are generated from these and skipped.
fn reference_surfaces() -> Vec<PathBuf> {
    let root = root();
    let mut found: Vec<PathBuf> = [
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
    found.extend(
        listed::listed_paths(&root)
            .iter()
            .filter(|path| path.starts_with("docs/") || path.starts_with("site/src/content/docs/"))
            .filter(|path| path.ends_with(".md") || path.ends_with(".mdx"))
            .map(|path| root.join(path)),
    );
    found.sort();
    found
}

/// Each record filename's claimed number with the filename; the index and any other file are ignored.
fn decision_records<'names>(names: impl IntoIterator<Item = &'names str>) -> Vec<(String, String)> {
    let mut records: Vec<(String, String)> = names
        .into_iter()
        .filter(|name| {
            name.len() > 5
                && name.as_bytes()[..4].iter().all(u8::is_ascii_digit)
                && name.as_bytes()[4] == b'-'
                && std::path::Path::new(name)
                    .extension()
                    .is_some_and(|extension| extension == "md")
        })
        .map(|name| (name[..4].to_owned(), name.to_owned()))
        .collect();
    records.sort();
    records
}

/// The required sections `text` lacks, and whether those it carries follow the template's order; extra sections are allowed.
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

fn record_identity_problem(name: &str, text: &str) -> Option<String> {
    let expected = format!("# ADR-{}: ", &name[..4]);
    (!text
        .lines()
        .next()
        .is_some_and(|first| first.starts_with(&expected)))
    .then(|| format!("{name} does not open with {expected:?}"))
}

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

/// Two records with one number is a broken chain, so it fails here, before any reference check trusts the set.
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
            .is_some_and(char::is_alphanumeric);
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

/// Whitespace-normalized so a phrase may wrap.
fn section_words(text: &str, heading: &str) -> Option<String> {
    let (_, section) = text.split_once(&format!("\n## {heading}"))?;
    let section = section.split("\n## ").next()?;
    Some(section.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// What CONTRIBUTING.md and GOVERNANCE.md must say for the hand-off path [ADR-0150] decides.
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

/// A typo or a renamed record is a broken supersession chain, not a style problem.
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

/// An item cannot be renumbered or dropped while prose keeps promising it.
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
}

/// `2026-11-02` or a compact `20261102`, in a directory or a file name.
fn has_date(component: &str) -> bool {
    let bytes = component.as_bytes();
    let digits = |window: &[u8]| window.iter().all(u8::is_ascii_digit);
    let number = |window: &[u8]| {
        window
            .iter()
            .fold(0_u32, |value, byte| value * 10 + u32::from(byte - b'0'))
    };
    let plausible = |year: &[u8], month: &[u8], day: &[u8]| {
        digits(year)
            && digits(month)
            && digits(day)
            && year.starts_with(b"20")
            && (1..=12).contains(&number(month))
            && (1..=31).contains(&number(day))
    };
    let dashed = bytes.windows(10).any(|window| {
        window[4] == b'-'
            && window[7] == b'-'
            && plausible(&window[..4], &window[5..7], &window[8..])
    });
    let compact = bytes.windows(8).enumerate().any(|(at, window)| {
        let bounded = (at == 0 || !bytes[at - 1].is_ascii_alphanumeric())
            && bytes
                .get(at + 8)
                .is_none_or(|next| !next.is_ascii_alphanumeric());
        bounded && plausible(&window[..4], &window[4..6], &window[6..])
    });
    dashed || compact
}

fn log_defect(path: &str) -> Option<String> {
    if LEFT_THE_TREE.iter().any(|left| path.starts_with(left)) {
        return Some(format!("{path} left the tree for the evidence tag"));
    }
    if path.starts_with("evals/leetcode/comparisons/")
        && path.matches('/').count() == 4
        && (path.ends_with(".json") || path.ends_with(".md"))
    {
        return Some(format!("{path} left the tree for the evidence tag"));
    }
    if let Some(rest) = path.strip_prefix("docs/") {
        match rest.split_once('/') {
            Some((directory, _)) if !DOC_DIRECTORIES.contains(&directory) => {
                return Some(format!("{path} is under an unlisted docs/ directory"));
            }
            None if !DOC_ROOT_PAGES.contains(&rest) => {
                return Some(format!("{path} is not a listed docs/ page"));
            }
            _ => {}
        }
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if ["docs/", "benchmarks/", "evals/"]
        .iter()
        .any(|area| path.starts_with(area))
        && path.split('/').any(has_date)
    {
        return Some(format!("{path} has a date in its path"));
    }
    None
}

/// Tracked only: a command's redirected output in a checkout is nobody's commit.
fn is_tracked_log(path: &str) -> bool {
    [".log", ".lcov", ".gz"]
        .iter()
        .any(|extension| path.ends_with(extension))
}

fn tracked_paths() -> Vec<String> {
    let output = std::process::Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(root())
        .output()
        .expect("git ls-files");
    assert!(output.status.success(), "git ls-files failed");
    String::from_utf8(output.stdout)
        .expect("tracked paths are UTF-8")
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect()
}

/// [ADR-0174]: prose never held this, so a failing test does.
#[test]
fn the_tree_keeps_no_logs_of_its_work() {
    let mut defects: Vec<String> = listed::listed_paths(&root())
        .iter()
        .filter_map(|path| log_defect(path))
        .collect();
    defects.extend(
        tracked_paths()
            .into_iter()
            .filter(|path| is_tracked_log(path)),
    );
    assert!(defects.is_empty(), "{}", defects.join("\n"));
}

#[test]
fn the_log_scanner_catches_what_it_exists_to_catch() {
    for refused in [
        "docs/research/README.md",
        "docs/notes/plan.md",
        "docs/handoff.md",
        "docs/spec/review-2026-11-02.md",
        "docs/spec/review-20261102.md",
        "docs/spec/2026-11-02/notes.md",
        "evals/agents/run_20261102/report.txt",
        "benchmarks/memory/gate-2026-11-02.json",
        "evals/leetcode/results/run.json",
        "evals/leetcode/REPORT.md",
        "evals/leetcode/comparisons/arrays/cases.json",
        "generated/runs/one.md",
    ] {
        assert!(log_defect(refused).is_some(), "{refused} passed");
    }
    for log in [
        "crates/wizc/out.log",
        "crates/wizc/coverage.lcov",
        "fuzz/bundle.gz",
    ] {
        assert!(is_tracked_log(log), "{log} passed");
        assert_eq!(log_defect(log), None);
    }
    assert!(!is_tracked_log("docs/README.md"));
    for allowed in [
        "docs/README.md",
        "docs/declarations/m1.md",
        "docs/spec/01-lexical.md",
        "evals/leetcode/comparisons/arrays/lc0001_two_sum/solution.wzi",
        "evals/leetcode/comparisons/arrays/observer/Cargo.toml",
        "evals/leetcode/qualification.json",
        "crates/wizc/tests/2026-11-02.rs",
        "docs/vision.md",
        "evals/leetcode/problems/lc20261399_not_a_date.wzi",
        "evals/leetcode/harness/abc20261102def.py",
    ] {
        assert_eq!(log_defect(allowed), None);
    }
}

#[test]
fn every_decision_number_names_one_record() {
    assert!(
        !decision_numbers().is_empty(),
        "the decision directory has no numbered records"
    );
}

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

#[test]
fn the_shape_scanner_names_what_a_record_lacks() {
    let complete = REQUIRED_SECTIONS
        .iter()
        .fold(String::new(), |mut complete, section| {
            writeln!(complete, "## {section}").unwrap();
            complete
        });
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
