mod metering;

use super::*;

use std::collections::HashMap;

#[test]
fn speculative_state_cannot_use_finalization_to_bypass_the_journal() {
    let mut journal = Journal::new(vec![1, 2]);
    let saved = journal.save();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        journal.finalized().clear();
    }));
    assert!(result.is_err());
    journal.restore(saved);
    assert_eq!(*journal, vec![1, 2]);
}

#[test]
fn a_panicking_iterator_does_not_escape_the_journal() {
    let mut journal = Journal::new(vec![1, 2]);
    let saved = journal.save();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        journal.extend(
            |values| values,
            (3..8).inspect(|&value| {
                assert_ne!(value, 5, "injected iterator failure");
            }),
        );
    }));
    assert!(result.is_err());
    journal.restore(saved);
    assert_eq!(*journal, vec![1, 2]);
    assert!(journal.settled());
}

#[test]
fn a_panicking_field_update_keeps_its_before_image() {
    let mut journal = Journal::new((1, 2));
    let saved = journal.save();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        journal.update(
            |pair| &mut pair.1,
            |value| {
                *value = 3;
                panic!("injected field update failure");
            },
        );
    }));
    assert!(result.is_err());
    journal.restore(saved);
    assert_eq!(*journal, (1, 2));
    assert!(journal.settled());
}

#[test]
fn a_panicking_snapshot_clone_cannot_remove_an_entry() {
    struct RefuseClone;
    impl Clone for RefuseClone {
        fn clone(&self) -> Self {
            panic!("injected clone failure");
        }
    }
    let mut journal = Journal::new(vec![RefuseClone]);
    let saved = journal.save();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        journal.pop(|values| values);
    }));
    assert!(result.is_err());
    journal.restore(saved);
    assert_eq!(journal.len(), 1);
    assert!(journal.settled());
}

#[test]
fn seeded_map_edits_match_snapshots_through_nested_commit_and_rollback() {
    for seed in 1..=64u64 {
        let original = HashMap::from([(0, 10), (1, 20), (2, 30)]);
        let mut journal = Journal::new(original.clone());
        let outer = journal.save();
        let mut random = seed;
        for round in 0..16 {
            let before_inner = (*journal).clone();
            let inner = journal.save();
            for _ in 0..16 {
                random ^= random << 13;
                random ^= random >> 7;
                random ^= random << 17;
                let key = random as u32 % 8;
                if random & 1 == 0 {
                    journal.insert(|map| map, key, random as u32);
                } else {
                    journal.remove(|map| map, key);
                }
            }
            if round % 2 == 0 {
                journal.restore(inner);
                assert_eq!(*journal, before_inner, "seed {seed}, round {round}");
            } else {
                journal.commit(inner);
            }
        }
        journal.restore(outer);
        assert_eq!(*journal, original, "seed {seed}");
        assert!(journal.settled());
    }
}
