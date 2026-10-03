//! What the checker says about interfaces, conformances and the bounds that
//! name them ([ADR-0133](../../../../docs/decisions/0133-an-interface-is-conformed-to-explicitly.md)).

use crate::check::{CallTarget, Checked};
use crate::diagnostics::{Diagnostic, Severity};
use crate::project;

fn checked(sources: &[(&str, &str)]) -> Checked {
    let modules = sources
        .iter()
        .map(|(name, source)| {
            project::analyze_source(name, &format!("{name}.wzi"), source.to_string()).unwrap()
        })
        .collect();
    let modules = project::with_prelude(modules).unwrap();
    for module in &modules {
        let syntax = module.syntax_diagnostics();
        assert!(syntax.is_empty(), "{}: {syntax:?}", module.path);
    }
    project::check_modules(&modules, 0).unwrap()
}

fn errors(sources: &[(&str, &str)]) -> Vec<Diagnostic> {
    checked(sources)
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter())
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .cloned()
        .collect()
}

fn codes(source: &str) -> Vec<&'static str> {
    errors(&[("main", source)])
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect()
}

/// The one diagnostic `source` draws, which has `code` and says `says`.
fn refuses(source: &str, code: &str, says: &str) {
    let found = errors(&[("main", source)]);
    assert_eq!(
        found
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        [code],
        "{found:?}\n{source}"
    );
    assert!(
        found[0].message.contains(says),
        "{}\n{source}",
        found[0].message
    );
}

/// `source` draws a diagnostic with `code` that says `says`, beside whatever
/// else the mistake leads to.
fn reports(source: &str, code: &str, says: &str) {
    let found = errors(&[("main", source)]);
    assert!(
        found
            .iter()
            .any(|diagnostic| diagnostic.code == code && diagnostic.message.contains(says)),
        "{found:?}\n{source}"
    );
}

const DESCRIBE: &str = "interface Describe {
    fn describe(value: Self) -> String
}

struct Point {
    x: Int
    y: Int
}
";

fn with_describe(rest: &str) -> String {
    format!("{DESCRIBE}\n{rest}")
}

#[test]
fn a_conformance_and_its_concrete_calls_check() {
    let source = with_describe(
        "conform Point to Describe {
    fn describe(point: Point) -> String {
        \"({point.x}, {point.y})\"
    }
}

fn main() uses io {
    let point = Point(x: 1, y: 2)
    print(point.describe())
    print(describe(point))
}
",
    );
    assert_eq!(codes(&source), Vec::<&str>::new());
}

#[test]
fn a_requirement_takes_the_conforming_type_first() {
    refuses(
        "interface Count {
    fn count() -> Int
}
",
        "requirement-receiver",
        "`count` must take the conforming type first",
    );
    refuses(
        "interface Count {
    fn count(n: Int, value: Self) -> Int
}
",
        "requirement-receiver",
        "as `value: Self` or `value: inout Self`",
    );
}

#[test]
fn a_requirement_has_no_type_parameters_or_defaults() {
    refuses(
        "interface Decode {
    fn decode<T>(value: Self) -> T
}
",
        "generic-requirement",
        "`interface Decode<T>`",
    );
    refuses(
        "interface Pad {
    fn pad(value: Self, width: Int = 4) -> String
}
",
        "requirement-default",
        "supplies every argument",
    );
}

#[test]
fn an_interface_is_not_a_type() {
    refuses(
        &with_describe(
            "fn show(value: Describe) -> String {
    \"\"
}
",
        ),
        "interface-as-type",
        "`fn show<T: Describe>(value: T)`",
    );
}

#[test]
fn a_bound_or_a_conformance_names_an_interface() {
    refuses(
        &with_describe("fn show<T: Point>(value: T) {}\n"),
        "not-an-interface",
        "`Point` is a type, not an interface",
    );
    refuses(
        &with_describe(
            "conform Point to Point {
}
",
        ),
        "not-an-interface",
        "`conform` names an interface after `to`",
    );
    refuses(
        &with_describe(
            "conform Point to Show {
}
",
        ),
        "not-an-interface",
        "`Show` is a derived trait",
    );
    refuses(
        &with_describe("fn show<T: Describ>(value: T) {}\n"),
        "unknown-trait",
        "no trait or interface `Describ`",
    );
    refuses(
        &with_describe(
            "conform Point to Describ {
}
",
        ),
        "unknown-trait",
        "no interface `Describ`",
    );
    refuses(
        &with_describe("fn show<T: Ord<Int>>(value: T) {}\n"),
        "type-arity",
        "`Ord` is a derived trait and takes no type arguments",
    );
}

#[test]
fn an_interface_takes_no_derived_trait_name() {
    refuses(
        "interface Hash {
}
",
        "reserved-interface-name",
        "a bound `T: Hash` always means the trait",
    );
}

/// A parameter named like a type shadows it in the block, so what follows
/// may draw more; the conformance is what is told why.
#[test]
fn a_conformance_names_its_types_own_parameters() {
    reports(
        "interface Total {
    fn total(value: Self) -> Int
}

conform List<Int> to Total {
    fn total(items: List<Int>) -> Int {
        items.len()
    }
}
",
        "conformance-target",
        "declares a type parameter named `Int`",
    );
}

#[test]
fn a_block_supplies_each_requirement_once() {
    refuses(
        &with_describe(
            "conform Point to Describe {
}
",
        ),
        "missing-requirement",
        "supplies no `describe`, which `Describe` requires",
    );
    refuses(
        &with_describe(
            "conform Point to Describe {
    fn describe(point: Point) -> String {
        \"point\"
    }

    fn helper(point: Point) -> Int {
        point.x
    }
}
",
        ),
        "unknown-requirement",
        "`Describe` has no requirement `helper`",
    );
    refuses(
        &with_describe(
            "conform Point to Describe {
    fn describe(point: Point) -> String {
        \"point\"
    }

    fn describe(point: Point) -> String {
        \"again\"
    }
}
",
        ),
        "duplicate-implementation",
        "`Describe.describe` is already implemented in this conformance",
    );
}

#[test]
fn an_implementation_has_its_requirements_signature() {
    let interface = "interface Store<Item> {
    fn put(store: inout Self, item: Item, next: fn(Item) -> Item) -> Bool
}

struct Shelf {
    items: List<Int>
}
";
    for (implementation, says) in [
        (
            "fn put(shelf: inout Shelf, item: String, next: fn(Int) -> Int) -> Bool {
        true
    }",
            "its parameter `item` is `String`, and the requirement's, read for this conformance, is `Int`",
        ),
        (
            "fn put(shelf: inout Shelf, item: Int, next: fn(Int) -> Int) -> Int {
        0
    }",
            "it returns `Int`, and the requirement, read for this conformance, returns `Bool`",
        ),
        (
            "fn put(shelf: Shelf, item: Int, next: fn(Int) -> Int) -> Bool {
        true
    }",
            "its parameter `shelf` is `inout` in only one of them",
        ),
        (
            "fn put(shelf: inout Shelf, value: Int, next: fn(Int) -> Int) -> Bool {
        true
    }",
            "its parameter `value` is `item` in the requirement",
        ),
        (
            "fn put(shelf: inout Shelf, item: Int = 0, next: fn(Int) -> Int) -> Bool {
        true
    }",
            "its parameter `item` has a default",
        ),
        (
            "fn put(shelf: inout Shelf, item: Int) -> Bool {
        true
    }",
            "it takes 2 parameters, and the requirement takes 3",
        ),
        (
            "fn put<T>(shelf: inout Shelf, item: Int, next: fn(Int) -> Int) -> Bool {
        true
    }",
            "an implementation declares no type parameters of its own",
        ),
        (
            "fn put(shelf: inout Shelf, item: Int, next: fn(Int) -> Int) -> Bool {
        let later = fn(value: Int) -> Int { next(value) }
        true
    }",
            "its parameter `next` is a function the requirement lends for the call",
        ),
    ] {
        let source = format!(
            "{interface}
conform Shelf to Store<Int> {{
    {implementation}
}}
"
        );
        let found = errors(&[("main", &source)]);
        let mismatches: Vec<_> = found
            .iter()
            .filter(|diagnostic| diagnostic.code == "requirement-mismatch")
            .collect();
        assert_eq!(mismatches.len(), 1, "{found:?}\n{source}");
        assert!(
            mismatches[0].message.contains("does not match `Store.put`")
                && mismatches[0].message.contains(says),
            "{}\n{source}",
            mismatches[0].message
        );
    }
}

#[test]
fn an_implementation_stays_under_its_requirements_ceiling() {
    let interface = "interface Sink {
    fn write(sink: inout Self, line: String) uses io
}

interface Quiet {
    fn note(value: Self) -> Int
}

struct Console {}
";
    assert_eq!(
        codes(&format!(
            "{interface}
conform Console to Sink {{
    fn write(console: inout Console, line: String) uses io {{
        print(line)
    }}
}}
"
        )),
        Vec::<&str>::new()
    );
    refuses(
        &format!(
            "{interface}
conform Console to Quiet {{
    fn note(console: Console) -> Int uses io {{
        print(\"noted\")
        1
    }}
}}
"
        ),
        "ceiling-exceeded",
        "`Quiet.note` has no `uses` clause, so it admits none",
    );
}

#[test]
fn an_interface_bound_goes_where_a_call_can_go_through_it() {
    refuses(
        &with_describe(
            "struct Shown<T: Describe> {
    value: T
}
",
        ),
        "interface-bound-place",
        "take derived traits only, a rule that is reserved, not frozen",
    );
}

/// A call through a bound resolves to the requirement by dot and by name;
/// what remains is the interim refusal of the bound itself.
#[test]
fn a_call_on_a_bounded_parameter_reaches_the_requirement() {
    let source = with_describe(
        "fn twice<T: Describe>(value: T) -> String {
    \"{value.describe()} {describe(value)} {describe(value: value)}\"
}
",
    );
    let checked = checked(&[("main", &source)]);
    let found: Vec<_> = checked
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter())
        .map(|diagnostic| diagnostic.code)
        .collect();
    assert_eq!(found, ["unexecuted-bound"]);
    let targets: Vec<_> = checked.module_tables()[0]
        .call_res
        .values()
        .map(|call| call.target)
        .collect();
    assert_eq!(targets.len(), 3, "{targets:?}");
    for target in targets {
        assert!(
            matches!(
                target,
                CallTarget::Requirement {
                    requirement: 0,
                    bound: 0,
                    ..
                }
            ),
            "{target:?}"
        );
    }
}

#[test]
fn two_bounds_that_require_one_name_are_ambiguous() {
    let source = with_describe(
        "interface Label {
    fn describe(value: Self) -> String
}

fn both<T: Describe + Label>(value: T) -> String {
    value.describe()
}
",
    );
    let found = codes(&source);
    assert!(found.contains(&"ambiguous-call"), "{found:?}");
}

#[test]
fn an_interface_bound_is_checked_where_the_generic_is_used() {
    let source = with_describe(
        "fn show<T: Describe>(value: T) -> String {
    value.describe()
}

fn main() uses io {
    print(show(Point(x: 1, y: 2)))
}
",
    );
    let found = errors(&[("main", &source)]);
    let missing: Vec<_> = found
        .iter()
        .filter(|diagnostic| diagnostic.code == "missing-bound")
        .collect();
    assert_eq!(missing.len(), 1, "{found:?}");
    assert!(
        missing[0]
            .message
            .contains("`Point` must conform to `Describe` here: `show` needs it"),
        "{}",
        missing[0].message
    );
    let conforming = format!(
        "{source}
conform Point to Describe {{
    fn describe(point: Point) -> String {{
        \"point\"
    }}
}}
"
    );
    assert_eq!(codes(&conforming), ["unexecuted-bound"]);
}

#[test]
fn a_pub_interface_names_no_private_type() {
    refuses(
        "struct Secret {}

pub interface Leak {
    fn leak(value: Self) -> Secret
}
",
        "private-in-public",
        "the requirements of `pub interface Leak`",
    );
}

#[test]
fn an_interface_is_imported_by_name() {
    let shapes = "pub struct Point {
    x: Int
}

pub interface Describe {
    fn describe(value: Self) -> String
}

interface Hidden {
    fn hide(value: Self) -> Int
}
";
    let main = "import shapes.Point as Point
import shapes.Describe as Describe

struct Label {}

conform Label to Describe {
    fn describe(label: Label) -> String {
        \"label\"
    }
}

fn main() uses io {
    print(Label().describe())
}
";
    let found = errors(&[("main", main), ("shapes", shapes)]);
    assert!(found.is_empty(), "{found:?}");
    let private = "import shapes.Hidden as Hidden

fn main() {}
";
    let found = errors(&[("main", private), ("shapes", shapes)]);
    assert_eq!(
        found
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        ["unknown-type"]
    );
    assert!(
        found[0]
            .message
            .contains("`Hidden` is not `pub` in `shapes`"),
        "{}",
        found[0].message
    );
}

/// Hover and definition answer for a call through a bound with the
/// requirement it reaches.
#[test]
fn a_call_through_a_bound_hovers_and_jumps_to_its_requirement() {
    let source = with_describe(
        "/// Says what it is.
fn twice<T: Describe>(value: T) -> String {
    value.describe()
}
",
    );
    let modules = vec![project::analyze_source("main", "main.wzi", source.clone()).unwrap()];
    let session = crate::api::Session::from_modules(modules, 0).unwrap();
    let at = (source.find("value.describe()").unwrap() + "value.".len()) as u32;
    let hover = session.hover("main.wzi", at).unwrap().expect("a hover");
    assert_eq!(hover.what, "fn Describe.describe");
    assert_eq!(hover.ty.as_deref(), Some("fn(Self) -> String"));
    let declared = source.find("describe(value: Self)").unwrap() as u32;
    let location = session
        .definition("main.wzi", at)
        .unwrap()
        .expect("a definition");
    assert_eq!(
        (location.span.start, location.span.end),
        (declared, declared + "describe".len() as u32)
    );
}
