use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const ROW_STATUS: [&str; 2] = ["held", "open"];

/// The planning document's 75 ledger items, frozen at the evidence tag; each keeps exactly one roadmap row.
const LEDGER_ITEMS: [u16; 75] = [
    1, 2, 3, 4, 5, 6, 7, 8, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 40, 41, 42, 43, 44, 45, 46,
    47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82,
    90, 91, 92, 93, 94, 95, 96, 97, 98, 110, 111, 112, 113, 114, 115, 116, 117, 120, 121, 122, 123,
    130, 131, 132, 133,
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn section<'text>(text: &'text str, start: &str, end: &str) -> &'text str {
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

/// The declaration pages, as a roadmap row spells their paths.
fn declaration_pages() -> BTreeSet<String> {
    std::fs::read_dir(root().join("docs/declarations"))
        .expect("declarations")
        .map(|entry| {
            let name = entry.expect("declaration").file_name();
            format!("docs/declarations/{}", name.to_string_lossy())
        })
        .collect()
}

/// A page identifies: a section per revision with its full revision, date, record link and digest, and a plain list of held rows.
fn declaration_page_defects(
    path: &str,
    text: &str,
    held: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut defects = Vec::new();
    let mut declared = BTreeSet::new();
    if !text.contains("A row is held only as its") {
        defects.push(format!("{path} does not send a reader to the record"));
    }
    let sections: Vec<&str> = text.split("\n## Held at `").skip(1).collect();
    if sections.is_empty() {
        defects.push(format!("{path} declares no revision"));
    }
    for section in sections {
        let short = section.split('`').next().unwrap_or_default();
        let revision = section
            .split_once("| Source revision | `")
            .and_then(|(_, tail)| tail.split_once('`'))
            .map_or("", |(revision, _)| revision);
        if revision.len() != 40 || !revision.starts_with(short) {
            defects.push(format!("{path}: `{short}` has no full source revision"));
        }
        let dated = section
            .lines()
            .find_map(|line| line.strip_prefix("| Declared | "))
            .is_some_and(|rest| {
                let date = rest.as_bytes();
                date.len() > 10
                    && date[4] == b'-'
                    && date[7] == b'-'
                    && date[..10]
                        .iter()
                        .enumerate()
                        .all(|(at, byte)| at == 4 || at == 7 || byte.is_ascii_digit())
            });
        if !dated {
            defects.push(format!("{path}: `{short}` has no declaration date"));
        }
        let recorded = section
            .lines()
            .find(|line| line.starts_with("| Record | "))
            .is_some_and(|line| {
                line.contains("/blob/evidence-")
                    && line.split('`').any(|code| {
                        code.len() == 64 && code.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
            });
        if !recorded {
            defects.push(format!("{path}: `{short}` lacks its record link or digest"));
        }
        let Some(rows) = section.lines().find_map(|line| line.strip_prefix("Rows: ")) else {
            defects.push(format!("{path}: `{short}` lists no rows"));
            continue;
        };
        for id in rows.split(", ") {
            if id.len() != 5 || !id.starts_with("G-") {
                defects.push(format!("{path}: `{short}` rows are not a plain list: {id}"));
                continue;
            }
            declared.insert(id.to_owned());
            if !held.get(id).is_some_and(|acceptance| {
                acceptance.contains(path) && acceptance.contains(&format!("Held at `{short}`"))
            }) {
                defects.push(format!("{path} declares {id}, which is not held on it"));
            }
        }
    }
    for (id, acceptance) in held {
        if acceptance.contains(path) && !declared.contains(id) {
            defects.push(format!("{id} links {path}, which does not declare it"));
        }
    }
    defects
}

/// A milestone row: six fields, a closed status, no placeholder and, once held, its declaration.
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

/// A bare id is a start edge and `(hold)` a hold edge ([ADR-0149]); any other marker is refused.
fn dependencies(cell: &str) -> Result<BTreeSet<String>, String> {
    if cell == "none" {
        return Ok(BTreeSet::new());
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

/// Held out of order is forbidden, so a row is ready exactly when it is open and every start edge is held.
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

/// Every Status value is defined where a reader meets the tables.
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
                .filter(|number| {
                    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                })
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
    let constitution = std::fs::read_to_string(
        root()
            .join("docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md"),
    )
    .expect("constitutional decision");
    let expected: BTreeSet<_> = (1..=18).map(|number| format!("D{number:02}")).collect();
    let ids: Vec<_> = constitution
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
    assert_eq!(
        unique, expected,
        "the constitution does not cover D01 to D18"
    );
    assert_eq!(ids.len(), expected.len(), "duplicate owner decision");
}

#[test]
fn every_roadmap_row_is_well_formed_and_acyclic() {
    let roadmap = std::fs::read_to_string(root().join("ROADMAP.md")).expect("roadmap");
    let declarations = declaration_pages();
    assert!(!declarations.is_empty(), "no declaration page exists");
    assert_eq!(status_legend_defect(&roadmap), None);

    let mut rows = BTreeMap::<String, (String, BTreeSet<String>)>::new();
    for line in roadmap.lines() {
        if !line.starts_with("| G-") {
            continue;
        }
        assert_eq!(row_defect(line, &declarations), None);
        let fields: Vec<_> = line
            .split(" | ")
            .map(|field| field.trim_matches('|').trim())
            .collect();
        let id = fields[0].to_owned();
        let deps = dependencies(fields[3]).unwrap_or_else(|defect| panic!("{id}: {defect}"));
        assert!(
            rows.insert(id.clone(), (fields[1].to_owned(), deps))
                .is_none(),
            "duplicate {id}"
        );
    }
    let missing: Vec<String> = LEDGER_ITEMS
        .iter()
        .map(|number| format!("G-{number:03}"))
        .filter(|id| !rows.contains_key(id))
        .collect();
    assert!(
        missing.is_empty(),
        "ledger items missing from the roadmap: {missing:?}"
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
fn every_declaration_page_binds_its_rows() {
    let roadmap = std::fs::read_to_string(root().join("ROADMAP.md")).expect("roadmap");
    let held: BTreeMap<String, String> = roadmap
        .lines()
        .filter(|line| line.starts_with("| G-"))
        .filter_map(|line| {
            let fields: Vec<_> = line
                .split(" | ")
                .map(|field| field.trim_matches('|').trim())
                .collect();
            (fields.get(1) == Some(&"held")).then(|| {
                (
                    fields[0].to_owned(),
                    fields.get(5).copied().unwrap_or("").to_owned(),
                )
            })
        })
        .collect();
    let mut defects = Vec::new();
    for path in declaration_pages() {
        let text = std::fs::read_to_string(root().join(&path)).expect("declaration page");
        defects.extend(declaration_page_defects(&path, &text, &held));
    }
    assert_eq!(defects, Vec::<String>::new());
}

#[test]
fn the_declaration_checker_names_what_a_page_lacks() {
    let path = "docs/declarations/m9.md";
    let page = format!(
        "# M9\n\nA row is held only as its record states.\n\n## Held at `abc1234`\n\n\
         | Source revision | `abc1234{}` |\n| Declared | 2026-11-02 |\n\
         | Record | [r](https://example.invalid/blob/evidence-2026-11/r.md), SHA-256 `{}` |\n\n\
         Rows: G-900\n",
        "0".repeat(33),
        "a".repeat(64)
    );
    let held = |id: &str| {
        BTreeMap::from([(
            id.to_owned(),
            format!("Held at `abc1234` ([declaration]({path}))"),
        )])
    };
    assert!(declaration_page_defects(path, &page, &held("G-900")).is_empty());
    for (broken, wanted) in [
        (page.replace("`abc1234000", "`abc"), "full source revision"),
        (page.replace("2026-11-02", "soon"), "declaration date"),
        (
            page.replace("/blob/evidence-2026-11", "/blob/main"),
            "record link",
        ),
        (
            page.replace(&"a".repeat(64), "short"),
            "record link or digest",
        ),
        (page.replace("Rows: G-900", ""), "lists no rows"),
        (
            page.replace("Rows: G-900", "Rows: G-900 held on one host"),
            "plain list",
        ),
        (
            page.replace("A row is held only as its", "Each row is"),
            "send a reader",
        ),
        ("# M9\n".to_owned(), "declares no revision"),
    ] {
        let found = declaration_page_defects(path, &broken, &held("G-900"));
        assert!(
            found.iter().any(|defect| defect.contains(wanted)),
            "{wanted}: {found:?}"
        );
    }
    assert!(!declaration_page_defects(path, &page, &held("G-901")).is_empty());
    assert!(!declaration_page_defects(path, &page, &BTreeMap::new()).is_empty());
}

#[test]
fn the_row_checker_catches_a_malformed_status_or_an_unbacked_held_row() {
    let declarations: BTreeSet<String> =
        ["docs/declarations/m0.md".to_owned()].into_iter().collect();
    let row = |status: &str, acceptance: &str| {
        format!("| G-900 | {status} | A decision | none | none yet | {acceptance} |")
    };
    let backed = "met ([declaration](docs/declarations/m0.md))";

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
    let ids = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(
        dependencies("G-020, G-023 (hold)"),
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
            dependencies(refused).is_err(),
            "{refused:?} was read as a dependency"
        );
    }
}

#[test]
fn the_status_checker_catches_a_held_row_on_an_open_hold_edge() {
    let rows = |status: &str| {
        BTreeMap::from([
            ("G-900".to_owned(), (status.to_owned(), BTreeSet::new())),
            (
                "G-901".to_owned(),
                (
                    "held".to_owned(),
                    dependencies("G-900 (hold)").expect("a hold edge"),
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
