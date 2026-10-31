use super::restore_slots::{MapStorage, RestoreCredit};
use super::retire::Retirement;
use std::collections::{HashMap, HashSet};
#[cfg(test)]
use std::convert::Infallible;
use std::hash::Hash;
#[cfg(test)]
use std::mem::MaybeUninit;

use crate::compiler_control::allocation::{self, BoxReservation};
use crate::compiler_control::materialize::{self, Budget};
use crate::compiler_control::{CompilerError, LOGICAL_SLOT_BYTES};

pub(super) trait Reservation<T> {
    fn write(self, value: T) -> Box<T>;
}

#[cfg(test)]
impl<T> Reservation<T> for Box<MaybeUninit<T>> {
    fn write(self, value: T) -> Box<T> {
        Self::write(self, value)
    }
}

impl<T> Reservation<T> for BoxReservation<T> {
    fn write(self, value: T) -> Box<T> {
        self.write(value)
    }
}

pub(super) trait Materializer {
    type Error;
    type Box<T>: Reservation<T>;

    fn work(&self, count: usize) -> Result<(), Self::Error>;
    fn record(&self) -> Result<(), Self::Error>;
    fn add(&self, left: u64, right: u64) -> Result<u64, Self::Error>;
    fn dispose(&self, work: u64) -> Result<(), Self::Error>;
    fn debt(&self, work: u64) -> Option<u64>;
    fn lookup(&self, bytes: u64) -> Result<(), Self::Error>;
    fn prepare_box<T>(&self) -> Result<Self::Box<T>, Self::Error>;
    fn grow<T>(
        &self,
        values: &mut Vec<T>,
        capacity: &mut u64,
        count: usize,
    ) -> Result<(), Self::Error>;
    fn map_insert<K: Eq + Hash, V>(
        &self,
        values: &mut HashMap<K, V>,
        storage: &MapStorage,
        new_entry: bool,
    ) -> Result<(), Self::Error>;
    fn map_remove<K: Eq + Hash, V>(
        &self,
        values: &mut HashMap<K, V>,
        storage: &MapStorage,
        journaled: bool,
    ) -> Result<Option<RestoreCredit>, Self::Error>;
    fn set<K: Eq + Hash>(
        &self,
        values: &mut HashSet<K>,
        capacity: &mut u64,
        count: usize,
    ) -> Result<(), Self::Error>;
}

pub(super) trait Measure<T>: Materializer {
    fn retirement(&self, value: &T) -> Result<u64, Self::Error>;
}

pub(super) struct Controlled<'a>(pub(super) &'a dyn Budget);

impl Controlled<'_> {
    fn required(&self, length: usize, count: usize) -> Result<usize, CompilerError> {
        length
            .checked_add(count)
            .ok_or_else(|| self.0.overflow_error())
    }
}

impl<T: Retirement> Measure<T> for Controlled<'_> {
    fn retirement(&self, value: &T) -> Result<u64, CompilerError> {
        value.retirement_work_in(self.0)
    }
}

impl Materializer for Controlled<'_> {
    type Error = CompilerError;
    type Box<T> = BoxReservation<T>;

    fn work(&self, count: usize) -> Result<(), Self::Error> {
        self.0
            .work(u64::try_from(count).map_err(|_| self.0.overflow_error())?)
    }

    fn record(&self) -> Result<(), Self::Error> {
        self.0.nodes(1)
    }

    fn add(&self, left: u64, right: u64) -> Result<u64, Self::Error> {
        left.checked_add(right)
            .ok_or_else(|| self.0.overflow_error())
    }
    fn dispose(&self, work: u64) -> Result<(), Self::Error> {
        self.0.work(work)
    }
    fn debt(&self, work: u64) -> Option<u64> {
        Some(work)
    }

    fn lookup(&self, bytes: u64) -> Result<(), Self::Error> {
        self.0.lookup(bytes)
    }

    fn prepare_box<T>(&self) -> Result<Self::Box<T>, Self::Error> {
        self.record()?;
        self.0.storage(LOGICAL_SLOT_BYTES)?;
        allocation::prepare_box(self.0)
    }

    fn grow<T>(
        &self,
        values: &mut Vec<T>,
        capacity: &mut u64,
        count: usize,
    ) -> Result<(), Self::Error> {
        let required = self.required(values.len(), count)?;
        materialize::reserve_vec(self.0, values, capacity, required)
    }

    fn map_insert<K: Eq + Hash, V>(
        &self,
        values: &mut HashMap<K, V>,
        storage: &MapStorage,
        new_entry: bool,
    ) -> Result<(), Self::Error> {
        storage.reserve_insert(self.0, values, new_entry)
    }
    fn map_remove<K: Eq + Hash, V>(
        &self,
        values: &mut HashMap<K, V>,
        storage: &MapStorage,
        journaled: bool,
    ) -> Result<Option<RestoreCredit>, Self::Error> {
        if journaled {
            storage.prepare_remove(self.0, values).map(Some)
        } else {
            storage.reserve_existing(self.0, values)?;
            Ok(None)
        }
    }
    fn set<K: Eq + Hash>(
        &self,
        values: &mut HashSet<K>,
        capacity: &mut u64,
        count: usize,
    ) -> Result<(), Self::Error> {
        let required = self.required(values.len(), count)?;
        materialize::reserve_set(self.0, values, capacity, required)
    }
}

#[cfg(test)]
pub(super) struct Ordinary;

#[cfg(test)]
impl<T> Measure<T> for Ordinary {
    fn retirement(&self, _: &T) -> Result<u64, Infallible> {
        Ok(0)
    }
}

#[cfg(test)]
impl Materializer for Ordinary {
    type Error = Infallible;
    type Box<T> = Box<MaybeUninit<T>>;

    fn work(&self, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }
    fn record(&self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn add(&self, _: u64, _: u64) -> Result<u64, Self::Error> {
        Ok(0)
    }
    fn dispose(&self, _: u64) -> Result<(), Self::Error> {
        Ok(())
    }
    fn debt(&self, _: u64) -> Option<u64> {
        None
    }

    fn lookup(&self, _: u64) -> Result<(), Self::Error> {
        Ok(())
    }
    fn prepare_box<T>(&self) -> Result<Self::Box<T>, Self::Error> {
        Ok(Box::new_uninit())
    }
    fn grow<T>(&self, values: &mut Vec<T>, _: &mut u64, count: usize) -> Result<(), Self::Error> {
        values.reserve(count);
        Ok(())
    }
    fn map_insert<K: Eq + Hash, V>(
        &self,
        values: &mut HashMap<K, V>,
        _: &MapStorage,
        new_entry: bool,
    ) -> Result<(), Self::Error> {
        values.reserve(usize::from(new_entry));
        Ok(())
    }
    fn map_remove<K: Eq + Hash, V>(
        &self,
        _: &mut HashMap<K, V>,
        _: &MapStorage,
        _: bool,
    ) -> Result<Option<RestoreCredit>, Self::Error> {
        Ok(None)
    }
    fn set<K: Eq + Hash>(
        &self,
        values: &mut HashSet<K>,
        _: &mut u64,
        count: usize,
    ) -> Result<(), Self::Error> {
        values.reserve(count);
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn ordinary<T>(result: Result<T, Infallible>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => match error {},
    }
}
