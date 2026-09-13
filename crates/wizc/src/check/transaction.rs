use std::ops::{Deref, DerefMut};

use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

pub(super) mod copy;
mod edits;
mod materialize;
mod restore_slots;
pub(super) use restore_slots::{MapStorage, PreparedMapCapacity};
pub(super) mod retire;
pub(super) use retire::TransferredVec;
mod undo;

#[cfg(test)]
mod metering_tests;

use copy::BeforeImage;
use retire::{
    Publication, Retirement, TransferProducer, Transferred, add, poll_transfer, prepare_transfer,
};

pub(super) trait ControlledSnapshot<T>: Snapshot<T> {
    fn prepare_in(value: &T, budget: &dyn Budget) -> Result<Self::Prepared, CompilerError>;
    fn settlement_work(
        value: &T,
        saved: &Self::Saved,
        rollback: bool,
        budget: &dyn Budget,
    ) -> Result<u64, CompilerError>;
}

pub(super) trait Snapshot<T> {
    type Prepared;
    type Saved;

    fn prepare(value: &T) -> Self::Prepared;
    fn open(value: &mut T, prepared: Self::Prepared) -> Self::Saved;
    #[cfg(test)]
    fn save(value: &mut T) -> Self::Saved {
        let prepared = Self::prepare(value);
        Self::open(value, prepared)
    }
    fn restore(value: &mut T, saved: Self::Saved);
    fn commit(_value: &mut T, _saved: Self::Saved) {}
    fn settled(_value: &T) -> bool {
        true
    }
}

pub(super) struct Cloned;

impl<T: Clone> Snapshot<T> for Cloned {
    type Prepared = T;
    type Saved = T;

    fn prepare(value: &T) -> T {
        value.clone()
    }
    fn open(_value: &mut T, prepared: T) -> T {
        prepared
    }

    fn restore(value: &mut T, saved: T) {
        *value = saved;
    }
}

impl<T: BeforeImage + Retirement> ControlledSnapshot<T> for Cloned {
    fn prepare_in(value: &T, budget: &dyn Budget) -> Result<T, CompilerError> {
        value.copy_in(budget)
    }
    fn settlement_work(
        value: &T,
        saved: &T,
        rollback: bool,
        budget: &dyn Budget,
    ) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let discarded = if rollback { value } else { saved };
        let work = add(budget, 1, discarded.retirement_work_in(budget)?)?;
        budget.poll()?;
        Ok(work)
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

impl<T> DerefMut for Append<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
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
    pub(super) fn into_inner(self) -> Vec<T> {
        self.0
    }

    #[cfg(test)]
    pub(super) fn push(&mut self, value: T) {
        self.0.push(value);
    }

    pub(super) fn prepare_push_in<'a>(
        &'a mut self,
        budget: &'a dyn Budget,
        capacity: &'a mut u64,
    ) -> Result<PreparedAppend<'a, T>, CompilerError> {
        budget.work(1)?;
        budget.nodes(1)?;
        let index = self.0.len();
        let required = index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let initial_capacity = *capacity;
        let mut next_capacity = initial_capacity;
        crate::compiler_control::materialize::reserve_vec(
            budget,
            &mut self.0,
            &mut next_capacity,
            required,
        )?;
        Ok(PreparedAppend {
            target: &mut self.0,
            budget,
            capacity,
            initial_capacity,
            next_capacity,
            index,
        })
    }
}

impl<T: Retirement> Retirement for Append<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        self.0.retirement_work_in(budget)
    }
}

pub(super) struct PreparedAppend<'a, T> {
    target: &'a mut Vec<T>,
    budget: &'a dyn Budget,
    capacity: &'a mut u64,
    initial_capacity: u64,
    next_capacity: u64,
    index: usize,
}

pub(super) struct PreparedAppendProducer<'a, T> {
    prepared: PreparedAppend<'a, T>,
    producer: TransferProducer<'a, T>,
}

impl<'a, T> PreparedAppend<'a, T> {
    pub(super) fn producer(self) -> Result<PreparedAppendProducer<'a, T>, CompilerError>
    where
        T: Publication,
    {
        Ok(PreparedAppendProducer {
            producer: prepare_transfer::<T>(self.budget)?,
            prepared: self,
        })
    }

    pub(super) fn publish_transferred(self, value: Transferred<T>) -> Result<usize, CompilerError>
    where
        T: Retirement,
    {
        self.try_publish_transferred(|| Ok(value))
    }

    pub(super) fn try_publish_transferred(
        self,
        make: impl FnOnce() -> Result<Transferred<T>, CompilerError>,
    ) -> Result<usize, CompilerError>
    where
        T: Retirement,
    {
        let Self {
            target,
            budget,
            capacity,
            initial_capacity,
            next_capacity,
            index,
        } = self;
        let value = match make() {
            Ok(value) => value,
            Err(error) => {
                budget.poll()?;
                return Err(error);
            }
        };
        let value = poll_transfer(budget, value)?;
        Self::commit_one(
            target,
            capacity,
            initial_capacity,
            next_capacity,
            index,
            value.into_inner(),
        );
        Ok(index)
    }

    fn commit_one(
        target: &mut Vec<T>,
        capacity: &mut u64,
        initial_capacity: u64,
        next_capacity: u64,
        index: usize,
        value: T,
    ) {
        assert_eq!(target.len(), index, "changed prepared append target");
        assert_eq!(
            *capacity, initial_capacity,
            "changed prepared append capacity"
        );
        debug_assert!(target.len() < target.capacity());
        target.push(value);
        *capacity = next_capacity;
    }
}

impl<T: Publication> PreparedAppendProducer<'_, T> {
    pub(super) fn publish(self, make: impl FnOnce() -> T) -> Result<usize, CompilerError> {
        let value = self.producer.create(make)?;
        self.prepared.publish_transferred(value)
    }

    #[cfg(test)]
    pub(super) fn try_publish(
        self,
        make: impl FnOnce() -> Result<T, CompilerError>,
    ) -> Result<usize, CompilerError> {
        let value = self.producer.try_create(make)?;
        self.prepared.publish_transferred(value)
    }
}

impl<T> Snapshot<Append<T>> for Appended {
    type Prepared = usize;
    type Saved = usize;

    fn prepare(value: &Append<T>) -> usize {
        value.len()
    }
    fn open(value: &mut Append<T>, prepared: usize) -> usize {
        assert_eq!(value.len(), prepared, "changed prepared append checkpoint");
        prepared
    }

    fn restore(value: &mut Append<T>, saved: usize) {
        assert!(
            value.len() >= saved,
            "an append-only inference buffer shrank"
        );
        value.0.truncate(saved);
    }
}

impl<T: Retirement> ControlledSnapshot<Append<T>> for Appended {
    fn prepare_in(value: &Append<T>, budget: &dyn Budget) -> Result<usize, CompilerError> {
        copy::record(budget)?;
        Ok(Self::prepare(value))
    }
    fn settlement_work(
        value: &Append<T>,
        saved: &usize,
        rollback: bool,
        budget: &dyn Budget,
    ) -> Result<u64, CompilerError> {
        budget.work(1)?;
        if value.len() < *saved {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let mut work = 2;
        if rollback {
            for item in &value.0[*saved..] {
                work = add(budget, work, item.retirement_work_in(budget)?)?;
            }
        }
        budget.poll()?;
        Ok(work)
    }
}

pub(super) struct JournalCheckpoint {
    entries: usize,
    depth: usize,
}

struct Undo<T> {
    restore: Box<dyn undo::Restore<T>>,
    commit: Option<u64>,
    rollback: Option<u64>,
}

impl<T> Undo<T> {
    fn restore(self, value: &mut T) {
        self.restore.restore(value);
    }
}

#[derive(Default)]
pub(super) struct JournalStorage {
    undo: u64,
}

impl JournalStorage {
    pub(super) fn new<T>(journal: &Journal<T>) -> Self {
        assert!(
            journal.settled(),
            "journal storage starts before transactions"
        );
        Self::default()
    }
}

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

    pub(super) fn into_inner(self) -> T {
        assert!(self.settled(), "inference state is still speculative");
        self.value
    }

    pub(super) fn finalized(&mut self) -> &mut T {
        assert!(self.settled(), "inference state is still speculative");
        &mut self.value
    }

    pub(super) fn prepare(&self) -> JournalCheckpoint {
        JournalCheckpoint {
            entries: self.undo.len(),
            depth: self
                .depth
                .checked_add(1)
                .expect("representable journal depth"),
        }
    }

    pub(super) fn prepare_in(
        &self,
        budget: &dyn Budget,
    ) -> Result<JournalCheckpoint, CompilerError> {
        copy::record(budget)?;
        Ok(JournalCheckpoint {
            entries: self.undo.len(),
            depth: self
                .depth
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?,
        })
    }

    pub(super) fn open(&mut self, prepared: JournalCheckpoint) -> JournalCheckpoint {
        assert_eq!(
            self.undo.len(),
            prepared.entries,
            "changed prepared journal"
        );
        assert_eq!(
            self.depth.checked_add(1),
            Some(prepared.depth),
            "changed prepared journal depth"
        );
        self.depth = prepared.depth;
        prepared
    }

    #[cfg(test)]
    pub(super) fn save(&mut self) -> JournalCheckpoint {
        let prepared = self.prepare();
        self.open(prepared)
    }

    pub(super) fn nested_after_commit(&self) -> bool {
        self.depth > 1
    }

    pub(super) fn settlement_work(
        &self,
        saved: &JournalCheckpoint,
        rollback: bool,
        budget: &dyn Budget,
    ) -> Result<u64, CompilerError> {
        budget.work(1)?;
        if saved.depth == 0 || self.depth != saved.depth || saved.entries > self.undo.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let mut work = 2;
        let entries = if rollback {
            &self.undo[saved.entries..]
        } else if self.depth == 1 {
            &self.undo[..]
        } else {
            &[]
        };
        for entry in entries {
            budget.work(1)?;
            let payload = if rollback {
                entry.rollback
            } else {
                entry.commit
            }
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            work = add(budget, work, add(budget, 2, payload)?)?;
        }
        budget.poll()?;
        Ok(work)
    }

    pub(super) fn restore(&mut self, saved: JournalCheckpoint) {
        assert_eq!(self.depth, saved.depth, "inference transactions must nest");
        while self.undo.len() > saved.entries {
            self.undo
                .pop()
                .expect("an inference journal entry")
                .restore(&mut self.value);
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

pub(super) struct Journaled;

impl<T> Snapshot<Journal<T>> for Journaled {
    type Prepared = JournalCheckpoint;
    type Saved = JournalCheckpoint;

    fn prepare(value: &Journal<T>) -> Self::Prepared {
        value.prepare()
    }
    fn open(value: &mut Journal<T>, prepared: Self::Prepared) -> Self::Saved {
        value.open(prepared)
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

impl<T> ControlledSnapshot<Journal<T>> for Journaled {
    fn prepare_in(
        value: &Journal<T>,
        budget: &dyn Budget,
    ) -> Result<Self::Prepared, CompilerError> {
        value.prepare_in(budget)
    }
    fn settlement_work(
        value: &Journal<T>,
        saved: &Self::Saved,
        rollback: bool,
        budget: &dyn Budget,
    ) -> Result<u64, CompilerError> {
        value.settlement_work(saved, rollback, budget)
    }
}

#[cfg(test)]
mod tests {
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
}
