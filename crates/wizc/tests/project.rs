//! A whole project, loaded the way the CLI loads one.
//!
//! `load_project` once returned its modules without the prelude, and the only
//! symptom was an index off the end of the units list while compiling — from
//! a command nothing exercised.

use std::path::PathBuf;

use wizc::compiler_control::CompilerError;
use wizc::interp::ModuleUnit;
use wizc::project::{self, ModuleData};

fn scaffold(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("wizzy-{}-{name}", std::process::id()));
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
    modules.iter().map(|m| m.unit()).collect()
}

#[test]
fn a_scaffolded_project_checks_runs_and_tests() {
    let root = scaffold("project");
    let (modules, entry) = project::load_project(&root).expect("a project");
    assert!(
        modules.iter().any(|m| m.is_prelude()),
        "a program is assembled with the prelude"
    );
    let checked = project::check_modules(&modules, entry).unwrap();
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

    let outcome = wizc::vm::run_tests(&checked, &units, wizc::interp::eval::TEST_SEED, None)
        .expect("program is executable");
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
    let checked = project::check_modules(&modules, 0).unwrap();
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
    let root = std::env::temp_dir().join(format!("wizzy-project-case-{}", std::process::id()));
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
    let root = std::env::temp_dir().join(format!("wizzy-project-dup-{}", std::process::id()));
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
    let Err(CompilerError::Load(error)) = project::load_project(&root) else {
        panic!("two modules named `foo` were both loaded");
    };
    assert_eq!(error.code, "duplicate-module");
    assert!(error.message.contains("foo"), "{}", error.message);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn loading_one_test_file_cannot_hide_a_duplicate_project_module() {
    let root =
        std::env::temp_dir().join(format!("wizzy-project-single-dup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("src");
    std::fs::create_dir_all(root.join("tests")).expect("tests");
    std::fs::write(
        root.join("src/foo.wzi"),
        include_str!("fixtures/embedded/projects/duplicate_module/src/foo.wzi"),
    )
    .expect("source module");
    std::fs::write(
        root.join("tests/foo.wzi"),
        include_str!("fixtures/embedded/projects/duplicate_module/tests/foo.wzi"),
    )
    .expect("test module");
    std::fs::write(
        root.join("tests/main_test.wzi"),
        include_str!("fixtures/embedded/projects/duplicate_module/tests/main_test.wzi"),
    )
    .expect("test entry");

    let Err(CompilerError::Load(error)) = project::load_program(&root.join("tests/main_test.wzi"))
    else {
        panic!("the import was allowed to choose one duplicate module")
    };
    assert_eq!(error.code, "duplicate-module");
    assert!(error.message.contains("src"), "{}", error.message);
    assert!(error.message.contains("tests"), "{}", error.message);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn loading_the_duplicate_test_module_itself_is_still_ambiguous() {
    let root = std::env::temp_dir().join(format!("wizzy-project-entry-dup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("src");
    std::fs::create_dir_all(root.join("tests")).expect("tests");
    std::fs::write(
        root.join("src/foo.wzi"),
        include_str!("fixtures/embedded/projects/duplicate_module/src/foo.wzi"),
    )
    .expect("source module");
    std::fs::write(
        root.join("tests/foo.wzi"),
        include_str!("fixtures/embedded/projects/duplicate_module/tests/foo.wzi"),
    )
    .expect("test module");

    let Err(CompilerError::Load(error)) = project::load_program(&root.join("tests/foo.wzi")) else {
        panic!("the test entry silently shadowed the source module")
    };
    assert_eq!(error.code, "duplicate-module");
    assert!(error.message.contains("src"), "{}", error.message);
    assert!(error.message.contains("tests"), "{}", error.message);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_project_source_path_that_is_not_a_directory_is_a_load_error() {
    let root = std::env::temp_dir().join(format!(
        "wizzy-project-source-not-directory-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("project root");
    std::fs::write(root.join("src"), "not a directory").expect("source path");

    let Err(CompilerError::Load(error)) = project::load_project(&root) else {
        panic!("the invalid source path was treated as an absent directory")
    };
    assert_eq!(error.code, "cannot-read");
    let _ = std::fs::remove_dir_all(root);
}

/// Only where the host filesystem can hold such a name. APFS refuses a
/// non-UTF-8 filename at creation (`EILSEQ`), so on macOS there is no file for
/// the loader to see; the contract itself is covered without a filesystem by
/// `project::tests::a_non_unicode_stem_is_an_invalid_module_path`.
#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn a_non_unicode_module_filename_is_a_load_error() {
    use std::os::unix::ffi::OsStringExt;

    let root =
        std::env::temp_dir().join(format!("wizzy-project-non-unicode-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("src");
    let filename = std::ffi::OsString::from_vec(b"bad\xff.wzi".to_vec());
    std::fs::write(
        root.join("src").join(filename),
        include_str!(
            "fixtures/embedded/templates/project/a_non_unicode_module_filename_is_a_load_error-01.wzi"
        ),
    )
    .expect("this filesystem accepts a non-UTF-8 filename");

    let Err(CompilerError::Load(error)) = project::load_project(&root) else {
        panic!("the lossy filename became a module identity")
    };
    assert_eq!(error.code, "invalid-module-path");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn imported_variants_stay_qualified_in_expressions_and_patterns() {
    let root = std::env::temp_dir().join(format!(
        "wizzy-project-imported-variants-{}",
        std::process::id()
    ));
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
    let checked = project::check_modules(&modules, entry).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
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
    let checked = project::check_modules(&modules, entry).unwrap();
    assert!(checked.module_tables().iter().any(|table| {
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
    let checked = project::check_modules(&modules, entry).unwrap();
    assert!(checked.module_tables().iter().any(|table| {
        table.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "variant-case" && diagnostic.message.contains("domain.Color.Red")
        })
    }));
    let _ = std::fs::remove_dir_all(&root);
}
