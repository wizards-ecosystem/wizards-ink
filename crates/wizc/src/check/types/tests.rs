mod metering;

use super::*;

struct Names;

impl TypeNames for Names {
    fn struct_name(&self, _id: StructId) -> &'static str {
        "Record"
    }

    fn enum_name(&self, _id: EnumId) -> &'static str {
        "Choice"
    }

    fn effect_path(&self, _id: crate::check::effects::EffectId) -> &'static str {
        "effect"
    }
}

fn nested(mut inner: Ty, depth: usize) -> Ty {
    for _ in 0..depth {
        inner = Ty::List(Box::new(inner));
    }
    inner
}

#[test]
fn rebuilding_and_display_preserve_every_type_constructor() {
    let ty = Ty::Tuple(vec![
        Ty::Int,
        Ty::Float,
        Ty::Bool,
        Ty::Str,
        Ty::Never,
        Ty::Error,
        Ty::Var(9),
        Ty::Param(0),
        Ty::List(Box::new(Ty::Param(0))),
        Ty::Map(Box::new(Ty::Param(0)), Box::new(Ty::Param(1))),
        Ty::Set(Box::new(Ty::Param(1))),
        Ty::Deque(Box::new(Ty::Param(0))),
        Ty::Heap(Box::new(Ty::Param(1))),
        Ty::Fn(
            vec![Ty::Param(0), Ty::Param(1)],
            Box::new(Ty::unit()),
            crate::check::types::Row::free(),
        ),
        Ty::Fn(
            vec![],
            Box::new(Ty::Task(Box::new(Ty::Chan(Box::new(Ty::Enum(
                EnumId(0),
                vec![Ty::Struct(StructId(0), vec![Ty::Param(0)])],
            )))))),
            crate::check::types::Row::free(),
        ),
    ]);
    assert_eq!(ty, ty.clone());
    let instantiated = ty.instantiate(&[Ty::Int, Ty::Str]);
    assert_eq!(
        display(&instantiated, &Names),
        "(Int, Float, Bool, String, Never, {error}, _, Int, List<Int>, Map<Int, String>, Set<String>, Deque<Int>, Heap<String>, fn(Int, String), fn() -> Task<Channel<Choice<Record<Int>>>>)"
    );
    assert_ne!(
        Ty::Struct(StructId(0), vec![]),
        Ty::Struct(StructId(1), vec![])
    );
    assert_ne!(
        Ty::Enum(EnumId(0), vec![]),
        Ty::Enum(EnumId(0), vec![Ty::Int])
    );
    assert_ne!(Ty::List(Box::new(Ty::Int)), Ty::List(Box::new(Ty::Str)));
}

#[test]
fn instantiation_does_not_rewrite_parameters_inside_its_arguments() {
    let argument = Ty::List(Box::new(Ty::Param(1)));
    assert_eq!(
        Ty::Param(0).instantiate(&[argument.clone(), Ty::Int]),
        argument
    );
    assert_eq!(Ty::Param(1).instantiate(&[]), Ty::Error);
}

#[test]
fn unification_keeps_left_to_right_bindings_and_the_original_parent_error() {
    let mut u = Unifier::default();
    let first = u.fresh();
    let later = u.fresh();
    let left = Ty::Fn(
        vec![first.clone(), Ty::Int, later.clone()],
        Box::new(Ty::Bool),
        crate::check::types::Row::free(),
    );
    let right = Ty::Fn(
        vec![Ty::Str, Ty::Bool, Ty::Float],
        Box::new(Ty::Str),
        crate::check::types::Row::free(),
    );
    assert_eq!(u.unify(&left, &right), Err((left.clone(), right.clone())));
    assert_eq!(u.known(&first), Ty::Str);
    assert!(!u.is_resolved(&later));
}

#[test]
fn a_row_variable_takes_a_row_and_a_rollback_returns_it() {
    use crate::check::effects::EffectId;
    let mut u = Unifier::default();
    let io = Row::Uses(EffectRow::of(&[EffectId(3)]));
    let net = Row::Uses(EffectRow::of(&[EffectId(4)]));
    let fresh = u
        .fresh_row_with(&Ordinary, &UnifierStorage::empty())
        .unwrap();
    let function = |row: Row| Ty::Fn(vec![Ty::Int], Box::new(Ty::Int), row);
    let checkpoint = u.checkpoint();
    u.unify(&function(fresh.clone()), &function(io.clone()))
        .unwrap();
    assert_eq!(u.row_with(&fresh, &Ordinary).unwrap(), io);
    assert_eq!(u.resolve(&function(fresh.clone())), function(io.clone()));
    assert!(
        u.unify(&function(fresh.clone()), &function(net.clone()))
            .is_err()
    );
    assert!(u.unify(&function(Row::Forwarded), &function(net)).is_ok());
    u.rollback(checkpoint);
    assert_eq!(u.row_with(&fresh, &Ordinary).unwrap(), fresh);
    assert!(!u.has_open_transaction());
    assert_eq!(
        display(&function(io.clone()), &Names),
        "fn(Int) -> Int uses effect"
    );
    let both = Row::Uses(EffectRow::of(&[EffectId(3), EffectId(4)]));
    assert_eq!(
        display(&function(both), &Names),
        "fn(Int) -> Int uses (effect, effect)"
    );
    assert_eq!(display(&function(Row::free()), &Names), "fn(Int) -> Int");
    assert_ne!(function(io), function(Row::free()));
}

#[test]
fn size_counts_bound_occurrences_and_mark_visits_each_free_variable_once() {
    let mut u = Unifier::default();
    let variable = u.fresh();
    let shared = u.fresh();
    u.unify(&shared, &Ty::List(Box::new(variable.clone())))
        .unwrap();
    let ty = Ty::Tuple(vec![shared.clone(), shared]);
    assert!(u.size_exceeds(&ty, 4));
    assert!(!u.size_exceeds(&ty, 5));
    assert!(!u.is_resolved(&ty));
    let checkpoint = u.checkpoint();
    u.mark(&ty);
    assert_eq!(u.trail.len(), 1);
    assert_eq!(u.known(&variable), Ty::Error);
    assert!(u.is_resolved(&ty));
    u.rollback(checkpoint);
    assert_eq!(u.known(&variable), variable);
}

#[test]
fn type_operations_fit_a_small_host_stack_without_recursive_temporaries() {
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(|| {
            let depth = 8192;
            let template = nested(Ty::Param(0), depth);
            let concrete = template.instantiate(&[Ty::Int]);
            let copied = concrete.clone();
            assert_eq!(concrete, copied);
            assert_eq!(display(&concrete, &Names).len(), depth * 6 + 3);

            let mut u = Unifier::default();
            let variable = u.fresh();
            let unknown = template.instantiate(std::slice::from_ref(&variable));
            assert!(!u.is_resolved(&unknown));
            assert!(u.size_exceeds(&unknown, MAX_TYPE_NODES));
            let known = u.known(&unknown);
            let unresolved = u.resolve(&unknown);
            assert_eq!(known, unknown);
            assert_eq!(unresolved, nested(Ty::Error, depth));
            assert!(u.unify(&unknown, &concrete).is_ok());
            let resolved = u.resolve(&unknown);
            assert_eq!(resolved, concrete);

            let occurs_var = u.fresh();
            let occurs_ty = nested(occurs_var.clone(), depth);
            let Err((left, right)) = u.unify(&occurs_var, &occurs_ty) else {
                panic!("a cyclic inference type was accepted");
            };
            drop((left, right));
            u.mark(&occurs_ty);
            assert!(u.is_resolved(&occurs_ty));

            let held = u.fresh();
            assert!(u.unify(&held, &concrete).is_ok());
            let held_result = u.known(&held);
            assert_eq!(held_result, concrete);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn unifier_transactions_dispose_replaced_deep_types_iteratively() {
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(|| {
            let mut u = Unifier::default();
            u.fresh();
            u.set(0, Some(nested(Ty::Int, 8192)));
            let checkpoint = u.checkpoint();
            u.set(0, Some(nested(Ty::Str, 8192)));
            u.rollback(checkpoint);
            let checkpoint = u.checkpoint();
            u.set(0, Some(nested(Ty::Bool, 8192)));
            u.commit(checkpoint);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn a_unified_variable_keeps_its_first_type() {
    let mut u = Unifier::default();
    let v = u.fresh();
    assert!(u.unify(&v, &Ty::Int).is_ok());
    assert_eq!(u.shallow(&v), Ty::Int);
    assert!(u.unify(&v, &Ty::Float).is_err());
}

#[test]
fn unifying_containers_binds_their_elements() {
    let mut u = Unifier::default();
    let element = u.fresh();
    let list = Ty::List(Box::new(element.clone()));
    assert!(u.unify(&list, &Ty::List(Box::new(Ty::Str))).is_ok());
    assert_eq!(u.resolve(&element), Ty::Str);
}

#[test]
fn never_unifies_without_binding() {
    let mut u = Unifier::default();
    let v = u.fresh();
    assert!(u.unify(&v, &Ty::Never).is_ok());
    assert!(u.unify(&v, &Ty::Int).is_ok());
    assert_eq!(u.resolve(&v), Ty::Int);
}

#[test]
fn a_variable_cannot_unify_with_a_type_containing_it() {
    let mut u = Unifier::default();
    let v = u.fresh();
    let list = Ty::List(Box::new(v.clone()));
    assert!(u.unify(&v, &list).is_err());
}

#[test]
fn probe_does_not_commit() {
    let mut u = Unifier::default();
    let v = u.fresh();
    assert!(u.probe(&v, &Ty::Int));
    assert!(u.unify(&v, &Ty::Str).is_ok());
}

#[test]
fn nested_commit_remains_undoable_by_its_parent() {
    let mut u = Unifier::default();
    let outer_var = u.fresh();
    let inner_var = u.fresh();
    let outer = u.checkpoint();
    u.unify(&outer_var, &Ty::Int).unwrap();
    let inner = u.checkpoint();
    u.unify(&inner_var, &Ty::Str).unwrap();
    u.commit(inner);
    assert_eq!(u.resolve(&outer_var), Ty::Int);
    assert_eq!(u.resolve(&inner_var), Ty::Str);

    u.rollback(outer);
    assert!(!u.is_resolved(&outer_var));
    assert!(!u.is_resolved(&inner_var));
    assert!(!u.has_open_transaction());
}

#[test]
fn nested_rollback_keeps_the_parent_and_top_level_commit_keeps_state() {
    let mut u = Unifier::default();
    let outer_var = u.fresh();
    let inner_var = u.fresh();
    let outer = u.checkpoint();
    u.unify(&outer_var, &Ty::Int).unwrap();
    let inner = u.checkpoint();
    u.unify(&inner_var, &Ty::Str).unwrap();
    u.rollback(inner);
    assert_eq!(u.resolve(&outer_var), Ty::Int);
    assert!(!u.is_resolved(&inner_var));

    u.commit(outer);
    assert_eq!(u.resolve(&outer_var), Ty::Int);
    assert!(!u.has_open_transaction());
}

#[test]
#[should_panic(expected = "unifier transactions must nest")]
fn a_checkpoint_cannot_close_its_parent_before_its_child() {
    let mut u = Unifier::default();
    let outer = u.checkpoint();
    let _inner = u.checkpoint();
    u.rollback(outer);
}
