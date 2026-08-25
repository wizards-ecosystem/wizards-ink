//! A type that leads back to itself with no way out holds no values.
//!
//! The rule is inhabitation, not size: every aggregate is behind one pointer,
//! so `struct A { a: A }` is not too big — it is impossible. Because a
//! generic parameter can carry the recursion (`struct A { b: Box<A> }`), the
//! answer for a definition is a function of its parameters rather than a
//! boolean, which is what [wizc::check::inhabited] computes.

use wizc::api::Session;
use wizc::project;

fn codes(source: &str) -> Vec<&'static str> {
    let modules = vec![project::analyze_source(
        "main",
        "main.wzi",
        source.to_string(),
    )];
    Session::from_modules(modules, 0)
        .diagnostics()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect()
}

const MAIN: &str = "\n\nfn main() uses io {\n    print(\"hi\")\n}\n";

fn check(types: &str) -> Vec<&'static str> {
    codes(&format!("{types}{MAIN}"))
}

#[test]
fn a_struct_holding_itself_is_rejected() {
    assert_eq!(
        check("struct A {\n    a: A\n}"),
        vec!["unconstructible-type"]
    );
}

#[test]
fn a_cycle_through_another_struct_names_both() {
    // Both are equally unbuildable, and reporting one would leave the reader
    // fixing the wrong end of the pair.
    assert_eq!(
        check("struct A {\n    b: B\n}\n\nstruct B {\n    a: A\n}"),
        vec!["unconstructible-type", "unconstructible-type"]
    );
}

#[test]
fn recursion_through_a_list_is_fine() {
    assert!(check("struct Node {\n    kids: List<Node>\n}").is_empty());
}

#[test]
fn recursion_through_option_is_fine() {
    assert!(check("struct Node {\n    next: Option<Node>\n}").is_empty());
}

#[test]
fn recursion_through_a_map_value_is_fine() {
    assert!(check("struct Node {\n    kids: Map<String, Node>\n}").is_empty());
}

#[test]
fn an_enum_with_a_base_case_is_fine() {
    assert!(check("enum Chain {\n    End\n    Link(Int, Chain)\n}").is_empty());
}

#[test]
fn an_enum_whose_every_variant_recurses_is_rejected() {
    assert_eq!(
        check("enum Chain {\n    More(Chain)\n    Also(Chain)\n}"),
        vec!["unconstructible-type"]
    );
}

#[test]
fn a_generic_wrapper_carries_the_recursion() {
    // The whole reason the answer is a function of the parameters: `Box` is
    // perfectly inhabited, and `A` is not.
    assert_eq!(
        check("struct Box<T> {\n    t: T\n}\n\nstruct A {\n    b: Box<A>\n}"),
        vec!["unconstructible-type"]
    );
}

#[test]
fn a_generic_wrapper_that_can_be_empty_does_not() {
    assert!(
        check("enum Maybe<T> {\n    Nothing\n    Just(T)\n}\n\nstruct A {\n    b: Maybe<A>\n}")
            .is_empty()
    );
}

#[test]
fn a_generic_definition_is_judged_on_its_own_recursion() {
    assert_eq!(
        check("struct Loop<T> {\n    t: T\n    more: Loop<T>\n}"),
        vec!["unconstructible-type"]
    );
}

#[test]
fn polymorphic_recursion_terminates_and_is_rejected() {
    // The expansion `A<T>`, `A<List<T>>`, `A<List<List<T>>>` never ends, so a
    // check over instantiations would not terminate; over parameters it does.
    assert_eq!(
        check("struct A<T> {\n    t: T\n    more: A<List<T>>\n}"),
        vec!["unconstructible-type"]
    );
}

#[test]
fn recursion_behind_a_function_type_is_fine() {
    assert!(check("struct A {\n    make: fn() -> A\n}").is_empty());
}

#[test]
fn a_deliberate_empty_enum_is_left_alone() {
    // Uninhabited, but nothing leads back to anything: the programmer meant
    // it, and a diagnostic here would be second-guessing rather than
    // reporting.
    assert!(check("enum Void {\n}").is_empty());
}

#[test]
fn a_tuple_field_still_carries_the_recursion() {
    assert_eq!(
        check("struct A {\n    pair: (Int, A)\n}"),
        vec!["unconstructible-type"]
    );
}

#[test]
fn the_rejection_points_at_the_name() {
    let modules = vec![project::analyze_source(
        "main",
        "main.wzi",
        format!("struct Alpha {{\n    a: Alpha\n}}{MAIN}"),
    )];
    let session = Session::from_modules(modules, 0);
    let found = session.diagnostics();
    let span = found[0].diagnostic.span;
    assert_eq!(
        &"struct Alpha {"[span.start as usize..span.end as usize],
        "Alpha"
    );
}
