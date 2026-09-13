use crate::check::types::materialize::Materializer;

use super::{Trait, TraitSet};
use crate::check::types::materialize::Producer;

pub(super) trait Key: Copy {
    const RETIREMENT_WORK: usize;

    fn compare<M: Materializer>(
        &self,
        other: &Self,
        meter: &M,
    ) -> Result<std::cmp::Ordering, M::Error>;
}

impl Key for u32 {
    const RETIREMENT_WORK: usize = 1;

    fn compare<M: Materializer>(
        &self,
        other: &Self,
        meter: &M,
    ) -> Result<std::cmp::Ordering, M::Error> {
        meter.work(1)?;
        Ok(self.cmp(other))
    }
}

pub(super) struct Ordered<T> {
    pub(super) items: Vec<T>,
    capacity: u64,
}

impl<T: Key> Ordered<T> {
    pub(super) fn new() -> Self {
        Self {
            items: Vec::new(),
            capacity: 0,
        }
    }

    pub(super) fn insert<M: Producer>(&mut self, value: T, meter: &M) -> Result<bool, M::Error> {
        let mut low = 0;
        let mut high = self.items.len();
        while low < high {
            meter.work(1)?;
            let middle = low + (high - low) / 2;
            match self.items[middle].compare(&value, meter)? {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Equal => return Ok(false),
                std::cmp::Ordering::Greater => high = middle,
            }
        }
        meter.work(1)?;
        meter.nodes(1)?;
        meter.grow(&mut self.items, &mut self.capacity, 1)?;
        meter.prepay_retirement(T::RETIREMENT_WORK)?;
        meter.work(self.items.len() - low)?;
        meter.poll()?;
        self.items.insert(low, value);
        Ok(true)
    }

    pub(super) fn equal<M: Materializer>(&self, other: &Self, meter: &M) -> Result<bool, M::Error> {
        meter.work(1)?;
        if self.items.len() != other.items.len() {
            return Ok(false);
        }
        for (left, right) in self.items.iter().zip(&other.items) {
            meter.work(1)?;
            if left.compare(right, meter)? != std::cmp::Ordering::Equal {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(3)?;
        for _ in &self.items {
            meter.work(T::RETIREMENT_WORK)?;
        }
        meter.poll()
    }
}

pub(super) struct Formula {
    pub(super) never: bool,
    pub(super) params: Ordered<u32>,
}

impl Formula {
    pub(super) fn new<M: Producer>(never: bool, meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(5)?;
        Ok(Self {
            never,
            params: Ordered::new(),
        })
    }

    pub(super) fn param<M: Producer>(index: u32, meter: &M) -> Result<Self, M::Error> {
        let mut formula = Self::new(false, meter)?;
        formula.params.insert(index, meter)?;
        Ok(formula)
    }

    pub(super) fn and<M: Producer>(mut self, other: Self, meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        if self.never {
            other.prepare_drop(meter)?;
            return Ok(self);
        }
        if other.never {
            self.prepare_drop(meter)?;
            return Ok(other);
        }
        for index in &other.params.items {
            meter.work(1)?;
            self.params.insert(*index, meter)?;
        }
        other.prepare_drop(meter)?;
        Ok(self)
    }

    pub(super) fn holds<M: Materializer>(
        &self,
        wanted: Trait,
        bounds: &[TraitSet],
        meter: &M,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        if self.never {
            return Ok(false);
        }
        for index in &self.params.items {
            meter.work(2)?;
            let Some(bound) = bounds.get(*index as usize) else {
                return Ok(false);
            };
            if !bound.contains_with(&wanted, meter)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn equal<M: Materializer>(&self, other: &Self, meter: &M) -> Result<bool, M::Error> {
        meter.work(1)?;
        if self.never != other.never {
            return Ok(false);
        }
        self.params.equal(&other.params, meter)
    }

    pub(super) fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(2)?;
        self.params.prepare_drop(meter)
    }
}
