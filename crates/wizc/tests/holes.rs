//! Typed holes: `???` is a question the compiler answers.

#[path = "support/backends.rs"]
mod backends;

use wizc::api::Session;
use wizc::project;

const PROGRAM: &str = include_str!("fixtures/embedded/programs/holes/session-01.wzi");

const UNPINNED: &str = "nothing here says what `???` should be: annotate it, or fill in enough around it that the compiler can tell";

const DOCUMENTED: &str =
    include_str!("fixtures/embedded/programs/holes/a_position_with_no_answer_says_so-01.wzi");

const TYPED_HOLE_SITE: &str = include_str!("../../../examples/site/diagnostics/typed_hole.wzi");

fn session(source: &str) -> Session {
    let modules = vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
    Session::from_modules(modules, 0).unwrap()
}

fn reported(source: &str) -> Vec<(&'static str, String)> {
    session(source)
        .diagnostics()
        .unwrap()
        .into_iter()
        .map(|entry| (entry.diagnostic.code, entry.diagnostic.message))
        .collect()
}

fn no_variant(name: &str) -> String {
    format!(
        "`{name}` names no variant or struct in scope: write a binding in lowercase, or a variant as `Type.Variant`"
    )
}

fn reported_beside(name: &str, module: &str, main: &str) -> Vec<(&'static str, String)> {
    let modules = vec![
        project::analyze_source(name, &format!("{name}.wzi"), module.to_string()).unwrap(),
        project::analyze_source("main", "main.wzi", main.to_string()).unwrap(),
    ];
    Session::from_modules(modules, 1)
        .unwrap()
        .diagnostics()
        .unwrap()
        .into_iter()
        .map(|entry| (entry.diagnostic.code, entry.diagnostic.message))
        .collect()
}

fn assert_no_marked_types(source: &str) {
    let (modules, checked) = backends::checked(source);
    for (module, tables) in modules.iter().zip(checked.module_tables()) {
        let ast = module.ast();
        let typed = tables
            .expr_tys
            .iter()
            .map(|(expr, ty)| (ast.expr(*expr).span, ty))
            .chain(
                tables
                    .pat_tys
                    .iter()
                    .map(|(pat, ty)| (ast.pat(*pat).span, ty)),
            );
        for (span, ty) in typed {
            let shown = wizc::check::types::display(ty, checked.world());
            assert!(
                !shown.contains("{error}"),
                "`{}` is {shown}\n{source}",
                &module.source[span.start as usize..span.end as usize]
            );
        }
    }
}

fn prefix(
    session: &Session,
    file: &str,
    offset: usize,
) -> Result<wizc::api::PrefixTypability, wizc::compiler_control::CompilerError> {
    use wizc::compiler_control::{CompilerProfile, CompilerRequest};
    let request = CompilerRequest::new(CompilerProfile::default());
    let revision = session.revision(file).unwrap().unwrap();
    let answer = session
        .prefix_typability_with_request(&request, file, offset as u32, revision)?
        .expect("an answer for an open file");
    request.try_publish()?;
    Ok(answer)
}

fn end_of(source: &str, needle: &str) -> usize {
    source.find(needle).expect("needle") + needle.len()
}

fn context_at(session: &Session, at: u32) -> wizc::api::HoleContext {
    session
        .context_for("main.wzi", at)
        .unwrap()
        .expect("a context")
}

fn observable(session: &Session) -> serde_json::Value {
    let at = TYPED_HOLE_SITE.find("default_port(").unwrap() as u32;
    observable_at(session, "main.wzi", at)
}

fn observable_at(session: &Session, file: &str, at: u32) -> serde_json::Value {
    serde_json::json!({
        "diagnostics": session.diagnostics().unwrap(),
        "effects": session.effects().unwrap(),
        "holes": session.holes().unwrap(),
        "hover": session.hover(file, at).unwrap(),
        "revision": session.revision(file).unwrap(),
    })
}

#[test]
fn a_hole_is_a_warning_not_an_error() {
    let session = session(PROGRAM);
    let found = session.diagnostics().unwrap();
    assert_eq!(found.len(), 2, "{found:?}");
    for entry in &found {
        assert_eq!(entry.diagnostic.code, "hole");
        assert_eq!(
            entry.diagnostic.severity,
            wizc::diagnostics::Severity::Warning
        );
        assert_eq!(entry.diagnostic.message, "`???` here is User");
    }
    assert!(!session.checked.has_errors());
}

#[test]
fn a_constructor_over_a_hole_column_gets_no_coverage_verdict() {
    for source in [
        include_str!(
            "fixtures/embedded/programs/holes/a_constructor_over_a_hole_column_gets_no_coverage_verdict-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/holes/a_constructor_over_a_hole_column_gets_no_coverage_verdict-02.wzi"
        ),
    ] {
        assert_eq!(
            reported(source)
                .iter()
                .map(|(code, _)| *code)
                .collect::<Vec<_>>(),
            ["hole"],
        );
    }
    let wildcards = reported(include_str!(
        "fixtures/embedded/programs/holes/a_constructor_over_a_hole_column_gets_no_coverage_verdict-03.wzi"
    ));
    assert!(
        wildcards.iter().any(|(code, _)| *code == "non-exhaustive"),
        "{wildcards:?}"
    );
}

#[test]
fn a_hole_takes_the_type_that_belongs_there() {
    let holes = session(PROGRAM).holes().unwrap();
    assert_eq!(holes.len(), 2);
    assert_eq!(holes[0].expected, "User");
    assert_eq!(holes[1].expected, "User");
}

#[test]
fn a_hole_knows_what_a_function_here_may_do() {
    let holes = session(PROGRAM).holes().unwrap();
    assert!(holes[0].allowed_effects.is_empty(), "the pure one");
    assert_eq!(holes[1].allowed_effects, vec!["io".to_string()]);
}

#[test]
fn a_hole_knows_what_is_in_scope() {
    let holes = session(PROGRAM).holes().unwrap();
    let names: Vec<&str> = holes[0]
        .in_scope
        .iter()
        .map(|binding| binding.name.as_str())
        .collect();
    assert!(names.contains(&"id"), "{names:?}");
    assert!(names.contains(&"fallback"), "{names:?}");
    assert!(names.contains(&"quiet"), "{names:?}");
}

#[test]
fn what_already_has_the_type_is_offered_first() {
    let holes = session(PROGRAM).holes().unwrap();
    let fits = &holes[0].fits;
    assert_eq!(fits[0].text, "fallback");
    assert_eq!(fits[0].kind, "exact");
    assert!(
        fits.iter()
            .any(|fit| fit.text == "quiet(_)" && fit.kind == "refine")
    );
}

#[test]
fn bare_variants_are_ranked_as_values_and_constructors() {
    let source = include_str!(
        "fixtures/embedded/programs/holes/bare_variants_are_ranked_as_values_and_constructors-01.wzi"
    );
    let holes = session(source).holes().unwrap();
    let fits: Vec<(&str, &str)> = holes[0]
        .fits
        .iter()
        .map(|fit| (fit.text.as_str(), fit.kind))
        .collect();
    assert!(fits.contains(&("Red", "exact")), "{fits:?}");
    assert!(fits.contains(&("Rgb(_)", "refine")), "{fits:?}");
}

#[test]
fn fits_cap_the_ranked_values_after_sorting_the_visible_scope() {
    let parameters = (0..25)
        .rev()
        .map(|index| format!("exact{index:02}: Int"))
        .collect::<Vec<_>>()
        .join(", ");
    let source = include_str!("fixtures/embedded/templates/holes/ranked_value_cap-01.wzi")
        .replace("{parameters}", &parameters);
    let session = session(&source);
    assert!(!session.checked.has_errors());
    let holes = session.holes().unwrap();
    assert_eq!(
        holes[0]
            .fits
            .iter()
            .map(|fit| fit.text.clone())
            .collect::<Vec<_>>(),
        (0..20)
            .map(|index| format!("exact{index:02}"))
            .collect::<Vec<_>>()
    );
    assert!(holes[0].fits.iter().all(|fit| fit.kind == "exact"));
}

#[test]
fn written_and_cursor_holes_share_the_complete_refinement_policy() {
    let source = include_str!(
        "fixtures/embedded/programs/holes/written_and_cursor_holes_share_the_complete_refinement_policy-01.wzi"
    );
    let offset = source.find("???").unwrap() as u32;
    let written = session(source);
    assert!(!written.checked.has_errors());
    let hole = written.fits("main.wzi", offset).unwrap().unwrap();
    assert_eq!(
        hole.fits
            .iter()
            .map(|fit| (fit.text.as_str(), fit.kind))
            .collect::<Vec<_>>(),
        vec![
            ("fallback", "exact"),
            ("make_zero()", "refine"),
            ("incarnation(_)", "refine"),
            ("inner(_)", "refine"),
            ("make_one(_)", "refine"),
            ("restarts(_)", "refine"),
            ("sum(_)", "refine"),
            ("count(_, _)", "refine"),
            ("make_two(_, _)", "refine"),
        ]
    );
    let expected = serde_json::to_value(&hole.fits).unwrap();
    let cursor = session(&source.replace("???", ""));
    assert_eq!(
        serde_json::to_value(cursor.fits("main.wzi", offset).unwrap().unwrap().fits).unwrap(),
        expected
    );
    assert_eq!(
        serde_json::to_value(
            cursor
                .context_for("main.wzi", offset)
                .unwrap()
                .unwrap()
                .hole
                .fits
        )
        .unwrap(),
        expected
    );
}

#[test]
fn a_fit_the_clause_does_not_allow_is_not_a_fit() {
    let holes = session(PROGRAM).holes().unwrap();
    let pure: Vec<&str> = holes[0].fits.iter().map(|fit| fit.text.as_str()).collect();
    assert!(
        !pure.contains(&"ask(_)"),
        "`ask` uses io, and this function may not: {pure:?}"
    );
    let loud: Vec<&str> = holes[1].fits.iter().map(|fit| fit.text.as_str()).collect();
    assert!(loud.contains(&"ask(_)"), "{loud:?}");
    // Quiet before loud: the smallest and quietest thing that would work.
    assert!(
        loud.iter().position(|text| *text == "quiet(_)")
            < loud.iter().position(|text| *text == "ask(_)"),
        "{loud:?}"
    );
}

#[test]
fn a_hole_never_suggests_the_function_it_is_in() {
    let holes = session(PROGRAM).holes().unwrap();
    assert!(
        !holes[0]
            .fits
            .iter()
            .any(|fit| fit.text.starts_with("pure_lookup")),
        "{:?}",
        holes[0]
            .fits
            .iter()
            .map(|fit| &fit.text)
            .collect::<Vec<_>>()
    );
    assert!(
        !holes[1]
            .fits
            .iter()
            .any(|fit| fit.text.starts_with("loud_lookup")),
        "{:?}",
        holes[1]
            .fits
            .iter()
            .map(|fit| &fit.text)
            .collect::<Vec<_>>()
    );
}

#[test]
fn fits_answers_for_the_hole_under_a_cursor() {
    let session = session(PROGRAM);
    let offset = PROGRAM.find("???").expect("a hole") as u32;
    let hole = session
        .fits("main.wzi", offset + 1)
        .unwrap()
        .expect("a hole");
    assert_eq!(hole.expected, "User");
    assert!(
        session.fits("main.wzi", 0).unwrap().is_none(),
        "not on a hole"
    );
}

#[test]
fn one_hole_does_not_cascade() {
    let found = session(include_str!(
        "fixtures/embedded/programs/holes/one_hole_does_not_cascade-01.wzi"
    ))
    .diagnostics()
    .unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].diagnostic.message, "`???` here is Int");
}

#[test]
fn a_hole_never_cascades() {
    // Each leaves something unknown that is not the hole itself; the unknown is the hole's, so the hole alone is reported, once, as a warning.
    let source = include_str!("fixtures/embedded/programs/holes/a_hole_never_cascades-01.wzi");
    let session = session(source);
    let found = session.diagnostics().unwrap();
    assert!(
        found.iter().all(|entry| entry.diagnostic.code == "hole"),
        "{found:?}"
    );
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(!session.checked.has_errors());
}

#[test]
fn a_hole_takes_the_type_its_use_requires() {
    // A pattern, an operator, a call and a loop each say something about the value they are handed; a hole there is that, not a mismatch.
    let cases = [
        (
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-01.wzi"
            ),
            vec!["`???` here is Option<Int>"],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-02.wzi"
            ),
            vec!["`???` here is Option<Int>"],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-03.wzi"
            ),
            vec!["`???` here is Int"],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-04.wzi"
            ),
            vec!["`???` here is fn(Int) -> Int"],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-05.wzi"
            ),
            vec![UNPINNED],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-07.wzi"
            ),
            vec!["`???` here is Option<Int>"],
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-08.wzi"
            ),
            vec!["`???` here is Int", "`???` here is Int"],
        ),
    ];
    for (source, messages) in cases {
        let wanted: Vec<_> = messages
            .into_iter()
            .map(|message| ("hole", message.to_string()))
            .collect();
        assert_eq!(reported(source), wanted, "{source}");
    }
    // A hole is no cover for a real mistake beside it.
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-06.wzi"
        )),
        vec![
            ("hole", "`???` here is Int".to_string()),
            (
                "type-mismatch",
                "this expression has type String, but Int is required here".to_string()
            ),
        ]
    );
    // A hole is not taken to be what no filling could make well typed.
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-09.wzi"
        )),
        vec![
            (
                "numeric-op",
                "`-` negates a signed integer or a float, not String".to_string()
            ),
            ("hole", UNPINNED.to_string()),
        ]
    );
    // The arguments of a call only a hole reaches are still checked.
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-10.wzi"
        )),
        vec![
            ("hole", UNPINNED.to_string()),
            (
                "unknown-name",
                "cannot find `nope`. Did you mean `None`?".to_string()
            ),
        ]
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-11.wzi"
        )),
        vec![
            ("hole", UNPINNED.to_string()),
            ("pattern-type", no_variant("Nope")),
        ]
    );
    // A value whose type mentions a hole's type does not make the call around it unreached.
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-12.wzi"
        )),
        vec![
            ("hole", UNPINNED.to_string()),
            (
                "cannot-infer",
                "the type here isn't known yet, so `total` can't be resolved: annotate it"
                    .to_string()
            ),
        ]
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-13.wzi"
        )),
        vec![
            ("hole", "`???` here is List<_>".to_string()),
            (
                "cannot-infer",
                "the type here isn't known yet, so `total` can't be resolved: annotate it"
                    .to_string()
            ),
        ]
    );
    // A hole after the selecting argument is checked against the overload it selects.
    let pinned = vec![
        (
            "type-mismatch",
            "this expression has type Int, but String is required here".to_string(),
        ),
        ("hole", "`???` here is Int".to_string()),
    ];
    assert_eq!(
        reported_beside(
            "stats",
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-14.wzi"
            ),
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-15.wzi"
            ),
        ),
        pinned
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-16.wzi"
        )),
        pinned
    );
    let unknown_first = include_str!(
        "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-17.wzi"
    );
    let with_hole = reported(unknown_first);
    assert_eq!(
        with_hole.iter().filter(|(code, _)| *code == "hole").count(),
        1,
        "{with_hole:?}"
    );
    let ordinary: Vec<_> = with_hole
        .into_iter()
        .filter(|(code, _)| *code != "hole")
        .collect();
    assert_eq!(ordinary, reported(&unknown_first.replace("???", "2")));
    assert!(
        ordinary.iter().any(|(code, _)| *code == "cannot-infer"),
        "{ordinary:?}"
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-19.wzi"
        )),
        vec![("hole", UNPINNED.to_string())]
    );
    // A type that comes after a use only a hole reached is reported in the use's own words.
    let late = |hole: &str, message: &str| {
        vec![
            ("hole", format!("`???` here is {hole}")),
            ("cannot-infer", message.to_string()),
        ]
    };
    let unknown = "the type here isn't known yet: annotate it";
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-20.wzi"
        )),
        late("Point", unknown)
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-21.wzi"
        )),
        late("List<Int>", unknown)
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-22.wzi"
        )),
        late(
            "List<Int>",
            "what this loop iterates isn't known yet: annotate it"
        )
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-23.wzi"
        )),
        late(
            "Circle",
            "the receiver's type isn't known yet, so `area` can't be resolved: annotate it"
        )
    );
    // A type name is not a pattern: its variants are.
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-18.wzi"
        )),
        vec![
            ("hole", UNPINNED.to_string()),
            (
                "pattern-type",
                "`Option` is a type: match one of its variants, `Option.Some(...)` or `Option.None`"
                    .to_string()
            ),
            (
                "pattern-type",
                "`Shape` is a type: match one of its variants, `Shape.Circle(...)` or `Shape.Dot`"
                    .to_string()
            ),
        ]
    );
}

#[test]
fn ordinary_code_keeps_its_diagnostics() {
    // What a hole's use says about its type is the hole's alone: an unknown that is not a hole's still reports what it always did.
    let codes = |source| {
        reported(source)
            .into_iter()
            .map(|(code, _)| code)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/holes/ordinary_code_keeps_its_diagnostics-01.wzi"
        )),
        vec!["not-callable"]
    );
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/holes/ordinary_code_keeps_its_diagnostics-02.wzi"
        )),
        vec!["pattern-type", "pattern-type"]
    );
    assert_eq!(
        codes(include_str!(
            "fixtures/embedded/programs/holes/ordinary_code_keeps_its_diagnostics-03.wzi"
        )),
        vec!["cannot-infer", "cannot-infer"]
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/ordinary_code_keeps_its_diagnostics-04.wzi"
        )),
        vec![
            ("pattern-type", no_variant("Nope")),
            ("pattern-type", no_variant("Nada")),
        ]
    );
    let diverging = reported(include_str!(
        "fixtures/embedded/programs/holes/ordinary_code_keeps_its_diagnostics-07.wzi"
    ));
    assert!(diverging.is_empty(), "{diverging:?}");
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/ordinary_code_keeps_its_diagnostics-08.wzi"
        )),
        vec![
            (
                "pattern-type",
                "`Void` is a type with no variants: match it with `_`".to_string()
            ),
            (
                "pattern-type",
                "`Day` is a type: match one of its variants, `Day.Mon`, `Day.Tue`, `Day.Wed`, `Day.Thu` and 2 more"
                    .to_string()
            ),
        ]
    );
    assert_eq!(
        reported_beside(
            "geo",
            include_str!(
                "fixtures/embedded/programs/holes/ordinary_code_keeps_its_diagnostics-05.wzi"
            ),
            include_str!(
                "fixtures/embedded/programs/holes/ordinary_code_keeps_its_diagnostics-06.wzi"
            ),
        ),
        vec![(
            "sealed-representation",
            "`geo.Token` has a sealed representation outside module `geo`: use its public operations; public operations that return it: `geo.end`".to_string()
        )]
    );
}

#[test]
fn everything_around_a_hole_is_still_checked() {
    let moved = (
        "use-after-move",
        "this linear value was already moved".to_string(),
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-01.wzi"
        )),
        vec![
            (
                "unused-binding",
                "`n` is never used: write `_` if that is deliberate".to_string()
            ),
            ("hole", "`???` here is Int".to_string()),
            moved.clone(),
        ]
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-02.wzi"
        )),
        vec![
            ("hole", UNPINNED.to_string()),
            (
                "unused-binding",
                "`x` is never used: write `_` if that is deliberate".to_string()
            ),
            moved.clone(),
        ]
    );
    let unused = |name: &str| {
        (
            "unused-binding",
            format!("`{name}` is never used: write `_` if that is deliberate"),
        )
    };
    let unpinned = ("hole", UNPINNED.to_string());
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-04.wzi"
        )),
        vec![
            unused("v"),
            unpinned.clone(),
            unpinned.clone(),
            moved.clone()
        ]
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-05.wzi"
        )),
        vec![unused("n"), unpinned.clone(), moved.clone()]
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-06.wzi"
        )),
        vec![unused("v"), unpinned.clone(), moved.clone()]
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-07.wzi"
        )),
        vec![unused("v"), unused("n"), unpinned.clone(), moved.clone()]
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-08.wzi"
        )),
        vec![unused("v"), unpinned.clone(), moved.clone()]
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-09.wzi"
        )),
        vec![
            ("hole", "`???` here is fn(Int) -> _".to_string()),
            moved.clone()
        ]
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-10.wzi"
        )),
        vec![unpinned.clone(), moved.clone()]
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-11.wzi"
        )),
        vec![unpinned.clone(), moved.clone()]
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-12.wzi"
        )),
        vec![
            ("hole", "`???` here is Result<_, String>".to_string()),
            moved.clone(),
            unused("r"),
        ]
    );
    // A builtin that never returns, alone or as an operand, still ends the walk.
    let panicked = reported(include_str!(
        "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-13.wzi"
    ));
    assert!(panicked.is_empty(), "{panicked:?}");
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-14.wzi"
        )),
        vec![unused("v")]
    );
    // A resource still live where the function ends after a hole is closed there.
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-15.wzi"
        )),
        vec![unused("n"), ("hole", "`???` here is Int".to_string())]
    );
    // A `for` over a hole makes the element settle with the hole, so a use of it is not an exit and the doubled close after it is still reported.
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-16.wzi"
        )),
        vec![unpinned.clone(), moved.clone()]
    );
    let (_, checked) = backends::checked(include_str!(
        "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-15.wzi"
    ));
    assert!(
        checked.module_tables()[0]
            .drops
            .values()
            .flatten()
            .any(|drop| wizc::check::types::display(&drop.ty, checked.world()) == "Ledger")
    );
    let compound = include_str!(
        "fixtures/embedded/programs/holes/everything_around_a_hole_is_still_checked-03.wzi"
    );
    let refused = (
        "numeric-op",
        "compound assignment is numeric: this target is String".to_string(),
    );
    assert_eq!(
        reported(compound),
        vec![
            ("hole", "`???` here is String".to_string()),
            refused.clone()
        ]
    );
    assert_eq!(
        reported(&compound.replace("???", "\"\"")),
        vec![refused.clone()]
    );
    assert_eq!(
        reported(include_str!(
            "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-24.wzi"
        )),
        vec![("hole", "`???` here is String".to_string()), refused]
    );
}

#[test]
fn a_hole_nothing_pins_down_says_so() {
    let unpinned = session(include_str!(
        "fixtures/embedded/programs/holes/a_hole_nothing_pins_down_says_so-01.wzi"
    ));
    let found = unpinned.diagnostics().unwrap();
    assert!(
        found[0].diagnostic.message.starts_with("nothing here says"),
        "{:?}",
        found[0].diagnostic.message
    );
    let partial = session(include_str!(
        "fixtures/embedded/programs/holes/a_hole_nothing_pins_down_says_so-02.wzi"
    ));
    assert_eq!(
        partial.diagnostics().unwrap()[0].diagnostic.message,
        "`???` here is fn(Int) -> _"
    );
}

#[test]
fn the_cursor_is_a_hole_even_where_none_is_written() {
    // Between tokens the question is what a `???` written here would be.
    let source = include_str!(
        "fixtures/embedded/programs/holes/the_cursor_is_a_hole_even_where_none_is_written-01.wzi"
    );
    let session = session(source);
    let after =
        |needle: &str| -> u32 { (source.find(needle).expect(needle) + needle.len()) as u32 };

    assert_eq!(
        session
            .expected_type("main.wzi", after("let n: Int = "))
            .unwrap()
            .as_deref(),
        Some("Int")
    );
    assert_eq!(
        session
            .expected_type("main.wzi", after("let who = greet("))
            .unwrap()
            .as_deref(),
        Some("User")
    );
    let hole = session
        .hole_at("main.wzi", after("let who = greet("))
        .unwrap()
        .expect("a hole");
    assert_eq!(hole.expected, "User");
    assert!(hole.allowed_effects.contains(&"io".to_string()));
    let names: Vec<&str> = hole
        .in_scope
        .iter()
        .map(|binding| binding.name.as_str())
        .collect();
    assert!(names.contains(&"n"), "{names:?}");
}

#[test]
fn a_position_with_no_answer_says_so() {
    let session = session(PROGRAM);
    // Between two items: a `???` there is not an expression at all.
    let nowhere = PROGRAM
        .find(include_str!(
            "fixtures/embedded/templates/holes/a_position_with_no_answer_says_so-01.wzi"
        ))
        .expect("between") as u32;
    assert!(
        session
            .expected_type("main.wzi", nowhere)
            .unwrap()
            .is_none()
    );
    assert!(session.expected_type("nowhere.wzi", 0).unwrap().is_none());
}

#[test]
fn context_for_a_hole_is_assembled_by_the_compiler() {
    // What fills a gap is the declaration of the type that belongs there, not whatever is written nearby: a compiler query.
    let session = session(DOCUMENTED);
    let at = DOCUMENTED.find("???").expect("a hole") as u32;
    let context = context_at(&session, at);

    assert_eq!(context.hole.expected, "User");
    let enclosing = context.enclosing.expect("the function it is inside");
    assert_eq!(enclosing.what, "fn lookup");
    assert_eq!(enclosing.signature, "fn(Int) -> User");

    let related: Vec<&str> = context
        .related
        .iter()
        .map(|related| related.what.as_str())
        .collect();
    assert!(related.contains(&"struct User"), "{related:?}");
    assert!(related.contains(&"fn anonymous"), "{related:?}");

    let user = context
        .related
        .iter()
        .find(|related| related.what == "struct User")
        .expect("User");
    assert_eq!(user.docs, "A person the system knows about.");
    assert!(user.signature.contains("id: Int"), "{}", user.signature);
    assert!(user.at.is_some(), "a declaration is somewhere");
}

#[test]
fn context_reaches_the_types_a_type_is_built_from() {
    let source = include_str!(
        "fixtures/embedded/programs/holes/context_reaches_the_types_a_type_is_built_from-01.wzi"
    );
    let session = session(source);
    let at = source.find("???").expect("a hole") as u32;
    let context = context_at(&session, at);
    let related: Vec<&str> = context
        .related
        .iter()
        .map(|related| related.what.as_str())
        .collect();
    assert!(related.contains(&"struct Line"), "{related:?}");
    assert!(
        related.contains(&"struct Point"),
        "the shape of a field's type is part of the shape: {related:?}"
    );
}

#[test]
fn context_answers_where_no_hole_is_written() {
    // A cursor is a hole, so this works between tokens too.
    let source = include_str!(
        "fixtures/embedded/layout-inputs/holes/context_answers_where_no_hole_is_written-01.wzi"
    );
    let session = session(source);
    let at = source.find("-> User {\n    ").expect("a body") as u32 + 15;
    let context = context_at(&session, at);
    assert_eq!(context.hole.expected, "User");
    assert!(
        context
            .related
            .iter()
            .any(|related| related.what == "struct User"),
        "{:?}",
        context
            .related
            .iter()
            .map(|related| &related.what)
            .collect::<Vec<_>>()
    );
    assert!(
        session.context_for("main.wzi", 0).unwrap().is_none(),
        "not a value position"
    );
}

#[test]
fn an_unpinned_hole_is_the_only_thing_reported() {
    let found = session(include_str!(
        "fixtures/embedded/programs/holes/an_unpinned_hole_is_the_only_thing_reported-01.wzi"
    ))
    .diagnostics()
    .unwrap();
    assert_eq!(
        found
            .iter()
            .map(|entry| entry.diagnostic.code)
            .collect::<Vec<_>>(),
        vec!["hole"]
    );
}

#[test]
fn a_partly_known_hole_still_shows_what_is_known() {
    // What is settled shows, and what is not shows as `_`.
    let found = session(include_str!(
        "fixtures/embedded/programs/holes/a_partly_known_hole_still_shows_what_is_known-01.wzi"
    ))
    .diagnostics()
    .unwrap();
    assert_eq!(
        found
            .iter()
            .map(|entry| entry.diagnostic.code)
            .collect::<Vec<_>>(),
        vec!["hole"]
    );
    assert_eq!(found[0].diagnostic.message, "`???` here is fn(Int) -> Int");
}

#[test]
fn a_hole_the_run_reaches_says_what_belonged_there() {
    // `{error}` is the compiler's word for "already complained", not an answer.
    backends::traps_everywhere(
        include_str!(
            "fixtures/embedded/programs/holes/a_hole_the_run_reaches_says_what_belonged_there-01.wzi"
        ),
        "reached a hole",
        2,
    );
}

#[test]
fn a_reached_hole_says_what_its_warning_says() {
    let source = include_str!(
        "fixtures/embedded/programs/holes/a_reached_hole_says_what_its_warning_says-01.wzi"
    );
    assert_eq!(
        reported(source),
        vec![("hole", "`???` here is Result<Int, _>".to_string())]
    );
    let queried = session(source);
    let at = source.find("???").expect("a hole") as u32;
    let hole = queried.hole_at("main.wzi", at).unwrap().expect("a hole");
    assert_eq!(hole.expected, "Result<Int, _>");
    assert_eq!(
        queried.expected_type("main.wzi", at).unwrap().as_deref(),
        Some("Result<Int, _>")
    );
    backends::traps_everywhere(
        source,
        "reached a hole: `???` here has to be Result<Int, _>",
        10,
    );
}

/// A program that checks hands no backend a type the checker marked as already reported.
#[test]
fn an_accepted_hole_program_runs_to_its_hole() {
    let unpinned = "reached a hole";
    let programs = [
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-01.wzi"
            ),
            unpinned,
            3,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-02.wzi"
            ),
            unpinned,
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-03.wzi"
            ),
            unpinned,
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-04.wzi"
            ),
            unpinned,
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-05.wzi"
            ),
            unpinned,
            7,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-06.wzi"
            ),
            unpinned,
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-07.wzi"
            ),
            unpinned,
            6,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-08.wzi"
            ),
            unpinned,
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-09.wzi"
            ),
            unpinned,
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-10.wzi"
            ),
            "reached a hole: `???` here has to be Int",
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-11.wzi"
            ),
            "reached a hole: `???` here has to be Int",
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-12.wzi"
            ),
            "reached a hole: `???` here has to be Point",
            7,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-13.wzi"
            ),
            "reached a hole: `???` here has to be Box<Int>",
            6,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-14.wzi"
            ),
            "reached a hole: `???` here has to be Int",
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-16.wzi"
            ),
            unpinned,
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-17.wzi"
            ),
            unpinned,
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-18.wzi"
            ),
            unpinned,
            7,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-19.wzi"
            ),
            unpinned,
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-20.wzi"
            ),
            unpinned,
            18,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-21.wzi"
            ),
            unpinned,
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-22.wzi"
            ),
            "reached a hole: `???` here has to be Int",
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-24.wzi"
            ),
            unpinned,
            12,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-25.wzi"
            ),
            unpinned,
            10,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-26.wzi"
            ),
            unpinned,
            18,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-27.wzi"
            ),
            unpinned,
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-28.wzi"
            ),
            unpinned,
            18,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-01.wzi"
            ),
            "reached a hole: `???` here has to be Option<Int>",
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-03.wzi"
            ),
            "reached a hole: `???` here has to be Int",
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-04.wzi"
            ),
            "reached a hole: `???` here has to be fn(Int) -> Int",
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-05.wzi"
            ),
            unpinned,
            3,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_takes_the_type_its_use_requires-07.wzi"
            ),
            "reached a hole: `???` here has to be Option<Int>",
            2,
        ),
        (
            include_str!("fixtures/embedded/programs/holes/a_hole_never_cascades-01.wzi"),
            "reached a hole: `???` here has to be Int",
            2,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/holes/a_hole_nothing_pins_down_says_so-02.wzi"
            ),
            "reached a hole: `???` here has to be fn(Int) -> _",
            2,
        ),
    ];
    for (source, message, line) in programs {
        assert!(
            reported(source).iter().all(|(code, _)| *code == "hole"),
            "{source}"
        );
        assert_no_marked_types(source);
        backends::traps_everywhere(source, message, line);
    }
    // A call after the hole is compiled but never reached.
    let after = include_str!(
        "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-23.wzi"
    );
    assert_eq!(
        reported(after),
        vec![("hole", "`???` here is List<_>".to_string())]
    );
    for (backend, launched) in backends::launch_everywhere(after) {
        assert_eq!(launched.stdout, "start\n", "{backend}");
        let failure = launched.failure.unwrap_or_default();
        assert!(
            failure.starts_with("panic: reached a hole: `???` here has to be List<_>\n")
                && failure.contains("--> main.wzi:3:"),
            "{backend}: {failure}"
        );
    }
    // A hole the run never reaches leaves the program's own result.
    let unreached = include_str!(
        "fixtures/embedded/programs/holes/an_accepted_hole_program_runs_to_its_hole-15.wzi"
    );
    assert_no_marked_types(unreached);
    backends::assert_everywhere(unreached, "done\n", None);
}

#[test]
fn callable_admission_keeps_headroom_when_body_inference_changes() {
    use serde_json::json;
    let base = include_str!("fixtures/embedded/programs/queries/g053_callable_admission.wzi");
    let unchanged = base.replacen("    1", "    3", 1);
    let growth = base.replacen("    1", "    print(\"answering\")\n    1", 1);
    let ceiling = include_str!(
        "fixtures/embedded/programs/queries/callable_admission_keeps_headroom_when_body_inference_changes-01.wzi"
    );
    let mut edited = session(base);
    for (source, exercised, expanded) in [
        (base, false, false),
        (unchanged.as_str(), false, false),
        (growth.as_str(), true, false),
        (base, false, false),
        (ceiling, false, true),
    ] {
        edited.edit("main.wzi", source).unwrap();
        let fresh = session(source);
        assert!(
            !edited.checked.has_errors(),
            "{:?}",
            edited.diagnostics().unwrap()
        );
        let pure = source.find("???").unwrap() as u32;
        let allowed = source.rfind("???").unwrap() as u32;
        let pure_hole = edited.fits("main.wzi", pure).unwrap().unwrap();
        let allowed_hole = edited.fits("main.wzi", allowed).unwrap().unwrap();
        assert!(!pure_hole.fits.iter().any(|fit| fit.text == "answer()"));
        assert!(pure_hole.fits.iter().any(|fit| fit.text == "quiet()"));
        let symbol = pure_hole
            .in_scope
            .iter()
            .find(|symbol| symbol.name == "answer")
            .unwrap();
        assert_eq!(
            symbol.callable.as_ref().unwrap().inferred,
            if exercised { vec!["io"] } else { vec![] }
        );
        assert_eq!(
            symbol.required,
            if expanded {
                vec!["audit", "io"]
            } else {
                vec!["io"]
            }
        );
        assert_eq!(
            json!(symbol.callable.as_ref().unwrap().unknown),
            json!(false)
        );
        let fit = allowed_hole.fits.iter().find(|fit| fit.text == "answer()");
        assert_eq!(fit.is_some(), !expanded);
        if let Some(fit) = fit {
            assert_eq!(fit.required, vec!["io"]);
            assert_eq!(
                serde_json::to_value(&fit.callable).unwrap(),
                serde_json::to_value(&symbol.callable).unwrap()
            );
        }
        let context = edited.context_for("main.wzi", allowed).unwrap().unwrap();
        assert_eq!(Some(context.revision), edited.revision("main.wzi").unwrap());
        let without_revision = |context| {
            let mut json = serde_json::to_value(context).unwrap();
            json.as_object_mut().unwrap().remove("revision");
            json
        };
        assert_eq!(
            without_revision(context),
            without_revision(fresh.context_for("main.wzi", allowed).unwrap().unwrap())
        );
        assert_eq!(
            serde_json::to_value(pure_hole).unwrap(),
            serde_json::to_value(fresh.fits("main.wzi", pure).unwrap().unwrap()).unwrap()
        );
        assert_eq!(
            serde_json::to_value(allowed_hole).unwrap(),
            serde_json::to_value(fresh.fits("main.wzi", allowed).unwrap().unwrap()).unwrap()
        );
    }
}

#[test]
fn prefix_witnesses_check_cleanly_on_the_typed_hole_site_program() {
    let session = session(TYPED_HOLE_SITE);
    for needle in ["else { ", "    if secure { 443 } else { 80 }\n"] {
        let at = end_of(TYPED_HOLE_SITE, needle);
        let answer = prefix(&session, "main.wzi", at).unwrap();
        assert_eq!(
            answer.verdict,
            wizc::api::PrefixVerdict::Possible,
            "{needle:?}"
        );
        let witness = answer
            .witness
            .expect("a possible answer carries its witness");
        let completed = format!("{}{witness}", &TYPED_HOLE_SITE[..at]);
        let checked = self::session(&completed);
        assert!(checked.diagnostics().unwrap().is_empty(), "{completed}");
        assert!(checked.holes().unwrap().is_empty(), "{completed}");
        assert_eq!(answer.scope.file, "main.wzi");
        assert_eq!(answer.scope.offset as usize, at);
        assert_eq!(answer.scope.revision, 0);
        assert_eq!(answer.scope.sources.len(), 1);
        assert_eq!(
            answer.profile.limits,
            wizc::compiler_control::CompilerLimits::V1
        );
    }
}

#[test]
fn prefix_answers_unknown_with_the_limit_it_met() {
    let session = session(TYPED_HOLE_SITE);
    for (needle, reason) in [
        (
            "fn default_port(",
            "the position is not inside a function or test body",
        ),
        (
            "let port: Int = ???",
            "the prefix contains a typed hole, which no witness may contain",
        ),
        (
            "    let port: Int = ",
            "the structural completion does not check cleanly",
        ),
    ] {
        let answer = prefix(&session, "main.wzi", end_of(TYPED_HOLE_SITE, needle)).unwrap();
        assert_eq!(
            answer.verdict,
            wizc::api::PrefixVerdict::Unknown,
            "{needle:?}"
        );
        assert_eq!(answer.reason, Some(reason), "{needle:?}");
        assert!(answer.witness.is_none() && answer.argument.is_none());
    }
}

#[test]
fn a_prefix_with_a_lexically_rejected_statement_is_impossible() {
    let source = TYPED_HOLE_SITE.replacen("{ 443 }", "{ 443; }", 1);
    let session = session(&source);
    let after = end_of(&source, "else { 80 }\n");
    let answer = prefix(&session, "main.wzi", after).unwrap();
    assert_eq!(answer.verdict, wizc::api::PrefixVerdict::Impossible);
    let argument = answer
        .argument
        .expect("an impossible answer carries its argument");
    assert_eq!(argument.diagnostic.diagnostic.code, "no-semicolons");
    assert_eq!(argument.diagnostic.file, "main.wzi");
    assert!(argument.diagnostic.diagnostic.span.end as usize <= after);
    let earlier = prefix(&session, "main.wzi", end_of(&source, "443;")).unwrap();
    assert_ne!(
        earlier.verdict,
        wizc::api::PrefixVerdict::Impossible,
        "a diagnostic at the end of the prefix proves nothing"
    );
}

#[test]
fn prefix_refusals_keep_their_typed_outcome_and_publish_nothing() {
    use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};
    let at = end_of(TYPED_HOLE_SITE, "else { ") as u32;
    let fresh = observable(&session(TYPED_HOLE_SITE));
    let stale = session(TYPED_HOLE_SITE);
    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        stale
            .prefix_typability_with_request(&request, "main.wzi", at, 1)
            .err()
            .map(|error| error.code()),
        Some("compiler-invalidated")
    );
    assert_eq!(observable(&stale), fresh);
    let cancelled = CompilerRequest::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(
        stale
            .prefix_typability_with_request(&cancelled, "main.wzi", at, 0)
            .err()
            .map(|error| error.code()),
        Some("compiler-cancelled")
    );
    let measured = CompilerRequest::new(CompilerProfile::default());
    let probe = session(TYPED_HOLE_SITE);
    let answer = probe
        .prefix_typability_with_request(&measured, "main.wzi", at, 0)
        .unwrap()
        .unwrap();
    let work = measured.usage().work;
    drop(answer);
    for limit in [work / 8, work / 4, work / 2, work * 3 / 4, work - 1] {
        let refused = session(TYPED_HOLE_SITE);
        let retained = refused.retained();
        let short = CompilerRequest::new(
            CompilerLimits {
                work: limit,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let outcome = refused.prefix_typability_with_request(&short, "main.wzi", at, 0);
        assert!(
            matches!(outcome, Err(CompilerError::BudgetExceeded { .. })),
            "limit {limit}"
        );
        assert!(short.try_publish().is_err());
        assert_eq!(
            refused.retained().semantic,
            retained.semantic,
            "limit {limit}"
        );
        assert_eq!(observable(&refused), fresh, "limit {limit}");
        let after = prefix(&refused, "main.wzi", at as usize).unwrap();
        assert_eq!(after.verdict, wizc::api::PrefixVerdict::Possible);
    }
}

#[test]
fn prefix_queries_leave_the_published_program_as_a_checker_that_never_asked() {
    use wizc::compiler_control::{CompilerProfile, CompilerRequest};
    let fresh = observable(&session(TYPED_HOLE_SITE));
    let mut asked = session(TYPED_HOLE_SITE);
    let retained = asked.retained();
    for at in [
        end_of(TYPED_HOLE_SITE, "else { "),
        end_of(TYPED_HOLE_SITE, "    let port: Int = "),
        end_of(TYPED_HOLE_SITE, "uses io {") + 1,
    ] {
        prefix(&asked, "main.wzi", at).unwrap();
    }
    assert_eq!(observable(&asked), fresh);
    assert_eq!(asked.retained().semantic, retained.semantic);
    let edited = TYPED_HOLE_SITE.replacen("443", "8443", 1);
    asked.edit("main.wzi", &edited).unwrap();
    let answer = prefix(&asked, "main.wzi", end_of(&edited, "else { ")).unwrap();
    assert_eq!(answer.scope.revision, 1);
    assert_eq!(answer.verdict, wizc::api::PrefixVerdict::Possible);
    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        asked
            .prefix_typability_with_request(&request, "main.wzi", 0, 0)
            .err()
            .map(|error| error.code()),
        Some("compiler-invalidated"),
        "a request prepared against revision 0 is refused once the session moves past it"
    );
}

#[test]
fn a_truncated_rehearsal_module_has_a_witness_that_checks_with_its_project() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../generated/selfhost");
    let project = Session::open_project(&root).unwrap();
    assert!(project.diagnostics().unwrap().is_empty());
    let file = project
        .files()
        .unwrap()
        .into_iter()
        .find(|file| file.ends_with("pipeline.wzi"))
        .unwrap();
    let source = project.source(&file).unwrap().unwrap().to_string();
    for (needle, past) in [
        ("lines = [\"== {name}\"]", 1),
        ("for text in diag.render_all(problems) {", 1),
        ("Ok(answer) => lines.push(", 0),
    ] {
        let at = end_of(&source, needle) + past;
        let answer = prefix(&project, &file, at).unwrap();
        assert_eq!(
            answer.verdict,
            wizc::api::PrefixVerdict::Possible,
            "{needle:?}"
        );
        let completed = format!("{}{}", &source[..at], answer.witness.unwrap());
        let checked =
            Session::open_project_from_sources(&root, &[(file.clone(), completed)]).unwrap();
        assert!(checked.diagnostics().unwrap().is_empty());
        assert!(checked.holes().unwrap().is_empty());
        assert_eq!(answer.scope.sources.len(), project.files().unwrap().len());
    }
    let answer = prefix(&project, &file, end_of(&source, "if problems.len() > ")).unwrap();
    assert_eq!(answer.verdict, wizc::api::PrefixVerdict::Unknown);
    assert_eq!(
        answer.reason,
        Some("another source has diagnostics once the prefix is truncated")
    );
}

#[test]
fn prefix_queries_leave_the_rehearsal_project_as_a_checker_that_never_asked() {
    use wizc::compiler_control::{CompilerProfile, CompilerRequest};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../generated/selfhost");
    let mut asked = Session::open_project(&root).unwrap();
    let file = asked
        .files()
        .unwrap()
        .into_iter()
        .find(|file| file.ends_with("pipeline.wzi"))
        .unwrap();
    let source = asked.source(&file).unwrap().unwrap().to_string();
    let hover = source.find("compile_and_run(source)").unwrap() as u32;
    let fresh = observable_at(&Session::open_project(&root).unwrap(), &file, hover);
    let retained = asked.retained();
    for at in [
        end_of(&source, "lines = [\"== {name}\"]") + 1,
        end_of(&source, "for text in diag.render_all(problems) {") + 1,
        end_of(&source, "Ok(answer) => lines.push("),
        end_of(&source, "let tokens = "),
    ] {
        prefix(&asked, &file, at).unwrap();
    }
    assert_eq!(observable_at(&asked, &file, hover), fresh);
    assert_eq!(asked.retained().semantic, retained.semantic);
    let edited = source.replacen("== {name}", "=== {name}", 1);
    asked.edit(&file, &edited).unwrap();
    let answer = prefix(
        &asked,
        &file,
        end_of(&edited, "lines = [\"=== {name}\"]") + 1,
    )
    .unwrap();
    assert_eq!(answer.scope.revision, 1);
    assert_eq!(answer.verdict, wizc::api::PrefixVerdict::Possible);
    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        asked
            .prefix_typability_with_request(&request, &file, hover, 0)
            .err()
            .map(|error| error.code()),
        Some("compiler-invalidated"),
        "a request prepared against revision 0 is refused once the session moves past it"
    );
}

#[test]
fn a_fit_is_typed_by_the_name_this_module_sees() {
    let modules = vec![
        project::analyze_source(
            "other",
            "other.wzi",
            include_str!("fixtures/embedded/programs/holes/a_fit_is_typed_by_the_name_this_module_sees-01.wzi")
                .to_string(),
        )
        .unwrap(),
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!("fixtures/embedded/programs/holes/a_fit_is_typed_by_the_name_this_module_sees-02.wzi")
                .to_string(),
        )
        .unwrap(),
    ];
    let session = Session::from_modules(modules, 1).unwrap();
    let holes = session.holes().unwrap();
    let fits: Vec<(&str, &str)> = holes[0]
        .fits
        .iter()
        .map(|fit| (fit.text.as_str(), fit.kind))
        .collect();
    assert!(fits.contains(&("helper()", "refine")), "{fits:?}");
    assert!(fits.contains(&("limit", "exact")), "{fits:?}");
}

#[test]
fn a_name_this_module_gives_another_meaning_is_not_the_prelude_function() {
    let fits = |session: &Session| -> Vec<String> {
        session.holes().unwrap()[0]
            .fits
            .iter()
            .map(|fit| fit.text.clone())
            .collect()
    };
    let offered = session(include_str!(
        "fixtures/embedded/programs/holes/a_name_this_module_gives_another_meaning_is_not_the_prelude_function-01.wzi"
    ));
    let names = fits(&offered);
    assert!(names.iter().any(|fit| fit.starts_with("sum(")), "{names:?}");

    let constant = session(include_str!(
        "fixtures/embedded/programs/holes/a_name_this_module_gives_another_meaning_is_not_the_prelude_function-02.wzi"
    ));
    let codes: Vec<_> = constant
        .diagnostics()
        .unwrap()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect();
    assert_eq!(codes, ["hole"]);
    let names = fits(&constant);
    assert!(
        names.iter().all(|fit| !fit.starts_with("sum(")),
        "{names:?}"
    );
    assert!(names.contains(&"sum".to_string()), "{names:?}");

    let imported = Session::from_modules(
        vec![
            project::analyze_source(
                "main",
                "main.wzi",
                include_str!(
                    "fixtures/embedded/programs/holes/a_name_this_module_gives_another_meaning_is_not_the_prelude_function-03.wzi"
                )
                .to_string(),
            )
            .unwrap(),
            project::analyze_source(
                "sum",
                "sum.wzi",
                include_str!(
                    "fixtures/embedded/programs/holes/a_name_this_module_gives_another_meaning_is_not_the_prelude_function-04.wzi"
                )
                .to_string(),
            )
            .unwrap(),
        ],
        0,
    )
    .unwrap();
    let names = fits(&imported);
    assert!(
        names.iter().all(|fit| !fit.starts_with("sum(")),
        "{names:?}"
    );
}
