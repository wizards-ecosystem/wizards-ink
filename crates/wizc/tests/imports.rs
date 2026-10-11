use wizc::project::{self, ModuleData};

const ALIAS_MAIN: &str =
    include_str!("fixtures/embedded/programs/imports/the_written_binding_is_the_qualifier-01.wzi");
const ALIAS_GEOMETRY: &str =
    include_str!("fixtures/embedded/programs/imports/the_written_binding_is_the_qualifier-02.wzi");
const COLLISIONS: &[&str] = &[
    include_str!("fixtures/embedded/templates/imports/two_imports_cannot_overwrite-01.wzi"),
    include_str!("fixtures/embedded/templates/imports/an_import_cannot_overwrite_a_value-01.wzi"),
    include_str!("fixtures/embedded/templates/imports/an_import_cannot_overwrite_a_type-01.wzi"),
];

fn module(name: &str, source: &str) -> ModuleData {
    let module = project::analyze_source(name, name, source.to_string()).unwrap();
    assert!(
        module.syntax_diagnostics().is_empty(),
        "{:?}",
        module.syntax_diagnostics()
    );
    module
}

fn codes(modules: &[ModuleData]) -> Vec<&'static str> {
    project::check_modules(modules, 0)
        .unwrap()
        .module_tables()
        .iter()
        .flat_map(|tables| tables.diagnostics.iter().map(|diagnostic| diagnostic.code))
        .collect()
}

const TYPE_IMPORT_MAIN: &str =
    include_str!("fixtures/embedded/programs/imports/an_import_may_name_a_type-01.wzi");
const TYPE_IMPORT_LEXER: &str =
    include_str!("fixtures/embedded/programs/imports/an_import_may_name_a_type-02.wzi");
const TYPE_IMPORT_PRIVATE: &str =
    include_str!("fixtures/embedded/programs/imports/an_import_may_name_a_type-03.wzi");
const TYPE_IMPORT_MISCASED: &str =
    include_str!("fixtures/embedded/programs/imports/an_import_may_name_a_type-04.wzi");

/// An import path may end at a `pub` type, and an enum imported that way puts
/// its variants in scope the way a local enum's are ([ADR-0093]).
#[test]
fn an_import_may_name_a_type() {
    let main = module("main", TYPE_IMPORT_MAIN);
    let lexer = module("lexer", TYPE_IMPORT_LEXER);
    assert!(codes(&[main, lexer]).is_empty());
}

#[test]
fn a_private_type_does_not_cross_and_the_binding_takes_the_paths_case() {
    let lexer = module("lexer", TYPE_IMPORT_LEXER);
    let found = codes(&[module("main", TYPE_IMPORT_PRIVATE), lexer]);
    assert_eq!(found.first(), Some(&"unknown-type"), "{found:?}");
    let lexer = module("lexer", TYPE_IMPORT_LEXER);
    assert_eq!(
        codes(&[module("main", TYPE_IMPORT_MISCASED), lexer])
            .into_iter()
            .filter(|code| *code == "noncanonical-name")
            .count(),
        1
    );
}

#[test]
fn ambiguous_imported_variants_name_their_local_type_bindings() {
    let modules = [
        module(
            "main",
            include_str!(
                "fixtures/embedded/programs/imports/ambiguous_imported_variants_name_their_bindings-01.wzi"
            ),
        ),
        module(
            "alpha",
            include_str!(
                "fixtures/embedded/programs/imports/ambiguous_imported_variants_name_their_bindings-02.wzi"
            ),
        ),
        module(
            "beta",
            include_str!(
                "fixtures/embedded/programs/imports/ambiguous_imported_variants_name_their_bindings-03.wzi"
            ),
        ),
    ];
    let checked = project::check_modules(&modules, 0).unwrap();
    let diagnostic = checked.module_tables()[0]
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "ambiguous-variant")
        .expect("the shared bare variant is ambiguous");
    assert_eq!(
        diagnostic.message,
        "`Shared` is declared by more than one enum; write AlphaKind.Shared or BetaKind.Shared"
    );
}

#[test]
fn imported_variant_case_guidance_uses_the_local_type_binding() {
    let modules = [
        module(
            "main",
            include_str!(
                "fixtures/embedded/programs/imports/imported_variant_case_uses_the_local_binding-01.wzi"
            ),
        ),
        module("lexer", TYPE_IMPORT_LEXER),
    ];
    let checked = project::check_modules(&modules, 0).unwrap();
    let diagnostic = checked.module_tables()[0]
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "variant-case")
        .expect("the lowercase variant is diagnosed");
    assert!(diagnostic.message.contains("`Kind.End`"), "{diagnostic:?}");
}

#[test]
fn the_written_binding_is_the_only_qualifier() {
    let main = module("main", ALIAS_MAIN);
    let geometry = module("geometry", ALIAS_GEOMETRY);
    assert!(codes(&[main, geometry]).is_empty());
}

#[test]
fn import_bindings_never_overwrite_each_other_or_items() {
    for source in COLLISIONS {
        let main = module("main", source);
        assert_eq!(
            codes(&[main])
                .into_iter()
                .filter(|code| *code == "duplicate-name")
                .count(),
            1,
            "{source}"
        );
    }
}

#[test]
fn program_loading_follows_the_path_not_the_alias() {
    let root = std::env::temp_dir().join(format!("wizzy-import-alias-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp directory");
    std::fs::write(root.join("main.wzi"), ALIAS_MAIN).expect("entry");
    std::fs::write(root.join("geometry.wzi"), ALIAS_GEOMETRY).expect("module");
    let modules = project::load_program(&root.join("main.wzi")).expect("program loads");
    assert!(modules.iter().any(|module| module.name == "geometry"));
    assert!(!modules.iter().any(|module| module.name == "shapes"));
    assert!(codes(&modules).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

/// [ADR-0119]: the file answers as if the fix-it had been applied, and is still
/// rejected.
#[test]
fn a_rejected_import_answers_and_binds_nothing() {
    let written = module(
        "main",
        include_str!(
            "fixtures/embedded/programs/imports/a_rejected_import_answers_and_binds_nothing-01.wzi"
        ),
    );
    let rejected = project::analyze_source(
        "main",
        "main.wzi",
        include_str!(
            "fixtures/embedded/programs/imports/a_rejected_import_answers_and_binds_nothing-02.wzi"
        )
        .to_string(),
    )
    .unwrap();
    assert_eq!(codes(&[written]), Vec::<&str>::new());
    assert_eq!(
        rejected
            .syntax_diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        vec!["missing-import-alias"]
    );
    assert_eq!(codes(&[rejected]), Vec::<&str>::new());

    // Binding nothing: the recovered name collides with nothing.
    let collides = project::analyze_source(
        "main",
        "main.wzi",
        include_str!(
            "fixtures/embedded/programs/imports/a_rejected_import_answers_and_binds_nothing-03.wzi"
        )
        .to_string(),
    )
    .unwrap();
    assert_eq!(codes(&[collides]), Vec::<&str>::new());
}

/// [ADR-0119] widened to what it says: every query answers for a rejected
/// import exactly as it would with the fix-it applied. Hover, definition,
/// allowed effects, the effect tree, and the capability manifest agree between
/// the written import and the bare one; only the syntax diagnostic differs.
#[test]
fn a_rejected_import_answers_every_query_like_the_fixed_one() {
    const WRITTEN: &str = include_str!(
        "fixtures/embedded/programs/imports/a_rejected_import_answers_and_binds_nothing-01.wzi"
    );
    const BARE: &str = include_str!(
        "fixtures/embedded/programs/imports/a_rejected_import_answers_and_binds_nothing-02.wzi"
    );

    fn session(source: &str) -> wizc::api::Session {
        let module = project::analyze_source("main", "main.wzi", source.to_string()).unwrap();
        wizc::api::Session::from_modules(vec![module], 0).unwrap()
    }
    fn offset(source: &str, needle: &str) -> u32 {
        source.find(needle).expect("the needle is in the fixture") as u32
    }
    fn hover_facts(
        session: &wizc::api::Session,
        source: &str,
        needle: &str,
    ) -> Option<(String, Option<String>, serde_json::Value, String)> {
        session
            .hover("main.wzi", offset(source, needle))
            .unwrap()
            .map(|hover| {
                (
                    hover.what,
                    hover.ty,
                    serde_json::to_value(hover.callable).unwrap(),
                    hover.docs,
                )
            })
    }
    fn definition_text(
        session: &wizc::api::Session,
        source: &str,
        needle: &str,
    ) -> Option<(String, String)> {
        session
            .definition("main.wzi", offset(source, needle))
            .unwrap()
            .map(|location| {
                let text = session
                    .index_of(&location.file)
                    .unwrap()
                    .map(|index| session.text_of(index, location.span).unwrap())
                    .unwrap_or_default();
                (location.file, text)
            })
    }

    let written = session(WRITTEN);
    let bare = session(BARE);
    // Each equality below is anchored on the written side to a fact that must
    // exist, so two empty answers cannot satisfy it; where an empty answer is
    // the specified one, it is asserted as such rather than compared.
    for (needle, ty) in [
        ("fs.read_text", "Result<String, Error>"),
        ("read_text(\"a.txt\")", "Result<String, Error>"),
        ("print(", "()"),
    ] {
        let facts = hover_facts(&written, WRITTEN, needle);
        let (_, hovered, _, _) = facts
            .clone()
            .unwrap_or_else(|| panic!("hover answers at {needle:?}"));
        assert_eq!(hovered.as_deref(), Some(ty), "hover type at {needle:?}");
        assert_eq!(
            facts,
            hover_facts(&bare, BARE, needle),
            "hover at {needle:?}"
        );
    }

    // A standard-library builtin is not a place to jump to, so both sessions
    // answer nothing here by design; the equality alone would prove nothing.
    for (session, source) in [(&written, WRITTEN), (&bare, BARE)] {
        assert_eq!(
            definition_text(session, source, "read_text(\"a.txt\")"),
            None,
            "a builtin has no definition location"
        );
    }

    let allowed = written
        .allowed_effects("main.wzi", offset(WRITTEN, "print("))
        .unwrap();
    let inside_main = allowed.clone().expect("the cursor is inside main");
    assert!(
        inside_main.iter().any(|effect| effect == "io"),
        "{inside_main:?}"
    );
    assert!(
        inside_main.iter().any(|effect| effect == "fs.read"),
        "{inside_main:?}"
    );
    assert_eq!(
        allowed,
        bare.allowed_effects("main.wzi", offset(BARE, "print("))
            .unwrap()
    );

    let effects = serde_json::to_value(written.effects().unwrap()).unwrap();
    assert!(effects.to_string().contains("fs.read"), "{effects}");
    assert_eq!(
        effects,
        serde_json::to_value(bare.effects().unwrap()).unwrap()
    );

    let semantic_manifest = |session: &wizc::api::Session| {
        let manifest = wizc::authority::manifest(session).unwrap();
        for category in [&manifest.program, &manifest.package, &manifest.tests] {
            for row in &category.declarations {
                let module = session
                    .modules
                    .iter()
                    .find(|module| module.path == row.declared_at.file)
                    .unwrap();
                let source = &module.source;
                let offsets: Vec<_> = source
                    .match_indices(&format!("fn {}", row.name))
                    .map(|(start, _)| start + 3)
                    .collect();
                let start = row.declared_at.span.start as usize;
                let end = row.declared_at.span.end as usize;
                assert!(offsets.contains(&start), "{}: {:?}", row.name, offsets);
                assert_eq!(end, start + row.name.len());
                let point = |at: usize| wizc::api::At {
                    line: source[..at].bytes().filter(|byte| *byte == b'\n').count() as u32,
                    column: source[..at].rsplit('\n').next().unwrap().chars().count() as u32,
                };
                assert_eq!(row.declared_at.start, point(start));
                assert_eq!(row.declared_at.end, point(end));
            }
        }
        let mut value = serde_json::to_value(manifest).unwrap();
        for category in ["program", "package", "tests"] {
            for row in value[category]["declarations"].as_array_mut().unwrap() {
                row.as_object_mut().unwrap().remove("declared_at");
            }
        }
        value
    };
    let manifest = semantic_manifest(&written);
    assert!(manifest.to_string().contains("fs.read"), "{manifest}");
    assert_eq!(manifest, semantic_manifest(&bare));
    let written_manifest = wizc::authority::manifest(&written).unwrap();
    let bare_manifest = wizc::authority::manifest(&bare).unwrap();
    assert_ne!(
        written_manifest.program.declarations[0].declared_at.span,
        bare_manifest.program.declarations[0].declared_at.span
    );
    assert!(written.diagnostics().unwrap().is_empty());
    assert_eq!(
        bare.diagnostics()
            .unwrap()
            .iter()
            .map(|found| found.diagnostic.code)
            .collect::<Vec<_>>(),
        vec!["missing-import-alias"]
    );
}
