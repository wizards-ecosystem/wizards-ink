use std::fmt;
use std::iter::FusedIterator;

use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{ALL, Trait};

#[derive(PartialEq, Eq, Hash, Default)]
pub struct TraitSet {
    bits: u8,
}

impl TraitSet {
    pub const fn new() -> Self {
        Self { bits: 0 }
    }

    pub fn len(&self) -> usize {
        self.bits.count_ones() as usize
    }

    pub fn is_empty(&self) -> bool {
        self.bits == 0
    }

    pub fn contains(&self, value: &Trait) -> bool {
        ordinary(self.contains_with(value, &Ordinary))
    }

    pub fn insert(&mut self, value: Trait) -> bool {
        ordinary(self.insert_with(value, &Ordinary))
    }

    pub fn iter(&self) -> Iter {
        Iter { bits: self.bits }
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&Trait) -> bool) {
        for value in self.iter() {
            if !keep(value) {
                self.bits &= !bit(*value);
            }
        }
    }

    pub(crate) fn new_in(budget: &dyn Budget) -> Result<Self, CompilerError> {
        Self::new_with(&Controlled(budget))
    }

    pub(crate) fn insert_in(
        &mut self,
        budget: &dyn Budget,
        value: Trait,
    ) -> Result<bool, CompilerError> {
        self.insert_with(value, &Controlled(budget))
    }

    pub(crate) fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        self.copy_with(&Controlled(budget))
    }

    pub(crate) fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let mut work = 1_u64;
        for _ in self {
            budget.work(1)?;
            work = work.checked_add(1).ok_or_else(|| budget.overflow_error())?;
        }
        Ok(work)
    }

    pub(in crate::check) fn contains_with<M: Materializer>(
        &self,
        value: &Trait,
        meter: &M,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        Ok(self.bits & bit(*value) != 0)
    }

    pub(in crate::check) fn copy_with<M: Producer>(&self, meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        for _ in self {
            meter.work(2)?;
            meter.nodes(1)?;
            meter.prepay_retirement(1)?;
        }
        meter.poll()?;
        Ok(Self { bits: self.bits })
    }

    pub(in crate::check) fn prepare_drop<M: Materializer>(
        &self,
        meter: &M,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.work(self.len())?;
        meter.poll()
    }

    fn insert_with<M: Producer>(&mut self, value: Trait, meter: &M) -> Result<bool, M::Error> {
        meter.work(1)?;
        let bit = bit(value);
        if self.bits & bit != 0 {
            return Ok(false);
        }
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        meter.poll()?;
        self.bits |= bit;
        Ok(true)
    }

    fn new_with<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        Ok(Self::new())
    }
}

impl Clone for TraitSet {
    fn clone(&self) -> Self {
        ordinary(self.copy_with(&Ordinary))
    }
}

impl fmt::Debug for TraitSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_set().entries(self.iter()).finish()
    }
}

impl PartialOrd for TraitSet {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TraitSet {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.iter().cmp(other.iter())
    }
}

impl FromIterator<Trait> for TraitSet {
    fn from_iter<T: IntoIterator<Item = Trait>>(iter: T) -> Self {
        let mut set = Self::new();
        set.extend(iter);
        set
    }
}

impl Extend<Trait> for TraitSet {
    fn extend<T: IntoIterator<Item = Trait>>(&mut self, iter: T) {
        for value in iter {
            self.insert(value);
        }
    }
}

impl<'value> Extend<&'value Trait> for TraitSet {
    fn extend<T: IntoIterator<Item = &'value Trait>>(&mut self, iter: T) {
        self.extend(iter.into_iter().copied());
    }
}

impl IntoIterator for &TraitSet {
    type Item = &'static Trait;
    type IntoIter = Iter;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for TraitSet {
    type Item = Trait;
    type IntoIter = std::iter::Copied<Iter>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter().copied()
    }
}

#[derive(Debug)]
pub struct Iter {
    bits: u8,
}

impl Iterator for Iter {
    type Item = &'static Trait;

    fn next(&mut self) -> Option<Self::Item> {
        if self.bits == 0 {
            return None;
        }
        let index = self.bits.trailing_zeros() as usize;
        self.bits &= self.bits - 1;
        Some(&ALL[index])
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }
}

impl DoubleEndedIterator for Iter {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.bits == 0 {
            return None;
        }
        let index = 7 - self.bits.leading_zeros() as usize;
        self.bits &= !(1 << index);
        Some(&ALL[index])
    }
}

impl ExactSizeIterator for Iter {
    fn len(&self) -> usize {
        self.bits.count_ones() as usize
    }
}

impl FusedIterator for Iter {}

impl<const N: usize> From<[Trait; N]> for TraitSet {
    fn from(values: [Trait; N]) -> Self {
        values.into_iter().collect()
    }
}

pub(super) fn parse_with<M: Materializer>(
    name: &str,
    meter: &M,
) -> Result<Option<Trait>, M::Error> {
    meter.work(meter.add(1, name.len())?)?;
    Ok(match name {
        "Show" => Some(Trait::Show),
        "Eq" => Some(Trait::Eq),
        "Ord" => Some(Trait::Ord),
        "Hash" => Some(Trait::Hash),
        "Data" => Some(Trait::Data),
        "Transfer" => Some(Trait::Transfer),
        "Copy" => Some(Trait::Copy),
        _ => None,
    })
}

pub(super) fn close_with<M: Producer>(
    values: impl IntoIterator<Item = Trait>,
    meter: &M,
) -> Result<TraitSet, M::Error> {
    let mut output = TraitSet::new_with(meter)?;
    let mut pending = 0_u8;
    let mut values = values.into_iter();
    loop {
        meter.work(1)?;
        let Some(value) = values.next() else {
            break;
        };
        if output.insert_with(value, meter)? {
            meter.work(1)?;
            pending |= bit(value);
        }
    }
    while pending != 0 {
        meter.work(4)?;
        let index = pending.trailing_zeros() as usize;
        pending &= pending - 1;
        let value = ALL[index];
        for implied in value.implied() {
            meter.work(1)?;
            if output.insert_with(*implied, meter)? {
                meter.work(1)?;
                pending |= bit(*implied);
            }
        }
    }
    meter.poll()?;
    Ok(output)
}

fn bit(value: Trait) -> u8 {
    1 << value as u8
}

#[cfg(test)]
mod tests;
