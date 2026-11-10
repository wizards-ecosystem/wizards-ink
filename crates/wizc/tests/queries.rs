//! Questions an editor asks constantly, each pinned to the right answer.

use wizc::api::Session;
use wizc::compiler_control::CompilerProfile;
use wizc::project;

const PROGRAM: &str = include_str!("fixtures/embedded/programs/queries/nth-01.wzi");

const CALLABLE_TARGETS: &str =
    include_str!("fixtures/embedded/programs/queries/g053_callable_targets.wzi");

fn session(source: &str) -> Session {
    let modules = vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
    Session::from_modules(modules, 0).unwrap()
}

fn nth(source: &str, needle: &str, n: usize) -> u32 {
    source
        .match_indices(needle)
        .nth(n)
        .unwrap_or_else(|| panic!("`{needle}` #{n}"))
        .0 as u32
}

fn members_after(
    session: &Session,
    file: &str,
    source: &str,
    needle: &str,
    n: usize,
) -> Vec<wizc::api::Symbol> {
    session
        .members(file, nth(source, needle, n) + needle.len() as u32)
        .unwrap()
}

fn output_on_both(session: &Session) -> String {
    let units: Vec<wizc::interp::ModuleUnit<'_>> =
        session.modules.iter().map(|module| module.unit()).collect();
    let mut compiled = Vec::new();
    wizc::vm::run_main(
        &session.checked,
        &units,
        vec!["main".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut compiled,
    )
    .expect("the checked program runs");
    let mut walked = Vec::new();
    wizc::interp::run_main(
        &session.checked,
        &units,
        vec!["main".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut walked,
    )
    .expect("the checked program tree-walks");
    assert_eq!(compiled, walked, "the backends agree");
    String::from_utf8(compiled).expect("utf-8 output")
}

fn reported(session: &Session) -> Vec<(&'static str, String)> {
    session
        .diagnostics()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic.diagnostic.code,
                diagnostic.diagnostic.message.clone(),
            )
        })
        .collect()
}

fn codes(session: &Session) -> Vec<&'static str> {
    session
        .diagnostics()
        .unwrap()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect()
}

fn member_names(
    session: &Session,
    file: &str,
    source: &str,
    needle: &str,
    occurrence: usize,
) -> Vec<String> {
    members_after(session, file, source, needle, occurrence)
        .into_iter()
        .map(|symbol| symbol.name)
        .collect()
}

fn member_names_at(session: &Session, at: u32) -> Vec<String> {
    session
        .members("main.wzi", at)
        .unwrap()
        .into_iter()
        .map(|symbol| symbol.name)
        .collect()
}

fn callable_json(session: &Session, source: &str, needle: &str) -> serde_json::Value {
    let at = source.rfind(needle).unwrap() as u32 + if needle == "other.answer()" { 6 } else { 0 };
    let hover = session.hover("main.wzi", at).unwrap().unwrap();
    serde_json::to_value(hover.callable.expect("callable facts")).unwrap()
}

fn assert_answer_facts(facts: &serde_json::Value, inferred: bool, expanded: bool) {
    use serde_json::json;
    assert_eq!(
        facts["inferred"],
        if inferred { json!(["io"]) } else { json!([]) }
    );
    assert_eq!(
        facts["declared"],
        if expanded {
            json!(["audit", "io"])
        } else {
            json!(["io"])
        }
    );
    assert_eq!(
        facts["behavior"],
        if inferred {
            json!(["state"])
        } else {
            json!([])
        }
    );
    assert_eq!(facts["unknown"], json!(false));
    assert_eq!(
        facts["reserved"],
        if expanded {
            json!(["audit", "io"])
        } else if inferred {
            json!([])
        } else {
            json!(["io"])
        }
    );
    assert_eq!(facts["forwards"], json!([]));
    assert_eq!(facts["cleanup_forwards"], json!([]));
    assert_eq!(
        facts["origins"],
        if inferred {
            json!([{ "module": "std", "effect": "io", "provenance": "ambient" }])
        } else {
            json!([])
        }
    );
}

#[test]
fn hovering_a_binding_declaration_answers_about_the_binding() {
    // The commonest hover there is: the name in a `let`, not the enclosing block.
    let session = session(PROGRAM);
    let at = nth(PROGRAM, "let u = ", 0) + 4;
    let hover = session.hover("main.wzi", at).unwrap().expect("a hover");
    assert_eq!(hover.what, "binding");
    assert_eq!(hover.ty.as_deref(), Some("User"));
}

#[test]
fn a_tuple_binding_has_a_type_and_not_a_variable() {
    let session = session(PROGRAM);
    let at = nth(PROGRAM, "(low, high)", 0) + 1;
    assert_eq!(
        session.type_at("main.wzi", at).unwrap().as_deref(),
        Some("Int")
    );
    let names: Vec<(String, String)> = session
        .symbols("main.wzi", nth(PROGRAM, "let n = shade", 0))
        .unwrap()
        .into_iter()
        .filter(|symbol| symbol.name == "low" || symbol.name == "high")
        .map(|symbol| (symbol.name, symbol.ty.expect("every binding has a type")))
        .collect();
    assert_eq!(
        names,
        vec![
            ("high".to_string(), "Int".to_string()),
            ("low".to_string(), "Int".to_string()),
        ]
    );
}

#[test]
fn a_shadow_wins_where_it_shadows() {
    let session = session(PROGRAM);
    let inside = nth(PROGRAM, "print(x)", 0) + 6;
    let shadow = session
        .symbols("main.wzi", inside)
        .unwrap()
        .into_iter()
        .find(|symbol| symbol.name == "x")
        .expect("x");
    assert_eq!(shadow.ty.as_deref(), Some("String"));
    let after = nth(PROGRAM, "let (low, high)", 0);
    let outer = session
        .symbols("main.wzi", after)
        .unwrap()
        .into_iter()
        .find(|symbol| symbol.name == "x")
        .expect("x");
    assert_eq!(outer.ty.as_deref(), Some("Int"));
}

#[test]
fn a_binding_is_not_in_scope_inside_its_own_initializer() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/a_binding_is_not_in_scope_inside_its_own_initializer-01.wzi"
    );
    let session = session(source);
    let at = nth(source, "= y", 0) + 2;
    assert!(
        !session
            .symbols("main.wzi", at)
            .unwrap()
            .iter()
            .any(|symbol| symbol.name == "y"),
        "the checker calls this an unknown name, and so must the query"
    );
}

#[test]
fn a_type_is_nameable_too() {
    let session = session(PROGRAM);
    let symbols = session
        .symbols("main.wzi", nth(PROGRAM, "let u = ", 0))
        .unwrap();
    assert!(
        symbols
            .iter()
            .any(|symbol| symbol.name == "User" && symbol.kind == wizc::api::SymbolKind::Struct),
        "completion has to be able to offer a constructor"
    );
}

#[test]
fn bare_variants_are_symbols_with_value_and_constructor_types() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/bare_variants_are_symbols_with_value_and_constructor_types-01.wzi"
    );
    let session = session(source);
    assert!(
        session.diagnostics().unwrap().is_empty(),
        "{:?}",
        session.diagnostics().unwrap()
    );

    let symbols = session
        .symbols("main.wzi", nth(source, "if red", 0))
        .unwrap();
    let red = symbols
        .iter()
        .find(|symbol| symbol.name == "Red")
        .expect("Red");
    assert_eq!(red.kind, wizc::api::SymbolKind::Variant);
    assert_eq!(red.ty.as_deref(), Some("Color"));
    let rgb = symbols
        .iter()
        .find(|symbol| symbol.name == "Rgb")
        .expect("Rgb");
    assert_eq!(rgb.kind, wizc::api::SymbolKind::Variant);
    assert_eq!(rgb.ty.as_deref(), Some("fn(Int) -> Color"));

    let red_value = nth(source, "Red", 1) + 1;
    let hover = session
        .hover("main.wzi", red_value)
        .unwrap()
        .expect("value hover");
    assert_eq!(hover.what, "Color.Red");
    assert_eq!(hover.ty.as_deref(), Some("Color"));
    assert_eq!(
        session
            .definition("main.wzi", red_value)
            .unwrap()
            .map(|location| location.start.line),
        Some(0)
    );

    let red_pattern = nth(source, "Red", 2) + 1;
    let hover = session
        .hover("main.wzi", red_pattern)
        .unwrap()
        .expect("pattern hover");
    assert_eq!(hover.what, "Color.Red");
    assert_eq!(hover.ty.as_deref(), Some("Color"));
    assert_eq!(
        session
            .definition("main.wzi", red_pattern)
            .unwrap()
            .map(|location| location.start.line),
        Some(0)
    );
}

#[test]
fn a_direct_calls_callee_has_an_answer() {
    let session = session(PROGRAM);
    let at = nth(PROGRAM, "shade(true)", 0) + 1;
    assert_eq!(
        session.type_at("main.wzi", at).unwrap().as_deref(),
        Some("fn(Bool) -> Int")
    );
    let hover = session.hover("main.wzi", at).unwrap().expect("a hover");
    assert_eq!(hover.what, "fn shade");
}

#[test]
fn callable_field_queries_use_the_instantiated_type() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/callable_field_queries_use_the_instantiated_type-01.wzi"
    );
    let session = session(source);
    assert!(
        session.diagnostics().unwrap().is_empty(),
        "{:?}",
        session.diagnostics().unwrap()
    );

    for (needle, ty) in [
        ("number.make()", "fn() -> Int"),
        ("maybe?.make()", "fn() -> String"),
    ] {
        let at = nth(source, needle, 0) + needle.find("make").unwrap() as u32;
        assert_eq!(
            session.type_at("main.wzi", at).unwrap().as_deref(),
            Some(ty)
        );
        let hover = session
            .hover("main.wzi", at)
            .unwrap()
            .expect("a field hover");
        assert_eq!(hover.what, "field Factory.make");
        assert_eq!(hover.ty.as_deref(), Some(ty));
        let definition = session
            .definition("main.wzi", at)
            .unwrap()
            .expect("the field declaration");
        assert_eq!((definition.start.line, definition.start.column), (1, 4));
        assert_eq!((definition.end.line, definition.end.column), (1, 8));
    }
}

#[test]
fn a_constructor_has_one_as_well() {
    let session = session(PROGRAM);
    let at = nth(PROGRAM, "User(id: 7", 0) + 1;
    let hover = session.hover("main.wzi", at).unwrap().expect("a hover");
    assert_eq!(hover.what, "struct User");
    assert_eq!(
        session
            .definition("main.wzi", at)
            .unwrap()
            .map(|at| at.start.line),
        Some(0)
    );
}

#[test]
fn a_jump_lands_on_the_name_not_the_whole_declaration() {
    let session = session(PROGRAM);
    let at = nth(PROGRAM, "shade(true)", 0) + 1;
    let found = session
        .definition("main.wzi", at)
        .unwrap()
        .expect("a definition");
    assert_eq!(found.start.line, 5);
    assert_eq!(found.start.column, 3, "the `s` of `shade`");
    assert_eq!(found.end.column, 8);
}

#[test]
fn inside_a_test_block_effects_are_allowed() {
    let session = session(PROGRAM);
    let at = nth(PROGRAM, "inside a test", 0);
    let allowed = session
        .allowed_effects("main.wzi", at)
        .unwrap()
        .expect("inside a test is somewhere");
    assert!(allowed.contains(&"io".to_string()), "{allowed:?}");
}

#[test]
fn nowhere_is_not_the_same_answer_as_nothing() {
    let session = session(PROGRAM);
    // Between two items: not inside any function at all.
    let nowhere = nth(
        PROGRAM,
        include_str!(
            "fixtures/embedded/templates/queries/nowhere_is_not_the_same_answer_as_nothing-01.wzi"
        ),
        0,
    );
    assert!(
        session
            .allowed_effects("main.wzi", nowhere)
            .unwrap()
            .is_none()
    );
    // Inside a pure function: here, and nothing.
    let pure = nth(PROGRAM, "if on {", 0);
    assert_eq!(
        session.allowed_effects("main.wzi", pure).unwrap(),
        Some(Vec::new()),
        "`shade` may do nothing, which is an answer"
    );
}

#[test]
fn formatting_a_file_that_is_not_open_is_not_a_diagnostic() {
    let session = session(PROGRAM);
    assert!(
        session.format("nowhere.wzi").unwrap().is_none(),
        "a client error is not a squiggle at byte zero"
    );
}

#[test]
fn effects_answer_even_when_the_program_does_not_check() {
    // A half-written program is the normal state in an editor.
    let session = session(include_str!(
        "fixtures/embedded/programs/queries/effects_answer_even_when_the_program_does_not_check-01.wzi"
    ));
    assert!(session.checked.has_errors());
    let rows = session.effects().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].function, "f");
    let shown = serde_json::to_value(&rows[0]).unwrap();
    assert_eq!(shown["inferred"], serde_json::json!(rows[0].inferred));
    assert!(shown.get("declared").is_some());
    assert!(shown.get("effects").is_none());
}

#[test]
fn public_source_positions_have_an_exact_retirement_boundary() {
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/queries/public_source_positions_have_an_exact_retirement_boundary-01.wzi"
    );
    let session = session(SOURCE);
    let measured = wizc::compiler_control::CompilerRequest::new(CompilerProfile::default());
    let positions = session
        .view()
        .positions_with_request(&measured, "main.wzi")
        .unwrap()
        .unwrap();
    assert_eq!(
        positions
            .utf16_span(wizc::span::Span::new(0, SOURCE.len() as u32))
            .unwrap(),
        (
            wizc::span::At { line: 0, column: 0 },
            wizc::span::At { line: 1, column: 0 }
        )
    );
    let before_retirement = measured.usage();
    positions.retire_with_request(&measured).unwrap();
    let complete = measured.usage();
    assert_eq!(complete.work - before_retirement.work, 4);
    measured.try_publish().unwrap();

    let exact = wizc::compiler_control::CompilerRequest::new(
        wizc::compiler_control::CompilerLimits {
            work: complete.work,
            storage: complete.storage,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let positions = session
        .view()
        .positions_with_request(&exact, "main.wzi")
        .unwrap()
        .unwrap();
    positions
        .utf16_span(wizc::span::Span::new(0, SOURCE.len() as u32))
        .unwrap();
    positions.retire_with_request(&exact).unwrap();
    assert_eq!(exact.usage(), complete);
    exact.try_publish().unwrap();

    let one_under = wizc::compiler_control::CompilerRequest::new(
        wizc::compiler_control::CompilerLimits {
            work: complete.work - 1,
            storage: complete.storage,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let positions = session
        .view()
        .positions_with_request(&one_under, "main.wzi")
        .unwrap()
        .unwrap();
    positions
        .utf16_span(wizc::span::Span::new(0, SOURCE.len() as u32))
        .unwrap();
    let error = positions.retire_with_request(&one_under).unwrap_err();
    assert!(matches!(
        error,
        wizc::compiler_control::CompilerError::BudgetExceeded { .. }
    ));
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = wizc::compiler_control::CompilerRequest::new(CompilerProfile::default());
    let positions = session
        .view()
        .positions_with_request(&cancelled, "main.wzi")
        .unwrap()
        .unwrap();
    let before = cancelled.usage();
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        positions.retire_with_request(&cancelled),
        Err(wizc::compiler_control::CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), before);
    assert_eq!(
        cancelled.try_publish(),
        Err(wizc::compiler_control::CompilerError::Cancelled)
    );

    let original = wizc::compiler_control::CompilerRequest::new(CompilerProfile::default());
    let other = wizc::compiler_control::CompilerRequest::new(CompilerProfile::default());
    let positions = session
        .view()
        .positions_with_request(&original, "main.wzi")
        .unwrap()
        .unwrap();
    assert_eq!(
        positions.retire_with_request(&other),
        Err(wizc::compiler_control::CompilerError::Invalidated)
    );
    assert_eq!(
        original.try_publish(),
        Err(wizc::compiler_control::CompilerError::Invalidated)
    );
    other.try_publish().unwrap();
}

#[test]
fn sarif_carries_the_change_a_fix_would_make() {
    let session = session(include_str!(
        "fixtures/embedded/programs/queries/sarif_carries_the_change_a_fix_would_make-01.wzi"
    ));
    let found = session.diagnostics().unwrap();
    let sources: Vec<(String, String)> = session
        .modules
        .iter()
        .map(|module| (module.path.clone(), module.source.clone()))
        .collect();
    let report = wizc::api::sarif(&found, &sources).unwrap();
    let report: serde_json::Value = serde_json::from_str(&report).expect("valid SARIF JSON");
    let request = wizc::compiler_control::CompilerRequest::new(CompilerProfile::default());
    let prepared =
        wizc::api::sarif_report_with_request(&request, &found, &session.modules).unwrap();
    assert_eq!(
        serde_json::to_string_pretty(&prepared).unwrap(),
        serde_json::to_string_pretty(&report).unwrap()
    );
    prepared.retire().unwrap();
    request.try_publish().unwrap();
    let result = &report["runs"][0]["results"][0];
    let fix = &result["fixes"][0];
    // SARIF requires a fix to say what it changes.
    let change = &fix["artifactChanges"][0];
    assert_eq!(
        change["artifactLocation"]["uri"],
        serde_json::json!("main.wzi"),
        "a relative path is a relative URI"
    );
    assert_eq!(
        change["replacements"][0]["insertedContent"]["text"],
        serde_json::json!(" uses io")
    );
    let rules = report["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .expect("rules");
    assert!(rules.iter().any(|rule| rule["id"] == result["ruleId"]));
}

#[test]
fn sarif_preparation_obeys_the_selected_compiler_budget() {
    let session = session(include_str!(
        "fixtures/embedded/programs/queries/sarif_carries_the_change_a_fix_would_make-01.wzi"
    ));
    let found = session.diagnostics().unwrap();
    let limits = wizc::compiler_control::CompilerLimits {
        work: 0,
        ..wizc::compiler_control::CompilerLimits::V1
    };
    let request = wizc::compiler_control::CompilerRequest::new(limits.validate().unwrap());
    let result = wizc::api::sarif_report_with_request(&request, &found, &session.modules);
    assert!(matches!(
        result,
        Err(wizc::compiler_control::CompilerError::BudgetExceeded { .. })
    ));
    assert!(matches!(
        request.try_publish(),
        Err(wizc::compiler_control::CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn sarif_preparation_has_an_exact_storage_boundary() {
    let session = session(include_str!(
        "fixtures/embedded/programs/queries/sarif_carries_the_change_a_fix_would_make-01.wzi"
    ));
    let found = session.diagnostics().unwrap();
    let baseline = wizc::compiler_control::CompilerRequest::new(CompilerProfile::default());
    let report = wizc::api::sarif_report_with_request(&baseline, &found, &session.modules).unwrap();
    let required = baseline.usage().storage;
    assert!(required > 0);
    report.retire().unwrap();
    baseline.try_publish().unwrap();

    for storage in [required - 1, required] {
        let limits = wizc::compiler_control::CompilerLimits {
            storage,
            ..wizc::compiler_control::CompilerLimits::V1
        };
        let request = wizc::compiler_control::CompilerRequest::new(limits.validate().unwrap());
        let result = wizc::api::sarif_report_with_request(&request, &found, &session.modules);
        if storage == required {
            let report = result.unwrap();
            assert_eq!(request.usage().storage, required);
            report.retire().unwrap();
            request.try_publish().unwrap();
        } else {
            assert!(matches!(
                result,
                Err(wizc::compiler_control::CompilerError::BudgetExceeded { .. })
            ));
        }
    }
}

#[test]
fn sarif_fix_columns_count_unicode_scalars() {
    let source = "😀x";
    let edit = wizc::diagnostics::TextEdit {
        span: wizc::span::Span::new(4, 5),
        replacement: "y".to_string(),
    };
    let found = [wizc::api::FileDiagnostic {
        file: "unicode.wzi".to_string(),
        start: wizc::span::At { line: 0, column: 1 },
        end: wizc::span::At { line: 0, column: 2 },
        diagnostic: wizc::diagnostics::Diagnostic::error(
            "unicode-fix",
            wizc::span::Span::new(4, 5),
            "replace x",
        )
        .with_fixit(
            "replace x",
            vec![edit],
            wizc::diagnostics::Applicability::MachineApplicable,
        ),
    }];
    let request = wizc::compiler_control::CompilerRequest::new(CompilerProfile::default());
    let report = wizc::api::owned_sarif_report_with_request(
        &request,
        found.to_vec(),
        &[("unicode.wzi", source)],
    )
    .unwrap();
    let report = serde_json::to_value(report).unwrap();
    request.try_publish().unwrap();
    let region = &report["runs"][0]["results"][0]["fixes"][0]["artifactChanges"][0]["replacements"]
        [0]["deletedRegion"];
    assert_eq!(region["startColumn"], 2);
    assert_eq!(region["endColumn"], 3);
}

#[test]
fn sarif_turns_a_path_into_a_uri() {
    let modules = vec![
        project::analyze_source(
            "abs",
            r"C:\scratch\a b\main.wzi",
            include_str!("fixtures/embedded/programs/queries/sarif_turns_a_path_into_a_uri-01.wzi")
                .to_string(),
        )
        .unwrap(),
    ];
    let session = Session::from_modules(modules, 0).unwrap();
    let sources: Vec<(String, String)> = session
        .modules
        .iter()
        .map(|module| (module.path.clone(), module.source.clone()))
        .collect();
    let report = wizc::api::sarif(&session.diagnostics().unwrap(), &sources).unwrap();
    let report: serde_json::Value = serde_json::from_str(&report).expect("valid SARIF JSON");
    assert_eq!(
        report["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        serde_json::json!("file:///C:/scratch/a%20b/main.wzi")
    );
}

#[test]
fn a_position_in_utf16_is_not_a_position_in_bytes() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/a_position_in_utf16_is_not_a_position_in_bytes-01.wzi"
    );
    let session = session(source);
    let wide = session
        .offset_of_utf16("main.wzi", 2, 26)
        .unwrap()
        .expect("a position");
    let narrow = session
        .offset_of("main.wzi", 2, 26)
        .unwrap()
        .expect("a position");
    assert_ne!(wide, narrow, "three astral emoji sit between them");
    assert_eq!(&source[wide as usize..wide as usize + 3], "tag");
    let at = session
        .at_utf16("main.wzi", wide)
        .unwrap()
        .expect("a position");
    assert_eq!((at.line, at.column), (2, 26));
}

#[test]
fn a_dot_offers_what_can_follow_it() {
    let source =
        include_str!("fixtures/embedded/programs/queries/a_dot_offers_what_can_follow_it-01.wzi");
    let session = session(source);

    // There are no methods, so a struct offers its fields then every function whose first parameter it fits.
    let after = nth(source, "{p.shift", 0) + 3;
    let names = member_names_at(&session, after);
    assert!(names.contains(&"x".to_string()), "{names:?}");
    assert!(names.contains(&"y".to_string()), "{names:?}");
    assert!(names.contains(&"shift".to_string()), "{names:?}");
    assert!(
        !names.contains(&"len".to_string()),
        "no `len` takes a Point"
    );

    let after = nth(source, "{xs.len", 0) + 4;
    let names = member_names_at(&session, after);
    assert!(names.contains(&"len".to_string()), "{names:?}");
    assert!(
        !names.contains(&"push".to_string()),
        "an immutable binding cannot be passed inout: {names:?}"
    );
    assert!(
        !names.contains(&"shift".to_string()),
        "no `shift` takes a List"
    );
}

#[test]
fn away_from_a_dot_there_are_no_members() {
    let session = session(PROGRAM);
    assert!(
        session
            .members("main.wzi", nth(PROGRAM, "let x = 1", 0))
            .unwrap()
            .is_empty(),
        "which is what tells completion to offer everything instead"
    );
}

/// The answer must not depend on declaration order: `Sound` is offered `describe` beside `fn(Pixel) -> String`.
#[test]
fn a_dot_offers_the_overload_that_takes_this_receiver() {
    const SHAPES: &str = include_str!(
        "fixtures/embedded/programs/queries/a_dot_offers_the_overload_that_takes_this_receiver-01.wzi"
    );
    let session = session(SHAPES);
    let found = |needle: &str| -> Vec<(String, Option<String>)> {
        session
            .members("main.wzi", nth(SHAPES, needle, 0) + needle.len() as u32)
            .unwrap()
            .into_iter()
            .filter(|symbol| symbol.name == "describe")
            .map(|symbol| (symbol.name, symbol.ty))
            .collect()
    };
    assert_eq!(
        found("sound."),
        vec![(
            "describe".to_string(),
            Some("fn(Sound) -> String".to_string())
        )]
    );
    assert_eq!(
        found("pixel."),
        vec![(
            "describe".to_string(),
            Some("fn(Pixel) -> String".to_string())
        )]
    );
}

/// A position that is not after a dot is not a member position.
#[test]
fn a_dot_offers_nothing_when_no_overload_takes_the_receiver() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/a_dot_offers_nothing_when_no_overload_takes_the_receiver-01.wzi"
    );
    let session = session(source);
    let names = member_names_at(&session, nth(source, "{n}", 0) + 2);
    assert!(!names.contains(&"describe".to_string()), "{names:?}");
}

/// `LineIndex` panics past the end, and an editor asks about the position after the last character whenever a cursor ends a line.
#[test]
fn a_position_outside_the_file_is_no_position() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/a_position_outside_the_file_is_no_position-01.wzi"
    );
    let session = session(source);
    // Line 2 is `}`, one character long.
    assert_eq!(session.offset_of("main.wzi", 2, 9).unwrap(), None);
    assert_eq!(session.offset_of("main.wzi", 0, 400).unwrap(), None);
    assert_eq!(session.offset_of_utf16("main.wzi", 2, 9).unwrap(), None);
    // The last position that *is* in the file still answers.
    assert_eq!(session.offset_of("main.wzi", 1, 4).unwrap(), Some(16));
    assert!(session.at("main.wzi", 4_000).unwrap().is_none());
    assert!(session.at_utf16("main.wzi", 4_000).unwrap().is_none());
}

#[test]
fn a_column_inside_a_character_is_no_position() {
    // Two bytes, one character: an offset between them is not a place.
    let source = include_str!(
        "fixtures/embedded/programs/queries/a_column_inside_a_character_is_no_position-01.wzi"
    );
    let session = session(source);
    assert!(session.at("main.wzi", 4).unwrap().is_none());
    assert!(session.members("main.wzi", 4).unwrap().is_empty());
}

/// A private function's signature is not the reader's to see, and the checker refuses another module's.
#[test]
fn a_dot_does_not_offer_another_modules_function() {
    let other = project::analyze_source(
        "other",
        "other.wzi",
        include_str!("fixtures/embedded/programs/queries/a_dot_does_not_offer_another_modules_function-01.wzi").to_string(),
    ).unwrap();
    let main = project::analyze_source(
        "main",
        "main.wzi",
        include_str!("fixtures/embedded/programs/queries/a_dot_does_not_offer_another_modules_function-02.wzi").to_string(),
    ).unwrap();
    let session = Session::from_modules(vec![main, other], 0).unwrap();
    let source = &session.modules[0].source.clone();
    let at = source.find("{t.n}").expect("the interpolation") as u32 + 3;
    let names = member_names_at(&session, at);
    assert_eq!(names, vec!["n".to_string()], "only the field is in scope");
}

/// `m[k]` is both a lookup, `Option<V>`, and a place, the `V` ([spec/03](../../../docs/spec/03-types.md)), and `a.f(b)` is `f(a, b)` for either.
#[test]
fn a_map_entry_is_both_a_lookup_and_a_place() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/a_map_entry_is_both_a_lookup_and_a_place-01.wzi"
    );
    let session = session(source);
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");

    let names = member_names(&session, "main.wzi", source, "m[\"k\"].", 0);
    assert!(names.contains(&"is_some".to_string()), "{names:?}");
    assert!(names.contains(&"unwrap_or".to_string()), "{names:?}");
    assert!(names.contains(&"push".to_string()), "{names:?}");
    assert!(
        !names.contains(&"len".to_string()),
        "a map entry reads as Option<V>, not V: {names:?}"
    );
}

#[test]
fn map_entry_method_identities_use_full_call_viability() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/map_entry_method_identities_use_full_call_viability-01.wzi"
    );
    let checked = session(source);
    assert!(
        checked.diagnostics().unwrap().is_empty(),
        "{:?}",
        checked.diagnostics().unwrap()
    );
    assert_eq!(output_on_both(&checked), "10 1 2 [7, 8] [1, 4] [5, 6]\n");

    let entry = members_after(&checked, "main.wzi", source, "groups[\"k\"].", 0);
    let touches: Vec<_> = entry
        .iter()
        .filter(|symbol| symbol.name == "touch")
        .filter_map(|symbol| symbol.ty.as_deref())
        .collect();
    assert_eq!(touches.len(), 2, "{touches:?}");
    assert!(
        touches
            .iter()
            .any(|ty| ty == &"fn(Option<List<Int>>) -> Int"),
        "{touches:?}"
    );
    assert!(
        touches.iter().any(|ty| ty == &"fn(List<Int>, Int) -> Int"),
        "{touches:?}"
    );

    // Completion at the dot offers both: the deciding arguments are not written yet.
    let placed = members_after(&checked, "main.wzi", source, "groups[\"k\"].", 1);
    let placed_touches: Vec<_> = placed
        .iter()
        .filter(|symbol| symbol.name == "touch")
        .filter_map(|symbol| symbol.ty.as_deref())
        .collect();
    assert_eq!(placed_touches, touches, "{placed_touches:?}");

    let bucket = members_after(&checked, "main.wzi", source, "buckets[\"k\"].", 0);
    let bucket_names: Vec<_> = bucket.iter().map(|symbol| symbol.name.as_str()).collect();
    assert!(
        bucket.iter().any(|symbol| symbol.name == "items"),
        "{bucket_names:?}"
    );
    assert!(
        bucket.iter().any(|symbol| symbol.name == "value"),
        "{bucket_names:?}"
    );
    let items = members_after(&checked, "main.wzi", source, "buckets[\"k\"].items.", 0);
    assert!(items.iter().any(|symbol| symbol.name == "push"));
    assert!(items.iter().all(|symbol| symbol.name != "len"));
    let nested = members_after(&checked, "main.wzi", source, "outer[\"a\"][\"b\"].", 0);
    assert!(nested.iter().any(|symbol| symbol.name == "push"));
    assert!(nested.iter().all(|symbol| symbol.name != "len"));

    let incomplete_source =
        include_str!("fixtures/embedded/templates/queries/incomplete_map_place_projection-01.wzi");
    let incomplete = session(incomplete_source);
    let items = members_after(
        &incomplete,
        "main.wzi",
        incomplete_source,
        "buckets[\"k\"].items.",
        0,
    );
    assert!(items.iter().any(|symbol| symbol.name == "push"));
    assert!(items.iter().all(|symbol| symbol.name != "len"));
}

#[test]
fn map_entry_dot_calls_reject_the_two_invalid_receiver_identities() {
    let value_read = session(include_str!(
        "fixtures/embedded/programs/queries/map_entry_dot_calls_reject_the_two_invalid_receiver_identities-01.wzi"
    ));
    // The message has to name both identities: the failing one alone leaves the reader looking at a signature that matches what the diagnostic quotes.
    let value = reported(&value_read);
    assert_eq!(
        value,
        vec![(
            "unknown-method",
            "no in-scope function `len` takes Option<List<Int>> first. A map entry reads as \
             Option<List<Int>>, and only an `inout` first parameter takes its List<Int>"
                .to_string()
        )]
    );

    let option_write = session(include_str!(
        "fixtures/embedded/programs/queries/map_entry_dot_calls_reject_the_two_invalid_receiver_identities-02.wzi"
    ));
    let option = reported(&option_write);
    assert_eq!(
        option,
        vec![(
            "unknown-method",
            "no in-scope function `mutate` takes Option<List<Int>> first. A map entry reads as \
             Option<List<Int>>, and only an `inout` first parameter takes its List<Int>"
                .to_string()
        )]
    );

    // A nested entry and a field through an entry have no read identity at all.
    let derived = session(include_str!(
        "fixtures/embedded/programs/queries/map_entry_dot_calls_reject_the_two_invalid_receiver_identities-03.wzi"
    ));
    let nested_note =
        ". A nested map entry is a place, so it needs an `inout` first parameter".to_string();
    assert_eq!(
        reported(&derived),
        vec![
            (
                "unknown-method",
                format!("no in-scope function `len` takes List<Int> first{nested_note}")
            ),
            (
                "unknown-method",
                format!("no in-scope function `len` takes List<Int> first{nested_note}")
            ),
        ]
    );
}

#[test]
fn members_follow_home_module_shadowing_and_prelude_precedence() {
    let main_source = include_str!(
        "fixtures/embedded/programs/queries/members_follow_home_module_shadowing_and_prelude_precedence-01.wzi"
    );
    let model_source = include_str!(
        "fixtures/embedded/programs/queries/members_follow_home_module_shadowing_and_prelude_precedence-02.wzi"
    );
    let main = project::analyze_source("main", "main.wzi", main_source.to_string()).unwrap();
    let model = project::analyze_source("model", "model.wzi", model_source.to_string()).unwrap();
    let session = Session::from_modules(vec![main, model], 0).unwrap();
    assert!(
        session.diagnostics().unwrap().is_empty(),
        "{:?}",
        session.diagnostics().unwrap()
    );

    let members = members_after(&session, "main.wzi", main_source, "item.", 0);
    let named = |name: &str| {
        members
            .iter()
            .find(|symbol| symbol.name == name)
            .unwrap_or_else(|| panic!("missing {name}: {}", members.len()))
    };
    assert_eq!(named("describe").ty.as_deref(), Some("fn(Item) -> Bool"));
    assert_eq!(named("fallback").ty.as_deref(), Some("fn(Item) -> String"));
    assert_eq!(named("len").ty.as_deref(), Some("fn(Item) -> String"));
    assert_eq!(named("len").kind, wizc::api::SymbolKind::Function);
    assert!(members.iter().all(|symbol| symbol.name != "hidden"));
}

#[test]
fn receiver_home_functions_stay_out_of_bare_prelude_overloads() {
    let main_source = include_str!(
        "fixtures/embedded/programs/queries/receiver_home_functions_stay_out_of_bare_prelude_overloads-01.wzi"
    );
    let shapes_source = include_str!(
        "fixtures/embedded/programs/queries/receiver_home_functions_stay_out_of_bare_prelude_overloads-02.wzi"
    );
    let session = Session::from_modules(
        vec![
            project::analyze_source("main", "main.wzi", main_source.to_string()).unwrap(),
            project::analyze_source("shapes", "shapes.wzi", shapes_source.to_string()).unwrap(),
        ],
        0,
    )
    .unwrap();
    let codes = codes(&session);
    assert_eq!(codes, vec!["no-overload", "unknown-method"]);
    assert!(
        session
            .diagnostics()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic.diagnostic.message.contains("Did you mean `map`")),
        "{:?}",
        session.diagnostics().unwrap()
    );
    let members = members_after(&session, "main.wzi", main_source, "box.", 0);
    let map = members
        .iter()
        .find(|member| member.name == "map")
        .expect("the public receiver-home function is a dot member");
    assert_eq!(
        map.declared_at.as_ref().map(|at| at.file.as_str()),
        Some("shapes.wzi")
    );
    let dot = nth(main_source, "box.map", 0) + "box.".len() as u32;
    assert_eq!(
        session
            .definition("main.wzi", dot)
            .unwrap()
            .map(|at| at.file),
        Some("shapes.wzi".to_string())
    );
    let bare = nth(main_source, "map(box", 0);
    assert!(session.definition("main.wzi", bare).unwrap().is_none());
}

#[test]
fn struct_constructor_values_support_ufcs() {
    let main_source = include_str!(
        "fixtures/embedded/programs/queries/struct_constructor_values_support_ufcs-01.wzi"
    );
    let types_source = include_str!(
        "fixtures/embedded/programs/queries/struct_constructor_values_support_ufcs-02.wzi"
    );
    let main = project::analyze_source("main", "main.wzi", main_source.to_string()).unwrap();
    let types = project::analyze_source("types", "types.wzi", types_source.to_string()).unwrap();
    let session = Session::from_modules(vec![main, types], 0).unwrap();
    assert!(
        session.diagnostics().unwrap().is_empty(),
        "{:?}",
        session.diagnostics().unwrap()
    );
    assert_eq!(
        output_on_both(&session),
        "local local remote remote remote remote\ngeneric generic generic generic\n"
    );
    for (needle, expected) in [
        ("User.", "local_kind"),
        ("ImportedUser.", "remote_kind"),
        ("types.RemoteUser.", "remote_kind"),
        ("ImportedBox.", "generic_remote_kind"),
        ("types.RemoteBox.", "generic_remote_kind"),
    ] {
        let members = members_after(&session, "main.wzi", main_source, needle, 0);
        assert!(
            members.iter().any(|symbol| symbol.name == expected),
            "{needle}"
        );
        assert!(members.iter().all(|symbol| symbol.name != "name"));
    }
}

#[test]
fn members_recover_leading_dot_whitespace_and_unwrap_optional_receivers() {
    let source = include_str!(
        "fixtures/embedded/layout-inputs/queries/members_recover_leading_dot_whitespace_and_unwrap_optional_receivers-01.wzi"
    );
    let session = session(source);
    assert!(
        session.diagnostics().unwrap().is_empty(),
        "{:?}",
        session.diagnostics().unwrap()
    );

    let multiline = members_after(&session, "main.wzi", source, "\n        .", 0);
    assert!(
        multiline.iter().any(|symbol| symbol.name == "describe"),
        "{}",
        multiline.len()
    );

    let trailing = members_after(&session, "main.wzi", source, "user.\n        des", 0);
    assert!(trailing.iter().any(|symbol| symbol.name == "describe"));

    let optional = members_after(&session, "main.wzi", source, "maybe?.\n        na", 0);
    assert!(optional.iter().any(|symbol| symbol.name == "name"));
    assert!(optional.iter().any(|symbol| symbol.name == "describe"));
    assert!(
        optional.iter().all(|symbol| symbol.name != "rename"),
        "optional access cannot carry an inout receiver"
    );
}

#[test]
fn map_place_members_follow_capture_mutability() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/map_place_members_follow_capture_mutability-01.wzi"
    );
    let checked = session(source);
    assert!(
        checked
            .diagnostics()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic.diagnostic.code == "escaping-capture")
    );

    let immediate = members_after(&checked, "main.wzi", source, "groups[\"k\"].", 0);
    assert!(immediate.iter().any(|symbol| symbol.name == "push"));
    assert!(immediate.iter().all(|symbol| symbol.name != "replace"));
    let escaping = members_after(&checked, "main.wzi", source, "groups[\"k\"].", 1);
    assert!(escaping.iter().all(|symbol| symbol.name != "push"));
    assert!(escaping.iter().all(|symbol| symbol.name != "replace"));
    assert!(escaping.iter().any(|symbol| symbol.name == "is_some"));

    let immutable_source = include_str!(
        "fixtures/embedded/programs/queries/map_place_members_follow_capture_mutability-02.wzi"
    );
    let immutable = session(immutable_source);
    assert!(immutable.diagnostics().unwrap().is_empty());
    let members = members_after(
        &immutable,
        "main.wzi",
        immutable_source,
        "groups[\"k\"].",
        0,
    );
    assert!(members.iter().any(|symbol| symbol.name == "is_some"));
    assert!(members.iter().all(|symbol| symbol.name != "replace"));
    assert!(members.iter().all(|symbol| symbol.name != "push"));
}

#[test]
fn member_matching_shares_each_generic_substitution() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/member_matching_shares_each_generic_substitution-01.wzi"
    );
    let session = session(source);
    assert!(
        session.diagnostics().unwrap().is_empty(),
        "{:?}",
        session.diagnostics().unwrap()
    );

    let hetero = members_after(&session, "main.wzi", source, "hetero.", 0);
    assert!(hetero.iter().any(|symbol| symbol.name == "mixed"));
    assert!(
        hetero.iter().all(|symbol| symbol.name != "same"),
        "(Int, String) cannot instantiate (T, T)"
    );
    let uniform = members_after(&session, "main.wzi", source, "uniform.", 0);
    assert!(uniform.iter().any(|symbol| symbol.name == "same"));
}

#[test]
fn receiver_bounds_filter_member_candidates_without_changing_diagnostics_or_shadowing() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/receiver_bounds_filter_member_candidates_without_changing_diagnostics_or_shadowing-01.wzi"
    );
    let session = session(source);
    let codes = codes(&session);
    assert!(codes.contains(&"missing-bound"), "{codes:?}");
    assert!(!codes.contains(&"unknown-method"), "{codes:?}");

    let bound_names = [
        "contains",
        "index_of",
        "insertion_point",
        "max",
        "min",
        "sort",
        "sorted",
    ];
    let names = |needle: &str, occurrence: usize| -> Vec<String> {
        member_names(&session, "main.wzi", source, needle, occurrence)
    };
    let funcs = names("funcs.", 0);
    assert!(
        bound_names
            .iter()
            .all(|name| !funcs.iter().any(|found| found == name)),
        "{funcs:?}"
    );
    let ints = names("ints.", 0);
    assert!(
        bound_names
            .iter()
            .all(|name| ints.iter().any(|found| found == name)),
        "{ints:?}"
    );
    let unbounded = names("values.", 0);
    assert!(
        bound_names
            .iter()
            .all(|name| !unbounded.iter().any(|found| found == name)),
        "{unbounded:?}"
    );
    let bounded = names("values.", 1);
    assert!(
        bound_names
            .iter()
            .all(|name| bounded.iter().any(|found| found == name)),
        "{bounded:?}"
    );
    assert_eq!(
        session
            .type_at("main.wzi", nth(source, "= []", 0) + "= [".len() as u32,)
            .unwrap(),
        Some("List<T>".to_string())
    );
    let shadow_source = include_str!(
        "fixtures/embedded/programs/queries/receiver_bounds_filter_member_candidates_without_changing_diagnostics_or_shadowing-02.wzi"
    );
    let shadow_session = Session::from_modules(
        vec![project::analyze_source("main", "main.wzi", shadow_source.to_string()).unwrap()],
        0,
    )
    .unwrap();
    let shadow_codes: Vec<_> = shadow_session
        .diagnostics()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic.diagnostic.code)
        .collect();
    assert_eq!(shadow_codes, vec!["missing-bound", "missing-bound"]);
    let shadowed = member_names(&shadow_session, "main.wzi", shadow_source, "floats.", 0);
    assert!(!shadowed.contains(&"contains".to_string()), "{shadowed:?}");
}

#[test]
fn unresolved_receivers_use_the_same_full_call_inputs_as_prefix_form() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/unresolved_receivers_use_the_same_full_call_inputs_as_prefix_form-01.wzi"
    );
    let checked = session(source);
    assert!(
        checked.diagnostics().unwrap().is_empty(),
        "{:#?}",
        checked.diagnostics().unwrap()
    );
    assert_eq!(
        output_on_both(&checked),
        "1 1 99 99 2 2 3 3\nbox box wrap wrap\n6 7\nstruct struct variant variant\n"
    );

    for (receiver, member) in [
        ("[].", "list_choose"),
        ("None.", "option_choose"),
        ("Map().", "map_choose"),
        ("Box.", "box_kind"),
        ("Wrap.", "wrap_kind"),
        ("Maker.struct_", "struct_kind"),
        ("Maker.variant_", "variant_kind"),
    ] {
        let members = members_after(&checked, "main.wzi", source, receiver, 0);
        let names: Vec<_> = members.iter().map(|symbol| symbol.name.as_str()).collect();
        assert!(
            members.iter().any(|symbol| symbol.name == member),
            "{receiver}: {names:?}"
        );
    }

    let collision = member_names(&checked, "main.wzi", source, "Maker.", 0);
    assert!(
        collision.contains(&"struct_kind".to_string()),
        "{collision:?}"
    );
    assert!(
        collision.contains(&"variant_kind".to_string()),
        "{collision:?}"
    );
    for occurrence in 0..3 {
        let constructor = member_names(&checked, "main.wzi", source, "Box.", occurrence);
        assert!(
            constructor.contains(&"ordered".to_string()),
            "{constructor:?}"
        );
    }
    let structurally_bounded = member_names(&checked, "main.wzi", source, "CallbackBox.", 0);
    assert!(
        structurally_bounded.contains(&"callback_kind".to_string()),
        "{structurally_bounded:?}"
    );
    assert!(
        !structurally_bounded.contains(&"impossible_bound".to_string()),
        "{structurally_bounded:?}"
    );

    let hole_source = include_str!(
        "fixtures/embedded/programs/queries/unresolved_receivers_use_the_same_full_call_inputs_as_prefix_form-02.wzi"
    );
    let hole_session = session(hole_source);
    assert!(!hole_session.checked.has_errors());
    let holes = hole_session.holes().unwrap();
    assert_eq!(holes.len(), 2);
    assert_eq!(holes[0].expected, "Int");
    assert_eq!(holes[1].expected, "List<Int>");

    let overload_source = include_str!(
        "fixtures/embedded/programs/queries/unresolved_receivers_use_the_same_full_call_inputs_as_prefix_form-03.wzi"
    );
    let overloads = session(overload_source);
    let codes = codes(&overloads);
    assert_eq!(codes, vec!["cannot-infer", "cannot-infer"]);

    let ambiguous_source = include_str!(
        "fixtures/embedded/programs/queries/unresolved_receivers_use_the_same_full_call_inputs_as_prefix_form-04.wzi"
    );
    let ambiguous = session(ambiguous_source);
    assert!(
        ambiguous
            .diagnostics()
            .unwrap()
            .iter()
            .any(|entry| entry.diagnostic.code == "ambiguous-variant")
    );
    // The control: an empty `Same.` alone is also what a dead resolver returns.
    let unique: Vec<_> = members_after(&ambiguous, "main.wzi", ambiguous_source, "Unique.", 0)
        .into_iter()
        .map(|member| member.name)
        .collect();
    assert!(unique.contains(&"only_kind".to_string()), "{unique:?}");
    assert!(members_after(&ambiguous, "main.wzi", ambiguous_source, "Same.", 0).is_empty());

    let shadow_source = include_str!(
        "fixtures/embedded/programs/queries/unresolved_receivers_use_the_same_full_call_inputs_as_prefix_form-05.wzi"
    );
    let shadow = session(shadow_source);
    assert!(
        !shadow.checked.has_errors(),
        "{:?}",
        shadow.diagnostics().unwrap()
    );
    assert_eq!(output_on_both(&shadow), "ok ok\n");
    let shadow_members: Vec<_> = members_after(&shadow, "main.wzi", shadow_source, "Type.", 0)
        .into_iter()
        .map(|member| member.name)
        .collect();
    assert!(
        shadow_members.contains(&"A".to_string()),
        "{shadow_members:?}"
    );
    assert!(
        shadow_members.contains(&"label".to_string()),
        "{shadow_members:?}"
    );

    let field_source = include_str!(
        "fixtures/embedded/programs/queries/unresolved_receivers_use_the_same_full_call_inputs_as_prefix_form-06.wzi"
    );
    let field = session(field_source);
    let field_codes: Vec<_> = field
        .diagnostics()
        .unwrap()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect();
    assert!(field_codes.contains(&"ambiguous-call"), "{field_codes:?}");

    let inout_source = include_str!(
        "fixtures/embedded/programs/queries/unresolved_receivers_use_the_same_full_call_inputs_as_prefix_form-07.wzi"
    );
    let inout = session(inout_source);
    let inout_codes: Vec<_> = inout
        .diagnostics()
        .unwrap()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect();
    assert_eq!(inout_codes, vec!["invalid-place"]);
}

#[test]
fn members_recover_every_expression_shape_at_a_true_trailing_operator() {
    let template =
        include_str!("fixtures/embedded/templates/queries/incomplete_member_receivers-01.wzi");
    for (access, expected) in [
        ("xs.", "len"),
        ("(xs).", "len"),
        ("make().", "len"),
        ("xss[0].", "len"),
        ("[1].", "len"),
        ("\"a\".", "len"),
        ("(1, 2).", "describe"),
        ("Box(items: [1]).", "describe_box"),
        ("box.items.", "len"),
        ("maybe?.", "len"),
        ("Packet.", "packet_kind"),
    ] {
        let source = template.replace("__ACCESS__", access);
        let session = session(&source);
        let members = members_after(&session, "main.wzi", &source, access, 0);
        assert!(
            members.iter().any(|symbol| symbol.name == expected),
            "{access}: {} members",
            members.len()
        );
    }

    let grouped_source = template.replace("__ACCESS__", "(xs).len()");
    let grouped = session(&grouped_source);
    let members = members_after(&grouped, "main.wzi", &grouped_source, "(xs).", 0);
    assert!(members.iter().any(|symbol| symbol.name == "len"));

    for access in ["xs.", "[1]."] {
        let source = template.replace("__ACCESS__", access);
        let session = session(&source);
        let members = members_after(&session, "main.wzi", &source, access, 0);
        assert!(members.iter().all(|symbol| symbol.name != "push"));
        assert!(members.iter().all(|symbol| symbol.name != "sort"));
    }
    let mutable_source = template.replace("__ACCESS__", "mutable.");
    let mutable = session(&mutable_source);
    let members = members_after(&mutable, "main.wzi", &mutable_source, "mutable.", 0);
    assert!(members.iter().any(|symbol| symbol.name == "push"));
    assert!(members.iter().any(|symbol| symbol.name == "sort"));

    let completed_access = "box.items\n    ";
    let completed_source = template.replace("__ACCESS__", completed_access);
    let completed = session(&completed_source);
    let completed_offset =
        nth(&completed_source, completed_access, 0) + completed_access.len() as u32;
    assert!(
        completed
            .member_context("main.wzi", completed_offset)
            .unwrap()
            .is_none()
    );

    let comment_access = "box. // member continuation\n    ";
    let comment_source = template.replace("__ACCESS__", comment_access);
    let comment = session(&comment_source);
    let after_comment = nth(&comment_source, comment_access, 0) + comment_access.len() as u32;
    let continued = comment
        .member_context("main.wzi", after_comment)
        .unwrap()
        .expect("the newline returns to code after the trailing operator");
    assert!(continued.iter().any(|symbol| symbol.name == "items"));
    let inside_comment =
        nth(&comment_source, "member continuation", 0) + "member continuation".len() as u32;
    assert!(
        comment
            .member_context("main.wzi", inside_comment)
            .unwrap()
            .is_none()
    );
}

#[test]
fn ordinary_members_follow_place_and_capture_mutability() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/ordinary_members_follow_place_and_capture_mutability-01.wzi"
    );
    let session = session(source);
    assert!(
        session
            .diagnostics()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic.diagnostic.code == "escaping-capture")
    );
    let names = |needle: &str, occurrence: usize| -> Vec<String> {
        member_names(&session, "main.wzi", source, needle, occurrence)
    };
    for members in [names("fixed.", 0), names("[1].", 0), names("mutable.", 2)] {
        assert!(members.contains(&"len".to_string()), "{members:?}");
        assert!(!members.contains(&"push".to_string()), "{members:?}");
        assert!(!members.contains(&"sort".to_string()), "{members:?}");
    }
    for members in [names("mutable.", 0), names("mutable.", 1)] {
        assert!(members.contains(&"push".to_string()), "{members:?}");
        assert!(members.contains(&"sort".to_string()), "{members:?}");
    }
}

#[test]
fn enum_qualifiers_offer_their_variants() {
    let main_source = include_str!(
        "fixtures/embedded/programs/queries/enum_qualifiers_offer_their_variants-01.wzi"
    );
    let types_source = include_str!(
        "fixtures/embedded/programs/queries/enum_qualifiers_offer_their_variants-02.wzi"
    );
    let main = project::analyze_source("main", "main.wzi", main_source.to_string()).unwrap();
    let types = project::analyze_source("types", "types.wzi", types_source.to_string()).unwrap();
    let session = Session::from_modules(vec![main, types], 0).unwrap();
    assert!(
        session.diagnostics().unwrap().is_empty(),
        "{:?}",
        session.diagnostics().unwrap()
    );

    let names = |needle: &str, index: usize| -> Vec<String> {
        member_names(&session, "main.wzi", main_source, needle, index)
    };
    assert_eq!(names("LocalKind.", 0), vec!["Failed", "Ready"]);
    assert_eq!(names(" = Kind.", 0), vec!["End", "Word"]);
    assert_eq!(names("types.TokenKind.", 0), vec!["End", "Word"]);
    assert_eq!(names("Option.", 0), vec!["None", "Some"]);
    assert_eq!(names("Option.", 2), vec!["None", "Some"]);
    assert_eq!(names("Result.", 0), vec!["Err", "Ok"]);
    assert_eq!(names("Result.", 2), vec!["Err", "Ok"]);
    assert_eq!(names("ParseError.", 0), vec!["Invalid"]);
    assert_eq!(names("Desc.", 0), vec!["Desc"]);
    assert_eq!(names("Desc.", 1), vec!["Desc"]);
    assert_eq!(names("LocalWrapped.", 0), vec!["Empty", "LocalWrapped"]);
    assert_eq!(names("LocalWrapped.", 2), vec!["Empty", "LocalWrapped"]);
    assert_eq!(names("\n        Wrapped.", 0), vec!["Empty", "Wrapped"]);
    assert_eq!(names(" = Wrapped.", 0), vec!["Empty", "Wrapped"]);
    assert_eq!(names("types.Wrapped.", 0), vec!["Empty", "Wrapped"]);
    assert_eq!(names("types.Wrapped.", 2), vec!["Empty", "Wrapped"]);
    assert_eq!(names("types.", 3), vec!["TokenKind", "Wrapped"]);
    let marker = names("Marker.", 1);
    assert!(marker.contains(&"Marker".to_string()), "{marker:?}");
    assert!(marker.contains(&"Other".to_string()), "{marker:?}");
    assert!(marker.contains(&"label".to_string()), "{marker:?}");
    let packet = names("Packet.", 0);
    assert!(packet.contains(&"Packet".to_string()), "{packet:?}");
    assert!(packet.contains(&"Other".to_string()), "{packet:?}");
    assert!(packet.contains(&"kind".to_string()), "{packet:?}");
}

#[test]
fn service_members_preserve_lsp_receiver_contexts() {
    let source = include_str!(
        "fixtures/embedded/layout-inputs/lsp/completion_preserves_leading_dot_and_optional_receiver_laws-01.wzi"
    );
    let types_source = include_str!(
        "fixtures/embedded/programs/lsp/completion_preserves_leading_dot_and_optional_receiver_laws-02.wzi"
    );
    let main = project::analyze_source("main", "main.wzi", source.to_string()).unwrap();
    let types = project::analyze_source("types", "types.wzi", types_source.to_string()).unwrap();
    let session = Session::from_modules(vec![main, types], 0).unwrap();

    let marker = member_names(&session, "main.wzi", source, "= Marker.", 0);
    assert!(marker.contains(&"Marker".to_string()), "{marker:?}");
    assert!(marker.contains(&"Other".to_string()), "{marker:?}");
    assert!(marker.contains(&"label".to_string()), "{marker:?}");

    let touch: Vec<_> = members_after(&session, "main.wzi", source, "groups[\"k\"].to", 0)
        .into_iter()
        .filter(|symbol| symbol.name == "touch")
        .filter_map(|symbol| symbol.ty)
        .collect();
    assert_eq!(touch.len(), 2, "{touch:?}");

    let nested = member_names(&session, "main.wzi", source, "outer[\"a\"][\"b\"].", 0);
    assert!(nested.contains(&"push".to_string()), "{nested:?}");
    assert!(!nested.contains(&"len".to_string()), "{nested:?}");

    for (needle, expected) in [
        ("User.", "constructor_kind"),
        ("ImportedUser.", "remote_kind"),
        ("types.RemoteUser.", "remote_kind"),
    ] {
        let members = members_after(&session, "main.wzi", source, needle, 0);
        assert!(
            members.iter().any(|symbol| symbol.name == expected),
            "{needle}"
        );
    }

    let offset = nth(source, "hetero.", 0) + "hetero.".len() as u32;
    assert!(matches!(
        session.member_context("main.wzi", offset).unwrap(),
        Some(members) if members.is_empty()
    ));

    let type_exports = member_names(&session, "main.wzi", source, "types.", 1);
    assert!(
        type_exports.contains(&"RemoteKind".to_string()),
        "{type_exports:?}"
    );
    assert!(
        type_exports.contains(&"RemoteUser".to_string()),
        "{type_exports:?}"
    );
    assert!(
        !type_exports.contains(&"exported_value".to_string()),
        "{type_exports:?}"
    );
    assert!(
        !type_exports.contains(&"HiddenType".to_string()),
        "{type_exports:?}"
    );

    let value_exports = member_names(&session, "main.wzi", source, "types.", 3);
    for visible in [
        "RemoteKind",
        "RemoteUser",
        "exported_constant",
        "exported_value",
    ] {
        assert!(
            value_exports.contains(&visible.to_string()),
            "{value_exports:?}"
        );
    }
    for private in ["HiddenType", "hidden_constant", "hidden_value"] {
        assert!(
            !value_exports.contains(&private.to_string()),
            "{value_exports:?}"
        );
    }
}

#[test]
fn qualified_modules_export_only_types_they_declare() {
    let main_source =
        include_str!("fixtures/embedded/projects/queries/module_type_exports/main.wzi");
    let bridge_source =
        include_str!("fixtures/embedded/projects/queries/module_type_exports/bridge.wzi");
    let origin_source =
        include_str!("fixtures/embedded/projects/queries/module_type_exports/origin.wzi");
    let session = Session::from_modules(
        vec![
            project::analyze_source("main", "main.wzi", main_source.to_string()).unwrap(),
            project::analyze_source("bridge", "bridge.wzi", bridge_source.to_string()).unwrap(),
            project::analyze_source("origin", "origin.wzi", origin_source.to_string()).unwrap(),
        ],
        0,
    )
    .unwrap();
    let codes: Vec<_> = session
        .diagnostics()
        .unwrap()
        .iter()
        .filter(|diagnostic| diagnostic.file == "main.wzi")
        .map(|diagnostic| diagnostic.diagnostic.code)
        .collect();
    assert!(codes.contains(&"unknown-type"), "{codes:?}");
    assert!(codes.contains(&"unknown-name"), "{codes:?}");
    assert!(
        session
            .diagnostics()
            .unwrap()
            .iter()
            .all(|diagnostic| diagnostic.file != "bridge.wzi"),
        "{:?}",
        session.diagnostics().unwrap()
    );

    let type_exports: Vec<_> = members_after(&session, "main.wzi", main_source, "bridge.", 1)
        .into_iter()
        .map(|member| member.name)
        .collect();
    assert_eq!(type_exports, vec!["PublicType"]);

    let value_exports: Vec<_> = members_after(&session, "main.wzi", main_source, "bridge.", 4)
        .into_iter()
        .map(|member| member.name)
        .collect();
    for visible in ["PublicType", "consume", "exported"] {
        assert!(
            value_exports.contains(&visible.to_string()),
            "{value_exports:?}"
        );
    }
    for hidden in ["Alias", "PrivateType", "hidden"] {
        assert!(
            !value_exports.contains(&hidden.to_string()),
            "{value_exports:?}"
        );
    }

    let shadowed: Vec<_> = members_after(&session, "main.wzi", main_source, "bridge.", 0)
        .into_iter()
        .map(|member| member.name)
        .collect();
    assert!(shadowed.contains(&"value".to_string()), "{shadowed:?}");
    for module_item in ["Alias", "PrivateType", "PublicType", "consume", "exported"] {
        assert!(!shadowed.contains(&module_item.to_string()), "{shadowed:?}");
    }
}

#[test]
fn callable_queries_track_body_changes_separately_from_admission() {
    let unchanged = CALLABLE_TARGETS.replacen("    1", "    2", 1);
    let growth = CALLABLE_TARGETS.replacen("    1", "    print(\"answering\")\n    1", 1);
    let ceiling = include_str!(
        "fixtures/embedded/programs/queries/callable_queries_track_body_changes_separately_from_admission-01.wzi"
    );
    let mut edited = session(CALLABLE_TARGETS);
    for (source, inferred, expanded) in [
        (CALLABLE_TARGETS, false, false),
        (unchanged.as_str(), false, false),
        (growth.as_str(), true, false),
        (CALLABLE_TARGETS, false, false),
        (ceiling, false, true),
    ] {
        edited.edit("main.wzi", source).unwrap();
        let fresh = session(source);
        assert!(
            !edited.checked.has_errors(),
            "{:?}",
            edited.diagnostics().unwrap()
        );
        let facts = callable_json(&edited, source, "answer()");
        assert_answer_facts(&facts, inferred, expanded);
        assert_eq!(facts, callable_json(&fresh, source, "answer()"));
        let offset = nth(source, "let number", 0);
        let symbols = edited.symbols("main.wzi", offset).unwrap();
        let answer = symbols
            .iter()
            .find(|symbol| symbol.name == "answer")
            .unwrap();
        assert_eq!(serde_json::to_value(&answer.callable).unwrap(), facts);
        assert_eq!(
            serde_json::to_value(&answer.required).unwrap(),
            facts["declared"]
        );
        assert_eq!(
            serde_json::to_value(symbols).unwrap(),
            serde_json::to_value(fresh.symbols("main.wzi", offset).unwrap()).unwrap()
        );
        let row = edited
            .effects()
            .unwrap()
            .into_iter()
            .find(|row| row.function == "answer")
            .unwrap();
        let mut row = serde_json::to_value(row).unwrap();
        for key in ["module", "function", "pub", "fip"] {
            row.as_object_mut().unwrap().remove(key);
        }
        assert_eq!(
            row, facts,
            "the shared producer preserves the FnEffects schema"
        );
    }
}

#[test]
fn callable_queries_preserve_selected_targets_and_module_identity() {
    use serde_json::json;
    let checked = session(CALLABLE_TARGETS);
    let quiet = callable_json(&checked, CALLABLE_TARGETS, "choose(1)");
    let loud = callable_json(&checked, CALLABLE_TARGETS, "choose(\"body\")");
    assert_eq!(quiet["inferred"], json!([]));
    assert_eq!(quiet["unknown"], json!(false));
    assert_eq!(loud["inferred"], json!(["io"]));
    assert_eq!(loud["behavior"], json!(["state"]));
    let symbols = checked
        .symbols("main.wzi", nth(CALLABLE_TARGETS, "let number", 0))
        .unwrap();
    let choose = symbols
        .iter()
        .find(|symbol| symbol.name == "choose")
        .unwrap();
    assert!(
        choose.callable.as_ref().unwrap().unknown,
        "an overload group has no selected body"
    );
    assert!(choose.callable.as_ref().unwrap().inferred.is_empty());

    let main = include_str!("fixtures/embedded/programs/queries/g053_callable_module.wzi");
    let other =
        include_str!("fixtures/embedded/programs/effects/public_authority_transition_increase.wzi");
    let modules = vec![
        project::analyze_source("main", "main.wzi", main.to_string()).unwrap(),
        project::analyze_source("other", "other.wzi", other.to_string()).unwrap(),
    ];
    let checked = Session::from_modules(modules, 0).unwrap();
    assert!(
        !checked.checked.has_errors(),
        "{:?}",
        checked.diagnostics().unwrap()
    );
    assert_eq!(
        callable_json(&checked, main, "other.answer()")["inferred"],
        json!(["io"])
    );
    let members = checked
        .members("main.wzi", nth(main, "other.answer()", 0) + 6)
        .unwrap();
    let answer = members
        .iter()
        .find(|symbol| symbol.name == "answer")
        .unwrap_or_else(|| panic!("members: {}", serde_json::to_value(&members).unwrap()));
    assert_eq!(
        serde_json::to_value(&answer.callable).unwrap()["inferred"],
        json!(["io"])
    );
    let local = checked
        .symbols("main.wzi", nth(main, "let number", 0))
        .unwrap();
    let answer = local.iter().find(|symbol| symbol.name == "answer").unwrap();
    assert!(answer.callable.as_ref().unwrap().inferred.is_empty());
}

#[test]
fn callable_queries_leave_stored_requirements_and_unresolved_bodies_unknown() {
    use serde_json::json;
    let source = include_str!("fixtures/embedded/programs/queries/g053_callable_stored.wzi");
    let checked = session(source);
    assert!(
        !checked.checked.has_errors(),
        "{:?}",
        checked.diagnostics().unwrap()
    );
    for needle in ["factory.make()", "stored()", "value.read()"] {
        let at = if needle == "factory.make()" {
            nth(source, needle, 0) + 8
        } else if needle == "value.read()" {
            nth(source, needle, 0) + 6
        } else {
            nth(source, needle, 0)
        };
        let hover = checked.hover("main.wzi", at).unwrap().unwrap();
        let facts = serde_json::to_value(hover.callable.unwrap()).unwrap();
        assert_eq!(facts["unknown"], json!(true), "{needle}");
        assert_eq!(facts["inferred"], json!([]));
        assert_eq!(
            facts["declared"],
            match needle {
                "value.read()" => json!(["io"]),
                "factory.make()" => json!([]),
                _ => json!(null),
            }
        );
        assert_eq!(
            facts["row"],
            match needle {
                "factory.make()" => json!(
                    "authority-free: a bare function type outside a parameter has the empty row"
                ),
                "stored()" =>
                    json!("inferred: a call does whatever the function values that reach it do"),
                _ => serde_json::Value::Null,
            },
            "{needle}"
        );
    }
    let builtin = callable_json(&checked, source, "read_line()");
    assert_eq!(builtin["inferred"], json!(["io"]));
    assert_eq!(builtin["behavior"], json!(["state", "suspend"]));
    assert_eq!(builtin["unknown"], json!(false));
    let symbols = checked
        .symbols("main.wzi", nth(source, "let number", 0))
        .unwrap();
    assert!(
        symbols
            .iter()
            .find(|symbol| symbol.name == "stored")
            .unwrap()
            .callable
            .as_ref()
            .unwrap()
            .unknown
    );
    assert!(
        symbols
            .iter()
            .find(|symbol| symbol.name == "factory")
            .unwrap()
            .callable
            .is_none()
    );
    let incomplete = include_str!(
        "fixtures/embedded/programs/queries/callable_queries_leave_stored_requirements_and_unresolved_bodies_unknown-01.wzi"
    );
    let checked = session(incomplete);
    assert!(checked.checked.has_errors());
    assert_eq!(
        callable_json(&checked, incomplete, "missing()")["unknown"],
        json!(true)
    );
    assert_eq!(
        callable_json(&checked, incomplete, "broken")["unknown"],
        json!(true)
    );
}

#[test]
fn callable_module_members_track_edits_without_borrowing_a_local_body() {
    let main = include_str!("fixtures/embedded/programs/queries/g053_callable_module.wzi");
    let base =
        include_str!("fixtures/embedded/programs/effects/public_authority_transition_base.wzi");
    let unchanged = include_str!(
        "fixtures/embedded/programs/effects/public_authority_transition_unchanged.wzi"
    );
    let growth =
        include_str!("fixtures/embedded/programs/effects/public_authority_transition_increase.wzi");
    let ceiling =
        include_str!("fixtures/embedded/programs/effects/public_authority_transition_ceiling.wzi");
    let make = |other: &str| {
        Session::from_modules(
            vec![
                project::analyze_source("main", "main.wzi", main.to_string()).unwrap(),
                project::analyze_source("other", "other.wzi", other.to_string()).unwrap(),
            ],
            0,
        )
        .unwrap()
    };
    let mut edited = make(base);
    let at = nth(main, "other.answer()", 0) + 6;
    for (source, inferred, expanded) in [
        (base, false, false),
        (unchanged, false, false),
        (growth, true, false),
        (base, false, false),
        (ceiling, false, true),
    ] {
        edited.edit("other.wzi", source).unwrap();
        assert!(
            !edited.checked.has_errors(),
            "{:?}",
            edited.diagnostics().unwrap()
        );
        let members = edited.members("main.wzi", at).unwrap();
        let answer = members
            .iter()
            .find(|symbol| symbol.name == "answer")
            .unwrap();
        let facts = serde_json::to_value(&answer.callable).unwrap();
        assert_answer_facts(&facts, inferred, expanded);
        assert_eq!(
            serde_json::to_value(&answer.required).unwrap(),
            facts["declared"]
        );
        let hover = callable_json(&edited, main, "other.answer()");
        assert_eq!(hover, facts);
        let fresh = make(source);
        assert_eq!(
            serde_json::to_value(members).unwrap(),
            serde_json::to_value(fresh.members("main.wzi", at).unwrap()).unwrap()
        );
        let locals = edited.symbols("main.wzi", at).unwrap();
        let local = locals
            .iter()
            .find(|symbol| symbol.name == "answer")
            .unwrap();
        assert!(local.callable.as_ref().unwrap().inferred.is_empty());
    }
}

#[test]
fn operands_of_refused_operators_keep_their_query_types() {
    let source = include_str!("fixtures/embedded/syntax-errors/faucet/recovery_operands-01.wzi");
    let session = session(source);
    let at = nth(source, "value and true", 0);
    assert_eq!(
        session.type_at("main.wzi", at).unwrap().as_deref(),
        Some("Int")
    );
    let hover = session
        .hover("main.wzi", at)
        .unwrap()
        .expect("retained operand hover");
    assert_eq!(hover.ty.as_deref(), Some("Int"));
    let at = nth(source, "takes_int(\"wrong\")", 0);
    assert!(session.hover("main.wzi", at).unwrap().is_some());
    let effects = session.effects().unwrap();
    let row = effects
        .iter()
        .find(|row| row.function == "effect_operand")
        .unwrap();
    assert_eq!(row.inferred, ["io"]);
    assert!(row.unknown);
}

#[test]
fn refused_bit_assignment_keeps_operand_query_types_and_known_effects() {
    let source = include_str!("fixtures/embedded/syntax-errors/faucet/bit_assignment-01.wzi");
    let session = session(source);
    for needle in ["bits &= value", "value |= other", "other\n}"] {
        let at = nth(source, needle, 0);
        assert_eq!(
            session.type_at("main.wzi", at).unwrap().as_deref(),
            Some("Int")
        );
        assert_eq!(
            session
                .hover("main.wzi", at)
                .unwrap()
                .unwrap()
                .ty
                .as_deref(),
            Some("Int")
        );
    }
    let effects = session.effects().unwrap();
    let row = effects
        .iter()
        .find(|row| row.function == "effect_operand")
        .unwrap();
    assert_eq!(row.inferred, ["io"]);
    assert!(row.unknown);
}

#[test]
fn a_two_phase_call_answers_queries_at_the_argument_that_reads_the_place() {
    let source = include_str!(
        "fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-01.wzi"
    );
    let checked = session(source);
    assert!(checked.diagnostics().unwrap().is_empty());
    for (needle, ty) in [("xs.push(", "List<Int>"), ("xs.len())", "List<Int>")] {
        assert_eq!(
            checked
                .type_at("main.wzi", nth(source, needle, 0))
                .unwrap()
                .as_deref(),
            Some(ty),
            "{needle}"
        );
    }
    let indexed = nth(source, "counts[index] + 1", 0);
    let hover = checked
        .hover("main.wzi", indexed)
        .unwrap()
        .expect("a hover");
    assert_eq!(hover.ty.as_deref(), Some("List<Int>"));
    assert_eq!(output_on_both(&checked), "[3, 2, 3, 1] [0, 1, 2]\n");

    let overlapping = session(include_str!(
        "fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-11.wzi"
    ));
    let refused: Vec<_> = overlapping
        .diagnostics()
        .unwrap()
        .into_iter()
        .map(|entry| (entry.diagnostic.code, entry.diagnostic.message))
        .collect();
    assert_eq!(
        refused,
        [(
            "exclusivity",
            "`xs` is passed inout twice with overlapping paths: two inout paths must be statically disjoint fields".to_string()
        )]
    );
}

#[test]
fn definition_follows_scope_and_captures() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/definition_follows_scope_and_captures-01.wzi"
    );
    let session = session(source);
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    let target = |at: u32| {
        session
            .definition("main.wzi", at)
            .unwrap()
            .map(|location| location.span.start)
    };
    let parameter = nth(source, "x: Int", 0);
    let inner = nth(source, "let x = x + 1", 0) + 4;
    assert_eq!(target(nth(source, "x + 1", 0)), Some(parameter));
    assert_eq!(target(nth(source, "return x", 0) + 7), Some(inner));
    assert_eq!(target(nth(source, "    x\n}", 0) + 4), Some(parameter));

    let outer = nth(source, "let x = {", 0) + 4;
    let block = nth(source, "let x = 1", 0) + 4;
    assert_eq!(target(nth(source, "        x\n", 0) + 8), Some(block));
    assert_eq!(target(nth(source, "    x\n}", 1) + 4), Some(outer));

    assert_eq!(
        target(nth(source, "item + base", 0) + 7),
        Some(nth(source, "base: Int", 0))
    );
    assert_eq!(
        target(nth(source, "item + base", 0)),
        Some(nth(source, "item)", 0))
    );
}

#[test]
fn a_qualifier_is_never_read_past_a_non_identifier() {
    let source =
        include_str!("fixtures/embedded/programs/queries/qualifier_needs_an_identifier-01.wzi");
    let session = session(source);
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    for (needle, member) in [
        ("make().fs.", "size"),
        ("items[0].fs.", "size"),
        ("maybe?.fs.", "is_some"),
    ] {
        let names = member_names(&session, "main.wzi", source, needle, 0);
        assert!(names.contains(&member.to_string()), "{needle}: {names:?}");
        assert!(!names.contains(&"Error".to_string()), "{needle}: {names:?}");
    }
    let names = member_names(&session, "main.wzi", source, "    fs.", 0);
    assert!(names.contains(&"Error".to_string()), "{names:?}");
}

#[test]
fn a_standard_definition_is_not_a_place_to_jump_to() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/a_standard_definition_is_not_a_place_to_jump_to-01.wzi"
    );
    let session = session(source);
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    let pattern = nth(source, "Null", 0);
    assert!(session.definition("main.wzi", pattern).unwrap().is_none());
}

#[test]
fn generic_names_show_in_patterns_and_scope() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/generic_names_show_in_patterns_and_scope-01.wzi"
    );
    let session = session(source);
    let hover = session
        .hover("main.wzi", nth(source, "bound =>", 0))
        .unwrap()
        .expect("a pattern hover");
    assert_eq!(hover.ty.as_deref(), Some("Elem"));
    let symbols = session
        .symbols("main.wzi", nth(source, "=> bound", 0) + 3)
        .unwrap();
    let shown = |name: &str| {
        symbols
            .iter()
            .find(|symbol| symbol.name == name)
            .and_then(|symbol| symbol.ty.as_deref())
    };
    assert_eq!(shown("value"), Some("Elem"));
    assert_eq!(shown("bound"), Some("Elem"));
}

#[test]
fn a_declaration_is_located_and_named_one_way() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/a_declaration_is_located_and_named_one_way-01.wzi"
    );
    let session = session(source);
    let name = nth(source, "Point {", 0);
    let shown = |at: u32| session.hover("main.wzi", at).unwrap().expect("a hover");

    let called = shown(nth(source, "Point(x: helper())", 0));
    assert_eq!(called.what, "struct Point");
    assert_eq!(called.span.expect("a span").span.start, name);

    let function = shown(nth(source, "helper())", 0));
    assert_eq!(function.what, "fn helper");
    assert_eq!(
        function.span.expect("a span").span.start,
        nth(source, "helper() ->", 0)
    );

    let requirement = shown(nth(source, "describe()", 0));
    assert_eq!(
        requirement.span.expect("a span").span.start,
        nth(source, "describe(value", 0)
    );

    let symbols = session
        .symbols("main.wzi", nth(source, "Point(x: helper())", 0))
        .unwrap();
    let point = symbols.iter().find(|symbol| symbol.name == "Point");
    assert_eq!(
        point
            .and_then(|symbol| symbol.declared_at.as_ref())
            .map(|at| at.span.start),
        Some(name)
    );
}

#[test]
fn a_standard_module_offers_its_functions() {
    let source =
        include_str!("fixtures/embedded/programs/queries/qualifier_needs_an_identifier-01.wzi");
    let names = member_names(&session(source), "main.wzi", source, "    fs.", 0);
    assert!(names.contains(&"exists".to_string()), "{names:?}");
}

#[test]
fn a_match_guard_names_the_binding_of_its_arm() {
    let source = include_str!(
        "fixtures/embedded/programs/queries/a_match_guard_names_the_binding_of_its_arm-01.wzi"
    );
    let session = session(source);
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    let target = |at: u32| {
        session
            .definition("main.wzi", at)
            .unwrap()
            .map(|location| location.span.start)
    };
    let arm = nth(source, "Some(x)", 0) + 5;
    assert_eq!(target(nth(source, "x > 0", 0)), Some(arm));
    assert_eq!(target(nth(source, "=> x", 0) + 3), Some(arm));
    assert_eq!(
        target(nth(source, "=> x", 1) + 3),
        Some(nth(source, "x: Int", 0))
    );
}
