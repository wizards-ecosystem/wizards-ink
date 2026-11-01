use std::fmt;
use std::iter::FusedIterator;

use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::BehaviorFacet;

const ALL: [BehaviorFacet; 5] = [
    BehaviorFacet::State,
    BehaviorFacet::Suspend,
    BehaviorFacet::Nondeterministic,
    BehaviorFacet::Terminate,
    BehaviorFacet::Nonportable,
];

#[derive(PartialEq, Eq)]
pub struct FacetSet {
    bits: u8,
}

impl FacetSet {
    pub const fn new() -> Self {
        Self { bits: 0 }
    }
    pub fn len(&self) -> usize {
        self.bits.count_ones() as usize
    }
    pub fn is_empty(&self) -> bool {
        self.bits == 0
    }
    pub fn iter(&self) -> Iter {
        Iter { bits: self.bits }
    }
    pub fn contains(&self, value: &BehaviorFacet) -> bool {
        ordinary(self.contains_for(&Ordinary, value))
    }
    pub fn insert(&mut self, value: BehaviorFacet) -> bool {
        ordinary(self.insert_for(&Ordinary, value))
    }

    pub(in crate::check::effects) fn insert_in(
        &mut self,
        budget: &dyn Budget,
        value: BehaviorFacet,
    ) -> Result<bool, CompilerError> {
        self.insert_for(&Controlled(budget), value)
    }
    pub(in crate::check::effects) fn contains_in(
        &self,
        budget: &dyn Budget,
        value: &BehaviorFacet,
    ) -> Result<bool, CompilerError> {
        self.contains_for(&Controlled(budget), value)
    }

    pub(super) fn new_for<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        Ok(Self { bits: 0 })
    }
    pub(super) fn contains_for<M: Materializer>(
        &self,
        meter: &M,
        value: &BehaviorFacet,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        let contains = self.bits & bit(*value) != 0;
        meter.poll()?;
        Ok(contains)
    }
    pub(super) fn insert_for<M: Producer>(
        &mut self,
        meter: &M,
        value: BehaviorFacet,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        let bit = bit(value);
        if self.bits & bit != 0 {
            meter.poll()?;
            return Ok(false);
        }
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        self.bits |= bit;
        Ok(true)
    }
    pub(super) fn copy_for<M: Producer>(&self, meter: &M) -> Result<Self, M::Error> {
        let mut copied = Self::new_for(meter)?;
        for value in self {
            meter.work(2)?;
            meter.nodes(1)?;
            meter.prepay_retirement(1)?;
            copied.bits |= bit(*value);
        }
        meter.poll()?;
        Ok(copied)
    }
    pub(super) fn extend_for<M: Producer>(
        &mut self,
        meter: &M,
        other: &Self,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        let mut bits = other.bits;
        let mut added = 0;
        while bits != 0 {
            meter.work(1)?;
            let index = bits.trailing_zeros() as usize;
            meter.work(1)?;
            let candidate = bit(ALL[index]);
            if self.bits & candidate == 0 {
                meter.nodes(1)?;
                meter.prepay_retirement(1)?;
                added |= candidate;
            } else {
                meter.poll()?;
            }
            bits &= bits - 1;
        }
        meter.poll()?;
        self.bits |= added;
        Ok(added != 0)
    }
    pub(super) fn equal_for<M: Materializer>(
        &self,
        meter: &M,
        other: &Self,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        let equal = self.bits == other.bits;
        meter.poll()?;
        Ok(equal)
    }
    pub(super) fn retirement_work_for<M: Materializer>(
        &self,
        meter: &M,
    ) -> Result<usize, M::Error> {
        meter.work(1)?;
        let count = self.len();
        meter.work(count)?;
        meter.poll()?;
        meter.add(1, count)
    }
}

impl Default for FacetSet {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for FacetSet {
    fn clone(&self) -> Self {
        ordinary(self.copy_for(&Ordinary))
    }
}

impl fmt::Debug for FacetSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_set().entries(self.iter()).finish()
    }
}

impl FromIterator<BehaviorFacet> for FacetSet {
    fn from_iter<I: IntoIterator<Item = BehaviorFacet>>(values: I) -> Self {
        let mut set = Self::new();
        set.extend(values);
        set
    }
}

impl Extend<BehaviorFacet> for FacetSet {
    fn extend<I: IntoIterator<Item = BehaviorFacet>>(&mut self, values: I) {
        for value in values {
            self.insert(value);
        }
    }
}

impl IntoIterator for &FacetSet {
    type Item = &'static BehaviorFacet;
    type IntoIter = Iter;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for FacetSet {
    type Item = BehaviorFacet;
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
    type Item = &'static BehaviorFacet;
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

impl<const N: usize> From<[BehaviorFacet; N]> for FacetSet {
    fn from(values: [BehaviorFacet; N]) -> Self {
        values.into_iter().collect()
    }
}

fn bit(value: BehaviorFacet) -> u8 {
    1 << value as u8
}
