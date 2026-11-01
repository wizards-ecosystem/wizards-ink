use std::cmp::Ordering;
use std::fmt;

use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::EffectId;

/// Nominal effect memberships, ordered by identity rather than rendered path.
pub struct EffectSet {
    pub(super) items: Vec<EffectId>,
    capacity: u64,
}

impl EffectSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn new_in(budget: &dyn Budget) -> Result<Self, CompilerError> {
        Self::new_with(&Controlled(budget))
    }

    pub(in crate::check) fn new_with<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.work(2)?;
        meter.nodes(1)?;
        meter.prepay_retirement(2)?;
        let output = Self {
            items: Vec::new(),
            capacity: 0,
        };
        meter.poll()?;
        Ok(output)
    }

    pub fn of(ids: impl IntoIterator<Item = EffectId>) -> Self {
        ordinary(Self::of_with(&Ordinary, ids))
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = EffectId> + DoubleEndedIterator + '_ {
        self.items.iter().copied()
    }

    pub fn insert(&mut self, id: EffectId) -> bool {
        ordinary(self.insert_with(&Ordinary, id))
    }

    pub(in crate::check) fn insert_in(
        &mut self,
        budget: &dyn Budget,
        id: EffectId,
    ) -> Result<bool, CompilerError> {
        self.insert_with(&Controlled(budget), id)
    }

    pub(in crate::check) fn insert_with<M: Producer>(
        &mut self,
        meter: &M,
        id: EffectId,
    ) -> Result<bool, M::Error> {
        let Err(index) = self.position(meter, id)? else {
            meter.poll()?;
            return Ok(false);
        };
        meter.work(1)?;
        meter.nodes(1)?;
        meter.grow(&mut self.items, &mut self.capacity, 1)?;
        meter.work(self.items.len() - index)?;
        meter.prepay_retirement(1)?;
        self.items.insert(index, id);
        Ok(true)
    }

    pub(super) fn append_ordered<M: Producer>(
        &mut self,
        meter: &M,
        id: EffectId,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.grow(&mut self.items, &mut self.capacity, 1)?;
        meter.prepay_retirement(1)?;
        self.items.push(id);
        Ok(())
    }

    pub fn contains(&self, id: EffectId) -> bool {
        ordinary(self.contains_with(&Ordinary, id))
    }

    pub(super) fn contains_in(
        &self,
        budget: &dyn Budget,
        id: EffectId,
    ) -> Result<bool, CompilerError> {
        self.contains_with(&Controlled(budget), id)
    }

    pub fn extend(&mut self, other: &Self) -> bool {
        ordinary(self.extend_with(&Ordinary, other))
    }

    pub(crate) fn extend_in(
        &mut self,
        budget: &dyn Budget,
        other: &Self,
    ) -> Result<bool, CompilerError> {
        self.extend_with(&Controlled(budget), other)
    }

    pub(super) fn extend_with<M: Producer>(
        &mut self,
        meter: &M,
        other: &Self,
    ) -> Result<bool, M::Error> {
        let mut count = 0;
        union(meter, &self.items, &other.items, |_| {
            count = meter.add(count, 1)?;
            Ok(())
        })?;
        meter.work(1)?;
        if count == self.items.len() {
            meter.poll()?;
            return Ok(false);
        }
        let mut next = Self::new_with(meter)?;
        meter.grow(&mut next.items, &mut next.capacity, count)?;
        union(meter, &self.items, &other.items, |id| {
            meter.work(1)?;
            meter.nodes(1)?;
            meter.prepay_retirement(1)?;
            next.items.push(*id);
            Ok(())
        })?;
        self.prepare_drop(meter)?;
        meter.work(1)?;
        meter.poll()?;
        *self = next;
        Ok(true)
    }

    pub(crate) fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        self.copy_with(&Controlled(budget))
    }

    pub(crate) fn retire_in(self, budget: &dyn Budget) -> Result<(), CompilerError> {
        let retirement = (|| {
            budget.poll()?;
            self.prepare_drop(&Controlled(budget))?;
            budget.poll()
        })();
        drop(self);
        retirement
    }

    pub(super) fn copy_with<M: Producer>(&self, meter: &M) -> Result<Self, M::Error> {
        let mut output = Self::new_with(meter)?;
        meter.grow(&mut output.items, &mut output.capacity, self.items.len())?;
        for index in 0..self.items.len() {
            meter.work(1)?;
            meter.nodes(1)?;
            meter.prepay_retirement(1)?;
            output.items.push(self.items[index]);
        }
        meter.poll()?;
        Ok(output)
    }

    pub(super) fn equal_in(
        &self,
        budget: &dyn Budget,
        other: &Self,
    ) -> Result<bool, CompilerError> {
        self.equal_with(&Controlled(budget), other)
    }

    pub(super) fn equal_with<M: Materializer>(
        &self,
        meter: &M,
        other: &Self,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        if self.items.len() != other.items.len() {
            meter.poll()?;
            return Ok(false);
        }
        for index in 0..self.items.len() {
            meter.work(2)?;
            if self.items[index] != other.items[index] {
                meter.poll()?;
                return Ok(false);
            }
        }
        meter.poll()?;
        Ok(true)
    }

    pub(super) fn retirement_work_with<M: Materializer>(
        &self,
        meter: &M,
    ) -> Result<usize, M::Error> {
        meter.work(2)?;
        meter.work(self.items.len())?;
        meter.add(2, self.items.len())
    }

    pub(in crate::check) fn prepare_drop<M: Materializer>(
        &self,
        meter: &M,
    ) -> Result<(), M::Error> {
        meter.work(self.retirement_work_with(meter)?)
    }

    fn of_with<M: Producer>(
        meter: &M,
        ids: impl IntoIterator<Item = EffectId>,
    ) -> Result<Self, M::Error> {
        let mut output = Self::new_with(meter)?;
        let mut ids = ids.into_iter();
        loop {
            meter.work(1)?;
            let Some(id) = ids.next() else { break };
            output.insert_with(meter, id)?;
        }
        meter.poll()?;
        Ok(output)
    }

    fn position<M: Materializer>(
        &self,
        meter: &M,
        id: EffectId,
    ) -> Result<Result<usize, usize>, M::Error> {
        let mut low = 0;
        let mut high = self.items.len();
        while low < high {
            meter.work(2)?;
            let middle = low + (high - low) / 2;
            match self.items[middle].cmp(&id) {
                Ordering::Less => low = middle + 1,
                Ordering::Equal => return Ok(Ok(middle)),
                Ordering::Greater => high = middle,
            }
        }
        Ok(Err(low))
    }

    fn contains_with<M: Materializer>(&self, meter: &M, id: EffectId) -> Result<bool, M::Error> {
        let found = self.position(meter, id)?.is_ok();
        meter.poll()?;
        Ok(found)
    }
}

impl Default for EffectSet {
    fn default() -> Self {
        ordinary(Self::new_with(&Ordinary))
    }
}

impl Clone for EffectSet {
    fn clone(&self) -> Self {
        ordinary(self.copy_with(&Ordinary))
    }
}

impl PartialEq for EffectSet {
    fn eq(&self, other: &Self) -> bool {
        ordinary(self.equal_with(&Ordinary, other))
    }
}

impl Eq for EffectSet {}

impl fmt::Debug for EffectSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct Members<'effect_id>(&'effect_id [EffectId]);
        impl fmt::Debug for Members<'_> {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.debug_set().entries(self.0).finish()
            }
        }
        formatter
            .debug_tuple("EffectSet")
            .field(&Members(&self.items))
            .finish()
    }
}

pub(super) fn sorted_union<T, M: Materializer>(
    meter: &M,
    left: &[T],
    right: &[T],
    compare: impl Fn(&M, &T, &T) -> Result<Ordering, M::Error>,
    mut emit: impl FnMut(&T) -> Result<(), M::Error>,
) -> Result<(), M::Error> {
    let (mut first, mut second) = (0, 0);
    while first < left.len() && second < right.len() {
        match compare(meter, &left[first], &right[second])? {
            Ordering::Less => {
                emit(&left[first])?;
                first += 1;
            }
            Ordering::Equal => {
                emit(&left[first])?;
                first += 1;
                second += 1;
            }
            Ordering::Greater => {
                emit(&right[second])?;
                second += 1;
            }
        }
    }
    for value in &left[first..] {
        meter.work(1)?;
        emit(value)?;
    }
    for value in &right[second..] {
        meter.work(1)?;
        emit(value)?;
    }
    Ok(())
}

fn union<M: Materializer>(
    meter: &M,
    left: &[EffectId],
    right: &[EffectId],
    emit: impl FnMut(&EffectId) -> Result<(), M::Error>,
) -> Result<(), M::Error> {
    sorted_union(
        meter,
        left,
        right,
        |meter, left, right| {
            meter.work(3)?;
            Ok(left.cmp(right))
        },
        emit,
    )
}

#[cfg(test)]
mod tests;
