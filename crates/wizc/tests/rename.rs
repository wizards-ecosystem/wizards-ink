use std::path::{Path, PathBuf};

use wizc::api::{RenameError, RenameFailure, Session, WorkspaceChange};
use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerRequest};
use wizc::project::ConfinedSourceRoot;

fn scratch(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "wizc-rename-{name}-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap_or("test")
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("project directory");
    for (name, source) in files {
        std::fs::write(root.join("src").join(name), source).expect("project source");
    }
    root
}

fn semantic_project() -> PathBuf {
    scratch(
        "semantic",
        &[
            (
                "models.wzi",
                include_str!("fixtures/embedded/projects/rename/semantic/models.wzi"),
            ),
            (
                "main.wzi",
                include_str!("fixtures/embedded/projects/rename/semantic/main.wzi"),
            ),
        ],
    )
}

fn offset(session: &Session, file: &Path, needle: &str) -> u32 {
    session
        .source(&file.display().to_string())
        .expect("open source")
        .expect("source file")
        .find(needle)
        .unwrap_or_else(|| panic!("missing {needle}")) as u32
}

fn renamed(session: &Session, file: &Path, at: u32, new_name: &str) -> WorkspaceChange {
    session
        .rename(&file.display().to_string(), at, new_name)
        .expect("a completed rename")
}

fn rejection(session: &Session, file: &Path, at: u32, new_name: &str) -> RenameFailure {
    let RenameError::Rejected(failure) = session
        .rename(&file.display().to_string(), at, new_name)
        .expect_err("a refused rename")
    else {
        panic!("expected semantic rename rejection");
    };
    failure
}

fn changed_source(session: &Session, change: &WorkspaceChange, file: &Path) -> String {
    let path = file.display().to_string();
    let source = session
        .source(&path)
        .expect("open source")
        .expect("source file");
    let edits = change
        .edits
        .iter()
        .find(|edits| Path::new(&edits.file) == file)
        .map(|edits| edits.edits.as_slice())
        .unwrap_or_default();
    wizc::diagnostics::apply(source, edits)
        .expect("edit application succeeds")
        .expect("non-overlapping workspace edits")
}

fn assert_sticky_budget_refusal(session: &Session, file: &Path, at: u32, limits: CompilerLimits) {
    let request = CompilerRequest::new(limits.validate().unwrap());
    let error = match session
        .rename_with_request(&request, &file.display().to_string(), at, "user_id")
        .expect_err("one unit below the exact rename budget is refused")
    {
        RenameError::Compiler(error @ CompilerError::BudgetExceeded { .. }) => error,
        other => panic!("expected a compiler budget refusal, got {other:?}"),
    };
    assert_eq!(request.try_publish(), Err(error.clone()));
    assert!(matches!(
        session.rename_with_request(&request, &file.display().to_string(), at, "user_id"),
        Err(RenameError::Compiler(repeated)) if repeated == error
    ));
}

fn semantic_rename_budget_boundary(work: bool, warm: bool) {
    let root = semantic_project();
    let models = root.join("src/models.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &models, "fn make<T>(id: T") + "fn make<T>(".len() as u32;
    let original = session
        .source(&models.display().to_string())
        .unwrap()
        .unwrap()
        .to_string();

    let warmup = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
    if warm {
        session
            .rename_with_request(&warmup, &models.display().to_string(), at, "user_id")
            .unwrap();
        warmup.try_publish().unwrap();
    }
    let baseline = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
    let expected = session
        .rename_with_request(&baseline, &models.display().to_string(), at, "user_id")
        .unwrap();
    let required = if work {
        baseline.usage().work
    } else {
        baseline.usage().storage
    };
    assert!(required > 0);
    baseline.try_publish().unwrap();

    let exact_session = (!warm).then(|| Session::open_project(&root).expect("project opens"));
    let exact_session = exact_session.as_ref().unwrap_or(&session);
    let limits = if work {
        CompilerLimits {
            work: required,
            ..CompilerLimits::V1
        }
    } else {
        CompilerLimits {
            storage: required,
            ..CompilerLimits::V1
        }
    };
    let exact = CompilerRequest::new(limits.validate().unwrap());
    let change = exact_session
        .rename_with_request(&exact, &models.display().to_string(), at, "user_id")
        .unwrap();
    assert_eq!(
        serde_json::to_value(change).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
    assert_eq!(
        if work {
            exact.usage().work
        } else {
            exact.usage().storage
        },
        required
    );
    exact.try_publish().unwrap();

    let refusal_session = (!warm).then(|| Session::open_project(&root).expect("project opens"));
    let refusal_session = refusal_session.as_ref().unwrap_or(&session);
    let limits = if work {
        CompilerLimits {
            work: required - 1,
            ..CompilerLimits::V1
        }
    } else {
        CompilerLimits {
            storage: required - 1,
            ..CompilerLimits::V1
        }
    };
    assert_sticky_budget_refusal(refusal_session, &models, at, limits);
    for observed in [&session, exact_session, refusal_session] {
        assert_eq!(
            observed.source(&models.display().to_string()).unwrap(),
            Some(original.as_str())
        );
    }
}

fn has_line(source: &str, line: &str) -> bool {
    source.lines().any(|candidate| candidate == line)
}

fn implicit_project(main: &str) -> PathBuf {
    scratch(
        "implicit",
        &[
            (
                "geometry.wzi",
                include_str!("fixtures/embedded/projects/rename/implicit_import/geometry.wzi"),
            ),
            ("main.wzi", main),
        ],
    )
}

#[test]
fn semantic_rename_has_an_exact_work_boundary_and_sticky_refusal() {
    semantic_rename_budget_boundary(true, false);
}

#[test]
fn semantic_rename_has_an_exact_storage_boundary_and_sticky_refusal() {
    semantic_rename_budget_boundary(false, false);
}

#[test]
fn warm_semantic_rename_has_an_exact_work_boundary_and_sticky_refusal() {
    semantic_rename_budget_boundary(true, true);
}

#[test]
fn warm_semantic_rename_has_an_exact_storage_boundary_and_sticky_refusal() {
    semantic_rename_budget_boundary(false, true);
}

#[test]
fn parameter_rename_expands_shorthand_and_updates_selected_labels() {
    let root = semantic_project();
    let models = root.join("src/models.wzi");
    let main = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    assert!(
        session.diagnostics().unwrap().is_empty(),
        "{:?}",
        session.diagnostics().unwrap()
    );

    let at = offset(&session, &models, "fn make<T>(id: T") + "fn make<T>(".len() as u32;
    let change = renamed(&session, &models, at, "user_id");
    let models = changed_source(&session, &change, &models);
    let main = changed_source(&session, &change, &main);
    assert!(models.contains("user_id: T"), "{models}");
    assert!(models.contains("User(id: user_id, name)"), "{models}");
    assert!(main.contains("make(user_id: 1, name: \"Ada\")"), "{main}");
}

#[test]
fn field_rename_expands_construction_and_pattern_shorthand() {
    let root = semantic_project();
    let models_path = root.join("src/models.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &models_path, "id: T");
    let change = renamed(&session, &models_path, at, "key");
    let models = changed_source(&session, &change, &models_path);
    assert!(models.contains("key: T"), "{models}");
    assert!(models.contains("User(key: id, name)"), "{models}");
    assert!(models.contains("User(key: id, ..)"), "{models}");
    assert!(models.contains("user.key"), "{models}");
}

#[test]
fn variant_field_rename_expands_construction_and_pattern_shorthand() {
    let root = scratch(
        "labeled",
        &[(
            "main.wzi",
            include_str!("fixtures/embedded/projects/rename/labeled/main.wzi"),
        )],
    );
    let main_path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &main_path, "path: String)");
    let change = renamed(&session, &main_path, at, "file");
    let main = changed_source(&session, &change, &main_path);
    assert!(main.contains("NotFound(file: String)"), "{main}");
    assert!(
        main.contains("InvalidConfig(path: String, reason: String)"),
        "{main}"
    );
    assert!(main.contains("NotFound(file: path) => path"), "{main}");
    assert!(main.contains("InvalidConfig(path: place, ..)"), "{main}");
    assert!(main.contains("describe(NotFound(file: path))"), "{main}");
    assert!(main.contains("reason: \"bad\", path: \"b.toml\""), "{main}");
    let at = offset(&session, &main_path, "reason: String");
    let change = renamed(&session, &main_path, at, "why");
    let main = changed_source(&session, &change, &main_path);
    assert!(
        main.contains("InvalidConfig(path: String, why: String)"),
        "{main}"
    );
    assert!(
        main.contains("InvalidConfig(why: \"bad\", path: \"b.toml\")"),
        "{main}"
    );
}

#[test]
fn field_rename_reaches_struct_update_replacements() {
    let root = scratch(
        "update",
        &[(
            "main.wzi",
            include_str!("fixtures/embedded/projects/rename/update/main.wzi"),
        )],
    );
    let main_path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &main_path, "x: Int");
    let change = renamed(&session, &main_path, at, "left");
    let main = changed_source(&session, &change, &main_path);
    for expected in [
        "left: Int",
        "Point(left: 1, y: 2)",
        "Point(..p, left: x)",
        "Point(..q, y: 9)",
        "r.left",
    ] {
        assert!(main.contains(expected), "{expected}: {main}");
    }
}

#[test]
fn mutating_iteration_binder_rename_keeps_collection_identity_separate() {
    let root = scratch(
        "mutating-iteration",
        &[(
            "main.wzi",
            include_str!("fixtures/embedded/projects/rename/mutating_iteration/main.wzi"),
        )],
    );
    let main = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &main, "value in &values");
    let change = renamed(&session, &main, at, "element");
    let changed = changed_source(&session, &change, &main);
    assert!(
        changed.contains("for inout element in &values"),
        "{changed}"
    );
    assert!(changed.contains("element += 1"), "{changed}");
    assert_eq!(changed.matches("values").count(), 2, "{changed}");
}

#[test]
fn overload_rename_changes_only_calls_resolved_to_that_member() {
    let root = semantic_project();
    let models_path = root.join("src/models.wzi");
    let main_path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let source = session
        .source(&models_path.display().to_string())
        .unwrap()
        .unwrap();
    let first = source.find("fn describe").expect("first overload") as u32 + 3;
    let change = renamed(&session, &models_path, first, "describe_user");
    let models = changed_source(&session, &change, &models_path);
    let main = changed_source(&session, &change, &main_path);
    assert_eq!(models.matches("fn describe_user").count(), 1, "{models}");
    assert_eq!(models.matches("fn describe(").count(), 1, "{models}");
    assert!(main.contains("records.describe_user(user)"), "{main}");
    assert!(main.contains("records.describe(choice)"), "{main}");
}

#[test]
fn types_variants_generics_and_constants_keep_their_own_identities() {
    let root = semantic_project();
    let models_path = root.join("src/models.wzi");
    let main_path = root.join("src/main.wzi");

    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &models_path, "pub struct User") + "pub struct ".len() as u32;
    let change = renamed(&session, &models_path, at, "Account");
    let models = changed_source(&session, &change, &models_path);
    let main = changed_source(&session, &change, &main_path);
    assert!(models.contains("struct Account<T>"), "{models}");
    assert!(models.contains("Account(id, name)"), "{models}");
    assert!(main.contains("records.Account<Int>"), "{main}");

    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &models_path, "Value(T)");
    let change = renamed(&session, &models_path, at, "Present");
    let models = changed_source(&session, &change, &models_path);
    let main = changed_source(&session, &change, &main_path);
    assert!(models.contains("Present(T)"), "{models}");
    assert!(models.contains("Choice.Present(value)"), "{models}");
    assert!(main.contains("records.Choice.Present(3)"), "{main}");

    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &models_path, "fn make<T>") + "fn make<".len() as u32;
    let change = renamed(&session, &models_path, at, "Value");
    let models = changed_source(&session, &change, &models_path);
    assert!(models.contains("fn make<Value>(id: Value"), "{models}");
    assert!(models.contains("-> User<Value>"), "{models}");
    assert!(models.contains("struct User<T>"), "{models}");

    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &models_path, "default_id");
    let change = renamed(&session, &models_path, at, "fallback_id");
    let main = changed_source(&session, &change, &main_path);
    assert!(main.contains("records.fallback_id"), "{main}");
}

#[test]
fn enum_rename_updates_local_and_imported_variant_qualifiers() {
    let root = semantic_project();
    let models_path = root.join("src/models.wzi");
    let main_path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &models_path, "enum Choice") + "enum ".len() as u32;
    let change = renamed(&session, &models_path, at, "Selection");
    let models = changed_source(&session, &change, &models_path);
    let main = changed_source(&session, &change, &main_path);
    assert!(models.contains("enum Selection<T>"), "{models}");
    assert!(models.contains("choice: Selection<Int>"), "{models}");
    assert!(models.contains("Selection.Value(value)"), "{models}");
    assert!(models.contains("Selection.Empty"), "{models}");
    assert!(main.contains("records.Selection.Value(3)"), "{main}");
    assert!(!models.contains("Choice"), "{models}");
    assert!(!main.contains("Choice"), "{main}");
}

#[test]
fn effect_paths_are_renamed_by_resolved_identity() {
    let root = scratch(
        "effect",
        &[(
            "effects.wzi",
            include_str!("fixtures/embedded/projects/rename/effect/effects.wzi"),
        )],
    );
    let path = root.join("src/effects.wzi");
    let session = Session::open_project(&root).expect("project opens");
    assert!(
        session
            .diagnostics()
            .unwrap()
            .iter()
            .any(|entry| entry.diagnostic.code == "unperformable-effect")
    );
    let at = offset(&session, &path, "effect audit") + "effect ".len() as u32;
    let change = renamed(&session, &path, at, "trace");
    let source = changed_source(&session, &change, &path);
    assert!(source.contains("effect trace"), "{source}");
    assert!(source.contains("uses trace"), "{source}");
}

#[test]
fn qualified_effect_renames_follow_nominal_owners() {
    let root = scratch(
        "nominal-effect",
        &[
            (
                "alpha.wzi",
                include_str!("fixtures/embedded/projects/rename/nominal_effect/alpha.wzi"),
            ),
            (
                "beta.wzi",
                include_str!("fixtures/embedded/projects/rename/nominal_effect/beta.wzi"),
            ),
            (
                "main.wzi",
                include_str!("fixtures/embedded/projects/rename/nominal_effect/main.wzi"),
            ),
        ],
    );
    let alpha_path = root.join("src/alpha.wzi");
    let beta_path = root.join("src/beta.wzi");
    let main_path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &alpha_path, "cache.read");
    let change = renamed(&session, &alpha_path, at, "store");
    let alpha = changed_source(&session, &change, &alpha_path);
    let beta = changed_source(&session, &change, &beta_path);
    let main = changed_source(&session, &change, &main_path);
    assert!(alpha.contains("effect store.read"), "{alpha}");
    assert!(beta.contains("effect cache.read"), "{beta}");
    assert!(main.contains("uses alpha.store.read"), "{main}");
    assert!(main.contains("uses beta.cache.read"), "{main}");
}

#[test]
fn import_binding_and_module_renames_are_distinct_transactions() {
    let root = semantic_project();
    let models_path = root.join("src/models.wzi");
    let main_path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let binding = offset(&session, &main_path, "as records") + 3;
    let change = renamed(&session, &main_path, binding, "domain");
    let main = changed_source(&session, &change, &main_path);
    assert!(main.contains("import models as domain"), "{main}");
    assert!(main.contains("domain.make"), "{main}");
    assert!(change.renames.is_empty());

    let module_change = renamed(&session, &models_path, 0, "entities");
    let main = changed_source(&session, &module_change, &main_path);
    assert!(main.contains("import entities as records"), "{main}");
    assert!(main.contains("records.make"), "{main}");
    assert_eq!(module_change.renames.len(), 1);
    assert!(module_change.renames[0].new_file.ends_with("entities.wzi"));
}

/// A rename writes the `as` it now needs and removes one that repeats the segment ([ADR-0136]).
#[test]
fn implicit_import_bindings_rename_like_written_ones() {
    let root = implicit_project(include_str!(
        "fixtures/embedded/projects/rename/implicit_import/main.wzi"
    ));
    let geometry_path = root.join("src/geometry.wzi");
    let main_path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");

    let at = offset(&session, &main_path, "geometry.area");
    let change = renamed(&session, &main_path, at, "geo");
    let main = changed_source(&session, &change, &main_path);
    assert!(has_line(&main, "import geometry as geo"), "{main}");
    assert!(has_line(&main, "import geometry.Shape"), "{main}");
    assert!(main.contains("geo.area(2, 3)"), "{main}");
    assert!(change.renames.is_empty());

    let at = offset(&session, &main_path, "as environment") + 3;
    let change = renamed(&session, &main_path, at, "env");
    let main = changed_source(&session, &change, &main_path);
    assert!(has_line(&main, "import std.env"), "{main}");
    assert!(main.contains("let _ = env.args()"), "{main}");

    let change = renamed(&session, &geometry_path, 0, "shapes");
    let main = changed_source(&session, &change, &main_path);
    assert!(has_line(&main, "import shapes"), "{main}");
    assert!(has_line(&main, "import shapes.Shape"), "{main}");
    assert!(main.contains("shapes.area(2, 3)"), "{main}");
    assert_eq!(change.renames.len(), 1);
    assert!(change.renames[0].new_file.ends_with("shapes.wzi"));

    let at = offset(&session, &geometry_path, "Shape");
    let change = renamed(&session, &geometry_path, at, "Figure");
    let main = changed_source(&session, &change, &main_path);
    assert!(has_line(&main, "import geometry.Figure"), "{main}");
    assert!(main.contains("fn side(shape: Figure)"), "{main}");
    assert!(main.contains("Figure.Square(3)"), "{main}");
}

#[test]
fn a_module_rename_refuses_to_collide_an_implicit_binding() {
    let root = implicit_project(include_str!(
        "fixtures/embedded/projects/rename/implicit_import/collision.wzi"
    ));
    let geometry_path = root.join("src/geometry.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let RenameFailure { code, message } = rejection(&session, &geometry_path, 0, "shapes");
    assert_eq!(code, "rename-collision");
    assert!(message.contains("import-name-taken"), "{message}");
}

#[cfg(unix)]
#[test]
fn a_dangling_link_is_an_existing_module_rename_destination() {
    let root = semantic_project();
    let models_path = root.join("src/models.wzi");
    let destination = root.join("src/entities.wzi");
    let session = Session::open_project(&root).expect("project opens");
    std::os::unix::fs::symlink(root.join("missing.wzi"), &destination)
        .expect("dangling destination link");

    let RenameFailure { code, .. } = rejection(&session, &models_path, 0, "entities");
    assert_eq!(code, "rename-destination-exists");
}

#[test]
fn type_import_bindings_and_foreign_type_renames_are_distinct_transactions() {
    let root = scratch(
        "type-import",
        &[
            (
                "types.wzi",
                include_str!("fixtures/embedded/projects/rename/type_import/types.wzi"),
            ),
            (
                "main.wzi",
                include_str!("fixtures/embedded/projects/rename/type_import/main.wzi"),
            ),
        ],
    );
    let types_path = root.join("src/types.wzi");
    let main_path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");

    let alias = offset(&session, &main_path, "as Kind") + 3;
    let change = renamed(&session, &main_path, alias, "SyntaxKind");
    let main = changed_source(&session, &change, &main_path);
    assert!(
        main.contains("import types.TokenKind as SyntaxKind"),
        "{main}"
    );
    assert!(main.contains("SyntaxKind.Word(text)"), "{main}");
    assert!(main.contains("SyntaxKind.End"), "{main}");
    assert!(main.contains("SyntaxKind.Word(\"wizzy\")"), "{main}");
    assert!(change.renames.is_empty());

    let structure_alias = offset(&session, &main_path, "as Lexeme") + 3;
    let change = session
        .rename(
            &main_path.display().to_string(),
            structure_alias,
            "SyntaxToken",
        )
        .expect("struct import binding rename");
    let main = changed_source(&session, &change, &main_path);
    assert!(main.contains("import types.Token as SyntaxToken"), "{main}");
    assert!(main.contains("token: SyntaxToken"), "{main}");
    assert!(main.contains("let token = SyntaxToken("), "{main}");

    let declaration = offset(&session, &types_path, "TokenKind");
    let change = session
        .rename(
            &types_path.display().to_string(),
            declaration,
            "LexicalKind",
        )
        .expect("foreign type declaration rename");
    let types = changed_source(&session, &change, &types_path);
    let main = changed_source(&session, &change, &main_path);
    assert!(types.contains("pub enum LexicalKind"), "{types}");
    assert!(types.contains("kind: LexicalKind"), "{types}");
    assert!(main.contains("import types.LexicalKind as Kind"), "{main}");
    assert!(main.contains("Kind.Word(text)"), "{main}");
    assert!(!main.contains("LexicalKind.Word"), "{main}");
}

#[test]
fn collisions_and_incomplete_sessions_never_offer_partial_renames() {
    let root = semantic_project();
    let models_path = root.join("src/models.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &models_path, "id: T");
    let RenameFailure { code, .. } = rejection(&session, &models_path, at, "name");
    assert_eq!(code, "rename-collision");

    let loose = Session::open(&models_path).expect("loose program opens");
    let RenameError::Rejected(RenameFailure { code, .. }) = loose
        .rename(&models_path.display().to_string(), at, "key")
        .expect_err("reverse uses are not loaded")
    else {
        panic!("expected semantic rename rejection");
    };
    assert_eq!(code, "incomplete-project");
}

#[test]
fn renaming_the_host_entrypoint_is_rejected() {
    let root = semantic_project();
    let path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &path, "fn main") + "fn ".len() as u32;
    let RenameFailure { code, .. } = rejection(&session, &path, at, "entry");
    assert_eq!(code, "rename-collision");
}

#[test]
fn a_module_rename_cannot_change_the_project_entry_on_reload() {
    let root = semantic_project();
    let path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let RenameFailure { code, .. } = rejection(&session, &path, 0, "z_main");
    assert_eq!(code, "rename-collision");
}

#[test]
fn a_rename_cannot_silently_capture_an_existing_reference() {
    let root = scratch(
        "capture",
        &[(
            "main.wzi",
            include_str!("fixtures/embedded/projects/rename/capture/main.wzi"),
        )],
    );
    let path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &path, "inner =");
    let RenameFailure { code, .. } = rejection(&session, &path, at, "outer");
    assert_eq!(code, "rename-collision");
}

#[test]
fn a_generic_rename_cannot_silently_capture_a_type_reference() {
    let root = scratch(
        "type-capture",
        &[(
            "main.wzi",
            include_str!("fixtures/embedded/projects/rename/capture/main.wzi"),
        )],
    );
    let path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &path, "Inner>");
    let RenameFailure { code, .. } = rejection(&session, &path, at, "Outer");
    assert_eq!(code, "rename-collision");
}

#[test]
fn canonical_migration_uses_the_same_semantic_workspace_transaction() {
    let root = scratch(
        "canonical",
        &[
            (
                "HTTPClient.wzi",
                include_str!("fixtures/embedded/projects/rename/canonical/HTTPClient.wzi"),
            ),
            (
                "main.wzi",
                include_str!("fixtures/embedded/projects/rename/canonical/main.wzi"),
            ),
        ],
    );
    let old_path = root.join("src/HTTPClient.wzi");
    let main_path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    assert!(
        session
            .diagnostics()
            .unwrap()
            .iter()
            .any(|entry| entry.diagnostic.code == "noncanonical-name")
    );
    let change = session
        .canonical_name_change()
        .expect("canonical semantic migration");
    let module = changed_source(&session, &change, &old_path);
    let main = changed_source(&session, &change, &main_path);
    assert!(module.contains("struct HttpClient"), "{module}");
    assert!(module.contains("let max_value"), "{module}");
    assert!(module.contains("fn parse_url"), "{module}");
    assert!(main.contains("import http_client as client_api"), "{main}");
    assert!(main.contains("client_api.parse_url"), "{main}");
    assert_eq!(change.renames.len(), 1);
    assert!(change.renames[0].new_file.ends_with("http_client.wzi"));
}

#[cfg(windows)]
#[test]
fn canonical_migration_keeps_a_case_only_file_rename() {
    let root = scratch(
        "case-only-canonical",
        &[(
            "Main.wzi",
            include_str!("fixtures/embedded/projects/rename/case_only/Main.wzi"),
        )],
    );
    let old_path = root.join("src/Main.wzi");
    let new_path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");

    let change = session
        .canonical_name_change()
        .expect("canonical semantic migration");

    assert_eq!(change.renames.len(), 1);
    assert_eq!(Path::new(&change.renames[0].old_file), old_path);
    assert_eq!(Path::new(&change.renames[0].new_file), new_path);
}

#[test]
fn canonical_migration_composes_both_identities_in_shorthand() {
    let root = scratch(
        "canonical-shorthand",
        &[(
            "main.wzi",
            include_str!("fixtures/embedded/projects/rename/canonical_shorthand/main.wzi"),
        )],
    );
    let path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let change = session
        .canonical_name_change()
        .expect("canonical shorthand migration");
    let changed = changed_source(&session, &change, &path);
    assert!(changed.contains("user_id: Int"), "{changed}");
    assert!(changed.contains("fn rebuild(user_id: Int)"), "{changed}");
    assert!(
        changed.contains("let made = UserRecord(user_id: user_id)"),
        "{changed}"
    );
    assert!(
        changed.contains("UserRecord(user_id: user_id) => UserRecord(user_id: user_id)"),
        "{changed}"
    );
    assert!(changed.contains("rebuild(user_id: 1)"), "{changed}");
    assert!(!changed.contains("userID"), "{changed}");
}

#[test]
fn a_variant_rename_updates_bare_values_constructors_and_patterns() {
    let root = scratch(
        "bare-variant",
        &[(
            "main.wzi",
            include_str!(
                "fixtures/embedded/programs/check/bare_variants_are_local_values_and_constructors-01.wzi"
            ),
        )],
    );
    let path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &path, "Rgb(Int)");
    let change = renamed(&session, &path, at, "Tone");
    let changed = changed_source(&session, &change, &path);
    assert!(changed.contains("Tone(Int)"), "{changed}");
    assert!(changed.contains("make(Tone)"), "{changed}");
    assert!(changed.contains("Tone(value)"), "{changed}");
    assert!(!changed.contains("Rgb"), "{changed}");
}

#[test]
fn an_import_binding_rename_updates_three_segment_variant_patterns() {
    let root = scratch(
        "imported-variant",
        &[
            (
                "types.wzi",
                include_str!("fixtures/embedded/projects/variants/imported/types.wzi"),
            ),
            (
                "main.wzi",
                include_str!("fixtures/embedded/projects/variants/imported/main.wzi"),
            ),
        ],
    );
    let path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &path, "domain\n");
    let change = renamed(&session, &path, at, "palette");
    let changed = changed_source(&session, &change, &path);
    assert!(changed.contains("palette.Color.Red =>"), "{changed}");
    assert!(changed.contains("palette.Color.Rgb(value)"), "{changed}");
    assert!(changed.contains("code(palette.Color.Red)"), "{changed}");
    assert!(!changed.contains("domain"), "{changed}");
}

#[test]
fn a_module_rename_in_a_project_with_no_main_keeps_its_meaning() {
    let files = [
        (
            "alpha.wzi",
            include_str!("fixtures/embedded/projects/rename/no_main/alpha.wzi"),
        ),
        (
            "beta.wzi",
            include_str!("fixtures/embedded/projects/rename/no_main/beta.wzi"),
        ),
    ];
    let root = scratch("no-main", &files);
    let session = Session::open_project(&root).expect("project opens");
    let change = renamed(&session, &root.join("src/alpha.wzi"), 0, "zeta");
    assert!(change.renames[0].new_file.ends_with("zeta.wzi"));
    let change = renamed(&session, &root.join("src/beta.wzi"), 0, "aaa");
    assert!(change.renames[0].new_file.ends_with("aaa.wzi"));
}

#[test]
fn a_rename_reloads_the_entry_in_the_order_the_project_loads() {
    let files = [
        (
            "B.wzi",
            include_str!("fixtures/embedded/projects/rename/case_order/B.wzi"),
        ),
        (
            "a.wzi",
            include_str!("fixtures/embedded/projects/rename/case_order/a.wzi"),
        ),
    ];
    let root = scratch("case-order", &files);
    let path = root.join("src/a.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &path, "value: Int");
    let change = renamed(&session, &path, at, "amount");
    let changed = changed_source(&session, &change, &path);
    assert!(changed.contains("amount: Int"), "{changed}");
}

#[test]
fn a_local_effect_wins_over_an_import_of_the_same_name() {
    let root = scratch(
        "shadowed-effect",
        &[(
            "main.wzi",
            include_str!("fixtures/embedded/projects/rename/shadowed_effect/main.wzi"),
        )],
    );
    let path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let found = session.diagnostics().unwrap();
    assert!(
        found
            .iter()
            .all(|entry| entry.diagnostic.code != "unknown-effect"),
        "{found:?}"
    );
    let at = offset(&session, &path, "read\n");
    let change = renamed(&session, &path, at, "scan");
    let changed = changed_source(&session, &change, &path);
    assert!(changed.contains("effect fs.scan"), "{changed}");
    assert!(changed.contains("uses fs.scan"), "{changed}");
    assert!(changed.contains("fs.exists"), "{changed}");
}

#[test]
fn a_confined_session_inspects_a_rename_destination_through_its_root() {
    let root = semantic_project();
    let models = root.join("src/models.wzi");
    let outside = root.with_extension("outside");
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir_all(&outside).expect("a directory outside the root");
    std::fs::write(outside.join("entities.wzi"), "").expect("a file outside the root");

    let confined = ConfinedSourceRoot::open(&root).expect("confinement root");
    let session = Session::open_project_confined_from_sources(&confined, &root, &[])
        .expect("confined project opens");
    let renamed_away = renamed(&session, &models, 0, "entities");
    assert!(renamed_away.renames[0].new_file.ends_with("entities.wzi"));

    std::fs::rename(root.join("src"), root.join("kept")).expect("the source directory moves");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, root.join("src")).expect("a link leaving the root");
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(root.join("src"))
            .arg(&outside)
            .output()
            .expect("mklink runs")
            .status
            .success()
    );
    let RenameFailure { code, .. } = rejection(&session, &models, 0, "entities");
    assert_eq!(code, "rename-destination-unreadable");
}

#[test]
fn a_rename_follows_a_match_guard_to_its_arm() {
    let root = scratch(
        "guard",
        &[(
            "main.wzi",
            include_str!("fixtures/embedded/projects/rename/guard/main.wzi"),
        )],
    );
    let path = root.join("src/main.wzi");
    let session = Session::open_project(&root).expect("project opens");
    let at = offset(&session, &path, "x > 0");
    let change = renamed(&session, &path, at, "inner");
    let changed = changed_source(&session, &change, &path);
    assert!(
        changed.contains("Some(inner) if inner > 0 => inner"),
        "{changed}"
    );
    assert!(changed.contains("fn first(x: Int"), "{changed}");
    assert!(changed.contains("_ => x"), "{changed}");
}

#[test]
fn a_confined_session_admits_and_retires_its_retained_root() {
    let root = semantic_project();
    let confined = ConfinedSourceRoot::open(&root).expect("confinement root");

    let ambient_request = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
    let ambient = Session::open_project_with_request(&ambient_request, &root).unwrap();
    let measured = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
    let session =
        Session::open_project_confined_from_sources_with_request(&measured, &confined, &root, &[])
            .unwrap();
    let required = measured.usage();
    assert!(required.storage > ambient_request.usage().storage);

    let retirement = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
    let ambient_work = ambient.retirement_work_with_request(&retirement).unwrap();
    let confined_work = session.retirement_work_with_request(&retirement).unwrap();
    assert_eq!(confined_work, ambient_work + 3);

    let exact = CompilerLimits {
        work: required.work,
        storage: required.storage,
        ..CompilerLimits::V1
    };
    let request = CompilerRequest::new(exact.validate().unwrap());
    Session::open_project_confined_from_sources_with_request(&request, &confined, &root, &[])
        .expect("the exact bill opens");
    request.try_publish().unwrap();

    let short = CompilerLimits {
        storage: required.storage - 1,
        ..CompilerLimits::V1
    };
    let request = CompilerRequest::new(short.validate().unwrap());
    let error =
        Session::open_project_confined_from_sources_with_request(&request, &confined, &root, &[])
            .expect_err("one byte short is refused");
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(request.try_publish(), Err(error));
}
