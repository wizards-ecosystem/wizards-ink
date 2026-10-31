use super::*;

use crate::check::types::materialize::Controlled;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

struct CancelAt {
    control: CompilerControl,
    work: u64,
}

impl Budget for CancelAt {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().work == self.work {
            self.control.cancel_handle().cancel();
        }
        Ok(())
    }
    fn poll(&self) -> Result<(), CompilerError> {
        self.control.poll()
    }
    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }
    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

struct CancelAtStorage {
    control: CompilerControl,
    storage: u64,
}

impl Budget for CancelAtStorage {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().storage == self.storage {
            self.control.cancel_handle().cancel();
        }
        Ok(())
    }
    fn poll(&self) -> Result<(), CompilerError> {
        self.control.poll()
    }
    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }
    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

fn limited(work: u64, storage: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

#[test]
fn ordinary_and_controlled_sets_preserve_sorted_membership_and_debug() {
    let ids = [EffectId(3), EffectId(1), EffectId(3), EffectId(2)];
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let mut controlled = EffectSet::of_for(&Controlled(&budget), ids).unwrap();
    let mut ordinary = EffectSet::of(ids);
    assert_eq!(
        controlled.iter().collect::<Vec<_>>(),
        [EffectId(1), EffectId(2), EffectId(3)]
    );
    assert_eq!(controlled, ordinary);
    assert_eq!(
        format!("{controlled:?}"),
        "EffectSet({EffectId(1), EffectId(2), EffectId(3)})"
    );
    for id in [EffectId(2), EffectId(0), EffectId(4)] {
        assert_eq!(
            controlled.insert_in(&budget, id).unwrap(),
            ordinary.insert(id)
        );
        assert_eq!(
            controlled.contains_in(&budget, id).unwrap(),
            ordinary.contains(id)
        );
    }
    let extra = EffectSet::of([EffectId(6), EffectId(4)]);
    assert_eq!(
        controlled.extend_in(&budget, &extra).unwrap(),
        ordinary.extend(&extra)
    );
    assert_eq!(
        controlled.extend_in(&budget, &extra).unwrap(),
        ordinary.extend(&extra)
    );
    assert!(controlled.equal_in(&budget, &ordinary).unwrap());
    assert_eq!(controlled.copy_in(&budget).unwrap(), ordinary.clone());
}

#[test]
fn construction_copy_and_lookup_have_exact_refusal_boundaries() {
    for (work, storage, succeeds) in [(4, 64, true), (3, 64, false), (4, 63, false)] {
        let budget = limited(work, storage);
        let result = EffectSet::new_in(&budget);
        if succeeds {
            assert!(result.unwrap().is_empty());
            assert_eq!(budget.usage().work, 4);
            assert_eq!(budget.usage().storage, 64);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    for (work, storage, succeeds) in [(8, 160, true), (7, 160, false), (8, 159, false)] {
        let budget = limited(work, storage);
        let result = EffectSet::of_for(&Controlled(&budget), [EffectId(2)]);
        if succeeds {
            assert_eq!(result.unwrap(), EffectSet::of([EffectId(2)]));
            assert_eq!(budget.usage().work, 8);
            assert_eq!(budget.usage().storage, 160);
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(budget.poll(), Err(error));
        }
    }
    let set = EffectSet::of([EffectId(0), EffectId(1)]);
    for (work, storage, succeeds) in [(8, 224, true), (7, 224, false), (8, 223, false)] {
        let budget = limited(work, storage);
        let result = set.copy_in(&budget);
        if succeeds {
            assert_eq!(result.unwrap(), set);
            assert_eq!(budget.usage().work, 8);
            assert_eq!(budget.usage().storage, 224);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    for work in [1, 2] {
        let budget = limited(work, 0);
        let result = set.contains_in(&budget, EffectId(1));
        if work == 2 {
            assert_eq!(result, Ok(true));
            assert_eq!(budget.usage().work, 2);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    for work in [4, 5] {
        let budget = limited(work, 0);
        let result = set.equal_in(&budget, &set);
        if work == 5 {
            assert_eq!(result, Ok(true));
            assert_eq!(budget.usage().work, 5);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
}

#[test]
fn retained_capacity_precharges_insert_relocation_before_membership_changes() {
    for (work, storage, succeeds) in [(12, 96, true), (11, 96, false), (12, 95, false)] {
        let mut set = EffectSet::of([EffectId(0), EffectId(2), EffectId(4), EffectId(6)]);
        let before = set.clone();
        assert_eq!(set.capacity, 4);
        let budget = limited(work, storage);
        let result = set.insert_in(&budget, EffectId(3));
        if succeeds {
            assert_eq!(result, Ok(true));
            assert_eq!(set.capacity, 8);
            assert_eq!(
                set.iter().collect::<Vec<_>>(),
                [
                    EffectId(0),
                    EffectId(2),
                    EffectId(3),
                    EffectId(4),
                    EffectId(6)
                ]
            );
            assert_eq!(budget.usage().work, 12);
            assert_eq!(budget.usage().storage, 96);
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(budget.poll(), Err(error));
            assert_eq!(set, before);
            if work == 11 {
                assert_eq!(set.capacity, 8);
                assert_eq!(set.clone().capacity, 4);
                let fresh = limited(8, 64);
                assert_eq!(set.insert_in(&fresh, EffectId(3)), Ok(true));
                assert_eq!(fresh.usage().work, 8);
                assert_eq!(fresh.usage().storage, 64);
            }
        }
    }
    let mut set = EffectSet::of([EffectId(1)]);
    let budget = limited(2, 0);
    assert_eq!(set.insert_in(&budget, EffectId(1)), Ok(false));
    assert_eq!(budget.usage().work, 2);
    assert_eq!(budget.usage().storage, 0);
}

#[test]
fn union_prepares_the_selected_replacement_before_mutation() {
    for (work, storage, succeeds) in [(24, 224, true), (23, 224, false), (24, 223, false)] {
        let mut set = EffectSet::of([EffectId(0)]);
        let other = EffectSet::of([EffectId(1)]);
        let before = set.clone();
        let budget = limited(work, storage);
        let result = set.extend_in(&budget, &other);
        if succeeds {
            assert_eq!(result, Ok(true));
            assert_eq!(set, EffectSet::of([EffectId(0), EffectId(1)]));
            assert_eq!(budget.usage().work, 24);
            assert_eq!(budget.usage().storage, 224);
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(budget.poll(), Err(error));
            assert_eq!(set, before);
        }
        assert_eq!(other, EffectSet::of([EffectId(1)]));
    }
    let mut set = EffectSet::of([EffectId(0), EffectId(1)]);
    let other = EffectSet::of([EffectId(1)]);
    for work in [6, 7] {
        let budget = limited(work, 0);
        let result = set.extend_in(&budget, &other);
        if work == 7 {
            assert_eq!(result, Ok(false));
            assert_eq!(budget.usage().work, 7);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
        assert_eq!(set, EffectSet::of([EffectId(0), EffectId(1)]));
    }
}

#[test]
fn construction_and_first_growth_prepay_cancelled_retirement() {
    let construction = CancelAtStorage {
        control: limited(2, 64),
        storage: 64,
    };
    assert!(matches!(
        EffectSet::new_in(&construction),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(
        construction.control.usage(),
        CompilerUsage {
            work: 2,
            storage: 64,
            ..CompilerUsage::default()
        }
    );

    let growth = CancelAtStorage {
        control: limited(6, 160),
        storage: 160,
    };
    assert!(matches!(
        EffectSet::of_for(&Controlled(&growth), [EffectId(0)]),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(growth.control.usage().storage, 160);
}

#[test]
fn cancellation_before_access_or_at_final_union_admission_preserves_the_set() {
    let mut set = EffectSet::of([EffectId(0)]);
    let other = EffectSet::of([EffectId(1)]);
    let before = set.clone();
    let stopped = limited(24, 224);
    assert!(stopped.cancel_handle().cancel());
    assert_eq!(
        set.extend_in(&stopped, &other),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(stopped.usage(), CompilerUsage::default());
    let late = CancelAt {
        control: limited(24, 224),
        work: 24,
    };
    assert_eq!(set.extend_in(&late, &other), Err(CompilerError::Cancelled));
    assert_eq!(set, before);
    assert_eq!(late.control.usage().work, 24);
    assert_eq!(late.control.usage().storage, 224);
    assert_eq!(set.extend_in(&limited(24, 224), &other), Ok(true));
}
