use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::Deserialize;
use wizc::{interp, project, vm};

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Expected {
    Int(i64),
    Bool(bool),
}

impl fmt::Display for Expected {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(value) => value.fmt(out),
            Self::Bool(value) => value.fmt(out),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    operation: String,
    arguments: Vec<i64>,
    expected: Expected,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Vectors {
    schema: u32,
    counts: BTreeMap<String, usize>,
    cases: Vec<Case>,
}

fn vectors() -> Vectors {
    let vectors: Vectors =
        serde_json::from_str(include_str!("fixtures/scalar-oracle.json")).expect("oracle vectors");
    assert_eq!(vectors.schema, 1);
    assert_eq!(vectors.cases.len(), 828);
    assert_eq!(vectors.counts.len(), 20);
    let mut counts = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for case in &vectors.cases {
        assert!(seen.insert((&case.operation, &case.arguments)));
        *counts.entry(case.operation.clone()).or_default() += 1usize;
    }
    assert_eq!(counts, vectors.counts);
    vectors
}

fn source(vectors: &Vectors) -> String {
    let mut calls = String::new();
    for case in &vectors.cases {
        let arguments = case
            .arguments
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        calls.push_str(&format!(
            "    print(\"{{{}({arguments})}}\")\n",
            case.operation
        ));
    }
    include_str!("fixtures/embedded/templates/scalar_oracle/program-01.wzi")
        .replace("$CALLS", calls.trim_end())
}

fn checked(source: &str) -> (Vec<project::ModuleData>, wizc::check::Checked) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    assert!(
        modules
            .iter()
            .all(|module| module.syntax_diagnostics().is_empty())
    );
    let checked = project::check_modules(&modules, 0).unwrap();
    for tables in checked.module_tables() {
        assert!(tables.diagnostics.is_empty(), "{:?}", tables.diagnostics);
    }
    (modules, checked)
}

fn compare(vectors: &Vectors, output: &[u8], backend: &str) {
    let output = std::str::from_utf8(output).expect("scalar output is UTF-8");
    let lines: Vec<_> = output.lines().collect();
    assert_eq!(lines.len(), vectors.cases.len(), "{backend} output length");
    for (case, line) in vectors.cases.iter().zip(lines) {
        assert_eq!(line, case.expected.to_string(), "{backend}: {case:?}");
    }
    let expected: String = vectors
        .cases
        .iter()
        .map(|case| format!("{}\n", case.expected))
        .collect();
    assert_eq!(output, expected, "{backend} exact output");
}

#[test]
fn tree_and_vm_match_independent_integer_vectors() {
    let vectors = vectors();
    let (modules, checked) = checked(&source(&vectors));
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut tree = Vec::new();
    interp::run_main(
        &checked,
        &units,
        Vec::new(),
        interp::eval::TEST_SEED,
        &mut tree,
    )
    .expect("tree scalar execution");
    compare(&vectors, &tree, "tree");
    let mut output = Vec::new();
    vm::run_main(
        &checked,
        &units,
        Vec::new(),
        interp::eval::TEST_SEED,
        &mut output,
    )
    .expect("VM scalar execution");
    compare(&vectors, &output, "VM");
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn complete_native_functions_match_independent_integer_vectors() {
    use wizc::native::{NativeOutcome, NativeProgram, NativeValue};

    let vectors = vectors();
    let (modules, checked) = checked(&source(&vectors));
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).expect("executable scalar program");
    let native = NativeProgram::compile(&program).expect("native scalar program");
    let mut bodies = BTreeMap::new();
    for operation in vectors.counts.keys() {
        let matches: Vec<_> = program
            .bodies()
            .iter()
            .enumerate()
            .filter(|(_, body)| &body.name == operation)
            .map(|(index, _)| vm::code::BodyId(index as u32))
            .collect();
        assert_eq!(matches.len(), 1, "unique body for {operation}");
        let body = matches[0];
        assert!(
            native.supports(body),
            "complete native lowering: {operation}"
        );
        bodies.insert(operation, body);
    }
    for case in &vectors.cases {
        let arguments: Vec<_> = case
            .arguments
            .iter()
            .copied()
            .map(NativeValue::Int)
            .collect();
        let expected = match case.expected {
            Expected::Int(value) => NativeValue::Int(value),
            Expected::Bool(value) => NativeValue::Bool(value),
        };
        assert_eq!(
            native.run_scalar(bodies[&case.operation], &arguments),
            Ok(NativeOutcome::Returned(expected)),
            "{case:?}"
        );
    }
}
