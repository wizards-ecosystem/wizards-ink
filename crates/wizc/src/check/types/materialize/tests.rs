use super::*;

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

#[test]
fn set_growth_shares_logical_capacity_and_preserves_members_on_refusal() {
    for (work, storage, succeeds) in [(4, 64, true), (3, 64, false), (4, 63, false)] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let meter = Controlled(&budget);
        let (mut left, mut right) = (HashSet::new(), HashSet::new());
        let (mut left_capacity, mut right_capacity) = (0, 0);
        for value in 0..4 {
            ordinary(Ordinary.grow_set(&mut left, &mut left_capacity, 1));
            meter.grow_set(&mut right, &mut right_capacity, 1).unwrap();
            left.insert(value);
            right.insert(value);
        }
        ordinary(Ordinary.grow_set(&mut left, &mut left_capacity, 1));
        left.insert(4);
        let result = meter.grow_set(&mut right, &mut right_capacity, 1);
        if succeeds {
            result.unwrap();
            right.insert(4);
            assert_eq!(left, right);
            assert_eq!((left_capacity, right_capacity), (8, 8));
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 4,
                    storage: 64,
                    ..CompilerUsage::default()
                }
            );
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(right.len(), 4);
            assert_eq!(right_capacity, 4);
            assert!(!right.contains(&4));
        }
    }
}

#[test]
fn ordinary_and_controlled_carriers_share_growth_and_checked_addition() {
    let budget = CompilerControl::new(
        CompilerLimits {
            work: 8,
            storage: 128,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let controlled = Controlled(&budget);
    let (mut left, mut right) = (Vec::new(), Vec::new());
    let (mut left_capacity, mut right_capacity) = (0, 0);
    let (mut left_map, mut right_map) = (HashMap::new(), HashMap::new());
    let (mut left_map_capacity, mut right_map_capacity) = (0, 0);
    for value in 0..5 {
        ordinary(Ordinary.grow(&mut left, &mut left_capacity, 1));
        controlled.grow(&mut right, &mut right_capacity, 1).unwrap();
        left.push(value);
        right.push(value);
        ordinary(Ordinary.grow_map(&mut left_map, &mut left_map_capacity, 1));
        controlled
            .grow_map(&mut right_map, &mut right_map_capacity, 1)
            .unwrap();
        left_map.insert(value, value);
        right_map.insert(value, value);
    }
    assert_eq!(
        (
            left_capacity,
            right_capacity,
            left_map_capacity,
            right_map_capacity
        ),
        (8, 8, 8, 8)
    );
    assert_eq!(left, right);
    assert_eq!(left_map, right_map);
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 8,
            storage: 128,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(controlled.add(2, 3).unwrap(), 5);
    assert!(matches!(
        controlled.add(usize::MAX, 1),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}
