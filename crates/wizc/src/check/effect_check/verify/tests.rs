use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits};

#[test]
fn the_difference_names_effects_missing_from_the_right_side() {
    let budget = CompilerControl::new(Default::default());
    let world = World::new();
    let io = world.effects.lookup("io").unwrap();
    let read = world.effects.lookup("fs.read").unwrap();
    let write = world.effects.lookup("fs.write").unwrap();
    let left = EffectSet::of([io, read, write]);
    let right = EffectSet::of([read]);
    let mut names = difference(&budget, &world, &left, &right).unwrap();
    names.sort_unstable();
    assert_eq!(names, vec!["fs.write", "io"]);
    assert!(
        difference(&budget, &world, &right, &left)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn dead_effects_nothing_can_perform_are_unperformable() {
    let budget = CompilerControl::new(Default::default());
    assert_eq!(
        dead_kind(&budget, &["fs.write"], &["fs.read"]).unwrap(),
        Mismatch::Unperformable
    );
    assert_eq!(
        dead_kind(&budget, &["fs.write", "io"], &["io"]).unwrap(),
        Mismatch::Dead
    );
    assert_eq!(
        dead_kind(&budget, &["io"], &["io", "fs.read"]).unwrap(),
        Mismatch::Dead
    );
}

#[test]
fn the_work_limit_stops_a_difference_and_cancellation_stops_a_dead_kind() {
    let world = World::new();
    let io = world.effects.lookup("io").unwrap();
    let left = EffectSet::of([io]);
    let right = EffectSet::new();
    let budget = CompilerControl::new(
        CompilerLimits {
            work: 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert!(matches!(
        difference(&budget, &world, &left, &right).err(),
        Some(CompilerError::BudgetExceeded { .. })
    ));

    let cancelled = CompilerControl::new(Default::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(
        dead_kind(&cancelled, &["io"], &[]).err(),
        Some(CompilerError::Cancelled)
    );
}
