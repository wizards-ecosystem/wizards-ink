use super::CheckResult;
use crate::check::transaction::retire::{
    self, FixedRetirement, Publication, Retirement, TransferredVec, prepare_transfer,
};
use crate::compiler_control::materialize::Budget;
use crate::compiler_control::{CompilerError, logical_capacity_growth};
use crate::db::phase::scan::character;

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

    fn finish_in<R: Copy>(self, budget: &dyn Budget, result: CheckResult<R>) -> CheckResult<R> {
        self.values.finish().finish_in(budget, result)
    }

    fn reject(self, budget: &dyn Budget, error: CompilerError) -> CompilerError {
        self.values.finish().reject_in(budget, error)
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

#[derive(Clone, Copy)]
pub(super) struct BorrowedCandidate<'a, T> {
    pub(super) name: &'a str,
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

pub(super) type BorrowedCandidates<'a, T> = Scratch<BorrowedCandidate<'a, T>>;

impl<'a, T: FixedRetirement + Retirement> Scratch<BorrowedCandidate<'a, T>> {
    pub(super) fn push_candidate(
        &mut self,
        budget: &dyn Budget,
        name: &'a str,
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
        use_values: impl FnOnce(&[BorrowedCandidate<'a, T>]) -> CheckResult<R>,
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

fn lowercase_edit_distance(budget: &dyn Budget, left: &str, right: &str) -> CheckResult<usize> {
    let left = lowercase_text(budget, left)?;
    left.with(budget, |left| {
        let right = lowercase_text(budget, right)?;
        right.with(budget, |right| {
            exact_edit_distance(budget, &left[0], &right[0])
        })
    })
}

pub(super) fn edit_distance_in(budget: &dyn Budget, left: &str, right: &str) -> CheckResult<usize> {
    exact_edit_distance(budget, left, right)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{
        CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage,
    };
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    fn limited(work: u64, storage: u64) -> CompilerControl {
        CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }

    fn first_enabled<'a>(
        budget: &dyn Budget,
        entries: impl IntoIterator<Item = (&'a str, bool)>,
    ) -> CheckResult<Option<&'a str>> {
        let candidates = BorrowedCandidates::collect(budget, |candidates| {
            for (name, enabled) in entries {
                candidates.push_candidate(budget, name, 0, enabled)?;
            }
            Ok(())
        })?;
        candidates.with_sorted(budget, |candidates| {
            Ok(candidates
                .iter()
                .find(|candidate| candidate.payload)
                .map(|candidate| candidate.name))
        })
    }

    #[test]
    fn borrowed_candidates_have_fixed_exact_and_one_under_boundaries() {
        let exact = limited(53, 160);
        assert_eq!(
            first_enabled(&exact, [("beta", true), ("alpha", true)]),
            Ok(Some("alpha"))
        );
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 53,
                storage: 160,
                ..CompilerUsage::default()
            }
        );

        for (work, storage) in [(52, 160), (53, 159)] {
            let budget = limited(work, storage);
            assert!(matches!(
                first_enabled(&budget, [("beta", true), ("alpha", true)]),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Trace {
        Charge(CompilerUsage),
        Admission(u64),
        Poll,
    }

    struct TraceBudget {
        control: CompilerControl,
        trace: RefCell<Vec<Trace>>,
    }

    impl TraceBudget {
        fn new() -> Self {
            Self {
                control: CompilerControl::new(CompilerProfile::default()),
                trace: RefCell::new(Vec::new()),
            }
        }
    }

    impl Budget for TraceBudget {
        fn charge(&self, usage: CompilerUsage) -> CheckResult<()> {
            self.trace.borrow_mut().push(Trace::Charge(usage));
            self.control.charge(usage)
        }

        fn poll(&self) -> CheckResult<()> {
            self.trace.borrow_mut().push(Trace::Poll);
            self.control.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }

        fn admit_retirement(&self, work: u64) -> CheckResult<()> {
            self.trace.borrow_mut().push(Trace::Admission(work));
            self.control.admit_retirement(work)
        }
    }

    #[test]
    fn canonical_sort_makes_hash_insertion_order_and_refusal_trace_irrelevant() {
        fn run(order: [&'static str; 3]) -> (Option<&'static str>, Vec<Trace>) {
            let mut values = HashMap::new();
            for name in order {
                values.insert(name, name != "hidden");
            }
            let budget = TraceBudget::new();
            let result = first_enabled(
                &budget,
                values.iter().map(|(name, enabled)| (*name, *enabled)),
            )
            .unwrap();
            (result, budget.trace.into_inner())
        }

        let left = run(["zeta", "alpha", "hidden"]);
        let right = run(["hidden", "alpha", "zeta"]);
        assert_eq!(left.0, Some("alpha"));
        assert_eq!(left, right);
    }

    #[derive(Clone, Copy)]
    enum Stop {
        Error,
        Cancel,
        Panic,
    }

    struct StopAtPoll {
        control: CompilerControl,
        target: usize,
        stop: Stop,
        polls: Cell<usize>,
    }

    impl StopAtPoll {
        fn new(target: usize, stop: Stop) -> Self {
            Self {
                control: CompilerControl::new(CompilerProfile::default()),
                target,
                stop,
                polls: Cell::new(0),
            }
        }
    }

    impl Budget for StopAtPoll {
        fn charge(&self, usage: CompilerUsage) -> CheckResult<()> {
            self.control.charge(usage)
        }

        fn poll(&self) -> CheckResult<()> {
            let poll = self.polls.get() + 1;
            self.polls.set(poll);
            if poll == self.target {
                return match self.stop {
                    Stop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
                    Stop::Cancel => {
                        self.control.cancel_handle().cancel();
                        self.control.poll()
                    }
                    Stop::Panic => panic!("injected suggestion terminal panic"),
                };
            }
            self.control.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }
    }

    #[test]
    fn candidate_terminal_rejects_error_cancellation_and_panic_before_use() {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = StopAtPoll::new(10, stop);
            let used = Cell::new(false);
            let result = catch_unwind(AssertUnwindSafe(|| {
                let candidates = BorrowedCandidates::collect(&budget, |candidates| {
                    candidates.push_candidate(&budget, "beta", 0, true)?;
                    candidates.push_candidate(&budget, "alpha", 0, true)
                })?;
                candidates.with_sorted(&budget, |_| {
                    used.set(true);
                    Ok(())
                })
            }));
            match (stop, result) {
                (Stop::Error, Ok(result)) => assert_eq!(result, Err(CompilerError::Invalidated)),
                (Stop::Cancel, Ok(result)) => assert_eq!(result, Err(CompilerError::Cancelled)),
                (Stop::Panic, Err(_)) => {}
                _ => panic!("unexpected candidate terminal outcome"),
            }
            assert!(!used.get());
        }
    }

    #[test]
    fn candidate_collection_retires_after_an_ordinary_builder_error() {
        let budget = CompilerControl::new(CompilerProfile::default());
        let result = BorrowedCandidates::collect(&budget, |candidates| {
            candidates.push_candidate(&budget, "owned", 0, true)?;
            Err(CompilerError::Invalidated)
        });
        match result {
            Ok(_) => panic!("failed candidate collection unexpectedly succeeded"),
            Err(error) => assert_eq!(error, CompilerError::Invalidated),
        }
    }

    #[test]
    fn edit_distance_has_fixed_exact_and_one_under_scratch_boundaries() {
        let exact = limited(30, 352);
        assert_eq!(edit_distance_in(&exact, "a", "b"), Ok(1));
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 30,
                storage: 352,
                ..CompilerUsage::default()
            }
        );

        for (work, storage) in [(29, 352), (30, 351)] {
            let budget = limited(work, storage);
            assert!(matches!(
                edit_distance_in(&budget, "a", "b"),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }
    }

    #[test]
    fn lowercase_distance_preserves_unicode_expansions() {
        let budget = CompilerControl::new(CompilerProfile::default());
        assert_eq!(lowercase_edit_distance(&budget, "İ", "i\u{307}"), Ok(0));
        assert_eq!(lowercase_edit_distance(&budget, "ΟΣ", "ος"), Ok(0));
        assert_eq!(lowercase_edit_distance(&budget, "ΟΣ", "οσ"), Ok(1));
    }

    #[test]
    fn edit_distance_terminal_rejects_error_cancellation_and_panic() {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = StopAtPoll::new(24, stop);
            let result = catch_unwind(AssertUnwindSafe(|| edit_distance_in(&budget, "a", "b")));
            match (stop, result) {
                (Stop::Error, Ok(result)) => assert_eq!(result, Err(CompilerError::Invalidated)),
                (Stop::Cancel, Ok(result)) => assert_eq!(result, Err(CompilerError::Cancelled)),
                (Stop::Panic, Err(_)) => {}
                _ => panic!("unexpected edit-distance terminal outcome"),
            }
        }
    }
}
