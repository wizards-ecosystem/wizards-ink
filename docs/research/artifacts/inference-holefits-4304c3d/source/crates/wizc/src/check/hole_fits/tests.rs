use super::*;
use crate::check::types::{EnumId, StructId};

struct Entry {
    name: String,
    ty: Ty,
    effects: Vec<String>,
}

fn entry(name: &str, ty: Ty, effects: &[&str]) -> Entry {
    Entry {
        name: name.to_owned(),
        ty,
        effects: effects.iter().map(|effect| (*effect).to_owned()).collect(),
    }
}

fn call(arguments: usize, result: Ty) -> Ty {
    Ty::Fn(vec![Ty::Int; arguments], Box::new(result))
}

fn rank(
    entries: &[Entry],
    expected: &Ty,
    allowed: &[&str],
    enclosing: Option<&str>,
) -> Vec<Choice> {
    let allowed: Vec<String> = allowed.iter().map(|effect| (*effect).to_owned()).collect();
    let mut fits = HoleFits::new(expected, &allowed, enclosing);
    for (index, entry) in entries.iter().enumerate() {
        fits.consider(Candidate {
            index,
            name: &entry.name,
            ty: entry.ty.clone(),
            effects: &entry.effects,
        });
    }
    fits.finish()
}

fn spellings(choices: &[Choice]) -> Vec<(&str, Kind)> {
    choices
        .iter()
        .map(|choice| (choice.text.as_str(), choice.kind))
        .collect()
}

#[test]
fn exact_values_precede_calls_ordered_by_arity_effects_and_name() {
    let mut entries = vec![
        entry("omega", Ty::Int, &[]),
        entry("zero", call(0, Ty::Int), &["io"]),
        entry("small", call(1, Ty::Int), &[]),
        entry("alpha", Ty::Int, &[]),
        entry("loud", call(1, Ty::Int), &["io"]),
        entry("two", call(2, Ty::Int), &[]),
        entry("too_many", call(3, Ty::Int), &[]),
        entry("wrong", Ty::Bool, &[]),
        entry("another", call(1, Ty::Int), &[]),
    ];
    for _ in 0..entries.len() {
        let choices = rank(&entries, &Ty::Int, &["io"], None);
        assert_eq!(
            spellings(&choices),
            vec![
                ("alpha", Kind::Exact),
                ("omega", Kind::Exact),
                ("zero()", Kind::Refine),
                ("another(_)", Kind::Refine),
                ("small(_)", Kind::Refine),
                ("loud(_)", Kind::Refine),
                ("two(_, _)", Kind::Refine),
            ]
        );
        entries.rotate_left(1);
    }
}

#[test]
fn the_twenty_result_cap_applies_after_complete_ranking() {
    let entries: Vec<_> = (0..25)
        .rev()
        .map(|index| entry(&format!("value{index:02}"), Ty::Int, &[]))
        .collect();
    let choices = rank(&entries, &Ty::Int, &[], None);
    assert_eq!(
        choices
            .iter()
            .map(|choice| choice.text.clone())
            .collect::<Vec<_>>(),
        (0..20)
            .map(|index| format!("value{index:02}"))
            .collect::<Vec<_>>()
    );
    let mut entries: Vec<_> = entries.into_iter().rev().take(19).collect();
    entries.insert(0, entry("one", call(1, Ty::Int), &[]));
    entries.insert(0, entry("zero", call(0, Ty::Int), &[]));
    let choices = rank(&entries, &Ty::Int, &[], None);
    assert_eq!(choices.len(), 20);
    assert!(
        choices[..19]
            .iter()
            .all(|choice| choice.kind == Kind::Exact)
    );
    assert_eq!(choices[19].text, "zero()");
}

#[test]
fn authority_and_enclosing_name_filter_exact_values_and_refinements() {
    let entries = vec![
        entry("inside", Ty::Int, &[]),
        entry("inside", call(0, Ty::Int), &[]),
        entry("broad", Ty::Int, &["fs"]),
        entry("narrow", call(0, Ty::Int), &["fs.read"]),
        entry("mixed", call(0, Ty::Int), &["fs.read", "io"]),
        entry("quiet", Ty::Int, &[]),
    ];
    assert_eq!(
        spellings(&rank(&entries, &Ty::Int, &["fs.read"], Some("inside"))),
        vec![("quiet", Kind::Exact), ("narrow()", Kind::Refine)]
    );
    assert_eq!(
        spellings(&rank(&entries, &Ty::Int, &["fs"], Some("inside"))),
        vec![("broad", Kind::Exact), ("quiet", Kind::Exact)]
    );
}

#[test]
fn selection_and_resolved_candidates_share_the_authority_and_name_contract() {
    let allowed = vec!["fs.read".to_owned()];
    let expected_ty = Ty::Int;
    let cases: [(&str, &[&str], bool); 7] = [
        ("inside", &[], false),
        ("quiet", &[], true),
        ("reader", &["fs.read"], true),
        ("broad", &["fs"], false),
        ("mixed", &["fs.read", "io"], false),
        ("writer", &["fs.write"], false),
        ("duplicate", &["fs.read", "fs.read"], true),
    ];
    for (index, (name, effects, accepted)) in cases.into_iter().enumerate() {
        let effects: Vec<String> = effects.iter().map(|effect| (*effect).to_owned()).collect();
        for (ty, text, kind) in [
            (Ty::Int, name.to_owned(), Kind::Exact),
            (call(0, Ty::Int), format!("{name}()"), Kind::Refine),
        ] {
            let mut fits = HoleFits::new(&expected_ty, &allowed, Some("inside"));
            assert_eq!(fits.accepts(name, &effects), accepted, "{name}");
            fits.consider(Candidate {
                index,
                name,
                ty,
                effects: &effects,
            });
            let expected = if accepted {
                vec![Choice {
                    candidate: index,
                    text,
                    kind,
                }]
            } else {
                vec![]
            };
            assert_eq!(fits.finish(), expected, "{name}");
        }
    }
}

#[test]
fn equal_rank_candidates_keep_input_identity_and_are_not_deduplicated() {
    let entries = vec![
        entry("same", call(1, Ty::Int), &["io"]),
        entry("same", Ty::Int, &["fs.read"]),
        entry("same", call(1, Ty::Int), &["fs.read"]),
        entry("same", Ty::Int, &["io"]),
    ];
    let choices = rank(&entries, &Ty::Int, &["io", "fs.read"], None);
    assert_eq!(
        choices
            .iter()
            .map(|choice| choice.candidate)
            .collect::<Vec<_>>(),
        vec![1, 3, 0, 2]
    );
}

#[test]
fn the_refinement_arity_limit_does_not_reject_an_exact_function_value() {
    let entries = vec![entry("wide", call(3, Ty::Int), &[])];
    assert_eq!(
        spellings(&rank(&entries, &call(3, Ty::Int), &[], None)),
        vec![("wide", Kind::Exact)]
    );
    assert!(rank(&entries, &Ty::Int, &[], None).is_empty());
}

#[test]
fn shape_wildcards_are_independent_and_do_not_unify_variables() {
    let repeated = Ty::Tuple(vec![Ty::Param(0), Ty::Param(0)]);
    let concrete = Ty::Tuple(vec![Ty::Int, Ty::Bool]);
    assert!(shape_matches(&repeated, &concrete));
    assert!(shape_matches(&concrete, &repeated));
    assert!(shape_matches(&Ty::Error, &concrete));
    assert!(shape_matches(&concrete, &Ty::Error));
    assert!(shape_matches(&Ty::Var(1), &Ty::Var(1)));
    assert!(!shape_matches(&Ty::Var(1), &Ty::Var(2)));
    assert!(!shape_matches(&Ty::Var(1), &Ty::Int));
    assert!(!shape_matches(&Ty::Never, &Ty::Int));
}

#[test]
fn structural_shapes_keep_constructor_nominal_and_arity_identity() {
    for wrap in [Ty::List, Ty::Set, Ty::Deque, Ty::Heap, Ty::Task, Ty::Chan] {
        assert!(shape_matches(
            &wrap(Box::new(Ty::Param(0))),
            &wrap(Box::new(Ty::Bool))
        ));
        assert!(!shape_matches(
            &wrap(Box::new(Ty::Int)),
            &wrap(Box::new(Ty::Bool))
        ));
    }
    assert!(!shape_matches(
        &Ty::List(Box::new(Ty::Int)),
        &Ty::Heap(Box::new(Ty::Int))
    ));
    assert!(shape_matches(
        &Ty::Map(Box::new(Ty::Str), Box::new(Ty::Param(0))),
        &Ty::Map(Box::new(Ty::Str), Box::new(Ty::Bool))
    ));
    assert!(!shape_matches(
        &Ty::Map(Box::new(Ty::Str), Box::new(Ty::Int)),
        &Ty::Map(Box::new(Ty::Int), Box::new(Ty::Int))
    ));
    assert!(!shape_matches(&Ty::Tuple(vec![Ty::Param(0)]), &Ty::unit()));
    assert!(!shape_matches(&call(1, Ty::Int), &call(2, Ty::Int)));
    assert!(shape_matches(
        &Ty::Struct(StructId(0), vec![Ty::Param(0)]),
        &Ty::Struct(StructId(0), vec![Ty::Int])
    ));
    assert!(!shape_matches(
        &Ty::Struct(StructId(0), vec![Ty::Param(0)]),
        &Ty::Struct(StructId(1), vec![Ty::Int])
    ));
    assert!(!shape_matches(
        &Ty::Struct(StructId(0), vec![Ty::Param(0)]),
        &Ty::Struct(StructId(0), vec![])
    ));
    assert!(shape_matches(
        &Ty::Enum(EnumId(0), vec![Ty::Param(0)]),
        &Ty::Enum(EnumId(0), vec![Ty::Int])
    ));
    assert!(!shape_matches(
        &Ty::Enum(EnumId(0), vec![Ty::Param(0)]),
        &Ty::Enum(EnumId(1), vec![Ty::Int])
    ));
    assert!(!shape_matches(
        &Ty::Enum(EnumId(0), vec![Ty::Param(0)]),
        &Ty::Enum(EnumId(0), vec![])
    ));
}

#[test]
fn hole_shape_matching_retains_wildcards_at_depth() {
    std::thread::spawn(|| {
        let mut candidate = Ty::Param(0);
        let mut expected = Ty::Int;
        for _ in 0..20_000 {
            candidate = Ty::List(Box::new(candidate));
            expected = Ty::List(Box::new(expected));
        }
        assert!(shape_matches(&candidate, &expected));
        assert!(shape_matches(&expected, &candidate));
        assert!(!shape_matches(&candidate, &Ty::Bool));
    })
    .join()
    .expect("hole matching fits the ordinary thread stack");
}
