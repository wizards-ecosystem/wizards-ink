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

/// A type that is uninhabited for some *other* reason is not this pass's
/// business.
///
/// `A` holds a `Void`, so it holds no values — and it also mentions itself
/// through a `List`, which bottoms out perfectly well. Reporting on the
/// strength of "uninhabited and cyclic" blamed the recursion and offered a fix
/// (`hold it behind a List<A>`) that the type had already taken.
#[test]
fn a_type_with_a_non_recursive_reason_is_left_alone() {
    assert!(check("enum Void {\n}\n\nstruct A {\n    v: Void\n    l: List<A>\n}").is_empty());
    assert!(check("enum Void {\n}\n\nstruct A {\n    v: Void\n}").is_empty());
}

#[test]
fn a_recursive_type_holding_an_empty_enum_is_still_left_alone() {
    // Uninhabited whichever way the cycle is read, so the cycle is not why.
    assert!(check("enum Void {\n}\n\nstruct A {\n    v: Void\n    a: A\n}").is_empty());
}

/// Forty independent either-or fields, in a file that is fine.
///
/// The exact answer is a monotone function of the parameters and `and`
/// multiplies clause counts, so k of these cost 2^k: sixteen took four
/// minutes. The formula widens to "inhabited" past a bound instead, which can
/// only miss a type that holds no values — never reject one that does.
#[test]
fn independent_choices_do_not_multiply() {
    let mut source = String::from("enum Sel<A, B> {\n    L(A)\n    R(B)\n}\n\nstruct Blow<");
    let params: Vec<String> = (0..80).map(|i| format!("T{i}")).collect();
    source.push_str(&params.join(", "));
    source.push_str("> {\n");
    for i in 0..40 {
        source.push_str(&format!("    f{i}: Sel<T{}, T{}>\n", i * 2, i * 2 + 1));
    }
    source.push('}');
    let start = std::time::Instant::now();
    assert!(check(&source).is_empty());
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
}
