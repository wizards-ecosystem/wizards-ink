use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::fmt;
use std::hash::Hash;

use super::Ty;
use super::unify::OwnedPair;
use super::walk::{Build, PrepaidTy, Print};
use crate::compiler_control::allocation::prepare_box;
use crate::compiler_control::materialize::{self, Budget, RetirementPermit};
use crate::compiler_control::{CompilerError, LOGICAL_SLOT_BYTES, logical_capacity_growth};

#[must_use]
pub(in crate::check) struct PrepaidText(String);

impl PrepaidText {
    pub(super) fn empty<M: Producer>(materializer: &M) -> Result<Self, M::Error> {
        materializer.prepay_retirement(1)?;
        Ok(Self(String::new()))
    }

    pub(super) fn formatted<M: Producer>(
        materializer: &M,
        arguments: fmt::Arguments<'_>,
    ) -> Result<Self, M::Error> {
        materializer.format_prepaid(arguments)
    }

    pub(super) fn as_mut(&mut self) -> &mut String {
        &mut self.0
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }

    pub(super) fn from_permit(permit: RetirementPermit) -> Self {
        Self(permit.create(String::new).into_inner())
    }

    pub(super) fn into_inner(self) -> String {
        self.0
    }

    pub(super) fn retire_with<M: Materializer, R>(
        self,
        materializer: &M,
        use_text: impl FnOnce(&str) -> Result<R, M::Error>,
    ) -> Result<R, M::Error> {
        let result = use_text(&self.0);
        self.finish(materializer, result)
    }

    pub(in crate::check) fn retire_in<R>(
        self,
        budget: &dyn Budget,
        use_text: impl FnOnce(&str) -> Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        self.retire_with(&Controlled(budget), use_text)
    }

    pub(super) fn finish<M: Materializer, R>(
        self,
        materializer: &M,
        result: Result<R, M::Error>,
    ) -> Result<R, M::Error> {
        match result {
            Ok(result) => {
                let retirement = (|| {
                    materializer.poll()?;
                    materializer.work(1)?;
                    materializer.poll()
                })();
                drop(self);
                retirement?;
                Ok(result)
            }
            Err(error) => {
                let stopped = materializer.poll();
                drop(self);
                stopped?;
                Err(error)
            }
        }
    }
}

pub(in crate::check) trait Materializer {
    type Error;

    fn work(&self, count: usize) -> Result<(), Self::Error>;
    fn nodes(&self, count: usize) -> Result<(), Self::Error>;
    fn slot(&self) -> Result<(), Self::Error>;
    fn poll(&self) -> Result<(), Self::Error>;
    fn index(&self, value: usize) -> Result<u32, Self::Error>;
    fn add(&self, left: usize, right: usize) -> Result<usize, Self::Error>;
    fn sort(&self, items: usize, key_bytes: usize) -> Result<(), Self::Error>;
    fn text_eq(&self, left: &str, right: &str) -> Result<bool, Self::Error>;
    fn grow<T>(
        &self,
        values: &mut Vec<T>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error>;
    fn grow_map<K: Eq + Hash, V>(
        &self,
        values: &mut HashMap<K, V>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error>;
    fn grow_set<T: Eq + Hash>(
        &self,
        values: &mut HashSet<T>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error>;
    fn append(
        &self,
        output: &mut String,
        capacity: &mut u64,
        text: &str,
    ) -> Result<(), Self::Error>;
}

pub(in crate::check) trait Producer: Materializer {
    fn prepay_retirement(&self, work: usize) -> Result<(), Self::Error>;
    fn format_prepaid(&self, arguments: fmt::Arguments<'_>) -> Result<PrepaidText, Self::Error>;
    fn box_prepaid_ty(&self, value: PrepaidTy) -> Result<Box<Ty>, Self::Error>;
}

mod workspace_entry {
    pub(in crate::check::types) trait Sealed {}
}

pub(super) trait WorkspaceEntry: workspace_entry::Sealed {}

impl workspace_entry::Sealed for PrepaidTy {}
impl WorkspaceEntry for PrepaidTy {}

impl workspace_entry::Sealed for &Ty {}
impl WorkspaceEntry for &Ty {}

impl workspace_entry::Sealed for (&Ty, &Ty) {}
impl WorkspaceEntry for (&Ty, &Ty) {}

impl workspace_entry::Sealed for Build<'_> {}
impl WorkspaceEntry for Build<'_> {}

impl workspace_entry::Sealed for Print<'_> {}
impl WorkspaceEntry for Print<'_> {}

impl workspace_entry::Sealed for OwnedPair {}
impl WorkspaceEntry for OwnedPair {}

#[cfg(test)]
impl workspace_entry::Sealed for u32 {}
#[cfg(test)]
impl WorkspaceEntry for u32 {}

#[must_use]
pub(super) struct PrepaidWorkspace<T: WorkspaceEntry> {
    values: Vec<T>,
    capacity: u64,
}

impl<T: WorkspaceEntry> PrepaidWorkspace<T> {
    pub(super) fn new_for<M: Producer>(materializer: &M) -> Result<Self, M::Error> {
        materializer.nodes(1)?;
        materializer.prepay_retirement(1)?;
        Ok(Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.values.len()
    }

    pub(super) fn pop<M: Materializer>(&mut self, materializer: &M) -> Result<Option<T>, M::Error> {
        if self.values.is_empty() {
            return Ok(None);
        }
        materializer.work(1)?;
        materializer.poll()?;
        Ok(self.values.pop())
    }

    pub(super) fn frame<M: Producer>(
        &mut self,
        materializer: &M,
        make: impl FnOnce() -> T,
    ) -> Result<(), M::Error> {
        materializer.nodes(1)?;
        self.push_with(materializer, make)
    }

    pub(super) fn push_with<M: Producer>(
        &mut self,
        materializer: &M,
        make: impl FnOnce() -> T,
    ) -> Result<(), M::Error> {
        materializer.grow(&mut self.values, &mut self.capacity, 1)?;
        materializer.prepay_retirement(1)?;
        self.values.push(make());
        Ok(())
    }

    pub(super) fn finish<M: Materializer, R: Copy>(
        self,
        materializer: &M,
        result: Result<R, M::Error>,
    ) -> Result<R, M::Error> {
        self.finish_inner(materializer, result)
    }

    pub(super) fn finish_prepaid_ty<M: Materializer>(
        self,
        materializer: &M,
        result: Result<PrepaidTy, M::Error>,
    ) -> Result<PrepaidTy, M::Error> {
        self.finish_inner(materializer, result)
    }

    pub(super) fn finish_prepaid_text<M: Materializer>(
        self,
        materializer: &M,
        result: Result<PrepaidText, M::Error>,
    ) -> Result<PrepaidText, M::Error> {
        self.finish_inner(materializer, result)
    }

    fn finish_inner<M: Materializer, R>(
        self,
        materializer: &M,
        result: Result<R, M::Error>,
    ) -> Result<R, M::Error> {
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                let stopped = materializer.poll();
                drop(self);
                stopped?;
                return Err(error);
            }
        };
        let retirement = (|| {
            materializer.poll()?;
            materializer.work(1)?;
            materializer.work(self.values.len())?;
            materializer.poll()
        })();
        drop(self);
        retirement?;
        Ok(result)
    }
}

impl PrepaidWorkspace<PrepaidTy> {
    pub(super) fn push_prepaid_ty<M: Materializer>(
        &mut self,
        materializer: &M,
        value: PrepaidTy,
    ) -> Result<(), M::Error> {
        materializer.grow(&mut self.values, &mut self.capacity, 1)?;
        self.values.push(value);
        Ok(())
    }

    pub(super) fn drain_from<'a, M: Materializer>(
        &'a mut self,
        materializer: &M,
        start: usize,
    ) -> Result<std::vec::Drain<'a, PrepaidTy>, M::Error> {
        let count = self
            .values
            .len()
            .checked_sub(start)
            .expect("a completed type range");
        materializer.work(count)?;
        materializer.poll()?;
        Ok(self.values.drain(start..))
    }
}

pub(in crate::check) struct Controlled<'a>(pub(in crate::check) &'a dyn Budget);

impl Controlled<'_> {
    fn count(&self, count: usize) -> Result<u64, CompilerError> {
        u64::try_from(count).map_err(|_| self.0.overflow_error())
    }
}

impl Materializer for Controlled<'_> {
    type Error = CompilerError;

    fn work(&self, count: usize) -> Result<(), Self::Error> {
        self.0.work(self.count(count)?)
    }

    fn nodes(&self, count: usize) -> Result<(), Self::Error> {
        self.0.nodes(self.count(count)?)
    }

    fn slot(&self) -> Result<(), Self::Error> {
        self.0.storage(LOGICAL_SLOT_BYTES)
    }

    fn poll(&self) -> Result<(), Self::Error> {
        self.0.poll()
    }

    fn index(&self, value: usize) -> Result<u32, Self::Error> {
        u32::try_from(value).map_err(|_| self.0.overflow_error())
    }

    fn add(&self, left: usize, right: usize) -> Result<usize, Self::Error> {
        left.checked_add(right)
            .ok_or_else(|| self.0.overflow_error())
    }

    fn sort(&self, items: usize, key_bytes: usize) -> Result<(), Self::Error> {
        self.0.sort(self.count(items)?, self.count(key_bytes)?)
    }

    fn text_eq(&self, left: &str, right: &str) -> Result<bool, Self::Error> {
        materialize::text_eq(self.0, left, right)
    }

    fn grow<T>(
        &self,
        values: &mut Vec<T>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error> {
        let required = values
            .len()
            .checked_add(additional)
            .ok_or_else(|| self.0.overflow_error())?;
        materialize::reserve_vec(self.0, values, capacity, required)
    }

    fn grow_map<K: Eq + Hash, V>(
        &self,
        values: &mut HashMap<K, V>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error> {
        let required = self.add(values.len(), additional)?;
        materialize::reserve_map(self.0, values, capacity, required)
    }

    fn grow_set<T: Eq + Hash>(
        &self,
        values: &mut HashSet<T>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error> {
        let required = self.add(values.len(), additional)?;
        materialize::reserve_set(self.0, values, capacity, required)
    }

    fn append(
        &self,
        output: &mut String,
        capacity: &mut u64,
        text: &str,
    ) -> Result<(), Self::Error> {
        materialize::append_text(self.0, output, capacity, text)
    }
}

impl Producer for Controlled<'_> {
    fn prepay_retirement(&self, work: usize) -> Result<(), Self::Error> {
        self.0.admit_retirement(self.count(work)?)?;
        self.0.poll()
    }

    fn box_prepaid_ty(&self, value: PrepaidTy) -> Result<Box<Ty>, Self::Error> {
        self.prepay_retirement(1)?;
        self.slot()?;
        let reservation = prepare_box(self.0)?;
        Ok(reservation.write(value.transfer()))
    }

    fn format_prepaid(&self, arguments: fmt::Arguments<'_>) -> Result<PrepaidText, Self::Error> {
        self.prepay_retirement(1)?;
        materialize::format_text(self.0, arguments).map(PrepaidText)
    }
}

pub(in crate::check) struct Ordinary;

impl Materializer for Ordinary {
    type Error = Infallible;

    fn work(&self, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }

    fn nodes(&self, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }

    fn slot(&self) -> Result<(), Self::Error> {
        Ok(())
    }

    fn poll(&self) -> Result<(), Self::Error> {
        Ok(())
    }

    fn index(&self, value: usize) -> Result<u32, Self::Error> {
        Ok(u32::try_from(value).expect("a representable type variable"))
    }

    fn add(&self, left: usize, right: usize) -> Result<usize, Self::Error> {
        Ok(left
            .checked_add(right)
            .expect("a representable logical count"))
    }

    fn sort(&self, _: usize, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }

    fn text_eq(&self, left: &str, right: &str) -> Result<bool, Self::Error> {
        Ok(left == right)
    }

    fn grow<T>(
        &self,
        values: &mut Vec<T>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error> {
        let (next, additional) = ordinary_growth(values.len(), *capacity, additional);
        values.reserve(additional);
        *capacity = next;
        Ok(())
    }

    fn grow_map<K: Eq + Hash, V>(
        &self,
        values: &mut HashMap<K, V>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error> {
        let (next, additional) = ordinary_growth(values.len(), *capacity, additional);
        values.reserve(additional);
        *capacity = next;
        Ok(())
    }

    fn grow_set<T: Eq + Hash>(
        &self,
        values: &mut HashSet<T>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error> {
        let (next, additional) = ordinary_growth(values.len(), *capacity, additional);
        values.reserve(additional);
        *capacity = next;
        Ok(())
    }

    fn append(&self, output: &mut String, _: &mut u64, text: &str) -> Result<(), Self::Error> {
        output.push_str(text);
        Ok(())
    }
}

impl Producer for Ordinary {
    fn prepay_retirement(&self, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }

    fn box_prepaid_ty(&self, value: PrepaidTy) -> Result<Box<Ty>, Self::Error> {
        self.prepay_retirement(1)?;
        self.slot()?;
        let reservation = Box::<Ty>::new_uninit();
        Ok(Box::write(reservation, value.transfer()))
    }

    fn format_prepaid(&self, arguments: fmt::Arguments<'_>) -> Result<PrepaidText, Self::Error> {
        self.prepay_retirement(1)?;
        Ok(PrepaidText(fmt::format(arguments)))
    }
}

fn ordinary_growth(length: usize, capacity: u64, additional: usize) -> (u64, usize) {
    let required = length
        .checked_add(additional)
        .expect("a representable logical count");
    let required = u64::try_from(required).expect("a representable logical capacity");
    let next =
        logical_capacity_growth(capacity, required).expect("a representable logical capacity");
    let additional = usize::try_from(next)
        .expect("a representable collection capacity")
        .checked_sub(length)
        .expect("a coherent logical capacity");
    (next, additional)
}

pub(in crate::check) fn ordinary<T>(result: Result<T, Infallible>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => match error {},
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

    #[test]
    fn set_growth_shares_logical_capacity_and_preserves_members_on_refusal() {
        for (work, storage, succeeds) in [(4, 64, true), (3, 64, false), (4, 63, false)] {
            let budget = CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let meter = Controlled(&budget);
            let (mut left, mut right) = (HashSet::new(), HashSet::new());
            let (mut left_capacity, mut right_capacity) = (0, 0);
            for value in 0..4 {
                ordinary(Ordinary.grow_set(&mut left, &mut left_capacity, 1));
                meter.grow_set(&mut right, &mut right_capacity, 1).unwrap();
                left.insert(value);
                right.insert(value);
            }
            ordinary(Ordinary.grow_set(&mut left, &mut left_capacity, 1));
            left.insert(4);
            let result = meter.grow_set(&mut right, &mut right_capacity, 1);
            if succeeds {
                result.unwrap();
                right.insert(4);
                assert_eq!(left, right);
                assert_eq!((left_capacity, right_capacity), (8, 8));
                assert_eq!(
                    budget.usage(),
                    CompilerUsage {
                        work: 4,
                        storage: 64,
                        ..CompilerUsage::default()
                    }
                );
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
                assert_eq!(right.len(), 4);
                assert_eq!(right_capacity, 4);
                assert!(!right.contains(&4));
            }
        }
    }

    #[test]
    fn ordinary_and_controlled_carriers_share_growth_and_checked_addition() {
        let budget = CompilerControl::new(
            CompilerLimits {
                work: 8,
                storage: 128,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let controlled = Controlled(&budget);
        let (mut left, mut right) = (Vec::new(), Vec::new());
        let (mut left_capacity, mut right_capacity) = (0, 0);
        let (mut left_map, mut right_map) = (HashMap::new(), HashMap::new());
        let (mut left_map_capacity, mut right_map_capacity) = (0, 0);
        for value in 0..5 {
            ordinary(Ordinary.grow(&mut left, &mut left_capacity, 1));
            controlled.grow(&mut right, &mut right_capacity, 1).unwrap();
            left.push(value);
            right.push(value);
            ordinary(Ordinary.grow_map(&mut left_map, &mut left_map_capacity, 1));
            controlled
                .grow_map(&mut right_map, &mut right_map_capacity, 1)
                .unwrap();
            left_map.insert(value, value);
            right_map.insert(value, value);
        }
        assert_eq!(
            (
                left_capacity,
                right_capacity,
                left_map_capacity,
                right_map_capacity
            ),
            (8, 8, 8, 8)
        );
        assert_eq!(left, right);
        assert_eq!(left_map, right_map);
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work: 8,
                storage: 128,
                ..CompilerUsage::default()
            }
        );
        assert_eq!(controlled.add(2, 3).unwrap(), 5);
        assert!(matches!(
            controlled.add(usize::MAX, 1),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}
