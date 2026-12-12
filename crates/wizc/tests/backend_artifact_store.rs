use std::collections::BTreeMap;

use wizc::project;
use wizc::vm;
use wizc::vm::fault_matrix::{self, CaseFacts, MatrixRequest, SimulationWorld};
use wizexec::execution::ExecutionProfile;
use wizexec::runtime::HostRequest;
use wizvm::matrix::MatrixOptions;

const APPLICATION: &str = include_str!("../../../evals/backend-artifact-store/main.wzi");
const SEED: u64 = 41;
const SUPERVISED: &str = "backend supervised";
const REQUESTS: [(&str, &str, &str); 3] = [
    ("alpha", "alpha-v1", "artifact alpha-v1\nbase=2\nutil=3\n"),
    (
        "beta",
        "beta-v1",
        "artifact beta-v1 framed\n8:shared=5\n7:other=7\n",
    ),
    (
        "gamma",
        "gamma-v1",
        "artifact gamma-v1 framed\n6:base=2\n6:util=3\n",
    ),
];

fn violations(facts: &CaseFacts) -> Vec<String> {
    let mut found = Vec::new();
    for (id, key, body) in REQUESTS {
        let release = facts.files.contains_key(&format!("/releases/{id}"));
        let artifact = facts.files.get(&format!("/artifacts/{key}"));
        if release && artifact.map(String::as_str) != Some(body) {
            found.push(format!("{id} released without its verified artifact"));
        }
        if release && facts.stdout.contains(&format!("result {id} faulted")) {
            found.push(format!("{id} faulted and still released"));
        }
    }
    found
}

fn domain_of(text: &str) -> Option<&'static str> {
    let owner = [
        "request begin ",
        "lease enter ",
        "lease retire ",
        "lease close ",
        "upload open ",
    ]
    .iter()
    .find_map(|marker| text.strip_prefix(marker))?;
    REQUESTS
        .iter()
        .map(|(id, _, _)| *id)
        .find(|id| owner.trim_end().split('/').next() == Some(id))
}

fn world() -> SimulationWorld {
    SimulationWorld {
        files: BTreeMap::from(
            [
                ("deps/base", "base=2"),
                ("deps/util", "util=3"),
                ("deps/shared", "shared=5"),
                ("deps/other", "other=7"),
            ]
            .map(|(path, text)| (path.to_owned(), text.to_owned())),
        ),
        directories: ["artifacts", "releases"]
            .map(str::to_owned)
            .into_iter()
            .collect(),
        ..Default::default()
    }
}

#[test]
fn a_fault_injected_in_a_supervised_request_ends_that_request_only() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", APPLICATION.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let test = checked
        .world()
        .tests
        .iter()
        .position(|test| test.name == SUPERVISED)
        .unwrap();
    let world = world();
    let outcome = fault_matrix::run(
        &program,
        &checked,
        &units,
        MatrixRequest {
            test,
            seed: SEED,
            profile: ExecutionProfile::default(),
            world: &world,
            options: MatrixOptions {
                max_report_bytes: MatrixOptions::MAX_SUPPORTED_REPORT_BYTES,
                ..MatrixOptions::default()
            },
            allowance: &wizexec::authority::Allowance::default(),
            assess_publication: Some(violations),
        },
    )
    .unwrap();
    assert!(outcome.refusal.is_none(), "{:?}", outcome.refusal);
    assert!(outcome.interrupted.is_none());
    let report = outcome.report.unwrap();
    assert!(report.complete && report.execution_replay_complete);
    let baseline = &report.baseline.facts;
    assert!(baseline.failure.is_none());
    for (id, key, body) in REQUESTS {
        assert_eq!(
            baseline
                .stdout
                .matches(&format!("result {id} published\n"))
                .count(),
            1
        );
        assert_eq!(baseline.files[&format!("/artifacts/{key}")], body);
    }
    assert_eq!(report.cases.len(), baseline.host_occurrences.len());

    let mut contained = 0;
    for (target, case) in baseline.host_occurrences.iter().zip(&report.cases) {
        let facts = &case.facts;
        assert_eq!(facts, &case.replay);
        assert!(case.execution_replay_complete && case.complete);
        assert!(case.publication_assessment.assessed);
        assert!(
            case.publication_assessment.violations.is_empty(),
            "{target:?}: {:?}",
            case.publication_assessment.violations
        );
        assert!(
            facts
                .coverage
                .cleanups
                .iter()
                .all(|cleanup| !cleanup.entered || cleanup.completed || cleanup.failed.is_some()),
            "{target:?}"
        );
        let faulted = facts.stdout.matches("faulted: ").count();
        match &target.request {
            HostRequest::Stdout { text } if domain_of(text).is_some() => {
                let id = domain_of(text).unwrap();
                assert!(facts.failure.is_none(), "{target:?}: {:?}", facts.failure);
                assert_eq!(faulted, 1, "{target:?}");
                assert!(facts.stdout.contains(&format!(
                    "result {id} faulted: write to standard output failed"
                )));
                assert!(!facts.files.contains_key(&format!("/releases/{id}")));
                for (other, key, _) in REQUESTS.iter().filter(|(other, _, _)| *other != id) {
                    assert!(
                        facts
                            .stdout
                            .contains(&format!("result {other} published\n")),
                        "{target:?}: {other} completes"
                    );
                    assert!(facts.files.contains_key(&format!("/artifacts/{key}")));
                }
                contained += 1;
            }
            HostRequest::Stdout { .. } => {
                let failure = facts.failure.as_ref().unwrap();
                assert_eq!(
                    failure.message, "write to standard output failed",
                    "{target:?}"
                );
                assert_eq!(faulted, 0, "{target:?}");
            }
            _ => {
                assert!(facts.failure.is_none(), "{target:?}: {:?}", facts.failure);
                assert_eq!(faulted, 0, "{target:?}");
            }
        }
    }
    assert!(
        contained >= REQUESTS.len(),
        "every request has a stdout boundary inside its domain"
    );
}
