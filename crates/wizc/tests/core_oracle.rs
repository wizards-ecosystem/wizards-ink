mod core_reference;

use core_reference::{Case, ReturnKind};
use std::collections::BTreeSet;
use wizc::{interp, project, vm};

const TEMPLATE: &str = include_str!("fixtures/embedded/templates/core_oracle/program-01.wzi");

#[derive(Clone, Copy, Debug)]
enum Spelling {
    Operators,
    Conditional,
}

fn render(case: &Case, spelling: Spelling) -> String {
    let [a, b, c] = case.booleans;
    let guard = match spelling {
        Spelling::Operators => {
            format!("(note_bool(4, {a}) && note_bool(5, {b})) || note_bool(6, {c})")
        }
        Spelling::Conditional => format!(
            "if if note_bool(4, {a}) {{ note_bool(5, {b}) }} else {{ false }} {{ true }} else {{ note_bool(6, {c}) }}"
        ),
    };
    let replacements = [
        ("@L0@", case.initial[0][0].to_string()),
        ("@L1@", case.initial[0][1].to_string()),
        ("@R0@", case.initial[1][0].to_string()),
        ("@R1@", case.initial[1][1].to_string()),
        ("@A@", case.arguments[0].to_string()),
        ("@B@", case.arguments[1].to_string()),
        ("@GUARD@", guard),
        ("@MODE@", case.return_kind.mode().to_string()),
        ("@LEFT_INDEX@", case.indices[0].to_string()),
        ("@RIGHT_INDEX@", case.indices[1].to_string()),
    ];
    let mut source = TEMPLATE.to_owned();
    for (marker, value) in replacements {
        assert_eq!(source.matches(marker).count(), 1, "{marker}");
        source = source.replace(marker, &value);
    }
    assert!(!source.contains('@'));
    source
}

fn execute(source: &str) -> [String; 2] {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    for module in &modules {
        assert!(
            module.syntax_diagnostics().is_empty(),
            "oracle program syntax: {:?}\n{source}",
            module.syntax_diagnostics()
        );
    }
    let checked = project::check_modules(&modules, 0).unwrap();
    for table in checked.module_tables() {
        assert!(
            table.diagnostics.is_empty(),
            "oracle program diagnostics: {:?}\n{source}",
            table.diagnostics
        );
    }
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut walked = Vec::new();
    let mut compiled = Vec::new();
    let arguments = vec!["main.wzi".to_owned()];
    let tree_result = interp::run_main(
        &checked,
        &units,
        arguments.clone(),
        interp::eval::TEST_SEED,
        &mut walked,
    );
    let vm_result = vm::run_main(
        &checked,
        &units,
        arguments,
        interp::eval::TEST_SEED,
        &mut compiled,
    );
    assert!(
        tree_result.is_ok() && vm_result.is_ok(),
        "ordinary oracle program must return: tree={tree_result:?}, VM={vm_result:?}\n{source}"
    );
    [
        String::from_utf8(walked).expect("UTF-8 tree output"),
        String::from_utf8(compiled).expect("UTF-8 VM output"),
    ]
}

fn retain(rows: &[serde_json::Value]) {
    if let Some(path) = std::env::var_os("WIZZY_CORE_ORACLE_CAPTURE") {
        std::fs::write(
            path,
            serde_json::to_vec_pretty(rows).expect("oracle evidence JSON"),
        )
        .expect("retain oracle evidence");
    }
}

#[test]
fn ordinary_calls_match_an_independent_core_reference() {
    let mut rows = Vec::new();
    for case in core_reference::cases() {
        let expected = core_reference::evaluate(&case);
        let expected_output = expected.output();
        for spelling in [Spelling::Operators, Spelling::Conditional] {
            let source = render(&case, spelling);
            let observed = execute(&source);
            rows.push(serde_json::json!({
                "seed": case.seed,
                "booleans": case.booleans,
                "returnKind": format!("{:?}", case.return_kind),
                "indices": case.indices,
                "arguments": case.arguments,
                "initial": case.initial,
                "spelling": format!("{spelling:?}"),
                "source": source,
                "expected": {"output": expected_output, "events": expected.events, "packed": expected.packed, "guard": expected.guard, "returned": expected.returned, "store": expected.store, "copy": expected.copy},
                "tree": observed[0],
                "vm": observed[1],
            }));
            if observed.iter().any(|output| output != &expected_output) {
                retain(&rows);
                panic!(
                    "Core oracle mismatch: {case:?}, {spelling:?}\n{source}\nexpected: {expected_output:?}\ntree: {:?}\nVM: {:?}",
                    observed[0], observed[1]
                );
            }
        }
    }
    assert_eq!(rows.len(), 96);
    retain(&rows);
}

#[test]
fn the_case_population_covers_each_contract_boundary() {
    let cases = core_reference::cases();
    assert_eq!(cases.len(), 48);
    let combinations: BTreeSet<_> = cases
        .iter()
        .map(|case| (case.booleans, case.return_kind, case.indices))
        .collect();
    assert_eq!(combinations.len(), 48);
    assert_eq!(
        cases
            .iter()
            .map(|case| case.booleans)
            .collect::<BTreeSet<_>>()
            .len(),
        8
    );
    for kind in [ReturnKind::Tail, ReturnKind::EarlyOk, ReturnKind::EarlyErr] {
        assert_eq!(
            cases.iter().filter(|case| case.return_kind == kind).count(),
            16
        );
    }
    for indices in [[0, 1], [1, 0]] {
        assert_eq!(
            cases.iter().filter(|case| case.indices == indices).count(),
            24
        );
    }
    let expectations: Vec<_> = cases.iter().map(core_reference::evaluate).collect();
    assert_eq!(
        expectations
            .iter()
            .filter(|expected| expected.events.contains(&5))
            .count(),
        24
    );
    assert_eq!(
        expectations
            .iter()
            .filter(|expected| expected.events.contains(&6))
            .count(),
        36
    );
}
