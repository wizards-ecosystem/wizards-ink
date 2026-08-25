//! One name, several functions — resolved on the first argument.
//!
//! [spec/05](../../../docs/spec/05-functions.md) always said a dot-call
//! resolves among in-scope functions whose *first parameter* matches, and that
//! two candidates with the same name *and matching first parameter* is the
//! error. The implementation was stricter; ADR-0037 §2 closed the gap.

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

fn codes(source: &str) -> Vec<&'static str> {
    session(source)
        .diagnostics()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect()
}

const SHAPES: &str = "\
struct Pixel {
    r: Int
}

struct Sound {
    hz: Int
}

fn describe(p: Pixel) -> String {
    \"pixel {p.r}\"
}

fn describe(s: Sound) -> String {
    \"sound {s.hz}\"
}

fn describe(n: Int) -> String {
    \"int {n}\"
}
";

#[test]
fn a_name_carries_several_functions() {
    let source = format!(
        "{SHAPES}\nfn main() uses io {{\n    print(\"{{Pixel(r: 1).describe()}} {{Sound(hz: 2).describe()}} {{describe(3)}}\")\n}}\n"
    );
    assert!(codes(&source).is_empty(), "{:?}", codes(&source));
}

#[test]
fn two_that_one_argument_could_match_are_still_an_error() {
    // Identical first parameters.
    assert_eq!(
        codes("fn f(n: Int) -> Int {\n    n\n}\nfn f(m: Int) -> Int {\n    m\n}\n"),
        vec!["duplicate-name"]
    );
    // A type parameter matches anything, so it overlaps everything.
    assert_eq!(
        codes("fn f(n: Int) -> Int {\n    n\n}\nfn f<T>(x: T) -> Int {\n    1\n}\n"),
        vec!["duplicate-name"]
    );
    // Nothing to tell them apart by.
    assert_eq!(
        codes("fn f() -> Int {\n    1\n}\nfn f() -> Int {\n    2\n}\n"),
        vec!["duplicate-name"]
    );
    // A name that is a function and something else is still just taken.
    assert_eq!(
        codes("let n: Int = 1\nfn n(x: Int) -> Int {\n    x\n}\n"),
        vec!["duplicate-name"]
    );
}

#[test]
fn the_error_names_the_other_one_and_why() {
    let session = session("fn f(n: Int) -> Int {\n    n\n}\nfn f<T>(x: T) -> Int {\n    1\n}\n");
    let found = &session.diagnostics()[0].diagnostic;
    assert_eq!(found.code, "duplicate-name");
    assert!(
        found.message.contains("could also match"),
        "{}",
        found.message
    );
    let label = found.labels.first().expect("a label at the other one");
    assert!(
        label.message.contains("Int") && label.message.contains("T"),
        "{}",
        label.message
    );
}

#[test]
fn a_resource_per_module_is_no_longer_one_resource_per_module() {
    // `close` is the name of a resource's cleanup, so one name per module was
    // one *resource* per module ([ADR-0028] needs `std.fs` to have both).
    let source = "\
import std.io

resource Handle {
    id: Int
}

resource Dir {
    path: String
}

fn close(h: Handle) uses io {
    match h {
        Handle(id: id) => print(\"closed handle {id}\")
    }
}

fn close(d: Dir) uses io {
    match d {
        Dir(path: path) => print(\"closed dir {path}\")
    }
}

fn main() uses io {
    let h = Handle(id: 1)
    let d = Dir(path: \"/tmp\")
    h.close()
    d.close()
}
";
    assert!(codes(source).is_empty(), "{:?}", codes(source));
}

#[test]
fn map_is_one_name_on_two_containers() {
    // `Option.map` was a builtin and `List.map` a prelude function, kept on
    // two shelves because a prelude function could not overload. It can now,
    // so `Option.map` moved into the prelude and the last builtin that called
    // back into Wizzy is gone.
    let source = "\
fn main() uses io {
    let a: Option<Int> = Some(3)
    let n: Option<Int> = None
    print(\"{a.map(fn(x) { x * 2 })} {n.map(fn(x) { x * 2 })}\")
    print(\"{[1, 2].map(fn(x) { x + 1 })}\")
    print(\"{map(a, fn(x) { x })} {map([1], fn(x) { x })}\")
}
";
    assert!(codes(source).is_empty(), "{:?}", codes(source));
}

#[test]
fn a_pub_clause_may_reserve_headroom() {
    // A `pub` clause is a promise about what a function may ever do, and
    // widening one is a major version ([ADR-0034]). A private clause has no
    // compatibility to protect.
    use wizc::diagnostics::Severity;
    let public = session(
        "import std.io\n\npub fn sync(url: String) -> String uses io {\n    \"got {url}\"\n}\n",
    );
    let found = &public.diagnostics()[0].diagnostic;
    assert_eq!(found.code, "dead-effect");
    assert_eq!(found.severity, Severity::Warning);
    assert!(!public.checked.has_errors());

    let private = session("import std.io\n\nfn helper() -> Int uses io {\n    1\n}\n");
    let found = &private.diagnostics()[0].diagnostic;
    assert_eq!(found.code, "dead-effect");
    assert_eq!(found.severity, Severity::Error);
}

#[test]
fn a_reserved_word_says_what_it_is_reserved_for() {
    // "Reserved for a future version" is a dead end. A word held for a decided
    // feature names the feature and the ADR that decided it.
    for (word, expected) in [
        ("query", "ADR-0035"),
        ("where", "ADR-0036"),
        ("fip", "ADR-0032"),
        ("component", "ADR-0026"),
    ] {
        let source = format!("fn main() uses io {{\n    let {word} = 1\n    print(\"hi\")\n}}\n");
        let module = project::analyze_source("main", "main.wzi", source);
        let found = module.syntax_diagnostics();
        let first = found.first().unwrap_or_else(|| panic!("{word}: clean"));
        assert_eq!(first.code, "reserved-word", "{word}");
        assert!(
            first.message.contains(expected),
            "{word}: {}",
            first.message
        );
    }
}
