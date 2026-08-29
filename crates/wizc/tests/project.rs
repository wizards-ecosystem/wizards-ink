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
        include_str!("fixtures/embedded/programs/project/scaffold-01.wzi"),
    )
    .expect("main");
    std::fs::write(
        root.join("tests/main_test.wzi"),
        include_str!("fixtures/embedded/programs/project/scaffold-02.wzi"),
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

    let outcome = wizc::vm::run_tests(&checked, &units, wizc::interp::eval::TEST_SEED, None);
    let names: Vec<&str> = outcome.tests.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, vec!["it works"]);
    assert_eq!(outcome.failed(), 0, "{:?}", outcome.tests);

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

/// A module is named by what the file is called, not by what the filesystem
/// will answer to.
///
/// `load_program` asked whether `A.wzi` existed and NTFS said yes for `a.wzi`,
/// then registered the module under the *import's* spelling — while
/// `load_project` named it from the file. The same tree gave opposite answers
/// depending on which way it was loaded, and a program that "worked" here could
/// not build on Linux.
#[test]
fn an_import_matches_the_file_name_exactly() {
    let root = std::env::temp_dir().join("wizzy-project-case");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("temp");
    std::fs::write(
        root.join("src/main.wzi"),
        include_str!(
            "fixtures/embedded/programs/project/an_import_matches_the_file_name_exactly-01.wzi"
        ),
    )
    .expect("write");
    std::fs::write(
        root.join("src/a.wzi"),
        include_str!(
            "fixtures/embedded/programs/project/an_import_matches_the_file_name_exactly-02.wzi"
        ),
    )
    .expect("write");

    // Neither way finds it, which is the point: they agree.
    let program = project::load_program(&root.join("src/main.wzi")).expect("loads");
    assert!(
        !program.iter().any(|m| m.name == "A"),
        "a case-insensitive filesystem answered for `A`"
    );
    let (project, entry) = project::load_project(&root).expect("loads");
    assert!(!project.iter().any(|m| m.name == "A"));
    let _ = entry;

    // Spelled the way the file is, both find it.
    std::fs::write(
        root.join("src/main.wzi"),
        include_str!(
            "fixtures/embedded/programs/project/an_import_matches_the_file_name_exactly-03.wzi"
        ),
    )
    .expect("write");
    let program = project::load_program(&root.join("src/main.wzi")).expect("loads");
    assert!(
        program.iter().any(|m| m.name == "a"),
        "exact name not found"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Two files of the same name are one module name, and an `import` of it can
/// only mean one of them. Both used to load, the later one won, and a program
/// in `src/` silently ran the copy in `tests/`.
#[test]
fn two_files_cannot_be_the_same_module() {
    let root = std::env::temp_dir().join("wizzy-project-dup");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("temp");
    std::fs::create_dir_all(root.join("tests")).expect("temp");
    for dir in ["src", "tests"] {
        std::fs::write(
            root.join(dir).join("foo.wzi"),
            format!(
                include_str!(
                    "fixtures/embedded/templates/project/two_files_cannot_be_the_same_module-01.wzi"
                ),
                dir = dir
            ),
        )
        .expect("write");
    }
    let Err(error) = project::load_project(&root) else {
        panic!("two modules named `foo` were both loaded");
    };
    assert_eq!(error.code, "duplicate-module");
    assert!(error.message.contains("foo"), "{}", error.message);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn imported_variants_stay_qualified_in_expressions_and_patterns() {
    let root = std::env::temp_dir().join("wizzy-project-imported-variants");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("temp");
    std::fs::write(
        root.join("src/types.wzi"),
        include_str!("fixtures/embedded/projects/variants/imported/types.wzi"),
    )
    .expect("types");
    std::fs::write(
        root.join("src/main.wzi"),
        include_str!("fixtures/embedded/projects/variants/imported/main.wzi"),
    )
    .expect("main");

    let (modules, entry) = project::load_project(&root).expect("project");
    let checked = project::check_modules(&modules, entry);
    assert!(!checked.has_errors(), "{:?}", checked.module_tables);
    wizc::vm::run_main(
        &checked,
        &units(&modules),
        vec!["main".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut Vec::new(),
    )
    .expect("qualified variants run");

    std::fs::write(
        root.join("src/main.wzi"),
        include_str!("fixtures/embedded/projects/variants/imported/unqualified.wzi"),
    )
    .expect("unqualified main");
    let (modules, entry) = project::load_project(&root).expect("project");
    let checked = project::check_modules(&modules, entry);
    assert!(checked.module_tables.iter().any(|table| {
        table
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "unknown-name")
    }));

    std::fs::write(
        root.join("src/main.wzi"),
        include_str!("fixtures/embedded/projects/variants/imported/lowercase.wzi"),
    )
    .expect("lowercase main");
    let (modules, entry) = project::load_project(&root).expect("project");
    let checked = project::check_modules(&modules, entry);
    assert!(checked.module_tables.iter().any(|table| {
        table.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "variant-case" && diagnostic.message.contains("domain.Color.Red")
        })
    }));
    let _ = std::fs::remove_dir_all(&root);
}
