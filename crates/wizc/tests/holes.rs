//! Typed holes: `???` is a question the compiler answers.

use wizc::api::Session;
use wizc::project;

fn session(source: &str) -> Session {
    let modules = vec![project::analyze_source(
        "main",
        "main.wzi",
        source.to_string(),
    )];
    Session::from_modules(modules, 0)
}

const PROGRAM: &str = "\
import std.io

struct User {
    id: Int
    name: String
}

fn ask(id: Int) -> User uses io {
    print(\"asking\")
    User(id: id, name: \"u\")
}

fn quiet(id: Int) -> User {
    User(id: id, name: \"q\")
}

fn pure_lookup(id: Int, fallback: User) -> User {
    ???
}

fn loud_lookup(id: Int) -> User uses io {
    ???
}

fn main() uses io {
    print(\"{pure_lookup(1, quiet(0)).name}{loud_lookup(2).name}\")
}
";

#[test]
fn a_hole_is_a_warning_not_an_error() {
    let session = session(PROGRAM);
    let found = session.diagnostics();
    assert_eq!(found.len(), 2, "{found:?}");
    for entry in &found {
        assert_eq!(entry.diagnostic.code, "hole");
        assert_eq!(
            entry.diagnostic.severity,
            wizc::diagnostics::Severity::Warning
        );
        assert_eq!(entry.diagnostic.message, "`???` here is User");
    }
    // A program full of holes still checks: the hole is the answer, not a
    // reason to stop.
    assert!(!session.checked.has_errors());
}

#[test]
fn a_hole_takes_the_type_that_belongs_there() {
    let holes = session(PROGRAM).holes();
    assert_eq!(holes.len(), 2);
    assert_eq!(holes[0].expected, "User");
    assert_eq!(holes[1].expected, "User");
}

#[test]
fn a_hole_knows_what_a_function_here_may_do() {
    let holes = session(PROGRAM).holes();
    assert!(holes[0].allowed_effects.is_empty(), "the pure one");
    assert_eq!(holes[1].allowed_effects, vec!["io".to_string()]);
}

#[test]
fn a_hole_knows_what_is_in_scope() {
    let holes = session(PROGRAM).holes();
    let names: Vec<&str> = holes[0].in_scope.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"id"), "{names:?}");
    assert!(names.contains(&"fallback"), "{names:?}");
    assert!(names.contains(&"quiet"), "{names:?}");
}

#[test]
fn what_already_has_the_type_is_offered_first() {
    let holes = session(PROGRAM).holes();
    let fits = &holes[0].fits;
    assert_eq!(fits[0].text, "fallback");
    assert_eq!(fits[0].kind, "exact");
    // Then what would have it after a call, smallest first.
    assert!(
        fits.iter()
            .any(|f| f.text == "quiet(_)" && f.kind == "refine")
    );
}

#[test]
fn a_fit_the_clause_does_not_allow_is_not_a_fit() {
    let holes = session(PROGRAM).holes();
    let pure: Vec<&str> = holes[0].fits.iter().map(|f| f.text.as_str()).collect();
    assert!(
        !pure.contains(&"ask(_)"),
        "`ask` uses io, and this function may not: {pure:?}"
    );
    let loud: Vec<&str> = holes[1].fits.iter().map(|f| f.text.as_str()).collect();
    assert!(loud.contains(&"ask(_)"), "{loud:?}");
    // Quiet before loud: the smallest and quietest thing that would work.
    assert!(
        loud.iter().position(|t| *t == "quiet(_)") < loud.iter().position(|t| *t == "ask(_)"),
        "{loud:?}"
    );
}

#[test]
fn a_hole_never_suggests_the_function_it_is_in() {
    let holes = session(PROGRAM).holes();
    assert!(
        !holes[0]
            .fits
            .iter()
            .any(|f| f.text.starts_with("pure_lookup")),
        "{:?}",
        holes[0].fits.iter().map(|f| &f.text).collect::<Vec<_>>()
    );
    assert!(
        !holes[1]
            .fits
            .iter()
            .any(|f| f.text.starts_with("loud_lookup")),
        "{:?}",
        holes[1].fits.iter().map(|f| &f.text).collect::<Vec<_>>()
    );
}

#[test]
fn fits_answers_for_the_hole_under_a_cursor() {
    let session = session(PROGRAM);
    let offset = PROGRAM.find("???").expect("a hole") as u32;
    let hole = session.fits("main.wzi", offset + 1).expect("a hole");
    assert_eq!(hole.expected, "User");
    assert!(session.fits("main.wzi", 0).is_none(), "not on a hole");
}

#[test]
fn one_hole_does_not_cascade() {
    // A hole takes the expected type rather than producing one, so the code
    // around it still checks.
    let found = session("fn main() uses io {\n    let n: Int = ???\n    print(\"{n + 1}\")\n}\n")
        .diagnostics();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].diagnostic.message, "`???` here is Int");
}

#[test]
fn a_hole_never_cascades() {
    // Every one of these leaves something unknown that is not the hole itself:
    // an operand type, a whole expression, a type argument. The unknown is the
    // hole's, so it is the hole that gets reported — once, as a warning.
    let source = "\
fn add() -> Int {
    ??? + ???
}

fn pick(xs: List<Int>) -> List<Int> uses io {
    print(\"{xs.map(???)}\")
    xs
}

fn main() uses io {
    print(\"{add()}{pick([1]).len()}\")
}
";
    let session = session(source);
    let found = session.diagnostics();
    assert!(
        found.iter().all(|e| e.diagnostic.code == "hole"),
        "{found:?}"
    );
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(!session.checked.has_errors());
}

#[test]
fn a_hole_nothing_pins_down_says_so() {
    let unpinned = session(
        "fn add() -> Int {\n    ??? + ???\n}\n\nfn main() uses io {\n    print(\"{add()}\")\n}\n",
    );
    let found = unpinned.diagnostics();
    assert!(
        found[0].diagnostic.message.starts_with("nothing here says"),
        "{:?}",
        found[0].diagnostic.message
    );
    // What *is* known about a hole is still worth saying.
    let partial = session(
        "fn pick(xs: List<Int>) -> Int {\n    xs.map(???).len()\n}\n\nfn main() uses io {\n    print(\"{pick([1])}\")\n}\n",
    );
    assert_eq!(
        partial.diagnostics()[0].diagnostic.message,
        "`???` here is fn(Int) -> _"
    );
}

#[test]
fn the_cursor_is_a_hole_even_where_none_is_written() {
    // `expectedType` used to answer only inside an expression, because that is
    // where a type lives. Between tokens the question is what a `???` written
    // here would be — which the compiler already answers, so nothing new had
    // to be invented.
    let source = "\
struct User {
    id: Int
    name: String
}

fn greet(u: User) -> String {
    \"hi {u.name}\"
}

fn main() uses io {
    let n: Int = 1
    let who = greet(User(id: n, name: \"a\"))
    print(\"{who}\")
}
";
    let session = session(source);
    let after =
        |needle: &str| -> u32 { (source.find(needle).expect(needle) + needle.len()) as u32 };

    assert_eq!(
        session
            .expected_type("main.wzi", after("let n: Int = "))
            .as_deref(),
        Some("Int")
    );
    assert_eq!(
        session
            .expected_type("main.wzi", after("let who = greet("))
            .as_deref(),
        Some("User")
    );
    // And the fuller answer is there too: effects, scope, and what would fit.
    let hole = session
        .hole_at("main.wzi", after("let who = greet("))
        .expect("a hole");
    assert_eq!(hole.expected, "User");
    assert!(hole.allowed_effects.contains(&"io".to_string()));
    let names: Vec<&str> = hole.in_scope.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"n"), "{names:?}");
}

#[test]
fn a_position_with_no_answer_says_so() {
    let session = session(PROGRAM);
    // Between two items: a `???` there is not an expression at all.
    let nowhere = PROGRAM.find("\n\nstruct User").expect("between") as u32;
    assert!(session.expected_type("main.wzi", nowhere).is_none());
    assert!(session.expected_type("nowhere.wzi", 0).is_none());
}

const DOCUMENTED: &str = "\
/// A person the system knows about.
struct User {
    id: Int
    name: String
}

/// The default, when nothing is known.
fn anonymous() -> User {
    User(id: 0, name: \"anon\")
}

fn lookup(id: Int) -> User {
    ???
}

fn main() uses io {
    print(\"{lookup(1).name}{anonymous().name}\")
}
";

#[test]
fn context_for_a_hole_is_assembled_by_the_compiler() {
    // What a reader needs to fill a gap is the declaration of the type that
    // belongs there and the shape of what could fill it — not whatever is
    // written nearby. That is a compiler question, so it is a compiler query.
    let session = session(DOCUMENTED);
    let at = DOCUMENTED.find("???").expect("a hole") as u32;
    let context = session.context_for("main.wzi", at).expect("a context");

    assert_eq!(context.hole.expected, "User");
    let enclosing = context.enclosing.expect("the function it is inside");
    assert_eq!(enclosing.what, "fn lookup");
    assert_eq!(enclosing.signature, "fn(Int) -> User");

    let related: Vec<&str> = context.related.iter().map(|d| d.what.as_str()).collect();
    assert!(related.contains(&"struct User"), "{related:?}");
    assert!(related.contains(&"fn anonymous"), "{related:?}");

    // And the docs come with them, which is the point of assembling rather
    // than retrieving.
    let user = context
        .related
        .iter()
        .find(|d| d.what == "struct User")
        .expect("User");
    assert_eq!(user.docs, "A person the system knows about.");
    assert!(user.signature.contains("id: Int"), "{}", user.signature);
    assert!(user.at.is_some(), "a declaration is somewhere");
}

#[test]
fn context_reaches_the_types_a_type_is_built_from() {
    let source = "\
struct Point {
    x: Int
}

struct Line {
    from: Point
    to: Point
}

fn draw() -> Line {
    ???
}

fn main() uses io {
    print(\"{draw().from.x}\")
}
";
    let session = session(source);
    let at = source.find("???").expect("a hole") as u32;
    let context = session.context_for("main.wzi", at).expect("a context");
    let related: Vec<&str> = context.related.iter().map(|d| d.what.as_str()).collect();
    assert!(related.contains(&"struct Line"), "{related:?}");
    assert!(
        related.contains(&"struct Point"),
        "the shape of a field's type is part of the shape: {related:?}"
    );
}

#[test]
fn context_answers_where_no_hole_is_written() {
    // A cursor is a hole, so this works between tokens too.
    let source = "struct User {\n    id: Int\n}\n\nfn f() -> User {\n    \n}\n";
    let session = session(source);
    let at = source.find("-> User {\n    ").expect("a body") as u32 + 15;
    let context = session.context_for("main.wzi", at).expect("a context");
    assert_eq!(context.hole.expected, "User");
    assert!(
        context.related.iter().any(|d| d.what == "struct User"),
        "{:?}",
        context.related.iter().map(|d| &d.what).collect::<Vec<_>>()
    );
    assert!(
        session.context_for("main.wzi", 0).is_none(),
        "not a value position"
    );
}

/// A hole nothing pins down is reported once, where it is written.
///
/// It used to leave a free type variable behind, so every later reader of the
/// binding was told its type could not be inferred: a second complaint about
/// a `???` the compiler had already answered, at a place the reader cannot
/// fix. What the hole leaves open is marked as soon as it has been described.
#[test]
fn an_unpinned_hole_is_the_only_thing_reported() {
    let found =
        session("fn main() uses io {\n    let n = ???\n    print(\"{n}\")\n}\n").diagnostics();
    assert_eq!(
        found.iter().map(|e| e.diagnostic.code).collect::<Vec<_>>(),
        vec!["hole"]
    );
}

#[test]
fn a_partly_known_hole_still_shows_what_is_known() {
    // Marking has to happen after the answer, or `fn(Int) -> _` — which says
    // exactly what is and is not settled — becomes `fn(Int) -> {error}`.
    let found = session(
        "fn apply(f: fn(Int) -> Int, n: Int) -> Int {\n    f(n)\n}\n\nfn main() uses io {\n    let g = ???\n    print(\"{apply(g, 1)}\")\n}\n",
    )
    .diagnostics();
    assert_eq!(
        found.iter().map(|e| e.diagnostic.code).collect::<Vec<_>>(),
        vec!["hole"]
    );
    assert_eq!(found[0].diagnostic.message, "`???` here is fn(Int) -> Int");
}

#[test]
fn a_hole_the_run_reaches_says_what_belonged_there() {
    // And when nothing pinned it down, it does not say `{error}`: a sentinel
    // is the compiler's word for "already complained", not an answer.
    let world = &session("fn main() uses io {\n    let n = ???\n    print(\"{n}\")\n}\n")
        .checked
        .world;
    assert_eq!(
        wizc::interp::eval::hole_message(world, Some(&wizc::check::types::Ty::Error)),
        "reached a hole"
    );
    assert_eq!(
        wizc::interp::eval::hole_message(world, Some(&wizc::check::types::Ty::Int)),
        "reached a hole: `???` here has to be Int"
    );
}
