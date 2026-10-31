use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const OLD_PREFIX_ORACLE: &str = "agrees with the batch check on the same prefix";

const TYPED_STOPS: [&str; 4] = [
    "compiler-budget-exceeded",
    "compiler-cancelled",
    "compiler-allocation-failed",
    "compiler-invalidated",
];

/// Sentences that once stated planned behavior as current, or current
/// behavior as planned, on the page named; each may not return.
const STALE_CLAIMS: [(&str, &str); 3] = [
    (
        "docs/design/compiler-architecture.md",
        "arrives with typed holes",
    ),
    ("docs/design/compiler-architecture.md", "has no roadmap row"),
    ("docs/design/authority.md", "recovered today by"),
];

/// One row of the roadmap's M2 delivery-stage table: the stage id, what it
/// delivers, and the stage or roadmap ids it requires.
struct Stage {
    id: String,
    delivers: String,
    requires: Vec<String>,
}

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

fn stages(text: &str) -> Vec<Stage> {
    stage_rows(text, "| M2-S")
}

fn stage_rows(text: &str, prefix: &str) -> Vec<Stage> {
    text.lines()
        .filter(|line| line.starts_with(prefix))
        .map(|line| {
            let cells: Vec<&str> = line.trim_matches('|').split(" | ").map(str::trim).collect();
            assert_eq!(cells.len(), 5, "stage row has the wrong shape: {line}");
            Stage {
                id: cells[0].to_owned(),
                delivers: cells[1].to_owned(),
                requires: cells[3]
                    .split(',')
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(|id| id.strip_suffix(" (hold)").unwrap_or(id).to_owned())
                    .collect(),
            }
        })
        .collect()
}

fn milestone_order_defect(text: &str) -> Option<String> {
    let m1 = stage_rows(text, "| M1-S");
    if m1.is_empty() {
        return Some("the M1 stages are missing".to_owned());
    }
    let mut graph = m1;
    graph.extend(stages(text));
    let mut later = BTreeSet::new();
    let mut after_m1 = false;
    for line in text.lines() {
        if line.starts_with("### M2:") {
            after_m1 = true;
        }
        if !line.starts_with("| G-") {
            continue;
        }
        let cells: Vec<_> = line.trim_matches('|').split(" | ").map(str::trim).collect();
        if cells.len() != 6 || !matches!(cells[1], "open" | "held") {
            continue;
        }
        if after_m1 {
            later.insert(cells[0].to_owned());
        }
        graph.push(Stage {
            id: cells[0].to_owned(),
            delivers: cells[2].to_owned(),
            requires: if after_m1 {
                Vec::new()
            } else {
                cells[3]
                    .split(',')
                    .map(str::trim)
                    .filter(|id| !id.is_empty() && *id != "none")
                    .map(|id| id.strip_suffix(" (hold)").unwrap_or(id).to_owned())
                    .collect()
            },
        });
    }
    later.extend(
        graph
            .iter()
            .filter(|s| s.id.starts_with("M2-"))
            .map(|s| s.id.clone()),
    );
    if let Some(defect) = stage_order_defect(&graph, &BTreeSet::new()) {
        return Some(defect);
    }
    for stage in graph.iter().filter(|s| s.id.starts_with("M1-")) {
        for target in &later {
            if stage_reaches(&graph, &stage.id, target, &mut BTreeSet::new()) {
                return Some(format!("{} requires later delivery {target}", stage.id));
            }
        }
    }
    None
}

fn roadmap_rows(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter_map(|line| line.strip_prefix("| G-"))
        .filter_map(|rest| rest.split(' ').next())
        .map(|number| format!("G-{number}"))
        .collect()
}

/// Whether `from` reaches `to` through stage prerequisites alone.
fn stage_reaches(stages: &[Stage], from: &str, to: &str, seen: &mut BTreeSet<String>) -> bool {
    let Some(stage) = stages.iter().find(|stage| stage.id == from) else {
        return false;
    };
    for id in &stage.requires {
        if id == to || (seen.insert(id.clone()) && stage_reaches(stages, id, to, seen)) {
            return true;
        }
    }
    false
}

/// Why a stage table is not a usable delivery order, or `None` when it is:
/// every id is unique and resolves, and no stage requires itself.
fn stage_order_defect(stages: &[Stage], rows: &BTreeSet<String>) -> Option<String> {
    let ids: BTreeSet<&str> = stages.iter().map(|stage| stage.id.as_str()).collect();
    if ids.len() != stages.len() {
        return Some("a stage id is claimed twice".to_owned());
    }
    for stage in stages {
        for id in &stage.requires {
            if !ids.contains(id.as_str()) && !rows.contains(id) {
                return Some(format!(
                    "{} requires {id}, which is neither a stage nor a roadmap row",
                    stage.id
                ));
            }
        }
        if stage_reaches(stages, &stage.id, &stage.id, &mut BTreeSet::new()) {
            return Some(format!("{} requires itself through the stages", stage.id));
        }
    }
    None
}

/// The order the milestone exists to fix: networking waits on the secrets
/// primitives, and the secrets primitives never wait on the joint witness.
fn secrets_precede_networking(stages: &[Stage]) -> Result<(), String> {
    let find = |id: &str, word: &str| {
        stages
            .iter()
            .find(|stage| stage.id == id)
            .filter(|stage| stage.delivers.to_lowercase().contains(word))
            .ok_or_else(|| format!("no stage {id} delivering {word:?}"))
    };
    let secrets = find("M2-S3", "secrets")?;
    let networking = find("M2-S4", "networking")?;
    let witness = find("M2-S5", "witness")?;
    if !stage_reaches(stages, &networking.id, &secrets.id, &mut BTreeSet::new()) {
        return Err("networking does not require the secrets stage".to_owned());
    }
    if stage_reaches(stages, &secrets.id, &witness.id, &mut BTreeSet::new()) {
        return Err("the secrets stage waits on the integration witness".to_owned());
    }
    if !stage_reaches(stages, &witness.id, &networking.id, &mut BTreeSet::new()) {
        return Err("the integration witness does not require networking".to_owned());
    }
    Ok(())
}

/// Why a G-031 row is not the witness-based contract, or `None` when it is.
fn prefix_query_defect(row: &str) -> Option<String> {
    if row.contains(OLD_PREFIX_ORACLE) {
        return Some(format!(
            "the row treats the batch checker as the oracle: {OLD_PREFIX_ORACLE:?}"
        ));
    }
    [
        "witness",
        "possible",
        "impossible",
        "unknown",
        "compiler-cancelled",
    ]
    .into_iter()
    .find(|word| !row.contains(word))
    .map(|word| format!("the row never mentions {word:?}"))
}

/// Why the source row of the pass-contract table conflates recovery with
/// operation refusal, or `None` when it keeps them apart.
fn source_pass_defect(table: &str) -> Option<String> {
    let Some(row) = table
        .lines()
        .find(|line| line.starts_with("| Source to lossless"))
    else {
        return Some("the source pass row is missing".to_owned());
    };
    if row.contains("| Any text |") {
        return Some("the source row admits any text unconditionally".to_owned());
    }
    TYPED_STOPS
        .into_iter()
        .find(|stop| !row.contains(stop))
        .map(|stop| format!("the source row never names the typed stop {stop:?}"))
}

fn first_stale_claim<'claims>(text: &str, claims: &[(&str, &'claims str)]) -> Option<&'claims str> {
    claims
        .iter()
        .map(|(_, claim)| *claim)
        .find(|claim| text.contains(claim))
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

#[test]
fn m1_delivery_has_no_dependency_on_later_milestones() {
    let roadmap = std::fs::read_to_string(root().join("ROADMAP.md")).expect("roadmap");
    assert_eq!(milestone_order_defect(&roadmap), None);

    let table = |first: &str, second: &str| {
        format!(
            "### M1: Current execution\n\
             | G-048 | open | Numerics | none | law | current execution |\n\
             | M1-S1 | Numerics | G-048 | {first} | current boundaries |\n\
             | M1-S2 | Declaration | gate | {second} | evidence |\n\
             ### M2: Foreign boundaries\n\
             | G-077 | open | Native ABI | G-048 | law | foreign library |\n\
             | M2-S1 | ABI integration | G-077 | G-077 | foreign witness |\n"
        )
    };
    assert_eq!(milestone_order_defect(&table("G-048", "M1-S1")), None);
    assert!(milestone_order_defect(&table("G-077", "M1-S1")).is_some());
    assert!(milestone_order_defect(&table("M2-S1", "M1-S1")).is_some());
    assert!(milestone_order_defect(&table("M1-S2", "M1-S1")).is_some());
    assert!(milestone_order_defect(&table("G-999", "M1-S1")).is_some());
    let indirect =
        table("G-048", "M1-S1").replace("Numerics | none | law", "Numerics | G-077 (hold) | law");
    assert!(milestone_order_defect(&indirect).is_some());
}

/// G-070 and G-134 used to depend on each other through the acceptance
/// column; the stage table is the order that replaced the loop.
#[test]
fn m2_delivery_stages_are_ordered_and_acyclic() {
    let roadmap = std::fs::read_to_string(root().join("ROADMAP.md")).expect("roadmap");
    let stages = stages(&roadmap);
    assert!(stages.len() >= 5, "the M2 delivery stages are missing");
    assert_eq!(stage_order_defect(&stages, &roadmap_rows(&roadmap)), None);
    secrets_precede_networking(&stages).expect("the M2 delivery order");
    assert!(
        roadmap.contains("#### M2 delivery stages"),
        "the stage table lost its anchor heading"
    );
}

#[test]
fn the_stage_checker_catches_loops_and_missing_prerequisites() {
    let rows: BTreeSet<String> = ["G-072".to_owned(), "G-090".to_owned()]
        .into_iter()
        .collect();
    let table = |s3: &str, s4: &str, s5: &str| {
        format!(
            "| M2-S1 | The threat model | G-072 | G-072 | held |\n\
             | M2-S2 | The capability substrate | G-070 | M2-S1 | held |\n\
             | M2-S3 | Secrets and crypto | G-134 | {s3} | held |\n\
             | M2-S4 | Networking | G-070 | {s4} | held |\n\
             | M2-S5 | The joint witness | gate | {s5} | held |\n"
        )
    };
    let good = stages(&table("M2-S2", "M2-S3", "M2-S4, G-090"));
    assert_eq!(stage_order_defect(&good, &rows), None);
    assert_eq!(secrets_precede_networking(&good), Ok(()));

    let looped = stages(&table("M2-S4", "M2-S3", "M2-S4"));
    assert!(
        stage_order_defect(&looped, &rows).is_some(),
        "a loop passed"
    );

    let dangling = stages(&table("M2-S9", "M2-S3", "M2-S4"));
    assert!(
        stage_order_defect(&dangling, &rows).is_some(),
        "a dangling id passed"
    );

    let held_after = stages(&table("M2-S2", "M2-S3", "M2-S4, G-090 (hold)"));
    assert_eq!(stage_order_defect(&held_after, &rows), None);
    let annotated = stages(&table("M2-S2", "M2-S3", "M2-S4, G-090 (soft)"));
    assert!(
        stage_order_defect(&annotated, &rows).is_some(),
        "an unknown annotation passed"
    );

    let network_first = stages(&table("M2-S2", "M2-S2", "M2-S4"));
    assert!(secrets_precede_networking(&network_first).is_err());

    let circular_witness = stages(&table("M2-S5", "M2-S3", "G-090"));
    assert!(secrets_precede_networking(&circular_witness).is_err());
}

#[test]
fn the_prefix_query_contract_is_witness_based() {
    let roadmap = std::fs::read_to_string(root().join("ROADMAP.md")).expect("roadmap");
    let row = roadmap
        .lines()
        .find(|line| line.starts_with("| G-031 |"))
        .expect("the G-031 row");
    assert_eq!(prefix_query_defect(row), None);

    let old = format!(
        "| G-031 | ... | witness possible impossible unknown compiler-cancelled {OLD_PREFIX_ORACLE} |"
    );
    assert!(
        prefix_query_defect(&old).is_some(),
        "the old oracle wording passed"
    );
    assert!(
        prefix_query_defect("| G-031 | ... | possible impossible unknown |").is_some(),
        "a row without witnesses passed"
    );
}

#[test]
fn pass_contracts_distinguish_recovery_from_typed_refusal() {
    let page = std::fs::read_to_string(root().join("docs/design/compiler-architecture.md"))
        .expect("compiler architecture");
    assert_eq!(source_pass_defect(&page), None);

    let old = "| Source to lossless tree and arena AST | Any text | The bytes reconstruct | Error nodes and marks | A mark, never a stop | G-023 |\n";
    assert!(
        source_pass_defect(old).is_some(),
        "the old source row passed"
    );
    assert!(source_pass_defect("| Checked program to WIR-M bytecode | ... |\n").is_some());
}

#[test]
fn corrected_stale_claims_do_not_return() {
    for (page, claim) in STALE_CLAIMS {
        let text = std::fs::read_to_string(root().join(page)).expect(page);
        assert!(!text.contains(claim), "{page} says {claim:?} again");
    }
    assert_eq!(
        first_stale_claim("expectedType arrives with typed holes", &STALE_CLAIMS),
        Some("arrives with typed holes")
    );
    assert_eq!(
        first_stale_claim("scopes are recovered today by propagation", &STALE_CLAIMS),
        Some("recovered today by")
    );
    assert_eq!(first_stale_claim("nothing stale here", &STALE_CLAIMS), None);
}
