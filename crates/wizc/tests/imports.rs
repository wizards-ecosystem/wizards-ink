use wizc::project::{self, ModuleData};

const ALIAS_MAIN: &str =
    include_str!("fixtures/embedded/programs/imports/the_written_binding_is_the_qualifier-01.wzi");
const ALIAS_GEOMETRY: &str =
    include_str!("fixtures/embedded/programs/imports/the_written_binding_is_the_qualifier-02.wzi");
const COLLISIONS: &[(&str, &str)] = &[
    (
        include_str!("fixtures/embedded/templates/imports/two_imports_cannot_overwrite-01.wzi"),
        "duplicate-import",
    ),
    (
        include_str!("fixtures/embedded/templates/imports/two_implicit_imports_collide-01.wzi"),
        "duplicate-import",
    ),
    (
        include_str!(
            "fixtures/embedded/templates/imports/an_import_cannot_overwrite_a_value-01.wzi"
        ),
        "import-name-taken",
    ),
    (
        include_str!(
            "fixtures/embedded/templates/imports/an_import_cannot_overwrite_a_type-01.wzi"
        ),
        "import-name-taken",
    ),
    (
        include_str!(
            "fixtures/embedded/templates/imports/an_implicit_binding_cannot_take_a_declared_name-01.wzi"
        ),
        "import-name-taken",
    ),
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
                "fixtures/embedded/programs/imports/ambiguous_imported_variants_name_their_bindings-02.wzi"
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

/// Written or implicit, two imports binding one name, or an import binding a
/// name the module declares, is an error and never a silent shadow
/// ([ADR-0136]).
#[test]
fn import_bindings_never_overwrite_each_other_or_items() {
    for (source, code) in COLLISIONS {
        let main = module("main", source);
        let found = codes(&[main]);
        assert_eq!(
            found.iter().filter(|found| *found == code).count(),
            1,
            "{source}: {found:?}"
        );
        assert!(
            found
                .iter()
                .all(|found| *found == *code || *found == "noncanonical-name"),
            "{source}: {found:?}"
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

/// `import std.json` loads the module from the compiler's own source, once,
/// however many modules import it, by module or by a type inside it. A
/// project module whose file calls itself `std.json` is an ordinary module
/// and never the standard one.
#[test]
fn a_standard_import_loads_the_compiler_source_once() {
    let main = module(
        "main",
        include_str!(
            "fixtures/embedded/programs/imports/a_standard_import_loads_the_compiler_source_once-01.wzi"
        ),
    );
    let shapes = module(
        "shapes",
        include_str!(
            "fixtures/embedded/programs/imports/a_standard_import_loads_the_compiler_source_once-02.wzi"
        ),
    );
    let impostor = project::analyze_source(
        "std.json",
        "std.json.wzi",
        include_str!(
            "fixtures/embedded/programs/imports/a_standard_import_loads_the_compiler_source_once-03.wzi"
        )
        .to_string(),
    )
    .unwrap();
    assert!(!impostor.is_standard());
    let crowded = project::with_prelude(vec![main.clone(), shapes.clone(), impostor]).unwrap();
    let standard: Vec<&str> = crowded
        .iter()
        .filter(|module| module.is_standard())
        .map(|module| module.name.as_str())
        .collect();
    assert_eq!(standard, ["<prelude>", "std.json"]);
    assert_eq!(codes(&crowded), ["noncanonical-name"]);
    let loaded = project::with_prelude(vec![main, shapes]).unwrap();
    assert_eq!(loaded.len(), 4);
    let checked = project::check_modules(&loaded, 0).unwrap();
    let units: Vec<_> = loaded.iter().map(|module| module.unit()).collect();
    let mut out = Vec::new();
    wizc::vm::run_main(
        &checked,
        &units,
        vec!["main".into()],
        wizc::interp::eval::TEST_SEED,
        &mut out,
    )
    .expect("the program runs");
    assert_eq!(String::from_utf8(out).unwrap(), "{\"x\":1,\"y\":0}\n");
}

/// Without `as` an import binds its last path segment ([ADR-0136]); with an
/// `as` that repeats the segment it binds the same and draws a warning whose
/// machine fix removes the clause. A target that does not resolve binds a mark,
/// so its uses report nothing more ([ADR-0119]).
#[test]
fn a_bare_import_binds_its_last_segment_and_a_rejected_one_is_a_mark() {
    let written = module(
        "main",
        include_str!(
            "fixtures/embedded/programs/imports/an_implicit_binding_answers_like_a_written_one-01.wzi"
        ),
    );
    assert_eq!(codes(&[written]), ["redundant-import-alias"]);
    let bare = module(
        "main",
        include_str!(
            "fixtures/embedded/programs/imports/an_implicit_binding_answers_like_a_written_one-02.wzi"
        ),
    );
    assert_eq!(codes(&[bare]), Vec::<&str>::new());
    let rejected = module(
        "main",
        include_str!("fixtures/embedded/programs/imports/a_rejected_import_is_a_mark-01.wzi"),
    );
    assert_eq!(codes(&[rejected]), ["unknown-module"]);
    // One mark answers the type namespace too: a field, parameter or return
    // type naming a rejected type import, or a type reached through a rejected
    // module import, reports nothing beyond the import's own error.
    let both = module(
        "main",
        include_str!("fixtures/embedded/programs/imports/a_rejected_import_is_a_mark-02.wzi"),
    );
    assert_eq!(codes(&[both]), ["unknown-type", "unknown-module"]);
    let aliases = module(
        "main",
        include_str!("fixtures/embedded/templates/imports/a_redundant_alias_is_removed-01.wzi"),
    );
    assert_eq!(
        codes(&[aliases]),
        ["redundant-import-alias", "redundant-import-alias"]
    );
}

/// Every query treats an implicit binding exactly as a written one: hover,
/// definition, completion, members, allowed effects, the effect tree, and the
/// capability manifest agree between `import std.fs as fs` and `import std.fs`.
#[test]
fn an_implicit_binding_answers_every_query_like_a_written_one() {
    const WRITTEN: &str = include_str!(
        "fixtures/embedded/programs/imports/an_implicit_binding_answers_like_a_written_one-01.wzi"
    );
    const BARE: &str = include_str!(
        "fixtures/embedded/programs/imports/an_implicit_binding_answers_like_a_written_one-02.wzi"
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
    /// Lines and columns agree; byte offsets differ by the alias's length.
    fn symbol_names(session: &wizc::api::Session, source: &str, needle: &str) -> Vec<String> {
        session
            .symbols("main.wzi", offset(source, needle))
            .unwrap()
            .into_iter()
            .map(|symbol| {
                let mut value = serde_json::to_value(symbol).unwrap();
                if let Some(at) = value["declared_at"].as_object_mut() {
                    at.remove("span");
                }
                value.to_string()
            })
            .collect()
    }
    fn member_names(session: &wizc::api::Session, source: &str, needle: &str) -> Vec<String> {
        session
            .members("main.wzi", offset(source, needle) + 3)
            .unwrap()
            .into_iter()
            .map(|symbol| serde_json::to_value(symbol).unwrap().to_string())
            .collect()
    }

    let written = session(WRITTEN);
    let bare = session(BARE);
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

    for (session, source) in [(&written, WRITTEN), (&bare, BARE)] {
        assert_eq!(
            definition_text(session, source, "read_text(\"a.txt\")"),
            None,
            "a builtin has no definition location"
        );
    }

    let symbols = symbol_names(&written, WRITTEN, "print(");
    assert!(
        symbols.iter().any(|symbol| symbol.contains("\"fs\"")),
        "{symbols:?}"
    );
    assert_eq!(symbols, symbol_names(&bare, BARE, "print("));
    let members = member_names(&written, WRITTEN, "fs.read_text");
    assert!(
        members.iter().any(|member| member.contains("\"Error\"")),
        "{members:?}"
    );
    assert_eq!(members, member_names(&bare, BARE, "fs.read_text"));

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
        let mut value = serde_json::to_value(wizc::authority::manifest(session).unwrap()).unwrap();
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
    assert!(bare.diagnostics().unwrap().is_empty());
    assert_eq!(
        written
            .diagnostics()
            .unwrap()
            .iter()
            .map(|found| found.diagnostic.code)
            .collect::<Vec<_>>(),
        vec!["redundant-import-alias"]
    );
}
