use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn ids_with_prefix(text: &str, prefix: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.strip_prefix(prefix))
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

fn section<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let (_, tail) = text
        .split_once(start)
        .unwrap_or_else(|| panic!("missing section {start:?}"));
    tail.split_once(end)
        .unwrap_or_else(|| panic!("missing section boundary {end:?}"))
        .0
}

fn markdown_bullets(text: &str) -> Vec<String> {
    let mut bullets = Vec::<String>::new();
    for line in text.lines() {
        if let Some(item) = line.strip_prefix("- ") {
            bullets.push(item.to_owned());
        } else if line.starts_with("  ")
            && !line.trim().is_empty()
            && let Some(item) = bullets.last_mut()
        {
            item.push(' ');
            item.push_str(line.trim());
        }
    }
    bullets
}

#[test]
fn godfile_archive_is_retired_and_fully_dispositioned() {
    let root = root();
    assert!(
        !root.join("WIZZY_GODFILE.md").exists(),
        "the root Godfile is a duplicate backlog; keep only the retired research record"
    );

    let godfile = std::fs::read_to_string(root.join("docs/research/archive/godfile-2026-09-03.md"))
        .expect("godfile record");
    assert!(
        godfile
            .contains("**Status:** reconciled source record; retired from authority on 2026-09-04")
    );
    let reconciliation_link = "../godfile-reconciliation-2026-09-04.md";
    assert!(godfile.contains(&format!("[reconciliation]({reconciliation_link})")));
    assert!(
        root.join("docs/research/archive")
            .join(reconciliation_link)
            .is_file(),
        "the godfile's reconciliation link resolves from the archive"
    );

    let reconciliation =
        std::fs::read_to_string(root.join("docs/research/godfile-reconciliation-2026-09-04.md"))
            .expect("godfile reconciliation");
    let rows: Vec<_> = reconciliation
        .lines()
        .filter(|line| {
            line.strip_prefix("| ")
                .and_then(|line| line.split('|').next())
                .is_some_and(|field| field.trim().parse::<u8>().is_ok())
        })
        .collect();
    let sections: BTreeSet<_> = rows
        .iter()
        .filter_map(|line| line.split('|').nth(1))
        .map(str::trim)
        .map(str::to_owned)
        .collect();
    let expected: BTreeSet<_> = (1..=14).map(|number| number.to_string()).collect();
    assert_eq!(
        sections, expected,
        "not every Godfile section has a disposition"
    );
    assert_eq!(rows.len(), expected.len(), "duplicate section disposition");
    for row in rows {
        let fields: Vec<_> = row.trim_matches('|').split('|').map(str::trim).collect();
        assert_eq!(
            fields.len(),
            4,
            "disposition row has the wrong shape: {row}"
        );
        assert!(
            matches!(fields[2], "Documented" | "Documented and discarded"),
            "unknown disposition: {row}"
        );
        assert!(fields.iter().all(|field| !field.is_empty()));
        assert!(fields.iter().all(|field| !field.contains("TBD")));
    }
}

#[test]
fn every_subtracted_plan_has_an_owner() {
    let roadmap = std::fs::read_to_string(root().join("ROADMAP.md")).expect("roadmap");
    let subtraction = section(
        &roadmap,
        "## Roadmap subtraction",
        "Determinism is a *scoped goal*",
    );
    let groups = [
        (
            "**Active before the Foundation Baseline (M1 and M2)**",
            "**Active before the first public preview (M3 to M5)**",
            "G-",
        ),
        (
            "**Active before the first public preview (M3 to M5)**",
            "**Committed after the preview unless a blocker pulls one earlier (M6 and M7)**",
            "G-",
        ),
        (
            "**Committed after the preview unless a blocker pulls one earlier (M6 and M7)**",
            "**Deferred from active scope**",
            "G-",
        ),
        (
            "**Deferred from active scope**",
            "**Refused unless identity-level evidence changes**",
            "ADR-",
        ),
        (
            "**Refused unless identity-level evidence changes**",
            "The surviving non-goals",
            "ADR-",
        ),
    ];

    let decisions: BTreeSet<_> = std::fs::read_dir(root().join("docs/decisions"))
        .expect("decisions")
        .map(|entry| {
            entry
                .expect("decision")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    for (start, end, owner) in groups {
        let bullets = markdown_bullets(section(subtraction, start, end));
        assert!(!bullets.is_empty(), "empty disposition group after {start}");
        for bullet in bullets {
            let owners: Vec<_> = bullet
                .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-')
                .filter_map(|word| word.strip_prefix(owner))
                .filter(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
                .collect();
            assert!(
                !owners.is_empty(),
                "subtracted plan has no {owner} owner: {bullet}"
            );
            for number in owners {
                let exists = if owner == "G-" {
                    roadmap.contains(&format!("| G-{number} |"))
                } else {
                    decisions
                        .iter()
                        .any(|file| file.starts_with(&format!("{number}-")))
                };
                assert!(
                    exists,
                    "subtracted plan names absent {owner}{number}: {bullet}"
                );
            }
        }
    }
}

#[test]
fn every_owner_decision_has_one_current_record() {
    let root = root();
    let godfile = std::fs::read_to_string(root.join("docs/research/archive/godfile-2026-09-03.md"))
        .expect("godfile record");
    let constitution = std::fs::read_to_string(
        root.join("docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md"),
    )
    .expect("constitutional decision");
    let expected: BTreeSet<_> = (1..=18).map(|n| format!("D{n:02}")).collect();

    for (name, text) in [("godfile", godfile), ("constitution", constitution)] {
        let ids: Vec<_> = text
            .lines()
            .filter_map(|line| line.split('|').nth(1))
            .map(|id| id.trim().trim_matches('*').to_owned())
            .filter(|id| {
                id.len() == 3
                    && id.starts_with('D')
                    && id[1..].bytes().all(|byte| byte.is_ascii_digit())
            })
            .collect();
        let unique: BTreeSet<_> = ids.iter().cloned().collect();
        assert_eq!(unique, expected, "{name} does not cover D01 to D18");
        assert_eq!(ids.len(), expected.len(), "duplicate decision in {name}");
    }
}

const ROW_STATUS: [&str; 2] = ["held", "open"];

/// The dated records the research index labels an owner declaration, as the
/// roadmap spells their paths.
fn declaration_records(index: &str) -> BTreeSet<String> {
    let mut records = BTreeSet::new();
    for line in index.lines() {
        let fields: Vec<_> = line.split(" | ").map(str::trim).collect();
        if fields.len() < 2 || fields[1] != "declaration" {
            continue;
        }
        if let Some((_, tail)) = fields[0].split_once("](")
            && let Some((path, _)) = tail.split_once(')')
        {
            records.insert(format!("docs/research/{path}"));
        }
    }
    records
}

/// A milestone row is data: six fields, a closed status, no placeholder, and,
/// once held, the declaration that bound the revision and the limitations.
fn row_defect(line: &str, declarations: &BTreeSet<String>) -> Option<String> {
    let fields: Vec<_> = line
        .split(" | ")
        .map(|field| field.trim_matches('|').trim())
        .collect();
    if fields.len() != 6 {
        return Some(format!("{} fields, not six: {line}", fields.len()));
    }
    if fields.iter().any(|field| field.is_empty()) {
        return Some(format!("empty field: {line}"));
    }
    if fields.iter().any(|field| field.contains("TBD")) {
        return Some(format!("TBD: {line}"));
    }
    let (id, status, acceptance) = (fields[0], fields[1], fields[5]);
    if !ROW_STATUS.contains(&status) {
        return Some(format!(
            "{id} carries status {status:?}, not one of {ROW_STATUS:?}"
        ));
    }
    if status == "held"
        && !declarations
            .iter()
            .any(|record| acceptance.contains(record))
    {
        return Some(format!("{id} is held without linking a declaration record"));
    }
    None
}

/// The rows a `Depends on` cell names. A start edge is a bare id and a hold edge
/// carries `(hold)` (ADR-0149); both must be held before the row is, so the
/// marker is refused in any other spelling and then set aside.
fn dependencies(
    cell: &str,
    milestone_items: &BTreeMap<String, Vec<String>>,
) -> Result<BTreeSet<String>, String> {
    if cell == "none" {
        return Ok(BTreeSet::new());
    }
    if cell == "every M1 and M2 item" {
        return Ok(["M1", "M2"]
            .into_iter()
            .flat_map(|milestone| {
                milestone_items
                    .get(milestone)
                    .into_iter()
                    .flatten()
                    .cloned()
            })
            .collect());
    }
    cell.split(',')
        .map(|edge| {
            let edge = edge.trim();
            let id = edge.strip_suffix(" (hold)").unwrap_or(edge);
            let digits = id.strip_prefix("G-").unwrap_or_default();
            if digits.len() == 3 && digits.bytes().all(|byte| byte.is_ascii_digit()) {
                Ok(id.to_owned())
            } else {
                Err(format!(
                    "{edge:?} is neither a row id nor one marked (hold)"
                ))
            }
        })
        .collect()
}

/// Held out of order is the one arrangement the sequencing rule forbids, and
/// forbidding it is what makes readiness a one-step question: a row is ready
/// exactly when it is open and every start edge names a held row.
fn held_order_defect(rows: &BTreeMap<String, (String, BTreeSet<String>)>) -> Option<String> {
    for (id, (status, dependencies)) in rows {
        if status != "held" {
            continue;
        }
        for dependency in dependencies {
            if rows.get(dependency).map(|(status, _)| status.as_str()) != Some("held") {
                return Some(format!("{id} is held while {dependency} is not"));
            }
        }
    }
    None
}

/// Every value the Status column may carry is defined where a reader meets the
/// tables, so a new one cannot enter as an undefined word.
fn status_legend_defect(roadmap: &str) -> Option<String> {
    let map = section(roadmap, "## Program map", "## v0.3");
    for status in ROW_STATUS {
        if !map.contains(&format!("`{status}`")) {
            return Some(format!("the program map does not define `{status}`"));
        }
    }
    None
}

#[test]
fn every_godfile_change_has_one_acyclic_roadmap_home() {
    let root = root();
    let godfile = std::fs::read_to_string(root.join("docs/research/archive/godfile-2026-09-03.md"))
        .expect("godfile record");
    let roadmap = std::fs::read_to_string(root.join("ROADMAP.md")).expect("roadmap");
    let index =
        std::fs::read_to_string(root.join("docs/research/README.md")).expect("research index");
    let declarations = declaration_records(&index);
    assert!(
        !declarations.is_empty(),
        "the research index labels no declaration"
    );
    assert_eq!(status_legend_defect(&roadmap), None);

    let source_ids = ids_with_prefix(&godfile, "#### ");
    let source_ids: Vec<_> = source_ids
        .into_iter()
        .filter(|id| id.starts_with("G-"))
        .collect();

    let mut rows = BTreeMap::<String, (String, BTreeSet<String>)>::new();
    let mut milestone_items = BTreeMap::<String, Vec<String>>::new();
    let mut milestone = None;
    for line in roadmap.lines() {
        if let Some(rest) = line.strip_prefix("### M") {
            milestone = rest.chars().next().map(|number| format!("M{number}"));
            continue;
        }
        if !line.starts_with("| G-") {
            continue;
        }
        assert_eq!(row_defect(line, &declarations), None);
        let fields: Vec<_> = line
            .split(" | ")
            .map(|field| field.trim_matches('|').trim())
            .collect();
        let id = fields[0].to_owned();
        let deps = dependencies(fields[3], &milestone_items)
            .unwrap_or_else(|defect| panic!("{id}: {defect}"));
        assert!(
            rows.insert(id.clone(), (fields[1].to_owned(), deps))
                .is_none(),
            "duplicate {id}"
        );
        if let Some(milestone) = &milestone {
            milestone_items
                .entry(milestone.clone())
                .or_default()
                .push(id);
        }
    }

    let source_set: BTreeSet<_> = source_ids.iter().cloned().collect();
    assert_eq!(source_set.len(), 75, "Godfile ledger item count changed");
    assert_eq!(
        source_ids.len(),
        source_set.len(),
        "duplicate godfile ledger id"
    );
    let roadmap_ids = rows.keys().cloned().collect();
    assert!(
        source_set.is_subset(&roadmap_ids),
        "Godfile items missing from roadmap: {:?}",
        source_set.difference(&roadmap_ids).collect::<Vec<_>>()
    );
    for (id, (_, deps)) in &rows {
        assert!(!deps.contains(id), "{id} depends on itself");
        for dep in deps {
            assert!(rows.contains_key(dep), "{id} has unknown dependency {dep}");
        }
    }
    assert_eq!(held_order_defect(&rows), None);

    let mut remaining: BTreeMap<_, _> =
        rows.into_iter().map(|(id, (_, deps))| (id, deps)).collect();
    while !remaining.is_empty() {
        let ready: Vec<_> = remaining
            .iter()
            .filter(|(_, deps)| deps.iter().all(|dep| !remaining.contains_key(dep)))
            .map(|(id, _)| id.clone())
            .collect();
        assert!(!ready.is_empty(), "roadmap dependency cycle: {remaining:?}");
        for id in ready {
            remaining.remove(&id);
        }
    }
}

#[test]
fn the_row_checker_catches_a_malformed_status_or_an_unbacked_held_row() {
    let declarations: BTreeSet<String> = ["docs/research/decl-2026-09-06.md".to_owned()]
        .into_iter()
        .collect();
    let row = |status: &str, acceptance: &str| {
        format!("| G-900 | {status} | A decision | none | none yet | {acceptance} |")
    };
    let backed = "met ([declaration](docs/research/decl-2026-09-06.md))";

    assert_eq!(row_defect(&row("held", backed), &declarations), None);
    assert_eq!(
        row_defect(&row("open", "a condensed test"), &declarations),
        None
    );
    assert!(row_defect(&row("blocked", backed), &declarations).is_some());
    assert!(row_defect(&row("held", "a condensed test"), &declarations).is_some());
    assert!(row_defect(&row("open", "TBD"), &declarations).is_some());
    assert!(row_defect(&row("held", ""), &declarations).is_some());
    assert!(
        row_defect(
            "| G-900 | held | A decision | none | none yet |",
            &declarations
        )
        .is_some()
    );
}

#[test]
fn the_status_checker_catches_a_held_row_on_an_open_dependency() {
    let rows = |status: &str| {
        BTreeMap::from([
            ("G-900".to_owned(), (status.to_owned(), BTreeSet::new())),
            (
                "G-901".to_owned(),
                ("held".to_owned(), BTreeSet::from(["G-900".to_owned()])),
            ),
        ])
    };
    assert_eq!(held_order_defect(&rows("held")), None);
    assert!(held_order_defect(&rows("open")).is_some());
}

#[test]
fn the_dependency_reader_accepts_only_the_hold_marker() {
    let items = BTreeMap::new();
    let ids = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(
        dependencies("G-020, G-023 (hold)", &items),
        Ok(ids(&["G-020", "G-023"]))
    );
    for refused in [
        "G-023 (soft)",
        "G-023 hold",
        "G-023 (hold) (hold)",
        "G-023(hold)",
        "G-023 (HOLD)",
        "(hold)",
    ] {
        assert!(
            dependencies(refused, &items).is_err(),
            "{refused:?} was read as a dependency"
        );
    }
}

#[test]
fn the_status_checker_catches_a_held_row_on_an_open_hold_edge() {
    let items = BTreeMap::new();
    let rows = |status: &str| {
        BTreeMap::from([
            ("G-900".to_owned(), (status.to_owned(), BTreeSet::new())),
            (
                "G-901".to_owned(),
                (
                    "held".to_owned(),
                    dependencies("G-900 (hold)", &items).expect("a hold edge"),
                ),
            ),
        ])
    };
    assert_eq!(held_order_defect(&rows("held")), None);
    assert!(held_order_defect(&rows("open")).is_some());
}

#[test]
fn the_legend_checker_catches_an_undefined_status() {
    let map = |defined: &str| {
        format!("## Program map\n\nA row is {defined} or `open`.\n\n## v0.3: Foundation\n")
    };
    assert_eq!(status_legend_defect(&map("`held`")), None);
    assert!(status_legend_defect(&map("held")).is_some());
}

#[test]
fn the_prior_security_audit_has_a_complete_ledger() {
    let ledger =
        std::fs::read_to_string(root().join("docs/research/security-audit-ledger-2026-09-04.md"))
            .expect("security audit ledger");
    let rows: Vec<_> = ledger
        .lines()
        .filter(|line| line.starts_with("| F-"))
        .collect();
    let expected: BTreeSet<_> = (1..=17).map(|n| format!("F-{n:02}")).collect();
    let actual: BTreeSet<_> = rows
        .iter()
        .filter_map(|line| line.split('|').nth(1))
        .map(str::trim)
        .map(str::to_owned)
        .collect();
    assert_eq!(actual, expected);
    assert_eq!(rows.len(), expected.len(), "duplicate security finding");
    assert!(rows.iter().all(|row| !row.contains("TBD")));
}
