use super::*;

use crate::check::traits::{close, close_in};
use crate::check::transaction::retire;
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
        ("Transfer", Some(Trait::Transfer), 9),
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
        (&[], &[], 3, 64),
        (&[Trait::Show], &[Trait::Show], 11, 128),
        (&[Trait::Ord], &[Trait::Eq, Trait::Ord], 19, 192),
        (&[Trait::Hash], &[Trait::Eq, Trait::Hash], 19, 192),
        (
            &[Trait::Data],
            &[Trait::Data, Trait::Transfer, Trait::Copy],
            27,
            256,
        ),
        (&[Trait::Copy], &[Trait::Copy], 11, 128),
        (&[Trait::Ord, Trait::Ord], &[Trait::Eq, Trait::Ord], 21, 192),
        (
            &[Trait::Ord, Trait::Hash, Trait::Data],
            &[
                Trait::Eq,
                Trait::Ord,
                Trait::Hash,
                Trait::Data,
                Trait::Transfer,
                Trait::Copy,
            ],
            53,
            448,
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
    let cancelled = CompilerControl::new(profile(19, 192));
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
    let budget = CompilerControl::new(profile(8, 192));
    assert_eq!(original.copy_in(&budget).unwrap(), original);
    assert_eq!(budget.usage(), usage(8, 192));
    for (work, storage) in [(7, 192), (8, 191)] {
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

    let fresh = CompilerControl::new(profile(7, 128));
    let mut set = TraitSet::new_in(&fresh).unwrap();
    assert!(set.insert_in(&fresh, Trait::Ord).unwrap());
    assert!(!set.insert_in(&fresh, Trait::Ord).unwrap());
    assert!(set.contains_with(&Trait::Ord, &Controlled(&fresh)).unwrap());
    assert!(!set.contains_with(&Trait::Eq, &Controlled(&fresh)).unwrap());
    assert_eq!(fresh.usage(), usage(7, 128));
}

#[test]
fn builtin_bound_builders_admit_metadata_output_and_closed_temporaries() {
    let world = World::new();
    for (kind, generics, expected, construction_work, retirement_work, total_work, storage) in [
        (Builtin::Print, 0, Vec::new(), 4, 1, 6, 64),
        (Builtin::ListNew, 1, vec![TraitSet::new()], 8, 2, 12, 160),
        (
            Builtin::SetNew,
            1,
            vec![TraitSet::from([Trait::Eq, Trait::Hash, Trait::Copy])],
            61,
            5,
            71,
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

        let construction = CompilerControl::new(profile(construction_work, storage));
        let bounds = world.builtin_param_bounds_in(id, &construction).unwrap();
        assert_eq!(bounds, expected);
        assert_eq!(construction.usage(), usage(construction_work, storage));
        drop(bounds);

        for (work, storage) in [
            (construction_work - 1, storage),
            (construction_work, storage - 1),
        ] {
            let limited = CompilerControl::new(profile(work, storage));
            assert!(matches!(
                world.builtin_param_bounds_in(id, &limited),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }

        let orderly = CompilerControl::new(profile(total_work, storage));
        let bounds = world.builtin_param_bounds_in(id, &orderly).unwrap();
        assert_eq!(retire::finish(&orderly, bounds, Ok(())), Ok(()));
        assert_eq!(orderly.usage(), usage(total_work, storage));

        let one_under = CompilerControl::new(profile(total_work - 1, storage));
        let bounds = world.builtin_param_bounds_in(id, &one_under).unwrap();
        assert!(matches!(
            retire::finish(&one_under, bounds, Ok(())),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(
            one_under.usage(),
            usage(construction_work + retirement_work, storage)
        );

        let failed = CompilerControl::new(profile(construction_work, storage));
        let bounds = world.builtin_param_bounds_in(id, &failed).unwrap();
        let before_failure = failed.usage();
        let result: Result<(), CompilerError> =
            retire::finish(&failed, bounds, Err(CompilerError::Invalidated));
        assert_eq!(result, Err(CompilerError::Invalidated));
        assert_eq!(failed.usage(), before_failure);
        assert_eq!(failed.poll(), Ok(()));

        let stopped = CompilerControl::new(profile(construction_work, storage));
        let bounds = world.builtin_param_bounds_in(id, &stopped).unwrap();
        let before_stop = stopped.usage();
        assert!(stopped.cancel_handle().cancel());
        let result: Result<(), CompilerError> =
            retire::finish(&stopped, bounds, Err(CompilerError::Invalidated));
        assert_eq!(result, Err(CompilerError::Cancelled));
        assert_eq!(stopped.usage(), before_stop);

        let cancelled = CompilerControl::new(profile(construction_work, storage));
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            world.builtin_param_bounds_in(id, &cancelled),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), CompilerUsage::default());
    }
}
