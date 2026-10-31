use crate::check::transaction::retire::{
    self, FixedRetirement, Publication, Retirement, TransferredVec, prepare_transfer,
};
use crate::compiler_control::materialize::Budget;
use crate::compiler_control::{CompilerError, logical_capacity_growth};
use crate::db::phase::scan::character;

use super::CheckResult;

pub(super) type BorrowedCandidates<'borrowed_candidate, T> =
    Scratch<BorrowedCandidate<'borrowed_candidate, T>>;

#[must_use = "finish the admitted scratch collection"]
pub(super) struct Scratch<T> {
    values: TransferredVec<T>,
}

impl<T: Retirement> Scratch<T> {
    pub(super) fn collect(
        budget: &dyn Budget,
        build: impl FnOnce(&mut Self) -> CheckResult<()>,
    ) -> CheckResult<Self> {
        let mut values = Self {
            values: TransferredVec::new(budget)?,
        };
        match build(&mut values) {
            Ok(()) => Ok(values),
            Err(error) => Err(values.reject(budget, error)),
        }
    }

    pub(super) fn with<R: Copy>(
        self,
        budget: &dyn Budget,
        use_values: impl FnOnce(&[T]) -> CheckResult<R>,
    ) -> CheckResult<R> {
        let result = use_values(self.values.as_slice());
        self.finish_in(budget, result)
    }

    pub(super) fn with_mut<R: Copy>(
        mut self,
        budget: &dyn Budget,
        use_values: impl FnOnce(&mut [T]) -> CheckResult<R>,
    ) -> CheckResult<R> {
        let result = use_values(self.values.as_mut_slice());
        self.finish_in(budget, result)
    }

    fn reject(self, budget: &dyn Budget, error: CompilerError) -> CompilerError {
        self.values.finish().reject_in(budget, error)
    }

    fn finish_in<R: Copy>(self, budget: &dyn Budget, result: CheckResult<R>) -> CheckResult<R> {
        self.values.finish().finish_in(budget, result)
    }
}

impl<T: Publication> Scratch<T> {
    pub(super) fn push_with(
        &mut self,
        budget: &dyn Budget,
        make: impl FnOnce() -> T,
    ) -> CheckResult<()> {
        self.values
            .try_push_with(budget, || prepare_transfer::<T>(budget)?.create(make))
    }
}

impl<'name, T: FixedRetirement + Retirement> Scratch<BorrowedCandidate<'name, T>> {
    pub(super) fn push_candidate(
        &mut self,
        budget: &dyn Budget,
        name: &'name str,
        rank: u8,
        payload: T,
    ) -> CheckResult<()> {
        self.push_with(budget, || BorrowedCandidate {
            name,
            rank,
            payload,
        })
    }

    pub(super) fn with_sorted<R: Copy>(
        mut self,
        budget: &dyn Budget,
        use_values: impl FnOnce(&[BorrowedCandidate<'name, T>]) -> CheckResult<R>,
    ) -> CheckResult<R> {
        let result = (|| {
            let mut bytes = 0u64;
            for candidate in self.values.as_slice() {
                budget.work(1)?;
                bytes = bytes
                    .checked_add(candidate.name.len() as u64)
                    .ok_or_else(|| budget.overflow_error())?;
            }
            budget.sort(self.values.as_slice().len() as u64, bytes)?;
            self.values.as_mut_slice().sort_unstable_by(|left, right| {
                left.name
                    .cmp(right.name)
                    .then_with(|| left.rank.cmp(&right.rank))
            });
            budget.poll()?;
            use_values(self.values.as_slice())
        })();
        self.finish_in(budget, result)
    }
}

#[derive(Clone, Copy)]
pub(super) struct BorrowedCandidate<'name, T> {
    pub(super) name: &'name str,
    pub(super) rank: u8,
    pub(super) payload: T,
}

impl<T: FixedRetirement> FixedRetirement for BorrowedCandidate<'_, T> {
    const RETIREMENT_WORK: u64 = 3 + T::RETIREMENT_WORK;
}

impl<T: Retirement> Retirement for BorrowedCandidate<'_, T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        retire::record(budget, [&self.name, &self.rank, &self.payload])
    }
}

pub(super) fn near_in(
    budget: &dyn Budget,
    candidate: &str,
    written: &str,
) -> CheckResult<Option<usize>> {
    if crate::compiler_control::materialize::text_eq(budget, candidate, written)?
        || written.len() <= 2
    {
        return Ok(None);
    }
    budget.poll()?;
    let folded = lowercase_edit_distance(budget, candidate, written)?
        .checked_mul(2)
        .ok_or_else(|| budget.overflow_error())?;
    let exact = edit_distance_in(budget, candidate, written)?
        .checked_mul(2)
        .ok_or_else(|| budget.overflow_error())?;
    let distance = folded
        .min(exact)
        .checked_add(usize::from(folded < exact))
        .ok_or_else(|| budget.overflow_error())?;
    Ok((distance <= 4).then_some(distance))
}

pub(super) fn edit_distance_in(budget: &dyn Budget, left: &str, right: &str) -> CheckResult<usize> {
    exact_edit_distance(budget, left, right)
}

fn lowercase_edit_distance(budget: &dyn Budget, left: &str, right: &str) -> CheckResult<usize> {
    let left = lowercase_text(budget, left)?;
    left.with(budget, |left| {
        let right = lowercase_text(budget, right)?;
        right.with(budget, |right| {
            exact_edit_distance(budget, &left[0], &right[0])
        })
    })
}

fn exact_edit_distance(budget: &dyn Budget, left: &str, right: &str) -> CheckResult<usize> {
    let left = codepoints(budget, left)?;
    left.with(budget, |left| {
        let right = codepoints(budget, right)?;
        right.with(budget, |right| {
            let columns = right
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            let row = Scratch::collect(budget, |row| {
                for index in 0..columns {
                    row.push_with(budget, || index)?;
                }
                Ok(())
            })?;
            row.with_mut(budget, |row| {
                for (left_index, left_value) in left.iter().enumerate() {
                    budget.work(1)?;
                    let index = left_index
                        .checked_add(1)
                        .ok_or_else(|| budget.overflow_error())?;
                    let mut diagonal = row[0];
                    row[0] = index;
                    for right_index in 1..columns {
                        budget.work(1)?;
                        let above = row[right_index];
                        let cost = usize::from(*left_value != right[right_index - 1]);
                        row[right_index] = above
                            .checked_add(1)
                            .ok_or_else(|| budget.overflow_error())?
                            .min(
                                row[right_index - 1]
                                    .checked_add(1)
                                    .ok_or_else(|| budget.overflow_error())?,
                            )
                            .min(
                                diagonal
                                    .checked_add(cost)
                                    .ok_or_else(|| budget.overflow_error())?,
                            );
                        diagonal = above;
                    }
                }
                budget.work(1)?;
                Ok(row[right.len()])
            })
        })
    })
}

fn lowercase_text(budget: &dyn Budget, text: &str) -> CheckResult<Scratch<String>> {
    Scratch::collect(budget, |lowercase| {
        let mut offset = 0;
        let mut bytes = 0u64;
        while let Some(value) = character(budget, text, offset)? {
            for mapped in value.to_lowercase() {
                budget.work(1)?;
                bytes = bytes
                    .checked_add(mapped.len_utf8() as u64)
                    .ok_or_else(|| budget.overflow_error())?;
            }
            offset = offset
                .checked_add(value.len_utf8())
                .ok_or_else(|| budget.overflow_error())?;
        }
        let capacity = logical_capacity_growth(0, bytes).ok_or_else(|| budget.overflow_error())?;
        budget.storage(capacity)?;
        lowercase.push_with(budget, || {
            let value = text.to_lowercase();
            debug_assert_eq!(value.len() as u64, bytes);
            value
        })
    })
}

fn codepoints(budget: &dyn Budget, text: &str) -> CheckResult<Scratch<u32>> {
    Scratch::collect(budget, |values| {
        let mut offset = 0;
        while let Some(value) = character(budget, text, offset)? {
            values.push_with(budget, || u32::from(value))?;
            offset = offset
                .checked_add(value.len_utf8())
                .ok_or_else(|| budget.overflow_error())?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests;
