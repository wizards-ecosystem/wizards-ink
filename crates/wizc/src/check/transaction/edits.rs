use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use crate::compiler_control::CompilerError;
use crate::compiler_control::allocation::BoxReservation;
use crate::compiler_control::materialize::Budget;

use super::copy::{BeforeImage, Key};
use super::materialize::{JournalPolicy, Measure, Metered, Reservation};
use super::retire::{Publication, Retirement, TransferProducer, Transferred, prepare_transfer};
use super::undo::{Extended, Field, Included, MapEntry, Popped, Restore};
use super::{Journal, JournalStorage, MapStorage, Undo};

struct InsertedKey<K, C> {
    key: K,
    copy: C,
    bytes: u64,
}

struct Edit<'policy, M> {
    policy: &'policy M,
    undo_capacity: &'policy mut u64,
    target_capacity: &'policy mut u64,
}

pub(in crate::check) struct PreparedJournalPush<'target, T, U, F> {
    target: &'target mut Vec<U>,
    undo: &'target mut Vec<Undo<T>>,
    at: F,
    reservation: Option<BoxReservation<Extended<F>>>,
    budget: &'target dyn Budget,
    length: usize,
}

impl<'target, T: 'static, U: Retirement + 'static, F> PreparedJournalPush<'target, T, U, F>
where
    F: Fn(&mut T) -> &mut Vec<U> + 'static,
{
    pub(in crate::check) fn producer(
        self,
    ) -> Result<PreparedJournalProducer<'target, T, U, F>, CompilerError>
    where
        U: Publication,
    {
        Ok(PreparedJournalProducer {
            producer: prepare_transfer::<U>(self.budget)?,
            prepared: self,
        })
    }

    pub(in crate::check) fn publish_transferred(
        self,
        value: Transferred<U>,
    ) -> Result<(), CompilerError> {
        let rollback = match self.rollback_work(value.as_ref()) {
            Ok(rollback) => rollback,
            Err(error) => return value.finish_in(self.budget, Err(error)),
        };
        if let Err(error) = self.budget.poll() {
            return value.finish_in(self.budget, Err(error));
        }
        self.commit(value.into_inner(), rollback);
        Ok(())
    }

    pub(in crate::check) fn try_publish_transferred(
        self,
        make: impl FnOnce() -> Result<Transferred<U>, CompilerError>,
    ) -> Result<(), CompilerError> {
        let value = match make() {
            Ok(value) => value,
            Err(error) => {
                self.budget.poll()?;
                return Err(error);
            }
        };
        self.publish_transferred(value)
    }

    fn rollback_work(&self, value: &U) -> Result<Option<u64>, CompilerError> {
        if self.reservation.is_some() {
            Ok(Some(super::retire::add(
                self.budget,
                1,
                value.retirement_work_in(self.budget)?,
            )?))
        } else {
            Ok(None)
        }
    }

    fn commit(self, value: U, rollback: Option<u64>) {
        let Self {
            target,
            undo,
            at,
            reservation,
            budget: _,
            length,
        } = self;
        assert_eq!(target.len(), length, "changed prepared journal target");
        debug_assert!(target.len() < target.capacity());
        let inverse = reservation.map(|reservation| Undo {
            restore: reservation.write(Extended { at, length }),
            commit: rollback.map(|_| 1),
            rollback,
        });
        target.push(value);
        if let Some(inverse) = inverse {
            debug_assert!(undo.len() < undo.capacity());
            undo.push(inverse);
        }
    }
}

pub(in crate::check) struct PreparedJournalExtend<'target, T, U, F> {
    target: &'target mut Vec<U>,
    undo: &'target mut Vec<Undo<T>>,
    at: F,
    reservation: Option<BoxReservation<Extended<F>>>,
    budget: &'target dyn Budget,
    length: usize,
    count: usize,
}

impl<T: 'static, U: Retirement + 'static, F> PreparedJournalExtend<'_, T, U, F>
where
    F: Fn(&mut T) -> &mut Vec<U> + 'static,
{
    pub(in crate::check) fn publish_transferred(
        self,
        values: Transferred<Vec<U>>,
    ) -> Result<(), CompilerError> {
        assert_eq!(values.as_ref().len(), self.count, "changed prepared extend");
        let rollback = match self.rollback_work(values.as_ref()) {
            Ok(rollback) => rollback,
            Err(error) => return values.finish_in(self.budget, Err(error)),
        };
        if let Err(error) = self.budget.work(1) {
            return values.finish_in(self.budget, Err(error));
        }
        if let Err(error) = self.budget.poll() {
            return values.finish_in(self.budget, Err(error));
        }
        self.commit(values.into_inner(), rollback);
        Ok(())
    }

    fn rollback_work(&self, values: &[U]) -> Result<Option<u64>, CompilerError> {
        if self.reservation.is_none() {
            return Ok(None);
        }
        let mut introduced = 0;
        for value in values {
            introduced = super::retire::add(
                self.budget,
                introduced,
                value.retirement_work_in(self.budget)?,
            )?;
        }
        Ok(Some(super::retire::add(self.budget, 1, introduced)?))
    }

    fn commit(self, values: Vec<U>, rollback: Option<u64>) {
        let Self {
            target,
            undo,
            at,
            reservation,
            budget: _,
            length,
            count,
        } = self;
        assert_eq!(target.len(), length, "changed prepared journal target");
        debug_assert!(target.capacity() - target.len() >= count);
        let inverse = reservation.map(|reservation| Undo {
            restore: reservation.write(Extended { at, length }),
            commit: Some(1),
            rollback,
        });
        target.extend(values);
        if let Some(inverse) = inverse {
            debug_assert!(undo.len() < undo.capacity());
            undo.push(inverse);
        }
    }
}

pub(in crate::check) struct PreparedJournalProducer<'prepared, T, U, F> {
    prepared: PreparedJournalPush<'prepared, T, U, F>,
    producer: TransferProducer<'prepared, U>,
}

impl<T: 'static, U: Retirement + 'static, F> PreparedJournalProducer<'_, T, U, F>
where
    F: Fn(&mut T) -> &mut Vec<U> + 'static,
{
    pub(in crate::check) fn publish(self, make: impl FnOnce() -> U) -> Result<(), CompilerError> {
        let value = self.producer.create(make)?;
        self.prepared.publish_transferred(value)
    }

    pub(in crate::check) fn publish_with_transferred<V: Retirement>(
        self,
        value: Transferred<V>,
        make: impl FnOnce(V) -> U,
    ) -> Result<(), CompilerError> {
        self.publish(|| make(value.into_inner()))
    }

    pub(in crate::check) fn try_publish(
        self,
        make: impl FnOnce() -> Result<U, CompilerError>,
    ) -> Result<(), CompilerError> {
        let value = self.producer.try_create(make)?;
        self.prepared.publish_transferred(value)
    }
}

impl<T: 'static> Journal<T> {
    #[cfg(test)]
    pub(super) fn modify<U: Clone + 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut U + 'static,
        update: impl FnOnce(&mut U),
    ) {
        super::materialize::unmetered(self.modify_with(
            at,
            |value| {
                update(value);
                Ok(())
            },
            |value| Ok(value.clone()),
            Edit {
                policy: &super::materialize::Unmetered,
                undo_capacity: &mut 0,
                target_capacity: &mut 0,
            },
        ));
    }

    pub(in crate::check) fn modify_in<U: BeforeImage + Retirement + 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut U + 'static,
        update: impl FnOnce(&mut U) -> Result<(), CompilerError>,
        budget: &dyn Budget,
        storage: &mut JournalStorage,
    ) -> Result<(), CompilerError> {
        self.modify_with(
            at,
            update,
            |value| value.copy_in(budget),
            Edit {
                policy: &Metered(budget),
                undo_capacity: &mut storage.undo,
                target_capacity: &mut 0,
            },
        )
    }

    #[cfg(test)]
    pub(in crate::check) fn push<U: 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut Vec<U> + 'static,
        value: U,
    ) {
        super::materialize::unmetered(self.append_with(
            at,
            1,
            0,
            |target| target.push(value),
            Edit {
                policy: &super::materialize::Unmetered,
                undo_capacity: &mut 0,
                target_capacity: &mut 0,
            },
        ));
    }

    pub(in crate::check) fn prepare_push_in<'journal, U: Retirement + 'static, F>(
        &'journal mut self,
        budget: &'journal dyn Budget,
        at: F,
        storage: &mut JournalStorage,
        capacity: &mut u64,
    ) -> Result<PreparedJournalPush<'journal, T, U, F>, CompilerError>
    where
        F: Fn(&mut T) -> &mut Vec<U> + 'static,
    {
        let policy = Metered(budget);
        policy.work(1)?;
        let mut edit = Edit {
            policy: &policy,
            undo_capacity: &mut storage.undo,
            target_capacity: capacity,
        };
        let reservation = self.prepare_undo::<Extended<F>, _>(&mut edit)?;
        let target = at(&mut self.value);
        policy.grow(target, edit.target_capacity, 1)?;
        let length = target.len();
        Ok(PreparedJournalPush {
            target,
            undo: &mut self.undo,
            at,
            reservation,
            budget,
            length,
        })
    }

    #[cfg(test)]
    pub(in crate::check) fn extend<U: 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut Vec<U> + 'static,
        values: impl IntoIterator<Item = U>,
    ) {
        super::materialize::unmetered(self.append_with(
            at,
            0,
            0,
            |target| target.extend(values),
            Edit {
                policy: &super::materialize::Unmetered,
                undo_capacity: &mut 0,
                target_capacity: &mut 0,
            },
        ));
    }

    pub(in crate::check) fn prepare_extend_in<'journal, U: Retirement + 'static, F>(
        &'journal mut self,
        budget: &'journal dyn Budget,
        at: F,
        count: usize,
        storage: &mut JournalStorage,
        capacity: &mut u64,
    ) -> Result<PreparedJournalExtend<'journal, T, U, F>, CompilerError>
    where
        F: Fn(&mut T) -> &mut Vec<U> + 'static,
    {
        budget.work(1)?;
        let policy = Metered(budget);
        policy.work(count)?;
        let mut edit = Edit {
            policy: &policy,
            undo_capacity: &mut storage.undo,
            target_capacity: capacity,
        };
        let reservation = self.prepare_undo::<Extended<F>, _>(&mut edit)?;
        let target = at(&mut self.value);
        policy.grow(target, edit.target_capacity, count)?;
        let length = target.len();
        Ok(PreparedJournalExtend {
            target,
            undo: &mut self.undo,
            at,
            reservation,
            budget,
            length,
            count,
        })
    }

    #[cfg(test)]
    pub(in crate::check) fn pop<U: Clone + 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut Vec<U> + 'static,
    ) -> Option<U> {
        super::materialize::unmetered(self.pop_with(
            at,
            |value| Ok(value.clone()),
            Edit {
                policy: &super::materialize::Unmetered,
                undo_capacity: &mut 0,
                target_capacity: &mut 0,
            },
        ))
    }

    pub(in crate::check) fn pop_in<U: BeforeImage + Retirement + 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut Vec<U> + 'static,
        budget: &dyn Budget,
        storage: &mut JournalStorage,
    ) -> Result<Option<U>, CompilerError> {
        self.pop_with(
            at,
            |value| value.copy_in(budget),
            Edit {
                policy: &Metered(budget),
                undo_capacity: &mut storage.undo,
                target_capacity: &mut 0,
            },
        )
    }

    #[cfg(test)]
    pub(in crate::check) fn insert<K: Eq + Hash + Clone + 'static, V: 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut HashMap<K, V> + 'static,
        key: K,
        value: V,
    ) {
        super::materialize::unmetered(self.insert_with(
            at,
            InsertedKey {
                key,
                copy: |key: &K| Ok(key.clone()),
                bytes: 0,
            },
            value,
            &MapStorage::default(),
            Edit {
                policy: &super::materialize::Unmetered,
                undo_capacity: &mut 0,
                target_capacity: &mut 0,
            },
        ));
    }

    pub(in crate::check) fn insert_in<K: Key + Retirement + 'static, V: Retirement + 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut HashMap<K, V> + 'static,
        key: K,
        value: V,
        budget: &dyn Budget,
        storage: &mut JournalStorage,
        map_storage: &MapStorage,
    ) -> Result<(), CompilerError> {
        let bytes = key.bytes();
        self.insert_with(
            at,
            InsertedKey {
                key,
                copy: |key: &K| key.copy_in(budget),
                bytes,
            },
            value,
            map_storage,
            Edit {
                policy: &Metered(budget),
                undo_capacity: &mut storage.undo,
                target_capacity: &mut 0,
            },
        )
    }

    #[cfg(test)]
    pub(in crate::check) fn remove<K: Eq + Hash + Clone + 'static, V: 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut HashMap<K, V> + 'static,
        key: K,
    ) {
        super::materialize::unmetered(self.remove_with(
            at,
            key,
            0,
            &MapStorage::default(),
            Edit {
                policy: &super::materialize::Unmetered,
                undo_capacity: &mut 0,
                target_capacity: &mut 0,
            },
        ));
    }

    pub(in crate::check) fn remove_in<K: Key + Retirement + 'static, V: Retirement + 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut HashMap<K, V> + 'static,
        key: K,
        budget: &dyn Budget,
        storage: &mut JournalStorage,
        map_storage: &MapStorage,
    ) -> Result<(), CompilerError> {
        let bytes = key.bytes();
        self.remove_with(
            at,
            key,
            bytes,
            map_storage,
            Edit {
                policy: &Metered(budget),
                undo_capacity: &mut storage.undo,
                target_capacity: &mut 0,
            },
        )
    }

    pub(in crate::check) fn include_in<K: Key + Retirement + 'static>(
        &mut self,
        at: impl Fn(&mut T) -> &mut HashSet<K> + 'static,
        value: K,
        budget: &dyn Budget,
        storage: &mut JournalStorage,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let bytes = value.bytes();
        self.include_with(
            at,
            value,
            |key| key.copy_in(budget),
            bytes,
            Edit {
                policy: &Metered(budget),
                undo_capacity: &mut storage.undo,
                target_capacity: capacity,
            },
        )
    }

    fn modify_with<U: 'static, F: Fn(&mut T) -> &mut U + 'static, M: Measure<U>>(
        &mut self,
        at: F,
        update: impl FnOnce(&mut U) -> Result<(), M::Error>,
        copy: impl FnOnce(&U) -> Result<U, M::Error>,
        mut edit: Edit<'_, M>,
    ) -> Result<(), M::Error> {
        edit.policy.work(1)?;
        let reservation = self.prepare_undo::<Field<F, U>, _>(&mut edit)?;
        let value = at(&mut self.value);
        if let Some(reservation) = reservation {
            let previous = copy(value)?;
            let commit = edit.policy.retirement(&previous)?;
            let index = self.undo.len();
            self.undo.push(Undo {
                restore: reservation.write(Field { at, previous }),
                commit: edit.policy.debt(commit),
                rollback: None,
            });
            update(value)?;
            let rollback = edit.policy.retirement(value)?;
            self.undo[index].rollback = edit.policy.debt(rollback);
            Ok(())
        } else {
            update(value)
        }
    }

    #[cfg(test)]
    fn append_with<U: 'static, F: Fn(&mut T) -> &mut Vec<U> + 'static, M: JournalPolicy>(
        &mut self,
        at: F,
        count: usize,
        introduced: u64,
        append: impl FnOnce(&mut Vec<U>),
        mut edit: Edit<'_, M>,
    ) -> Result<(), M::Error> {
        edit.policy.work(count)?;
        let reservation = self.prepare_undo::<Extended<F>, _>(&mut edit)?;
        let target = at(&mut self.value);
        edit.policy.grow(target, edit.target_capacity, count)?;
        let length = target.len();
        if let Some(reservation) = reservation {
            let rollback = edit.policy.add(1, introduced)?;
            self.undo.push(Undo {
                restore: reservation.write(Extended { at, length }),
                commit: edit.policy.debt(1),
                rollback: edit.policy.debt(rollback),
            });
        }
        append(target);
        Ok(())
    }

    fn prepare_undo<R: Restore<T> + 'static, M: JournalPolicy>(
        &mut self,
        edit: &mut Edit<'_, M>,
    ) -> Result<Option<M::Box<R>>, M::Error> {
        if !self.active() {
            return Ok(None);
        }
        edit.policy.charge_node()?;
        edit.policy.grow(&mut self.undo, edit.undo_capacity, 1)?;
        edit.policy.prepare_box().map(Some)
    }

    fn pop_with<U: 'static, F: Fn(&mut T) -> &mut Vec<U> + 'static, M: Measure<U>>(
        &mut self,
        at: F,
        copy: impl FnOnce(&U) -> Result<U, M::Error>,
        mut edit: Edit<'_, M>,
    ) -> Result<Option<U>, M::Error> {
        edit.policy.work(1)?;
        if at(&mut self.value).is_empty() {
            return Ok(None);
        }
        let reservation = self.prepare_undo::<Popped<F, U>, _>(&mut edit)?;
        let target = at(&mut self.value);
        if let Some(reservation) = reservation {
            let previous = copy(target.last().expect("nonempty journal target"))?;
            let commit = edit.policy.retirement(&previous)?;
            self.undo.push(Undo {
                restore: reservation.write(Popped { at, previous }),
                commit: edit.policy.debt(commit),
                rollback: edit.policy.debt(0),
            });
        }
        Ok(target.pop())
    }

    fn insert_with<K: Eq + Hash + 'static, V: 'static, F, M>(
        &mut self,
        at: F,
        inserted: InsertedKey<K, impl FnOnce(&K) -> Result<K, M::Error>>,
        value: V,
        map_storage: &MapStorage,
        mut edit: Edit<'_, M>,
    ) -> Result<(), M::Error>
    where
        F: Fn(&mut T) -> &mut HashMap<K, V> + 'static,
        M: JournalPolicy + Measure<K> + Measure<V>,
    {
        let InsertedKey {
            key,
            copy: copy_key,
            bytes: key_bytes,
        } = inserted;
        edit.policy.lookup(key_bytes)?;
        let exists = at(&mut self.value).contains_key(&key);
        if !exists {
            edit.policy.charge_node()?;
        }
        let reservation = self.prepare_undo::<MapEntry<F, K, V>, _>(&mut edit)?;
        let target = at(&mut self.value);
        edit.policy.map_insert(target, map_storage, !exists)?;
        if let Some(reservation) = reservation {
            let inserted_key = copy_key(&key)?;
            let key_work = edit.policy.retirement(&key)?;
            let inserted_key_work = edit.policy.retirement(&inserted_key)?;
            let introduced = edit.policy.retirement(&value)?;
            edit.policy.lookup(key_bytes)?;
            let previous_work = match target.get(&key) {
                Some(previous) => edit.policy.retirement(previous)?,
                None => 0,
            };
            let commit = edit
                .policy
                .add(2, edit.policy.add(key_work, previous_work)?)?;
            let lookup = edit.policy.add(1, key_bytes)?;
            let mut rollback = edit.policy.add(
                2,
                edit.policy
                    .add(lookup, edit.policy.add(key_work, introduced)?)?,
            )?;
            if exists {
                edit.policy.dispose(inserted_key_work)?;
            } else {
                rollback = edit
                    .policy
                    .add(rollback, edit.policy.add(1, inserted_key_work)?)?;
            }
            edit.policy.lookup(key_bytes)?;
            let mut restore = reservation.write(MapEntry {
                at,
                key,
                previous: None,
                credit: None,
            });
            restore.previous = target.insert(inserted_key, value);
            self.undo.push(Undo {
                restore,
                commit: edit.policy.debt(commit),
                rollback: edit.policy.debt(rollback),
            });
        } else {
            if exists {
                let incoming_key = edit.policy.retirement(&key)?;
                edit.policy.lookup(key_bytes)?;
                let previous = target.get(&key).expect("existing journal map entry");
                let previous = edit.policy.retirement(previous)?;
                edit.policy
                    .dispose(edit.policy.add(incoming_key, previous)?)?;
            }
            edit.policy.lookup(key_bytes)?;
            target.insert(key, value);
        }
        Ok(())
    }

    fn remove_with<K: Eq + Hash + 'static, V: 'static, F, M>(
        &mut self,
        at: F,
        key: K,
        key_bytes: u64,
        map_storage: &MapStorage,
        mut edit: Edit<'_, M>,
    ) -> Result<(), M::Error>
    where
        F: Fn(&mut T) -> &mut HashMap<K, V> + 'static,
        M: JournalPolicy + Measure<K> + Measure<V>,
    {
        edit.policy.lookup(key_bytes)?;
        if !at(&mut self.value).contains_key(&key) {
            edit.policy.dispose(edit.policy.retirement(&key)?)?;
            return Ok(());
        }
        let reservation = self.prepare_undo::<MapEntry<F, K, V>, _>(&mut edit)?;
        let target = at(&mut self.value);
        let credit = edit
            .policy
            .map_remove(target, map_storage, reservation.is_some())?;
        let key_work = edit.policy.retirement(&key)?;
        edit.policy.lookup(key_bytes)?;
        let (resident, previous) = target
            .get_key_value(&key)
            .expect("existing journal map entry");
        let resident_work = edit.policy.retirement(resident)?;
        let previous_work = edit.policy.retirement(previous)?;
        let immediate = edit.policy.add(1, resident_work)?;
        if let Some(reservation) = reservation {
            // The operational MapStorage remains alive throughout selected settlement.
            let credit_work = if credit.is_some() { 4 } else { 1 };
            let commit = edit.policy.add(
                credit_work,
                edit.policy
                    .add(1, edit.policy.add(key_work, previous_work)?)?,
            )?;
            let rollback = edit.policy.add(
                credit_work,
                edit.policy.add(1, edit.policy.add(1, key_bytes)?)?,
            )?;
            edit.policy.dispose(immediate)?;
            edit.policy.lookup(key_bytes)?;
            let mut restore = reservation.write(MapEntry {
                at,
                key,
                previous: None,
                credit,
            });
            restore.previous = target.remove(&restore.key);
            self.undo.push(Undo {
                restore,
                commit: edit.policy.debt(commit),
                rollback: edit.policy.debt(rollback),
            });
        } else {
            edit.policy.dispose(
                edit.policy
                    .add(immediate, edit.policy.add(key_work, previous_work)?)?,
            )?;
            edit.policy.lookup(key_bytes)?;
            target.remove(&key);
        }
        Ok(())
    }

    fn include_with<K: Eq + Hash + 'static, F, M: Measure<K>>(
        &mut self,
        at: F,
        key: K,
        copy_key: impl FnOnce(&K) -> Result<K, M::Error>,
        key_bytes: u64,
        mut edit: Edit<'_, M>,
    ) -> Result<(), M::Error>
    where
        F: Fn(&mut T) -> &mut HashSet<K> + 'static,
    {
        edit.policy.lookup(key_bytes)?;
        if at(&mut self.value).contains(&key) {
            edit.policy.dispose(edit.policy.retirement(&key)?)?;
            return Ok(());
        }
        edit.policy.charge_node()?;
        let reservation = self.prepare_undo::<Included<F, K>, _>(&mut edit)?;
        let target = at(&mut self.value);
        edit.policy.set(target, edit.target_capacity, 1)?;
        if let Some(reservation) = reservation {
            let inserted_key = copy_key(&key)?;
            let commit = edit.policy.retirement(&key)?;
            let inserted = edit.policy.retirement(&inserted_key)?;
            let lookup = edit.policy.add(1, key_bytes)?;
            let rollback = edit.policy.add(
                1,
                edit.policy
                    .add(lookup, edit.policy.add(commit, inserted)?)?,
            )?;
            let restore = reservation.write(Included { at, key });
            edit.policy.lookup(key_bytes)?;
            target.insert(inserted_key);
            self.undo.push(Undo {
                restore,
                commit: edit.policy.debt(commit),
                rollback: edit.policy.debt(rollback),
            });
        } else {
            edit.policy.lookup(key_bytes)?;
            target.insert(key);
        }
        Ok(())
    }
}
