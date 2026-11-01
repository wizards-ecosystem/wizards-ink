use std::fmt;

use crate::check::bit_iter::BitIter;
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

type Iter = BitIter<BehaviorFacet>;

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
        BitIter::new(self.bits, &ALL)
    }
    pub fn contains(&self, value: BehaviorFacet) -> bool {
        ordinary(self.contains_with(&Ordinary, value))
    }
    pub fn insert(&mut self, value: BehaviorFacet) -> bool {
        ordinary(self.insert_with(&Ordinary, value))
    }

    pub(in crate::check::effects) fn insert_in(
        &mut self,
        budget: &dyn Budget,
        value: BehaviorFacet,
    ) -> Result<bool, CompilerError> {
        self.insert_with(&Controlled(budget), value)
    }
    pub(in crate::check::effects) fn contains_in(
        &self,
        budget: &dyn Budget,
        value: BehaviorFacet,
    ) -> Result<bool, CompilerError> {
        self.contains_with(&Controlled(budget), value)
    }

    pub(super) fn new_with<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        Ok(Self { bits: 0 })
    }
    pub(super) fn contains_with<M: Materializer>(
        &self,
        meter: &M,
        value: BehaviorFacet,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        let contains = self.bits & bit(value) != 0;
        meter.poll()?;
        Ok(contains)
    }
    pub(super) fn insert_with<M: Producer>(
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
    pub(super) fn copy_with<M: Producer>(&self, meter: &M) -> Result<Self, M::Error> {
        let mut copied = Self::new_with(meter)?;
        for value in self {
            meter.work(2)?;
            meter.nodes(1)?;
            meter.prepay_retirement(1)?;
            copied.bits |= bit(*value);
        }
        meter.poll()?;
        Ok(copied)
    }
    pub(super) fn extend_with<M: Producer>(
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
    pub(super) fn equal_with<M: Materializer>(
        &self,
        meter: &M,
        other: &Self,
    ) -> Result<bool, M::Error> {
        meter.work(1)?;
        let equal = self.bits == other.bits;
        meter.poll()?;
        Ok(equal)
    }
    pub(super) fn retirement_work_with<M: Materializer>(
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
        ordinary(self.copy_with(&Ordinary))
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

impl<const N: usize> From<[BehaviorFacet; N]> for FacetSet {
    fn from(values: [BehaviorFacet; N]) -> Self {
        values.into_iter().collect()
    }
}

fn bit(value: BehaviorFacet) -> u8 {
    1 << value as u8
}
