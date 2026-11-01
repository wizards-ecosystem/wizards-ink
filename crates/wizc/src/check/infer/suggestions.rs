use crate::check::transaction::retire::{
    self, FixedRetirement, Publication, Retirement, TransferredVec, prepare_transfer,
};
use crate::check::types::Ty;
use crate::check::world::{TypeDef, ValueDef};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::text_eq;
use crate::compiler_control::{CompilerError, logical_capacity_growth};
use crate::db::phase::scan::character;

use super::{CheckResult, Checker};

pub(super) type BorrowedCandidates<'name, T> = Scratch<BorrowedCandidate<'name, T>>;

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
    if text_eq(budget, candidate, written)? || written.len() <= 2 {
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

fn lowercase_edit_distance(budget: &dyn Budget, left: &str, right: &str) -> CheckResult<usize> {
    let left = lowercase_text(budget, left)?;
    left.with(budget, |left| {
        let right = lowercase_text(budget, right)?;
        right.with(budget, |right| {
            edit_distance_in(budget, &left[0], &right[0])
        })
    })
}

pub(super) fn edit_distance_in(budget: &dyn Budget, left: &str, right: &str) -> CheckResult<usize> {
    let left = codepoints(budget, left)?;
    left.with(budget, |left| {
        let right = codepoints(budget, right)?;
        right.with(budget, |right| edit_distance_of(budget, left, right))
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

fn edit_distance_of(budget: &dyn Budget, left: &[u32], right: &[u32]) -> CheckResult<usize> {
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
                let inserted = row[right_index - 1];
                row[right_index] = checked_step(budget, above, 1)?
                    .min(checked_step(budget, inserted, 1)?)
                    .min(checked_step(budget, diagonal, cost)?);
                diagonal = above;
            }
        }
        budget.work(1)?;
        Ok(row[right.len()])
    })
}

fn checked_step(budget: &dyn Budget, value: usize, step: usize) -> CheckResult<usize> {
    value
        .checked_add(step)
        .ok_or_else(|| budget.overflow_error())
}

impl Checker<'_> {
    pub(super) fn suggest<'checker>(
        &'checker self,
        name: &str,
    ) -> CheckResult<Option<&'checker str>> {
        if let Some(lookups) = self.lookup_dependencies {
            lookups.suggestions(self.budget, self.module_id)?;
        }
        let candidates = self.nameable()?;
        candidates.with_sorted(self.budget, |candidates| {
            self.best_suggestion(candidates, name)
        })
    }

    pub(super) fn suggest_for<'checker>(
        &'checker self,
        name: &str,
        receiver: &Ty,
    ) -> CheckResult<Option<&'checker str>> {
        if let Some(lookups) = self.lookup_dependencies {
            lookups.suggestions(self.budget, self.module_id)?;
        }
        let known = self.known(receiver)?;
        let result = (|| {
            let home = match &known {
                Ty::Struct(id, _) => Some(self.world.struct_info(*id).module),
                Ty::Enum(id, _) => Some(self.world.enum_info(*id).module),
                _ => None,
            };
            let candidates = BorrowedCandidates::collect(self.budget, |candidates| {
                if let Some(home) = home
                    && let Some(lookups) = self.lookup_dependencies
                {
                    lookups.suggestions(self.budget, home)?;
                }
                for (candidate, definition) in &self.world.module(self.module_id).values {
                    self.budget.work(1)?;
                    candidates.push_candidate(
                        self.budget,
                        candidate,
                        0,
                        UfcsSuggestionSource::Local(definition),
                    )?;
                }
                if let Some(home) = home
                    && home != self.module_id
                {
                    for (candidate, definition) in &self.world.module(home).values {
                        self.budget.work(1)?;
                        candidates.push_candidate(
                            self.budget,
                            candidate,
                            1,
                            UfcsSuggestionSource::ReceiverHome(definition),
                        )?;
                    }
                }
                for candidate in self.world.prelude_fns.keys() {
                    self.budget.work(1)?;
                    candidates.push_candidate(
                        self.budget,
                        candidate,
                        2,
                        UfcsSuggestionSource::PreludeFunction,
                    )?;
                }
                for (candidate, definition) in &self.world.prelude_values {
                    self.budget.work(1)?;
                    candidates.push_candidate(
                        self.budget,
                        candidate,
                        3,
                        UfcsSuggestionSource::PreludeValue(definition),
                    )?;
                }
                Ok(())
            })?;
            candidates.with_sorted(self.budget, |candidates| {
                self.best_ufcs_suggestion(candidates, name, &known)
            })
        })();
        retire::finish(self.budget, known, result)
    }

    pub(super) fn enum_with_variant<'checker>(
        &'checker self,
        name: &str,
    ) -> CheckResult<Option<&'checker str>> {
        if let Some(lookups) = self.lookup_dependencies {
            lookups.suggestions(self.budget, self.module_id)?;
        }
        let types = BorrowedCandidates::collect(self.budget, |types| {
            for (key, definition) in &self.world.module(self.module_id).types {
                self.budget.work(1)?;
                types.push_candidate(self.budget, key, 0, definition)?;
            }
            Ok(())
        })?;
        types.with_sorted(self.budget, |types| {
            for candidate in types {
                self.budget.work(1)?;
                if crate::check::world::is_anonymous(candidate.name) {
                    continue;
                }
                let TypeDef::Enum(id) = candidate.payload else {
                    continue;
                };
                let info = self.world.enum_info(*id);
                for (variant, _) in &info.variants {
                    self.budget.work(1)?;
                    if text_eq(self.budget, variant, name)? {
                        return Ok(Some(info.name.as_str()));
                    }
                }
            }
            Ok(None)
        })
    }

    fn nameable(&self) -> CheckResult<BorrowedCandidates<'_, bool>> {
        BorrowedCandidates::collect(self.budget, |candidates| {
            for body in self.bodies.iter() {
                self.budget.work(1)?;
                for scope in &body.scopes {
                    self.budget.work(1)?;
                    for (name, _) in scope {
                        self.budget.work(1)?;
                        candidates.push_candidate(self.budget, name, 0, true)?;
                    }
                }
            }
            for name in self.world.module(self.module_id).values.keys() {
                self.budget.work(1)?;
                candidates.push_candidate(
                    self.budget,
                    name,
                    1,
                    !crate::check::world::is_anonymous(name),
                )?;
            }
            for name in self.world.module(self.module_id).variants.keys() {
                self.budget.work(1)?;
                candidates.push_candidate(self.budget, name, 2, true)?;
            }
            for name in self.world.prelude_values.keys() {
                self.budget.work(1)?;
                candidates.push_candidate(self.budget, name, 3, true)?;
            }
            for name in self.world.prelude_fns.keys() {
                self.budget.work(1)?;
                candidates.push_candidate(self.budget, name, 4, true)?;
            }
            Ok(())
        })
    }

    fn best_suggestion<'candidates>(
        &self,
        candidates: &[BorrowedCandidate<'candidates, bool>],
        name: &str,
    ) -> CheckResult<Option<&'candidates str>> {
        let mut best: Option<(usize, u8, &'candidates str)> = None;
        let mut index = 0;
        while index < candidates.len() {
            let candidate = candidates[index].name;
            let mut nearest: Option<u8> = None;
            let mut next = index;
            while next < candidates.len() && text_eq(self.budget, candidate, candidates[next].name)?
            {
                self.budget.work(1)?;
                if candidates[next].payload && nearest.is_none() {
                    nearest = Some(candidates[next].rank);
                }
                next += 1;
            }
            self.budget.work(1)?;
            let Some(rank) = nearest else {
                index = next;
                continue;
            };
            let Some(distance) = near_in(self.budget, candidate, name)? else {
                index = next;
                continue;
            };
            // At equal distance the nearer scope's name is the likelier intent.
            if best.is_none_or(|(old, old_rank, _)| (distance, rank) < (old, old_rank)) {
                best = Some((distance, rank, candidate));
            }
            index = next;
        }
        Ok(best.map(|(_, _, name)| name))
    }

    fn best_ufcs_suggestion<'candidates>(
        &self,
        candidates: &[BorrowedCandidate<'candidates, UfcsSuggestionSource<'candidates>>],
        name: &str,
        receiver: &Ty,
    ) -> CheckResult<Option<&'candidates str>> {
        let mut best: Option<(usize, &'candidates str)> = None;
        let mut index = 0;
        while index < candidates.len() {
            let candidate = candidates[index].name;
            let mut eligible = false;
            let mut next = index;
            while next < candidates.len() && text_eq(self.budget, candidate, candidates[next].name)?
            {
                self.budget.work(1)?;
                eligible |= match candidates[next].payload {
                    UfcsSuggestionSource::Local(definition) => !definition.fns().is_empty(),
                    UfcsSuggestionSource::ReceiverHome(definition) => {
                        let mut visible = false;
                        for function in definition.fns() {
                            self.budget.work(1)?;
                            visible |= self.world.fn_info(*function).public;
                        }
                        visible
                    }
                    UfcsSuggestionSource::PreludeFunction => true,
                    UfcsSuggestionSource::PreludeValue(definition) => {
                        matches!(definition, ValueDef::Builtins(set) if !set.is_empty())
                    }
                };
                next += 1;
            }
            self.budget.work(1)?;
            if eligible && let Some(distance) = near_in(self.budget, candidate, name)? {
                let found = self.world.ufcs_candidates_in(
                    self.module_id,
                    candidate,
                    receiver,
                    &self.param_bounds,
                    self.budget,
                )?;
                let fits = !found.is_empty();
                found.retire_in(self.budget)?;
                if fits && best.is_none_or(|(old, _)| distance < old) {
                    best = Some((distance, candidate));
                }
            }
            index = next;
        }
        Ok(best.map(|(_, name)| name))
    }
}

#[derive(Clone, Copy)]
enum UfcsSuggestionSource<'value_def> {
    Local(&'value_def ValueDef),
    ReceiverHome(&'value_def ValueDef),
    PreludeFunction,
    PreludeValue(&'value_def ValueDef),
}

impl retire::FixedRetirement for UfcsSuggestionSource<'_> {
    const RETIREMENT_WORK: u64 = 2;
}

impl retire::Retirement for UfcsSuggestionSource<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        let work = <Self as retire::FixedRetirement>::RETIREMENT_WORK;
        budget.work(work)?;
        Ok(work)
    }
}

#[cfg(test)]
mod tests;
