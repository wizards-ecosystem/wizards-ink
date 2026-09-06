use std::collections::{HashMap, HashSet};

use super::*;
use crate::check::types::Ty;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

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

fn usage(work: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    }
}

#[test]
fn cloned_snapshot_copies_each_owned_text_and_container_before_opening() {
    let value = vec!["ab".to_owned(), "c".to_owned()];
    for (work, storage) in [(8, 232), (9, 233)] {
        let budget = limited(work, storage);
        let prepared = Cloned::prepare_in(&value, &budget).unwrap();
        assert_eq!(prepared, value);
        assert_eq!(budget.usage(), usage(8, 232));
    }
    for (work, storage) in [(7, 232), (8, 231)] {
        let budget = limited(work, storage);
        assert!(matches!(
            Cloned::prepare_in(&value, &budget),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(value, ["ab", "c"]);
    }
}

#[test]
fn journal_marker_and_append_have_exact_pre_mutation_bills() {
    for (work, storage) in [(3, 264), (4, 265), (2, 264), (3, 263)] {
        let budget = limited(work, storage);
        let mut journal = Journal::new(Vec::<u32>::new());
        let mut retained = JournalStorage::new(&journal);
        let mut capacity = 0;
        let marker = journal.prepare_in(&budget).unwrap();
        assert!(journal.settled());
        let marker = journal.open(marker);
        let result = journal.push_in(|values| values, 7, &budget, &mut retained, &mut capacity);
        if work >= 3 && storage >= 264 {
            result.unwrap();
            assert_eq!(*journal, [7]);
            assert_eq!(budget.usage(), usage(3, 264));
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(journal.is_empty());
            assert!(journal.undo.is_empty());
        }
        let before_cleanup = budget.usage();
        journal.restore(marker);
        assert!(journal.is_empty());
        assert!(journal.settled());
        assert_eq!(budget.usage(), before_cleanup);
    }
}

#[test]
fn type_beforeimage_refusal_cannot_pop_the_original_value() {
    for storage in [720, 719] {
        let budget = limited(11, storage);
        let original = Ty::List(Box::new(Ty::Int));
        let mut journal = Journal::new(vec![original.clone()]);
        let mut retained = JournalStorage::new(&journal);
        let marker = journal.open(journal.prepare_in(&budget).unwrap());
        let result = journal.pop_in(|values| values, &budget, &mut retained);
        if storage == 720 {
            assert_eq!(result.unwrap(), Some(original.clone()));
            assert!(journal.is_empty());
            assert_eq!(budget.usage(), usage(11, 720));
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(*journal, std::slice::from_ref(&original));
            assert!(journal.undo.is_empty());
        }
        journal.restore(marker);
        assert_eq!(*journal, [original]);
    }
}

#[test]
fn a_stopped_update_keeps_the_registered_beforeimage_until_restoration() {
    let budget = limited(5, 296);
    let cancel = budget.cancel_handle();
    let mut journal = Journal::new(false);
    let mut retained = JournalStorage::new(&journal);
    let marker = journal.open(journal.prepare_in(&budget).unwrap());
    let result = journal.update_in(
        |value| value,
        |value| {
            budget.work(1)?;
            *value = true;
            assert!(cancel.cancel());
            budget.poll()
        },
        &budget,
        &mut retained,
    );
    assert_eq!(result, Err(CompilerError::Cancelled));
    assert!(*journal);
    assert_eq!(journal.undo.len(), 1);
    assert_eq!(budget.usage(), usage(5, 296));
    journal.restore(marker);
    assert!(!*journal);
    assert!(journal.settled());
    assert_eq!(budget.usage(), usage(5, 296));
}

struct CancelOnReservation(CompilerControl);

impl Budget for CancelOnReservation {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.0.charge(usage)
    }
    fn poll(&self) -> Result<(), CompilerError> {
        if self.0.usage().storage == 264 {
            self.0.cancel_handle().cancel();
        }
        self.0.poll()
    }
    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.0.stop_error(error)
    }
    fn overflow_error(&self) -> CompilerError {
        Budget::overflow_error(&self.0)
    }
}

#[test]
fn post_reservation_cancellation_keeps_capacities_without_publishing_a_mutation() {
    let budget = CancelOnReservation(CompilerControl::new(CompilerProfile::default()));
    let mut journal = Journal::new(Vec::<u32>::new());
    let mut retained = JournalStorage::new(&journal);
    let mut capacity = 0;
    let marker = journal.open(journal.prepare_in(&budget).unwrap());
    assert_eq!(
        journal.push_in(|values| values, 7, &budget, &mut retained, &mut capacity),
        Err(CompilerError::Cancelled)
    );
    assert!(journal.is_empty());
    assert!(journal.undo.is_empty());
    assert_eq!((retained.undo, capacity), (4, 4));
    journal.restore(marker);
    assert!(journal.settled());
    assert_eq!(budget.0.usage(), usage(3, 264));
}

#[test]
fn nested_prepared_edits_restore_in_reverse_without_refunding_storage() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut journal = Journal::new(Vec::<u32>::new());
    let mut retained = JournalStorage::new(&journal);
    let mut capacity = 0;
    let outer = journal.open(journal.prepare_in(&budget).unwrap());
    journal
        .push_in(|v| v, 1, &budget, &mut retained, &mut capacity)
        .unwrap();
    let inner = journal.open(journal.prepare_in(&budget).unwrap());
    journal
        .extend_in(|v| v, vec![2, 3], &budget, &mut retained, &mut capacity)
        .unwrap();
    assert_eq!(
        journal.pop_in(|v| v, &budget, &mut retained).unwrap(),
        Some(3)
    );
    journal.commit(inner);
    assert_eq!(*journal, [1, 2]);
    let before_cleanup = budget.usage();
    journal.restore(outer);
    assert!(journal.is_empty());
    assert!(journal.settled());
    assert_eq!(budget.usage(), before_cleanup);
    assert_eq!((retained.undo, capacity), (4, 4));
}

#[test]
fn map_and_set_inverses_are_prepared_before_their_membership_changes() {
    for storage in [392, 391] {
        let budget = limited(21, storage);
        let mut journal = Journal::new(HashMap::<u32, bool>::new());
        let mut retained = JournalStorage::new(&journal);
        let capacity = MapStorage::default();
        let marker = journal.open(journal.prepare_in(&budget).unwrap());
        let result = journal.insert_in(|v| v, 1, true, &budget, &mut retained, &capacity);
        if storage == 392 {
            result.unwrap();
            assert_eq!(budget.usage(), usage(21, 392));
            assert_eq!(journal.get(&1), Some(&true));
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(journal.is_empty());
            assert!(journal.undo.is_empty());
        }
        journal.restore(marker);
        assert!(journal.is_empty());
    }
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut map = Journal::new(HashMap::from([(1u32, "old".to_owned())]));
    let mut retained = JournalStorage::new(&map);
    let capacity = MapStorage::default();
    let marker = map.open(map.prepare_in(&budget).unwrap());
    map.insert_in(
        |v| v,
        1,
        "new".to_owned(),
        &budget,
        &mut retained,
        &capacity,
    )
    .unwrap();
    map.remove_in(|v| v, 1, &budget, &mut retained, &capacity)
        .unwrap();
    assert!(map.is_empty());
    map.restore(marker);
    assert_eq!(map.get(&1).map(String::as_str), Some("old"));
    let mut set = Journal::new(HashSet::new());
    let mut retained = JournalStorage::new(&set);
    let mut capacity = 0;
    let marker = set.open(set.prepare_in(&budget).unwrap());
    set.include_in(|v| v, 7u32, &budget, &mut retained, &mut capacity)
        .unwrap();
    set.include_in(|v| v, 7u32, &budget, &mut retained, &mut capacity)
        .unwrap();
    assert_eq!(set.len(), 1);
    assert_eq!(set.undo.len(), 1);
    set.restore(marker);
    assert!(set.is_empty());
}

#[test]
fn selected_metadata_does_not_dereference_targets_removed_by_later_inverses() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut journal = Journal::new(vec![vec!["old".to_owned()]]);
    let mut storage = JournalStorage::new(&journal);
    let saved = journal.open(journal.prepare_in(&budget).unwrap());
    journal
        .update_in(
            |rows| &mut rows[0][0],
            |value| {
                let discarded = value.retirement_work_in(&budget)?;
                budget.work(discarded)?;
                *value = "new".to_owned();
                Ok(())
            },
            &budget,
            &mut storage,
        )
        .unwrap();
    let removed = journal.pop_in(|rows| rows, &budget, &mut storage).unwrap();
    assert_eq!(removed, Some(vec!["new".to_owned()]));
    assert!(journal.is_empty());
    assert_eq!(journal.settlement_work(&saved, true, &budget).unwrap(), 7);
    assert_eq!(journal.settlement_work(&saved, false, &budget).unwrap(), 9);
    budget.work(7).unwrap();
    journal.restore(saved);
    assert_eq!(*journal, [vec!["old".to_owned()]]);
    assert!(journal.settled());
}

#[test]
fn nested_commit_keeps_inverse_debt_for_its_parent() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut journal = Journal::new(Vec::<u32>::new());
    let mut storage = JournalStorage::new(&journal);
    let mut capacity = 0;
    let outer = journal.open(journal.prepare_in(&budget).unwrap());
    journal
        .push_in(|v| v, 1, &budget, &mut storage, &mut capacity)
        .unwrap();
    let inner = journal.open(journal.prepare_in(&budget).unwrap());
    journal
        .extend_in(|v| v, vec![2, 3], &budget, &mut storage, &mut capacity)
        .unwrap();
    assert_eq!(
        journal.pop_in(|v| v, &budget, &mut storage).unwrap(),
        Some(3)
    );
    assert!(journal.nested_after_commit());
    assert_eq!(journal.settlement_work(&inner, false, &budget).unwrap(), 2);
    budget.work(2).unwrap();
    journal.commit(inner);
    assert!(!journal.nested_after_commit());
    assert_eq!(journal.settlement_work(&outer, true, &budget).unwrap(), 13);
    budget.work(13).unwrap();
    journal.restore(outer);
    assert!(journal.is_empty());
    assert!(journal.settled());
}

#[test]
fn selected_disposal_refusal_keeps_the_live_inverse_available_for_cleanup() {
    let budget = limited(12, 296);
    let mut journal = Journal::new(false);
    let mut storage = JournalStorage::new(&journal);
    let saved = journal.open(journal.prepare_in(&budget).unwrap());
    journal
        .update_in(
            |value| value,
            |value| {
                budget.work(1)?;
                *value = true;
                Ok(())
            },
            &budget,
            &mut storage,
        )
        .unwrap();
    let future = journal.settlement_work(&saved, true, &budget).unwrap();
    assert_eq!(future, 5);
    assert_eq!(budget.usage(), usage(8, 296));
    assert!(matches!(
        budget.work(future),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(*journal);
    assert_eq!(journal.undo.len(), 1);
    journal.restore(saved);
    assert!(!*journal);
    assert!(journal.settled());
}

#[test]
fn ordinary_inverse_metadata_cannot_be_used_as_controlled_zero_debt() {
    let mut journal = Journal::new(Vec::<u32>::new());
    let saved = journal.save();
    journal.push(|values| values, 7);
    let budget = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        journal.settlement_work(&saved, true, &budget),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(*journal, [7]);
    journal.restore(saved);
    assert!(journal.is_empty());
}

#[test]
fn immediate_map_disposals_are_refused_before_the_membership_changes() {
    for remove in [false, true] {
        let budget = limited(if remove { 17 } else { 14 }, 32);
        let mut journal = Journal::new(HashMap::from([(1u32, true)]));
        let mut storage = JournalStorage::new(&journal);
        let capacity = MapStorage::default();
        let result = if remove {
            journal.remove_in(|map| map, 1, &budget, &mut storage, &capacity)
        } else {
            journal.insert_in(|map| map, 1, false, &budget, &mut storage, &capacity)
        };
        assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        assert_eq!(journal.get(&1), Some(&true));
        assert!(journal.settled());
    }
}

#[test]
fn snapshots_count_only_the_selected_discarded_payload_and_retained_tail() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let saved = vec!["old".to_owned()];
    let current = vec!["new".to_owned(), "second".to_owned()];
    assert_eq!(
        Cloned::settlement_work(&current, &saved, true, &budget).unwrap(),
        4
    );
    assert_eq!(
        Cloned::settlement_work(&current, &saved, false, &budget).unwrap(),
        3
    );
    let mut appended = Append::default();
    appended.push(Ty::Int);
    let saved = Appended::save(&mut appended);
    appended.push(Ty::List(Box::new(Ty::Bool)));
    assert_eq!(
        Appended::settlement_work(&appended, &saved, false, &budget).unwrap(),
        2
    );
    assert_eq!(
        Appended::settlement_work(&appended, &saved, true, &budget).unwrap(),
        5
    );
    Appended::restore(&mut appended, saved);
    assert_eq!(appended.as_slice(), [Ty::Int]);
}

#[test]
fn map_and_set_debt_tracks_moved_and_discarded_keys_on_each_selected_branch() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut map = Journal::new(HashMap::from([(
        "key".to_owned(),
        Ty::List(Box::new(Ty::Int)),
    )]));
    let mut storage = JournalStorage::new(&map);
    let capacity = MapStorage::default();
    let saved = map.open(map.prepare_in(&budget).unwrap());
    map.insert_in(
        |m| m,
        "key".to_owned(),
        Ty::Tuple(vec![Ty::Bool, Ty::Str]),
        &budget,
        &mut storage,
        &capacity,
    )
    .unwrap();
    assert_eq!(map.settlement_work(&saved, true, &budget).unwrap(), 15);
    assert_eq!(map.settlement_work(&saved, false, &budget).unwrap(), 10);
    map.remove_in(|m| m, "key".to_owned(), &budget, &mut storage, &capacity)
        .unwrap();
    assert!(map.is_empty());
    assert_eq!(map.settlement_work(&saved, true, &budget).unwrap(), 26);
    assert_eq!(map.settlement_work(&saved, false, &budget).unwrap(), 22);
    budget.work(26).unwrap();
    map.restore(saved);
    assert_eq!(map.get("key"), Some(&Ty::List(Box::new(Ty::Int))));
    let mut empty = Journal::new(HashMap::<String, Ty>::new());
    let mut storage = JournalStorage::new(&empty);
    let capacity = MapStorage::default();
    let saved = empty.open(empty.prepare_in(&budget).unwrap());
    empty
        .insert_in(
            |m| m,
            "key".to_owned(),
            Ty::Int,
            &budget,
            &mut storage,
            &capacity,
        )
        .unwrap();
    assert_eq!(empty.settlement_work(&saved, true, &budget).unwrap(), 14);
    assert_eq!(empty.settlement_work(&saved, false, &budget).unwrap(), 7);
    budget.work(14).unwrap();
    empty.restore(saved);
    assert!(empty.is_empty());
    let mut set = Journal::new(HashSet::<String>::new());
    let mut storage = JournalStorage::new(&set);
    let mut capacity = 0;
    let saved = set.open(set.prepare_in(&budget).unwrap());
    set.include_in(
        |set| set,
        "key".to_owned(),
        &budget,
        &mut storage,
        &mut capacity,
    )
    .unwrap();
    assert_eq!(set.settlement_work(&saved, true, &budget).unwrap(), 11);
    assert_eq!(set.settlement_work(&saved, false, &budget).unwrap(), 5);
    budget.work(11).unwrap();
    set.restore(saved);
    assert!(set.is_empty());
}
