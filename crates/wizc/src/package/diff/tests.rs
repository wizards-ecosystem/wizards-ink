use std::fmt::Write as _;

use super::*;
use crate::compiler_control::{CompilerProfile, CompilerRequest};
use crate::package::{Version, parse_package_file};

fn policy(text: &str) -> Policy {
    let request = CompilerRequest::new(CompilerProfile::default());
    let file = format!("[package]\nname = \"app\"\nversion = \"1.0.0\"\n\n[policy]\n{text}");
    parse_package_file(&request, "wzi.toml", &file, true)
        .expect("a policy")
        .policy
}

fn package(name: &str, version: &str, needs: &[&str], inferred: &[&str]) -> LockedPackage {
    LockedPackage {
        name: name.to_string(),
        version: Version::parse(version).expect("version"),
        source: LockSource::Registry("main".to_string()),
        tree: sha256_hex(format!("{name} {version} {inferred:?}").as_bytes()),
        dependencies: needs.iter().map(ToString::to_string).collect(),
        declared: inferred.iter().map(ToString::to_string).collect(),
        inferred: inferred.iter().map(ToString::to_string).collect(),
        native: inferred
            .iter()
            .take(1)
            .map(|_| "trusted-native".to_string())
            .collect(),
        plugins: Vec::new(),
        components: Vec::new(),
        provenance: None,
        yanked: false,
    }
}

fn lock(packages: Vec<LockedPackage>, acknowledgments: Vec<Acknowledgment>) -> Lock {
    Lock::new("0.0.1", "app", packages, acknowledgments)
}

fn direct(name: &str) -> Vec<String> {
    vec![name.to_string()]
}

#[test]
fn each_policy_decides_each_fact_it_keys() {
    let after = lock(vec![package("kit", "1.0.0", &[], &["io"])], Vec::new());
    let before = lock(Vec::new(), Vec::new());
    let keyed = || Fact::ALL.into_iter().filter(|fact| *fact != Fact::Build);
    for fact in keyed() {
        for (word, expected) in [
            ("allow", Disposition::Allow),
            ("warn", Disposition::Warn),
            ("deny", Disposition::Deny),
        ] {
            let mut text = String::new();
            for key in keyed() {
                let chosen = if key == fact { word } else { "allow" };
                writeln!(text, "{} = \"{chosen}\"", key.name()).unwrap();
            }
            let report = package_diff(&before, &after, &direct("kit@1.0.0"), &policy(&text));
            for delta in &report.changes[0].deltas {
                let wanted = if delta.fact == fact {
                    expected
                } else {
                    Disposition::Allow
                };
                assert_eq!(
                    delta.disposition,
                    wanted,
                    "{} under {word}",
                    delta.fact.name()
                );
            }
            assert_eq!(
                report.denied().len(),
                usize::from(expected == Disposition::Deny),
                "{} under {word}",
                fact.name()
            );
        }
    }
}

#[test]
fn the_defaults_warn_on_four_facts_and_allow_artifacts() {
    let report = package_diff(
        &lock(Vec::new(), Vec::new()),
        &lock(vec![package("kit", "1.0.0", &[], &["io"])], Vec::new()),
        &direct("kit@1.0.0"),
        &Policy::default(),
    );
    let marks: Vec<(Fact, Disposition)> = report.changes[0]
        .deltas
        .iter()
        .map(|delta| (delta.fact, delta.disposition))
        .collect();
    assert_eq!(
        marks,
        [
            (Fact::Declared, Disposition::Warn),
            (Fact::Inferred, Disposition::Warn),
            (Fact::Native, Disposition::Warn),
            (Fact::Provenance, Disposition::Warn),
            (Fact::Artifacts, Disposition::Allow),
        ]
    );
    assert!(report.denied().is_empty());
}

#[test]
fn a_narrowing_is_allowed_under_deny_and_an_upgrade_shows_deltas() {
    let deny = policy("declared = \"deny\"\ninferred = \"deny\"\nnative = \"deny\"\n");
    let wide = lock(
        vec![package("kit", "1.0.0", &[], &["env", "io"])],
        Vec::new(),
    );
    let narrow = lock(vec![package("kit", "1.1.0", &[], &["io"])], Vec::new());
    let report = package_diff(&wide, &narrow, &direct("kit@1.1.0"), &deny);
    assert!(report.denied().is_empty(), "{report:?}");
    let inferred = report.changes[0]
        .deltas
        .iter()
        .find(|delta| delta.fact == Fact::Inferred)
        .expect("inferred changed");
    assert_eq!(inferred.removed, ["env"]);
    assert!(inferred.added.is_empty());
    assert_eq!(report.changes[0].previous.as_deref(), Some("1.0.0"));

    let grown = package_diff(&narrow, &wide, &direct("kit@1.0.0"), &deny);
    let inferred = grown.changes[0]
        .deltas
        .iter()
        .find(|delta| delta.fact == Fact::Inferred)
        .expect("inferred changed");
    assert_eq!(inferred.added, ["env"]);
    assert!(
        !grown.changes[0]
            .deltas
            .iter()
            .any(|delta| delta.fact == Fact::Native),
        "an unchanged fact is not repeated in an upgrade"
    );
    assert_eq!(grown.denied().len(), 2, "declared and inferred both grew");
    assert!(grown.render().contains("(was 1.1.0)"));
}

#[test]
fn attribution_names_the_path_from_the_direct_dependency() {
    let after = lock(
        vec![
            package("alpha", "1.0.0", &["beta@1.0.0"], &[]),
            package("beta", "1.0.0", &["gamma@1.0.0"], &[]),
            package("gamma", "1.0.0", &[], &["io"]),
        ],
        Vec::new(),
    );
    let report = package_diff(
        &lock(Vec::new(), Vec::new()),
        &after,
        &direct("alpha@1.0.0"),
        &Policy::default(),
    );
    let gamma = report
        .changes
        .iter()
        .find(|change| change.package == "gamma")
        .expect("gamma");
    assert_eq!(gamma.via, ["alpha", "beta", "gamma"]);
    assert!(
        report
            .render()
            .contains("required by: app -> alpha -> beta -> gamma")
    );
}

#[test]
fn an_acknowledgment_covers_the_fact_it_digests_and_no_other_value() {
    let deny = policy("inferred = \"deny\"\n");
    let kit = package("kit", "1.0.0", &[], &["io"]);
    let row = |package: &LockedPackage| Acknowledgment {
        package: package.name.clone(),
        version: package.version,
        fact: Fact::Inferred,
        digest: fact_digest(package, Fact::Inferred),
    };
    let none = lock(Vec::new(), Vec::new());
    let held = lock(vec![kit.clone()], vec![row(&kit)]);
    assert!(
        package_diff(&none, &held, &direct("kit@1.0.0"), &deny)
            .denied()
            .is_empty()
    );

    let mut widened = kit.clone();
    widened.inferred.push("net".to_string());
    let stale = lock(vec![widened.clone()], vec![row(&kit)]);
    let report = package_diff(&none, &stale, &direct("kit@1.0.0"), &deny);
    assert_eq!(report.denied().len(), 1, "the old digest no longer matches");
    assert!(standing(&stale).is_empty());
    assert_eq!(
        report.commands(),
        [format!(
            "wzi audit --acknowledge kit@1.0.0 inferred {}",
            fact_digest(&widened, Fact::Inferred)
        )]
    );
}

#[test]
fn a_policy_names_five_keys_and_three_dispositions() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let read = |table: &str, root: bool| {
        let file = format!("[package]\nname = \"app\"\nversion = \"1.0.0\"\n\n{table}");
        parse_package_file(&request, "wzi.toml", &file, root)
            .err()
            .map(|error| error.code())
    };
    assert_eq!(
        read("[policy]\nbuild = \"allow\"\n", true),
        Some("unknown-package-field")
    );
    assert_eq!(
        read("[policy]\nspeed = \"warn\"\n", true),
        Some("unknown-package-field")
    );
    assert_eq!(
        read("[policy]\ninferred = \"block\"\n", true),
        Some("invalid-package-field")
    );
    assert_eq!(
        read("[policy]\ninferred = true\n", true),
        Some("invalid-package-field")
    );
    assert_eq!(
        read("[policy]\ninferred = \"deny\"\n", false),
        Some("root-only-table")
    );
    assert_eq!(read("[policy]\n", true), None);
}

#[test]
fn the_lock_round_trips_its_facts_and_refuses_an_import_it_does_not_hold() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let mut yanked = package("beta", "1.0.0", &[], &["io"]);
    yanked.yanked = true;
    let kit = package("alpha", "1.0.0", &["beta@1.0.0"], &["env"]);
    let row = Acknowledgment {
        package: "alpha".to_string(),
        version: kit.version,
        fact: Fact::Native,
        digest: fact_digest(&kit, Fact::Native),
    };
    let held = lock(vec![kit, yanked], vec![row]);
    let text = held.emit();
    assert_eq!(
        Lock::parse(&request, "wzi.lock", &text).expect("parses"),
        held
    );
    let orphaned = text.replace(
        "dependencies = [\"beta@1.0.0\"]",
        "dependencies = [\"beta@2.0.0\"]",
    );
    assert_eq!(
        Lock::parse(&request, "wzi.lock", &orphaned)
            .expect_err("an import the lock lacks")
            .code(),
        "invalid-lockfile"
    );
}
