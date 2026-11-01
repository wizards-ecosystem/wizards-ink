use std::cmp::Ordering;

use crate::check::transaction::retire;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{self};

pub(super) struct CanonicalCandidates<T: Copy> {
    values: Vec<T>,
    value_capacity: u64,
    order: Vec<usize>,
    order_capacity: u64,
}

impl<T: Copy> CanonicalCandidates<T> {
    pub(super) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(3)?;
        retire::admit(budget, 3, || Self {
            values: Vec::new(),
            value_capacity: 0,
            order: Vec::new(),
            order_capacity: 0,
        })
    }

    pub(super) fn push(&mut self, budget: &dyn Budget, value: T) -> Result<(), CompilerError> {
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        materialize::reserve_vec(budget, &mut self.values, &mut self.value_capacity, required)?;
        materialize::reserve_vec(budget, &mut self.order, &mut self.order_capacity, required)?;
        budget.nodes(2)?;
        let value = retire::admit(budget, 1, || value)?;
        let index = retire::admit(budget, 1, || self.values.len())?;
        self.values.push(value);
        self.order.push(index);
        Ok(())
    }

    pub(super) fn sort_by(
        &mut self,
        budget: &dyn Budget,
        mut compare: impl FnMut(T, T) -> Result<Ordering, CompilerError>,
    ) -> Result<(), CompilerError> {
        let values = &self.values;
        try_heap_sort(budget, &mut self.order, |left, right| {
            let ordering = compare(values[left], values[right])?;
            if ordering == Ordering::Equal {
                Ok(left.cmp(&right))
            } else {
                Ok(ordering)
            }
        })
    }

    pub(super) fn len(&self) -> usize {
        self.order.len()
    }

    pub(super) fn dedup_by(
        &mut self,
        budget: &dyn Budget,
        mut equal: impl FnMut(T, T) -> Result<bool, CompilerError>,
    ) -> Result<(), CompilerError> {
        let mut retained = 0usize;
        for index in 0..self.order.len() {
            budget.work(1)?;
            let source = self.order[index];
            let duplicate = if retained == 0 {
                false
            } else {
                equal(self.values[self.order[retained - 1]], self.values[source])?
            };
            if !duplicate {
                self.order[retained] = source;
                retained = retained
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
            }
        }
        let removed = self
            .order
            .len()
            .checked_sub(retained)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.work(u64::try_from(removed).map_err(|_| budget.overflow_error())?)?;
        budget.poll()?;
        self.order.truncate(retained);
        Ok(())
    }

    pub(super) fn get(&self, index: usize) -> Option<T> {
        self.order
            .get(index)
            .and_then(|source| self.values.get(*source))
            .copied()
    }

    pub(super) fn retirement_work(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(3)?;
        let entries = self
            .values
            .len()
            .checked_add(self.order.len())
            .ok_or_else(|| budget.overflow_error())?;
        let entries = u64::try_from(entries).map_err(|_| budget.overflow_error())?;
        budget.work(entries)?;
        entries
            .checked_add(3)
            .ok_or_else(|| budget.overflow_error())
    }

    pub(super) fn finish<R: Copy>(
        self,
        budget: &dyn Budget,
        result: Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        retire::finish(budget, self, result)
    }
}

impl<T: Copy> retire::Retirement for CanonicalCandidates<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        self.retirement_work(budget)
    }
}

fn try_heap_sort(
    budget: &dyn Budget,
    order: &mut [usize],
    mut compare: impl FnMut(usize, usize) -> Result<Ordering, CompilerError>,
) -> Result<(), CompilerError> {
    let mut start = order.len() / 2;
    while start != 0 {
        budget.work(1)?;
        start -= 1;
        sift_down(budget, order, start, order.len(), &mut compare)?;
    }

    let mut end = order.len();
    while end > 1 {
        budget.work(1)?;
        end -= 1;
        order.swap(0, end);
        sift_down(budget, order, 0, end, &mut compare)?;
    }
    budget.poll()
}

fn sift_down(
    budget: &dyn Budget,
    order: &mut [usize],
    mut root: usize,
    end: usize,
    compare: &mut impl FnMut(usize, usize) -> Result<Ordering, CompilerError>,
) -> Result<(), CompilerError> {
    loop {
        budget.work(1)?;
        let Some(left) = root.checked_mul(2).and_then(|root| root.checked_add(1)) else {
            return Err(budget.overflow_error());
        };
        if left >= end {
            break;
        }
        let right = left.checked_add(1).ok_or_else(|| budget.overflow_error())?;
        let child = if right < end {
            budget.work(1)?;
            if compare(order[left], order[right])? == Ordering::Less {
                right
            } else {
                left
            }
        } else {
            left
        };
        budget.work(1)?;
        if compare(order[root], order[child])? != Ordering::Less {
            break;
        }
        order.swap(root, child);
        root = child;
    }
    budget.poll()
}

#[cfg(test)]
mod tests;
