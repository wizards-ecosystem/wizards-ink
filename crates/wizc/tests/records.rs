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

#[test]
fn every_godfile_change_has_one_acyclic_roadmap_home() {
    let root = root();
    let godfile = std::fs::read_to_string(root.join("docs/research/archive/godfile-2026-09-03.md"))
        .expect("godfile record");
    let roadmap = std::fs::read_to_string(root.join("ROADMAP.md")).expect("roadmap");
    let source_ids = ids_with_prefix(&godfile, "#### ");
    let source_ids: Vec<_> = source_ids
        .into_iter()
        .filter(|id| id.starts_with("G-"))
        .collect();

    let mut dependencies = BTreeMap::<String, BTreeSet<String>>::new();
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
        let fields: Vec<_> = line
            .split(" | ")
            .map(|field| field.trim_matches('|').trim())
            .collect();
        assert_eq!(fields.len(), 5, "roadmap row has the wrong shape: {line}");
        assert!(fields.iter().all(|field| !field.is_empty()), "{line}");
        assert!(fields.iter().all(|field| !field.contains("TBD")), "{line}");
        let id = fields[0].to_owned();
        let deps = if fields[2] == "none" {
            BTreeSet::new()
        } else if fields[2] == "every M1 and M2 item" {
            ["M1", "M2"]
                .into_iter()
                .flat_map(|milestone| {
                    milestone_items
                        .get(milestone)
                        .into_iter()
                        .flatten()
                        .cloned()
                })
                .collect()
        } else {
            fields[2]
                .split(',')
                .map(|dep| dep.trim().to_owned())
                .collect()
        };
        assert!(
            dependencies.insert(id.clone(), deps).is_none(),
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
    let roadmap_ids = dependencies.keys().cloned().collect();
    assert!(
        source_set.is_subset(&roadmap_ids),
        "Godfile items missing from roadmap: {:?}",
        source_set.difference(&roadmap_ids).collect::<Vec<_>>()
    );
    for (id, deps) in &dependencies {
        assert!(!deps.contains(id), "{id} depends on itself");
        for dep in deps {
            assert!(
                dependencies.contains_key(dep),
                "{id} has unknown dependency {dep}"
            );
        }
    }

    let mut remaining = dependencies;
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
