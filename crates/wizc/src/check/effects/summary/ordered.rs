use std::cmp::Ordering;
use std::fmt;
use std::slice;

use crate::check::effects::set::sorted_union;
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use wizir::ids::FnId;

use super::{CaptureOrigin, EffectSource};
use crate::foreign::evidence::EvidenceEntry;

macro_rules! controlled {
    ($ty:ty, $compare:ident) => {
        impl OrderedSet<$ty> {
            pub(crate) fn insert_in(
                &mut self,
                budget: &dyn Budget,
                value: $ty,
            ) -> Result<bool, CompilerError> {
                self.insert_with(&Controlled(budget), value, $compare)
            }
        }
    };
}

pub struct OrderedSet<T> {
    values: Vec<T>,
    capacity: u64,
}

impl<T> OrderedSet<T> {
    pub fn new() -> Self {
        ordinary(Self::new_with(&Ordinary))
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
    pub fn len(&self) -> usize {
        self.values.len()
    }
    pub fn iter(&self) -> slice::Iter<'_, T> {
        self.values.iter()
    }
    pub(in crate::check) fn as_slice(&self) -> &[T] {
        &self.values
    }

    pub(in crate::check) fn new_in(budget: &dyn Budget) -> Result<Self, CompilerError> {
        Self::new_with(&Controlled(budget))
    }

    pub(super) fn new_with<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(2)?;
        Ok(Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    pub(crate) fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        let work = self.retirement_work_with(&Controlled(budget))?;
        u64::try_from(work).map_err(|_| budget.overflow_error())
    }

    pub(super) fn retirement_work_with<M: Materializer>(
        &self,
        meter: &M,
    ) -> Result<usize, M::Error> {
        meter.work(2)?;
        meter.work(self.values.len())?;
        meter.poll()?;
        meter.add(2, self.values.len())
    }
}

impl<T: Copy + Ord> OrderedSet<T> {
    pub fn insert(&mut self, value: T) -> bool {
        ordinary(self.insert_with(&Ordinary, value, scalar_compare))
    }

    pub fn contains(&self, value: &T) -> bool {
        ordinary(self.contains_with(&Ordinary, value, scalar_compare))
    }

    pub(super) fn copy_with<M: Producer>(&self, meter: &M) -> Result<Self, M::Error> {
        let mut copied = Self::new_with(meter)?;
        meter.grow(&mut copied.values, &mut copied.capacity, self.values.len())?;
        for index in 0..self.values.len() {
            meter.work(1)?;
            meter.nodes(1)?;
            meter.prepay_retirement(1)?;
            copied.values.push(self.values[index]);
        }
        meter.poll()?;
        Ok(copied)
    }

    pub(super) fn insert_with<M: Producer>(
        &mut self,
        meter: &M,
        value: T,
        compare: impl Fn(&M, &T, &T) -> Result<Ordering, M::Error>,
    ) -> Result<bool, M::Error> {
        let Err(index) = self.position(meter, &value, compare)? else {
            meter.poll()?;
            return Ok(false);
        };
        meter.work(1)?;
        meter.nodes(1)?;
        meter.grow(&mut self.values, &mut self.capacity, 1)?;
        meter.work(self.values.len() - index)?;
        meter.prepay_retirement(1)?;
        self.values.insert(index, value);
        Ok(true)
    }

    pub(super) fn equal_with<M: Materializer>(
        &self,
        meter: &M,
        other: &Self,
        compare: impl Fn(&M, &T, &T) -> Result<Ordering, M::Error>,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        if self.values.len() != other.values.len() {
            meter.poll()?;
            return Ok(false);
        }
        for index in 0..self.values.len() {
            meter.work(1)?;
            if compare(meter, &self.values[index], &other.values[index])? != Ordering::Equal {
                meter.poll()?;
                return Ok(false);
            }
        }
        meter.poll()?;
        Ok(true)
    }

    pub(super) fn extend_with<M: Producer>(
        &mut self,
        meter: &M,
        other: &Self,
        compare: impl Fn(&M, &T, &T) -> Result<Ordering, M::Error> + Copy,
    ) -> Result<bool, M::Error> {
        let mut count = 0;
        union(meter, &self.values, &other.values, compare, |_| {
            count = meter.add(count, 1)?;
            Ok(())
        })?;
        meter.work(1)?;
        if count == self.values.len() {
            meter.poll()?;
            return Ok(false);
        }
        let mut next = Self::new_with(meter)?;
        meter.grow(&mut next.values, &mut next.capacity, count)?;
        union(meter, &self.values, &other.values, compare, |value| {
            meter.work(1)?;
            meter.nodes(1)?;
            meter.prepay_retirement(1)?;
            next.values.push(*value);
            Ok(())
        })?;
        meter.work(self.retirement_work_with(meter)?)?;
        meter.work(1)?;
        meter.poll()?;
        *self = next;
        Ok(true)
    }

    fn contains_with<M: Materializer>(
        &self,
        meter: &M,
        value: &T,
        compare: impl Fn(&M, &T, &T) -> Result<Ordering, M::Error>,
    ) -> Result<bool, M::Error> {
        let result = self.position(meter, value, compare)?.is_ok();
        meter.poll()?;
        Ok(result)
    }

    fn position<M: Materializer>(
        &self,
        meter: &M,
        value: &T,
        compare: impl Fn(&M, &T, &T) -> Result<Ordering, M::Error>,
    ) -> Result<Result<usize, usize>, M::Error> {
        let (mut low, mut high) = (0, self.values.len());
        while low < high {
            meter.work(1)?;
            let middle = low + (high - low) / 2;
            match compare(meter, &self.values[middle], value)? {
                Ordering::Less => low = middle + 1,
                Ordering::Equal => return Ok(Ok(middle)),
                Ordering::Greater => high = middle,
            }
        }
        Ok(Err(low))
    }
}

impl<T> Default for OrderedSet<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy + Ord> Clone for OrderedSet<T> {
    fn clone(&self) -> Self {
        ordinary(self.copy_with(&Ordinary))
    }
}

impl<T: Copy + Ord> PartialEq for OrderedSet<T> {
    fn eq(&self, other: &Self) -> bool {
        ordinary(self.equal_with(&Ordinary, other, scalar_compare))
    }
}

impl<T: Copy + Ord> Eq for OrderedSet<T> {}

impl<T: fmt::Debug> fmt::Debug for OrderedSet<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_set().entries(&self.values).finish()
    }
}

impl<T: Copy + Ord> FromIterator<T> for OrderedSet<T> {
    fn from_iter<I: IntoIterator<Item = T>>(values: I) -> Self {
        let mut set = Self::new();
        set.extend(values);
        set
    }
}

impl<T: Copy + Ord> Extend<T> for OrderedSet<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, values: I) {
        for value in values {
            self.insert(value);
        }
    }
}

impl<T> IntoIterator for OrderedSet<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.values.into_iter()
    }
}

impl<'set, T> IntoIterator for &'set OrderedSet<T> {
    type Item = &'set T;
    type IntoIter = slice::Iter<'set, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T: Copy + Ord, const N: usize> From<[T; N]> for OrderedSet<T> {
    fn from(values: [T; N]) -> Self {
        values.into_iter().collect()
    }
}

controlled!(u32, scalar_compare);

impl OrderedSet<u32> {
    pub(in crate::check) fn contains_in(
        &self,
        budget: &dyn Budget,
        value: u32,
    ) -> Result<bool, CompilerError> {
        self.contains_with(&Controlled(budget), &value, scalar_compare)
    }
}

controlled!(FnId, scalar_compare);

controlled!(CaptureOrigin, origin_compare);

controlled!(EvidenceEntry, scalar_compare);

controlled!(EffectSource, scalar_compare);

impl OrderedSet<EffectSource> {
    pub(in crate::check) fn extend_in(
        &mut self,
        budget: &dyn Budget,
        other: &Self,
    ) -> Result<bool, CompilerError> {
        self.extend_with(&Controlled(budget), other, scalar_compare)
    }

    pub(in crate::check) fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        self.copy_with(&Controlled(budget))
    }
}

pub(super) fn scalar_compare<M: Materializer, T: Ord>(
    meter: &M,
    left: &T,
    right: &T,
) -> Result<Ordering, M::Error> {
    meter.work(1)?;
    Ok(left.cmp(right))
}

#[cfg_attr(
    not(target_family = "wasm"),
    expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "a sort hands its comparison references"
    )
)]
pub(super) fn origin_compare<M: Materializer>(
    meter: &M,
    left: &CaptureOrigin,
    right: &CaptureOrigin,
) -> Result<Ordering, M::Error> {
    meter.work(1)?;
    match left.effect.cmp(&right.effect) {
        Ordering::Equal => {
            meter.work(1)?;
            Ok(left.provenance.cmp(&right.provenance))
        }
        order => Ok(order),
    }
}

fn union<T, M: Materializer>(
    meter: &M,
    left: &[T],
    right: &[T],
    compare: impl Fn(&M, &T, &T) -> Result<Ordering, M::Error>,
    emit: impl FnMut(&T) -> Result<(), M::Error>,
) -> Result<(), M::Error> {
    sorted_union(
        meter,
        left,
        right,
        |meter, left, right| {
            meter.work(2)?;
            compare(meter, left, right)
        },
        emit,
    )
}
