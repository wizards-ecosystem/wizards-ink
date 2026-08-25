//! A whole project, loaded the way the CLI loads one.
//!
//! `load_project` once returned its modules without the prelude, and the only
//! symptom was an index off the end of the units list while compiling — from
//! a command nothing exercised.

use std::path::PathBuf;

use wizc::interp::ModuleUnit;
use wizc::project::{self, ModuleData};

fn scaffold(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("wizzy-{name}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("src");
    std::fs::create_dir_all(root.join("tests")).expect("tests");
    std::fs::write(
        root.join("wzi.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n"),
    )
    .expect("manifest");
    std::fs::write(
        root.join("src/main.wzi"),
        "fn main() uses io {\n    let xs = [1, 2, 3]\n    print(\"{xs.map(fn(n) { n * 2 })}\")\n}\n",
    )
    .expect("main");
    std::fs::write(
        root.join("tests/main_test.wzi"),
        "test \"it works\" {\n    assert [1, 2].map(fn(n) { n + 1 }) == [2, 3]\n}\n",
    )
    .expect("test");
    root
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules
        .iter()
        .map(|m| ModuleUnit {
            name: m.name.clone(),
            path: m.path.clone(),
            source: &m.source,
            ast: &m.lowered.module,
        })
        .collect()
}

#[test]
fn a_scaffolded_project_checks_runs_and_tests() {
    let root = scaffold("project");
    let (modules, entry) = project::load_project(&root).expect("a project");
    assert!(
        modules.iter().any(|m| m.is_prelude()),
        "a program is assembled with the prelude"
    );
    let checked = project::check_modules(&modules, entry);
    assert!(!checked.has_errors());

    let units = units(&modules);
    let mut out = Vec::new();
    wizc::vm::run_main(
        &checked,
        &units,
        vec![".".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut out,
    )
    .expect("no panic");
    assert_eq!(String::from_utf8(out).expect("utf-8"), "[2, 4, 6]\n");

    let mut out = Vec::new();
    let outcome = wizc::vm::run_tests(&checked, &units, wizc::interp::eval::TEST_SEED, &mut out);
    assert_eq!(outcome.passed, vec!["it works".to_string()]);
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_single_file_program_is_assembled_the_same_way() {
    let root = scaffold("single");
    let modules = project::load_program(&root.join("src/main.wzi")).expect("a program");
    assert!(modules.iter().any(|m| m.is_prelude()));
    let checked = project::check_modules(&modules, 0);
    assert!(!checked.has_errors());
    let _ = std::fs::remove_dir_all(&root);
}
