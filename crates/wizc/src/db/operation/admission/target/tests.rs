use std::hash::{BuildHasherDefault, Hasher};

use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits};

fn control(work: u64, storage: u64) -> CompilerControl {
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

fn empty(budget: &dyn Budget, entry: usize) -> Result<ProgramKey, CompilerError> {
    prepare(budget, [], entry, None)
}

#[test]
fn empty_target_exact_duplicate_and_refusal_precede_set_membership() {
    let exact = control(73, 512);
    let mut targets: TargetRegistry = TargetRegistry::default();
    let first = targets.admit(&exact, empty(&exact, 0).unwrap()).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 44,
            storage: 304,
            program_targets: 1,
            ..CompilerUsage::default()
        }
    );
    let repeated = targets.admit(&exact, empty(&exact, 0).unwrap()).unwrap();
    assert!(Arc::ptr_eq(&first.modules, &repeated.modules));
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 73,
            storage: 512,
            program_targets: 1,
            ..CompilerUsage::default()
        }
    );

    for (work, storage) in [(43, 304), (44, 303)] {
        let stopped = control(work, storage);
        let mut targets: TargetRegistry = TargetRegistry::default();
        let error = targets
            .admit(&stopped, empty(&stopped, 0).unwrap())
            .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert!(targets.values.is_empty());
        assert_eq!(stopped.try_publish(), Err(error));
    }
}

#[derive(Default)]
struct Collision;

impl Hasher for Collision {
    fn finish(&self) -> u64 {
        0
    }
    fn write(&mut self, _: &[u8]) {}
}

fn five_targets<S: BuildHasher + Default>() -> CompilerUsage {
    let budget = control(325, 1632);
    let mut targets = TargetRegistry::<S>::default();
    let mut first = None;
    for entry in [0, 1, 2, 3, usize::MAX] {
        let key = targets
            .admit(&budget, empty(&budget, entry).unwrap())
            .unwrap();
        assert_eq!(key.entry, entry);
        if first.is_none() {
            first = Some(key);
        }
    }
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 296,
            storage: 1424,
            program_targets: 5,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(targets.values.len(), 5);
    assert_eq!(targets.capacity, 8);
    assert_eq!(targets.hash_work, 90);
    let repeated = targets.admit(&budget, empty(&budget, 0).unwrap()).unwrap();
    assert!(Arc::ptr_eq(&first.unwrap().modules, &repeated.modules));
    budget.usage()
}

#[test]
fn forced_hash_collisions_preserve_full_equality_and_the_same_growth_bill() {
    let ordinary = five_targets::<RandomState>();
    let collisions = five_targets::<BuildHasherDefault<Collision>>();
    assert_eq!(ordinary, collisions);
    assert_eq!(
        ordinary,
        CompilerUsage {
            work: 325,
            storage: 1632,
            program_targets: 5,
            ..CompilerUsage::default()
        }
    );
}
