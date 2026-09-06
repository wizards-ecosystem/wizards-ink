use super::*;
use crate::check::traits::{close, close_in};
use crate::check::types::BuiltinId;
use crate::check::types::materialize::Controlled;
use crate::check::world::{Builtin, World, builtin_bounds};
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

fn profile(work: u64, storage: u64) -> CompilerProfile {
    CompilerLimits {
        work,
        storage,
        ..CompilerLimits::V1
    }
    .validate()
    .unwrap()
}

fn usage(work: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    }
}

#[test]
fn inline_sets_preserve_canonical_order_and_ordinary_builder_semantics() {
    let mut set = TraitSet::from([Trait::Copy, Trait::Ord, Trait::Show, Trait::Ord]);
    assert_eq!(set.len(), 3);
    assert_eq!(
        set.iter().copied().collect::<Vec<_>>(),
        [Trait::Show, Trait::Ord, Trait::Copy]
    );
    assert_eq!(format!("{set:?}"), "{Show, Ord, Copy}");
    assert!(TraitSet::from([Trait::Show, Trait::Copy]) < TraitSet::from([Trait::Eq]));
    let mut iter = set.iter();
    assert_eq!(iter.next_back(), Some(&Trait::Copy));
    assert_eq!(iter.next(), Some(&Trait::Show));
    assert_eq!(iter.len(), 1);
    assert_eq!(iter.next_back(), Some(&Trait::Ord));
    assert_eq!(iter.next(), None);
    assert_eq!(iter.next_back(), None);
    let original = set.clone();
    set.retain(|value| *value != Trait::Ord);
    set.extend([Trait::Data]);
    assert!(original.contains(&Trait::Ord));
    assert!(!set.contains(&Trait::Ord));
    assert_eq!(
        set.into_iter().collect::<Vec<_>>(),
        [Trait::Show, Trait::Data, Trait::Copy]
    );
    assert_eq!(close(ALL), TraitSet::from(ALL));
}

#[test]
fn trait_name_lookup_has_exact_key_admission_and_cancellation() {
    for (text, expected, work) in [
        ("Show", Some(Trait::Show), 5),
        ("Eq", Some(Trait::Eq), 3),
        ("Ord", Some(Trait::Ord), 4),
        ("Hash", Some(Trait::Hash), 5),
        ("Data", Some(Trait::Data), 5),
        ("Copy", Some(Trait::Copy), 5),
        ("ord", None, 4),
        ("", None, 1),
    ] {
        let budget = CompilerControl::new(profile(work, 0));
        assert_eq!(Trait::parse_in(&budget, text).unwrap(), expected);
        assert_eq!(Trait::parse(text), expected);
        assert_eq!(budget.usage(), usage(work, 0));
        let limited = CompilerControl::new(profile(work - 1, 0));
        assert!(matches!(
            Trait::parse_in(&limited, text),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(limited.usage(), CompilerUsage::default());
    }
    let cancelled = CompilerControl::new(profile(5, 0));
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        Trait::parse_in(&cancelled, "Hash"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

#[test]
fn closure_admits_each_unique_member_and_preserves_implications() {
    let cases: &[(&[Trait], &[Trait], u64, u64)] = &[
        (&[], &[], 2, 64),
        (&[Trait::Show], &[Trait::Show], 9, 128),
        (&[Trait::Ord], &[Trait::Eq, Trait::Ord], 16, 192),
        (&[Trait::Hash], &[Trait::Eq, Trait::Hash], 16, 192),
        (&[Trait::Data], &[Trait::Data, Trait::Copy], 16, 192),
        (&[Trait::Copy], &[Trait::Copy], 9, 128),
        (&[Trait::Ord, Trait::Ord], &[Trait::Eq, Trait::Ord], 18, 192),
        (
            &[Trait::Ord, Trait::Hash, Trait::Data],
            &[Trait::Eq, Trait::Ord, Trait::Hash, Trait::Data, Trait::Copy],
            39,
            384,
        ),
    ];
    for &(input, expected, work, storage) in cases {
        let budget = CompilerControl::new(profile(work, storage));
        let result = close_in(&budget, input).unwrap();
        assert_eq!(result.iter().copied().collect::<Vec<_>>(), expected);
        assert_eq!(close(input.iter().copied()), result);
        assert_eq!(budget.usage(), usage(work, storage));
        for (work, storage) in [(work - 1, storage), (work, storage - 1)] {
            let limited = CompilerControl::new(profile(work, storage));
            let error = close_in(&limited, input).unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(limited.poll(), Err(error));
        }
    }
    let cancelled = CompilerControl::new(profile(16, 192));
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        close_in(&cancelled, &[Trait::Ord]),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

#[test]
fn member_copy_and_retirement_preserve_the_owned_set_bill() {
    let original = TraitSet::from([Trait::Eq, Trait::Ord]);
    let budget = CompilerControl::new(profile(5, 192));
    assert_eq!(original.copy_in(&budget).unwrap(), original);
    assert_eq!(budget.usage(), usage(5, 192));
    for (work, storage) in [(4, 192), (5, 191)] {
        let limited = CompilerControl::new(profile(work, storage));
        assert!(matches!(
            original.copy_in(&limited),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
    let retirement = CompilerControl::new(profile(6, 0));
    let selected = original.retirement_work_in(&retirement).unwrap();
    assert_eq!(selected, 3);
    assert_eq!(retirement.usage(), usage(3, 0));
    retirement.work(selected).unwrap();
    assert_eq!(retirement.usage(), usage(6, 0));

    let limited = CompilerControl::new(profile(2, 127));
    let mut set = TraitSet::new_in(&limited).unwrap();
    let error = set.insert_in(&limited, Trait::Ord).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert!(set.is_empty());
    assert_eq!(limited.usage(), usage(2, 64));
    assert_eq!(limited.poll(), Err(error));

    let fresh = CompilerControl::new(profile(5, 128));
    let mut set = TraitSet::new_in(&fresh).unwrap();
    assert!(set.insert_in(&fresh, Trait::Ord).unwrap());
    assert!(!set.insert_in(&fresh, Trait::Ord).unwrap());
    assert!(set.contains_with(&Trait::Ord, &Controlled(&fresh)).unwrap());
    assert!(!set.contains_with(&Trait::Eq, &Controlled(&fresh)).unwrap());
    assert_eq!(fresh.usage(), usage(5, 128));
}

#[test]
fn builtin_bound_builders_admit_metadata_output_and_closed_temporaries() {
    let world = World::new();
    for (kind, generics, expected, work, storage) in [
        (Builtin::Print, 0, Vec::new(), 3, 64),
        (Builtin::ListNew, 1, vec![TraitSet::new()], 6, 160),
        (
            Builtin::SetNew,
            1,
            vec![TraitSet::from([Trait::Eq, Trait::Hash, Trait::Copy])],
            51,
            672,
        ),
    ] {
        let index = world
            .builtins
            .iter()
            .position(|info| info.kind == kind)
            .unwrap();
        let id = BuiltinId(u32::try_from(index).unwrap());
        assert_eq!(world.builtin(id).generics, generics);
        if kind == Builtin::SetNew {
            assert_eq!(builtin_bounds(kind), &[(0, Trait::Hash), (0, Trait::Copy)]);
        } else {
            assert!(builtin_bounds(kind).is_empty());
        }
        let budget = CompilerControl::new(profile(work, storage));
        assert_eq!(
            world.builtin_param_bounds_in(id, &budget).unwrap(),
            expected
        );
        assert_eq!(budget.usage(), usage(work, storage));
        for (work, storage) in [(work - 1, storage), (work, storage - 1)] {
            let limited = CompilerControl::new(profile(work, storage));
            assert!(matches!(
                world.builtin_param_bounds_in(id, &limited),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }
        let cancelled = CompilerControl::new(profile(work, storage));
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            world.builtin_param_bounds_in(id, &cancelled),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), CompilerUsage::default());
    }
}
