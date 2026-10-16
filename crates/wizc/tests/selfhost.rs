//! The self-hosting rehearsal keeps compiling.
//!
//! [`generated/selfhost`](../../../generated/selfhost) is a compiler for a small
//! language written in Wizzy, and it is the evidence that the language carries a
//! compiler at the shape v0.4 asks for. It is the largest Wizzy program in the
//! repository, so it is also the one most likely to be broken silently by a
//! change to the language it is written in.
//!
//! Checking and formatting it are cheap and run here. Executing its own test
//! suite on both backends takes long enough to belong with the other randomised
//! gates, so it is ignored by default and named in the nightly run.

use std::path::{Path, PathBuf};

use wizc::interp::{self, ModuleUnit, TestRun};
use wizc::project::{self, ModuleData};
use wizc::{fmt, vm};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../generated/selfhost")
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|m| m.unit()).collect()
}

#[test]
fn the_rehearsal_checks_clean() {
    let (modules, entry) = project::load_project(&root()).expect("the rehearsal loads");
    let checked = project::check_modules(&modules, entry).unwrap();
    let found: Vec<String> = checked
        .module_tables()
        .iter()
        .flat_map(|table| &table.diagnostics)
        .map(|d| format!("{}: {}", d.code, d.message))
        .collect();
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn the_rehearsal_is_canonical() {
    let (modules, _) = project::load_project(&root()).expect("the rehearsal loads");
    for module in modules.iter().filter(|m| !m.is_prelude()) {
        let formatted = fmt::format(&module.source).expect("the rehearsal parses");
        assert_eq!(
            formatted, module.source,
            "{} is not in canonical wzi fmt form",
            module.path
        );
    }
}

/// The rehearsal's constant folder rewrites each function body with a struct
/// update, `FnDecl(..decl, body: ...)` ([ADR-0156]): its tests run on both
/// backends here, outside the nightly run of the whole suite.
#[test]
fn the_folding_transformation_runs_on_both_backends() {
    let (modules, entry) = project::load_project(&root()).expect("the rehearsal loads");
    let checked = project::check_modules(&modules, entry).unwrap();
    assert!(!checked.has_errors());
    let units = units(&modules);
    let walked = interp::run_tests(&checked, &units, interp::eval::TEST_SEED, Some("fold"))
        .expect("program is executable");
    let compiled = vm::run_tests(&checked, &units, interp::eval::TEST_SEED, Some("fold"))
        .expect("program is executable");
    for outcome in [&walked, &compiled] {
        let names: Vec<&str> = outcome.tests.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "folding rewrites the body and keeps the rest of the declaration",
                "a folded program computes what the original does"
            ]
        );
        assert!(
            outcome.tests.iter().all(|t| t.failure.is_none()),
            "{:#?}",
            outcome.tests
        );
    }
}

/// Runs with the nightly gates: two backends over a 2,000-line program.
#[test]
#[ignore]
fn the_rehearsal_passes_its_own_tests_on_both_backends() {
    let (modules, entry) = project::load_project(&root()).expect("the rehearsal loads");
    let checked = project::check_modules(&modules, entry).unwrap();
    assert!(!checked.has_errors());
    let units = units(&modules);

    let walked = interp::run_tests(&checked, &units, interp::eval::TEST_SEED, None)
        .expect("program is executable");
    let compiled = vm::run_tests(&checked, &units, interp::eval::TEST_SEED, None)
        .expect("program is executable");

    let failed: Vec<&TestRun> = walked
        .tests
        .iter()
        .chain(&compiled.tests)
        .filter(|test| test.failure.is_some())
        .collect();
    assert!(failed.is_empty(), "{failed:#?}");

    let walked_names: Vec<&str> = walked.tests.iter().map(|t| t.name.as_str()).collect();
    let compiled_names: Vec<&str> = compiled.tests.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(walked_names, compiled_names, "the backends disagreed");
    assert!(walked.tests.len() >= 47, "{} tests ran", walked.tests.len());
}
