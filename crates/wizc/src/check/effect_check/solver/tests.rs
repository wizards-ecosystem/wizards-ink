use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits};

#[test]
fn a_new_worklist_queues_every_function_and_pops_in_reverse_order() {
    let budget = CompilerControl::new(Default::default());
    let mut pending = Worklist::new(&budget, 3).unwrap();
    assert_eq!(pending.pop(&budget).unwrap(), Some(2));
    assert_eq!(pending.pop(&budget).unwrap(), Some(1));
    assert_eq!(pending.pop(&budget).unwrap(), Some(0));
    assert_eq!(pending.pop(&budget).unwrap(), None);
    assert!(pending.queued.iter().all(|queued| !queued));
    pending.finish(&budget).unwrap();
}

#[test]
fn waking_requeues_a_function_once_until_it_is_popped_again() {
    let budget = CompilerControl::new(Default::default());
    let mut pending = Worklist::new(&budget, 2).unwrap();
    assert_eq!(pending.pop(&budget).unwrap(), Some(1));
    pending.wake(&budget, 1).unwrap();
    pending.wake(&budget, 1).unwrap();
    assert_eq!(pending.queue, vec![0, 1]);
    pending.wake(&budget, 0).unwrap();
    assert_eq!(pending.queue, vec![0, 1]);
    assert_eq!(pending.pop(&budget).unwrap(), Some(1));
    assert_eq!(pending.pop(&budget).unwrap(), Some(0));
    assert_eq!(pending.pop(&budget).unwrap(), None);
    pending.finish(&budget).unwrap();
}

#[test]
fn slots_are_owned_by_one_walk_at_a_time() {
    let budget = CompilerControl::new(Default::default());
    let mut pending = Worklist::new(&budget, 1).unwrap();
    let slots = pending.take_slots(&budget, 0).unwrap();
    assert!(slots.get_in(&budget, &(None, 0)).unwrap().is_none());
    assert_eq!(
        pending.take_slots(&budget, 0).err(),
        Some(CompilerError::Invalidated)
    );
    pending.slots[0] = Some(slots);
    assert_eq!(
        pending.take_slots(&budget, 0).err(),
        Some(CompilerError::Invalidated)
    );
    assert_eq!(
        pending.finish(&budget).err(),
        Some(CompilerError::Invalidated)
    );
}

#[test]
fn mismatched_module_tables_invalidate_the_check_before_any_walk() {
    let budget = CompilerControl::new(Default::default());
    let world = World::new();
    let module = ast::Module::default();
    let modules = [(String::from("main"), &module)];
    let mut tables: [ModuleTables; 0] = [];
    let storage: [TableStorage; 0] = [];
    assert_eq!(
        check(&budget, &world, &modules, &mut tables, &storage, true).err(),
        Some(CompilerError::Invalidated)
    );
}

#[test]
fn the_work_limit_stops_worklist_construction() {
    let budget = CompilerControl::new(
        CompilerLimits {
            work: 4,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert!(matches!(
        Worklist::new(&budget, 8).err(),
        Some(CompilerError::BudgetExceeded { .. })
    ));
}
