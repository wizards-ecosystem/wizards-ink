use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::ops::Deref;

pub(super) trait Snapshot<T> {
    type Saved;

    fn save(value: &mut T) -> Self::Saved;
    fn restore(value: &mut T, saved: Self::Saved);
    fn commit(_value: &mut T, _saved: Self::Saved) {}
    fn settled(_value: &T) -> bool {
        true
    }
}

pub(super) struct Cloned;

impl<T: Clone> Snapshot<T> for Cloned {
    type Saved = T;

    fn save(value: &mut T) -> T {
        value.clone()
    }

    fn restore(value: &mut T, saved: T) {
        *value = saved;
    }
}

pub(super) struct Appended;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Append<T>(Vec<T>);

impl<T> Default for Append<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> Deref for Append<T> {
    type Target = Vec<T>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> IntoIterator for Append<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<T> Append<T> {
    pub(super) fn push(&mut self, value: T) {
        self.0.push(value);
    }
}

impl<T> Snapshot<Append<T>> for Appended {
    type Saved = usize;

    fn save(value: &mut Append<T>) -> usize {
        value.len()
    }

    fn restore(value: &mut Append<T>, saved: usize) {
        assert!(
            value.len() >= saved,
            "an append-only inference buffer shrank"
        );
        value.0.truncate(saved);
    }
}

pub(super) struct JournalCheckpoint {
    entries: usize,
    depth: usize,
}

type Undo<T> = Box<dyn FnOnce(&mut T)>;

pub(super) struct Journal<T> {
    value: T,
    undo: Vec<Undo<T>>,
    depth: usize,
}

impl<T: std::fmt::Debug> std::fmt::Debug for Journal<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.value.fmt(f)
    }
}

#[cfg(test)]
impl<T: PartialEq> PartialEq for Journal<T> {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

impl<T> Deref for Journal<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T: Default> Default for Journal<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> Journal<T> {
    pub(super) fn new(value: T) -> Self {
        Self {
            value,
            undo: Vec::new(),
            depth: 0,
        }
    }

    pub(super) fn active(&self) -> bool {
        self.depth != 0
    }

    pub(super) fn settled(&self) -> bool {
        self.depth == 0 && self.undo.is_empty()
    }

    pub(super) fn finalized(&mut self) -> &mut T {
        assert!(self.settled(), "inference state is still speculative");
        &mut self.value
    }

    pub(super) fn save(&mut self) -> JournalCheckpoint {
        self.depth += 1;
        JournalCheckpoint {
            entries: self.undo.len(),
            depth: self.depth,
        }
    }

    pub(super) fn restore(&mut self, saved: JournalCheckpoint) {
        assert_eq!(self.depth, saved.depth, "inference transactions must nest");
        while self.undo.len() > saved.entries {
            self.undo.pop().expect("an inference journal entry")(&mut self.value);
        }
        self.depth -= 1;
        debug_assert!(self.active() || self.undo.is_empty());
    }

    pub(super) fn commit(&mut self, saved: JournalCheckpoint) {
        assert_eq!(self.depth, saved.depth, "inference transactions must nest");
        self.depth -= 1;
        if !self.active() {
            self.undo.clear();
        }
    }
}

impl<T: 'static> Journal<T> {
    pub(super) fn update<U: Clone + 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut U + 'static,
        update: impl FnOnce(&mut U),
    ) {
        let active = self.active();
        let value = at(&mut self.value);
        let old = active.then(|| value.clone());
        if let Some(old) = old {
            self.undo.push(Box::new(move |state| *at(state) = old));
        }
        update(value);
    }

    pub(super) fn push<U: 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut Vec<U> + 'static,
        value: U,
    ) {
        at(&mut self.value).push(value);
        if self.active() {
            self.undo.push(Box::new(move |state| {
                at(state).pop().expect("an appended inference entry");
            }));
        }
    }

    pub(super) fn extend<U: 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut Vec<U> + 'static,
        values: impl IntoIterator<Item = U>,
    ) {
        let active = self.active();
        let target = at(&mut self.value);
        let length = target.len();
        if active {
            self.undo
                .push(Box::new(move |state| at(state).truncate(length)));
        }
        target.extend(values);
    }

    pub(super) fn pop<U: Clone + 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut Vec<U> + 'static,
    ) -> Option<U> {
        let active = self.active();
        let target = at(&mut self.value);
        let old = if active {
            Some(target.last()?.clone())
        } else {
            None
        };
        let value = target.pop()?;
        if let Some(old) = old {
            self.undo.push(Box::new(move |state| at(state).push(old)));
        }
        Some(value)
    }

    pub(super) fn insert<K: Eq + Hash + Clone + 'static, V: 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut HashMap<K, V> + 'static,
        key: K,
        value: V,
    ) {
        let old = at(&mut self.value).insert(key.clone(), value);
        if self.active() {
            self.undo.push(Box::new(move |state| {
                let map = at(state);
                if let Some(old) = old {
                    map.insert(key, old);
                } else {
                    map.remove(&key);
                }
            }));
        }
    }

    pub(super) fn remove<K: Eq + Hash + Clone + 'static, V: 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut HashMap<K, V> + 'static,
        key: K,
    ) {
        if let Some(old) = at(&mut self.value).remove(&key)
            && self.active()
        {
            self.undo.push(Box::new(move |state| {
                at(state).insert(key, old);
            }));
        }
    }

    pub(super) fn include<K: Eq + Hash + Clone + 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut HashSet<K> + 'static,
        value: K,
    ) {
        if at(&mut self.value).insert(value.clone()) && self.active() {
            self.undo.push(Box::new(move |state| {
                at(state).remove(&value);
            }));
        }
    }
}

pub(super) struct Journaled;

impl<T> Snapshot<Journal<T>> for Journaled {
    type Saved = JournalCheckpoint;

    fn save(value: &mut Journal<T>) -> Self::Saved {
        value.save()
    }

    fn restore(value: &mut Journal<T>, saved: Self::Saved) {
        value.restore(saved);
    }

    fn commit(value: &mut Journal<T>, saved: Self::Saved) {
        value.commit(saved);
    }

    fn settled(value: &Journal<T>) -> bool {
        value.settled()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
