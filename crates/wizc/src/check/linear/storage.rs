use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::Hash;
use std::ops::{Deref, DerefMut};

use crate::check::transaction::retire::{
    self, FixedRetirement, Retirement, TransferredVec, add, admit,
};
use crate::check::types::Ty;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{RetirementPermit, reserve_map, reserve_vec};
use crate::diagnostics::Diagnostic;
use wizir::ids::{ExprId, Site};
use wizir::span::Span;

use super::Drop;

pub(super) type Result<T> = std::result::Result<T, CompilerError>;

pub(super) struct Path {
    values: Vec<u32>,
    capacity: u64,
}

impl Path {
    pub(super) fn new(budget: &dyn Budget) -> Result<Self> {
        Ok(Self {
            values: empty_vec(budget)?,
            capacity: 0,
        })
    }

    pub(super) fn push(&mut self, budget: &dyn Budget, part: u32) -> Result<()> {
        budget.work(1)?;
        budget.nodes(1)?;
        reserve_one(budget, &mut self.values, &mut self.capacity)?;
        let part = retire::admit_fixed(budget, || part)?;
        budget.poll()?;
        self.values.push(part);
        Ok(())
    }

    pub(super) fn reverse(&mut self, budget: &dyn Budget) -> Result<()> {
        budget.work(u64::try_from(self.values.len()).map_err(|_| budget.overflow_error())?)?;
        budget.poll()?;
        self.values.reverse();
        Ok(())
    }

    pub(super) fn as_slice(&self) -> &[u32] {
        &self.values
    }

    pub(super) fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub(super) fn finish(self, budget: &dyn Budget) -> Result<()> {
        retire::finish(budget, self.values, Ok(()))
    }

    fn into_values(self) -> Vec<u32> {
        self.values
    }
}

#[derive(Clone, Copy)]
pub(super) struct Move {
    pub(super) at: Span,
    /// Moved on some paths that joined here and live on others: neither usable nor droppable.
    pub(super) maybe: bool,
}

retire::scalars!(Move);

/// The moved places of a live binding, sorted, none inside another.
pub(super) struct MovedPaths {
    entries: Vec<(Vec<u32>, Move)>,
    capacity: u64,
}

impl MovedPaths {
    pub(super) fn new(budget: &dyn Budget) -> Result<Self> {
        Ok(Self {
            entries: empty_vec(budget)?,
            capacity: 0,
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn copy_in(&self, budget: &dyn Budget) -> Result<Self> {
        let mut copied = Self::new(budget)?;
        reserve_vec(
            budget,
            &mut copied.entries,
            &mut copied.capacity,
            self.entries.len(),
        )?;
        for (path, moved) in &self.entries {
            copied.push_copy(budget, path, *moved)?;
        }
        budget.poll()?;
        Ok(copied)
    }

    pub(super) fn first_conflict(&self, budget: &dyn Budget, path: &[u32]) -> Result<Option<Move>> {
        for (other, moved) in &self.entries {
            budget.work(1)?;
            if paths_overlap(budget, path, other)? {
                return Ok(Some(*moved));
            }
        }
        Ok(None)
    }

    pub(super) fn first_maybe(&self, budget: &dyn Budget) -> Result<Option<Span>> {
        for (_, moved) in &self.entries {
            budget.work(1)?;
            if moved.maybe {
                return Ok(Some(moved.at));
            }
        }
        Ok(None)
    }

    /// Where two moved sets first differ, and whether that place is moved only in `other`; a place
    /// moved alike in both agrees whichever move each recorded.
    pub(super) fn first_difference(
        &self,
        budget: &dyn Budget,
        other: &Self,
    ) -> Result<Option<(Span, bool)>> {
        let mut left = 0;
        let mut right = 0;
        loop {
            budget.work(1)?;
            match (self.entries.get(left), other.entries.get(right)) {
                (Some((left_path, left_move)), Some((right_path, right_move))) => {
                    match compare_path(budget, left_path, right_path)? {
                        Ordering::Less => return Ok(Some((left_move.at, false))),
                        Ordering::Greater => return Ok(Some((right_move.at, true))),
                        Ordering::Equal if left_move.maybe != right_move.maybe => {
                            return Ok(Some((left_move.at, left_move.maybe)));
                        }
                        Ordering::Equal => {
                            left += 1;
                            right += 1;
                        }
                    }
                }
                (Some((_, moved)), None) => return Ok(Some((moved.at, false))),
                (None, Some((_, moved))) => return Ok(Some((moved.at, true))),
                (None, None) => return Ok(None),
            }
        }
    }

    /// A place moved alike on both paths stays moved, any other may have been moved: lowered code's holes agree path for path.
    pub(super) fn join(&self, budget: &dyn Budget, other: &Self) -> Result<Self> {
        let mut joined = Self::new(budget)?;
        let mut left = 0;
        let mut right = 0;
        loop {
            budget.work(1)?;
            let (path, moved) = match (self.entries.get(left), other.entries.get(right)) {
                (Some((left_path, left_move)), Some((right_path, right_move)))
                    if paths_overlap(budget, left_path, right_path)? =>
                {
                    match left_path.len().cmp(&right_path.len()) {
                        Ordering::Equal => {
                            left += 1;
                            right += 1;
                            let maybe = left_move.maybe || right_move.maybe;
                            (
                                left_path,
                                Move {
                                    maybe,
                                    ..*left_move
                                },
                            )
                        }
                        Ordering::Less => {
                            left += 1;
                            right = other.skip_below(budget, right, left_path)?;
                            (
                                left_path,
                                Move {
                                    maybe: true,
                                    ..*left_move
                                },
                            )
                        }
                        Ordering::Greater => {
                            right += 1;
                            left = self.skip_below(budget, left, right_path)?;
                            (
                                right_path,
                                Move {
                                    maybe: true,
                                    ..*right_move
                                },
                            )
                        }
                    }
                }
                (Some((left_path, left_move)), Some((right_path, _)))
                    if compare_path(budget, left_path, right_path)? == Ordering::Less =>
                {
                    left += 1;
                    (
                        left_path,
                        Move {
                            maybe: true,
                            ..*left_move
                        },
                    )
                }
                (_, Some((right_path, right_move))) => {
                    right += 1;
                    (
                        right_path,
                        Move {
                            maybe: true,
                            ..*right_move
                        },
                    )
                }
                (Some((left_path, left_move)), None) => {
                    left += 1;
                    (
                        left_path,
                        Move {
                            maybe: true,
                            ..*left_move
                        },
                    )
                }
                (None, None) => break,
            };
            joined.push_copy(budget, path, moved)?;
        }
        budget.poll()?;
        Ok(joined)
    }

    /// Every maybe-moved place counted as moved: the state a refused loop leaves behind.
    pub(super) fn settle(&mut self, budget: &dyn Budget) -> Result<()> {
        budget.work(u64::try_from(self.entries.len()).map_err(|_| budget.overflow_error())?)?;
        budget.poll()?;
        for (_, moved) in &mut self.entries {
            moved.maybe = false;
        }
        Ok(())
    }

    pub(super) fn insert(&mut self, budget: &dyn Budget, path: Path, at: Span) -> Result<()> {
        let moved = Move { at, maybe: false };
        let mut low = 0;
        let mut high = self.entries.len();
        while low < high {
            budget.work(1)?;
            let middle = low + (high - low) / 2;
            match compare_path(budget, &self.entries[middle].0, path.as_slice())? {
                Ordering::Less => low = middle + 1,
                Ordering::Equal => {
                    let next = retire::admit_fixed(budget, || moved)?;
                    let old = self.entries[middle].1;
                    budget.work(old.retirement_work_in(budget)?)?;
                    budget.poll()?;
                    self.entries[middle].1 = next;
                    path.finish(budget)?;
                    return Ok(());
                }
                Ordering::Greater => high = middle,
            }
        }
        budget
            .work(u64::try_from(self.entries.len() - low).map_err(|_| budget.overflow_error())?)?;
        budget.nodes(1)?;
        reserve_one(budget, &mut self.entries, &mut self.capacity)?;
        let entry = admit(budget, 2, || (path.into_values(), moved))?;
        budget.poll()?;
        self.entries.insert(low, entry);
        Ok(())
    }

    /// `path` counted as moved after a refused move of it, so the refusal does not repeat.
    pub(super) fn force(&mut self, budget: &dyn Budget, path: Path, at: Span) -> Result<()> {
        for (moved, prior) in &mut self.entries {
            budget.work(1)?;
            if moved.len() <= path.as_slice().len()
                && paths_overlap(budget, path.as_slice(), moved)?
            {
                prior.maybe = false;
                return path.finish(budget);
            }
        }
        self.remove_below(budget, path.as_slice())?;
        self.insert(budget, path, at)
    }

    fn skip_below(&self, budget: &dyn Budget, mut index: usize, prefix: &[u32]) -> Result<usize> {
        while let Some((path, _)) = self.entries.get(index) {
            budget.work(1)?;
            if path.len() <= prefix.len() || !paths_overlap(budget, prefix, path)? {
                break;
            }
            index += 1;
        }
        Ok(index)
    }

    fn push_copy(&mut self, budget: &dyn Budget, path: &[u32], moved: Move) -> Result<()> {
        budget.work(1)?;
        budget.nodes(1)?;
        reserve_one(budget, &mut self.entries, &mut self.capacity)?;
        let path = copy_path(budget, path)?;
        let entry = admit(budget, 2, || (path, moved))?;
        budget.poll()?;
        self.entries.push(entry);
        Ok(())
    }

    pub(super) fn remove(&mut self, budget: &dyn Budget, path: &[u32]) -> Result<bool> {
        let mut found = None;
        for (index, (candidate, _)) in self.entries.iter().enumerate() {
            budget.work(1)?;
            match compare_path(budget, candidate, path)? {
                Ordering::Less => {}
                Ordering::Equal => {
                    found = Some(index);
                    break;
                }
                Ordering::Greater => break,
            }
        }
        let Some(index) = found else {
            budget.poll()?;
            return Ok(false);
        };
        let retirement = self.entries[index].retirement_work_in(budget)?;
        let shifts = self.entries.len() - index - 1;
        budget.work(add(
            budget,
            retirement,
            u64::try_from(shifts).map_err(|_| budget.overflow_error())?,
        )?)?;
        budget.poll()?;
        drop(self.entries.remove(index));
        Ok(true)
    }

    /// Whether `path` or one of its ancestors was moved on every path.
    pub(super) fn covers(&self, budget: &dyn Budget, path: &[u32]) -> Result<bool> {
        for (moved, prior) in &self.entries {
            budget.work(1)?;
            if !prior.maybe && moved.len() <= path.len() && paths_overlap(budget, path, moved)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether a part strictly below `path` was moved.
    pub(super) fn has_strict_descendant(&self, budget: &dyn Budget, path: &[u32]) -> Result<bool> {
        for (moved, _) in &self.entries {
            budget.work(1)?;
            if moved.len() > path.len() && paths_overlap(budget, path, moved)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The removal of every moved part at or below `path`, which a whole replacement restores.
    pub(super) fn remove_below(&mut self, budget: &dyn Budget, path: &[u32]) -> Result<()> {
        let mut index = 0;
        while index < self.entries.len() {
            budget.work(1)?;
            let (moved, _) = &self.entries[index];
            if moved.len() >= path.len() && paths_overlap(budget, path, moved)? {
                budget.work(self.entries[index].retirement_work_in(budget)?)?;
                drop(self.entries.remove(index));
            } else {
                index += 1;
            }
        }
        budget.poll()
    }

    /// Why a value cannot be written to `path`: a containing part was or may have been moved, or a
    /// part at or below it may still be live on another path.
    pub(super) fn replacement_conflict(
        &self,
        budget: &dyn Budget,
        path: &[u32],
    ) -> Result<Option<(Span, &'static str)>> {
        for (moved, prior) in &self.entries {
            budget.work(1)?;
            if !paths_overlap(budget, path, moved)? {
                continue;
            }
            if moved.len() < path.len() {
                let message = if prior.maybe {
                    "the containing part may already have been moved"
                } else {
                    "the containing part was already moved"
                };
                return Ok(Some((prior.at, message)));
            }
            if prior.maybe {
                return Ok(Some((
                    prior.at,
                    "this part may still be live on another path, so it cannot be overwritten",
                )));
            }
        }
        Ok(None)
    }

    pub(super) fn copied_paths(&self, budget: &dyn Budget) -> Result<Vec<Vec<u32>>> {
        let mut paths = empty_vec(budget)?;
        let mut capacity = 0;
        reserve_vec(budget, &mut paths, &mut capacity, self.entries.len())?;
        for (path, _) in &self.entries {
            budget.work(1)?;
            budget.nodes(1)?;
            paths.push(copy_path(budget, path)?);
        }
        budget.poll()?;
        Ok(paths)
    }
}

impl Retirement for MovedPaths {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        self.entries.retirement_work_in(budget)
    }
}

pub(super) struct Status<'ty> {
    pub(super) name: Span,
    pub(super) ty: &'ty Ty,
    pub(super) ownership: Ownership,
    pub(super) temp: bool,
}

impl<'ty> Status<'ty> {
    pub(super) fn new(
        budget: &dyn Budget,
        name: Span,
        ty: &'ty Ty,
        ownership: Ownership,
    ) -> Result<Self> {
        admit(budget, 1, || Self {
            name,
            ty,
            ownership,
            temp: false,
        })
    }

    pub(super) fn replace_ownership(&mut self, budget: &dyn Budget, next: Ownership) -> Result<()> {
        let retirement = self.ownership.retirement_work_in(budget)?;
        budget.work(retirement)?;
        budget.poll()?;
        let old = std::mem::replace(&mut self.ownership, next);
        drop(old);
        Ok(())
    }

    pub(super) fn replace_ownership_after_poll(&mut self, next: Ownership) {
        let old = std::mem::replace(&mut self.ownership, next);
        drop(old);
    }

    fn copy_in(&self, budget: &dyn Budget) -> Result<Self> {
        let mut copy = Self::new(budget, self.name, self.ty, self.ownership.copy_in(budget)?)?;
        copy.temp = self.temp;
        Ok(copy)
    }
}

impl Retirement for Status<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        add(budget, 1, self.ownership.retirement_work_in(budget)?)
    }
}

pub(super) enum Ownership {
    Live {
        moved: MovedPaths,
    },
    Moved {
        at: Span,
    },
    Maybe {
        at: Span,
    },
    Borrowed,
    /// A `read` parameter: the caller owns it, so this frame never moves or cleans it.
    Read,
    /// A copyable binding that may reach a channel: never moved, released at its block's end.
    Held,
}

impl Ownership {
    pub(super) fn live(budget: &dyn Budget) -> Result<Self> {
        Self::partly_moved(budget, MovedPaths::new(budget)?)
    }

    pub(super) fn partly_moved(budget: &dyn Budget, moved: MovedPaths) -> Result<Self> {
        admit(budget, 1, || Self::Live { moved })
    }

    /// Where a value that cannot be cleaned up, because it may have been moved, was moved.
    pub(super) fn maybe_at(&self, budget: &dyn Budget) -> Result<Option<Span>> {
        match self {
            Self::Maybe { at } => Ok(Some(*at)),
            Self::Live { moved } => moved.first_maybe(budget),
            _ => Ok(None),
        }
    }

    pub(super) fn moved(budget: &dyn Budget, at: Span) -> Result<Self> {
        admit(budget, 1, || Self::Moved { at })
    }

    pub(super) fn maybe(budget: &dyn Budget, at: Span) -> Result<Self> {
        admit(budget, 1, || Self::Maybe { at })
    }

    pub(super) fn borrowed(budget: &dyn Budget) -> Result<Self> {
        admit(budget, 1, || Self::Borrowed)
    }

    pub(super) fn read(budget: &dyn Budget) -> Result<Self> {
        admit(budget, 1, || Self::Read)
    }

    pub(super) fn held(budget: &dyn Budget) -> Result<Self> {
        admit(budget, 1, || Self::Held)
    }

    fn copy_in(&self, budget: &dyn Budget) -> Result<Self> {
        match self {
            Self::Live { moved } => Self::partly_moved(budget, moved.copy_in(budget)?),
            Self::Moved { at } => Self::moved(budget, *at),
            Self::Maybe { at } => Self::maybe(budget, *at),
            Self::Borrowed => Self::borrowed(budget),
            Self::Read => Self::read(budget),
            Self::Held => Self::held(budget),
        }
    }
}

impl Retirement for Ownership {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        budget.work(1)?;
        match self {
            Self::Live { moved } => add(budget, 1, moved.retirement_work_in(budget)?),
            Self::Moved { .. } | Self::Maybe { .. } | Self::Borrowed | Self::Read | Self::Held => {
                Ok(1)
            }
        }
    }
}

pub(super) struct State<'slots> {
    slots: Vec<Option<Status<'slots>>>,
    capacity: u64,
}

impl<'slots> State<'slots> {
    pub(super) fn new(budget: &dyn Budget) -> Result<Self> {
        Ok(Self {
            slots: empty_vec(budget)?,
            capacity: 0,
        })
    }

    pub(super) fn copy_in(&self, budget: &dyn Budget) -> Result<Self> {
        let mut copied = Self::new(budget)?;
        reserve_vec(
            budget,
            &mut copied.slots,
            &mut copied.capacity,
            self.slots.len(),
        )?;
        for status in &self.slots {
            budget.work(1)?;
            budget.nodes(1)?;
            let permit = RetirementPermit::new(budget, 1)?;
            let status = match permit.try_create(|| match status {
                Some(status) => status.copy_in(budget).map(Some),
                None => Ok(None),
            }) {
                Ok(status) => status.into_inner(),
                Err(error) => {
                    budget.poll()?;
                    return Err(error);
                }
            };
            budget.poll()?;
            copied.slots.push(status);
        }
        budget.poll()?;
        Ok(copied)
    }

    pub(super) fn ensure(&mut self, budget: &dyn Budget, slot: u32) -> Result<usize> {
        let index = usize::try_from(slot).map_err(|_| budget.overflow_error())?;
        let required = index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.slots, &mut self.capacity, required)?;
        while self.slots.len() < required {
            budget.work(1)?;
            budget.nodes(1)?;
            self.slots.push(admit(budget, 1, || None)?);
        }
        budget.poll()?;
        Ok(index)
    }

    pub(super) fn contains(&self, budget: &dyn Budget, slot: u32) -> Result<bool> {
        budget.lookup(4)?;
        Ok(self.raw_status(slot).is_some())
    }

    pub(super) fn get(&self, budget: &dyn Budget, slot: u32) -> Result<Option<&Status<'slots>>> {
        budget.lookup(4)?;
        Ok(self.raw_status(slot))
    }

    pub(super) fn get_mut(
        &mut self,
        budget: &dyn Budget,
        slot: u32,
    ) -> Result<Option<&mut Status<'slots>>> {
        budget.lookup(4)?;
        Ok(self.raw_status_mut(slot))
    }

    pub(super) fn insert(
        &mut self,
        budget: &dyn Budget,
        slot: u32,
        status: Status<'slots>,
    ) -> Result<()> {
        let index = self.ensure(budget, slot)?;
        if self.slots[index].is_some() {
            return retire::finish(budget, status, Ok(()));
        }
        budget.poll()?;
        self.slots[index] = Some(status);
        Ok(())
    }

    pub(super) fn remove(&mut self, budget: &dyn Budget, slot: u32) -> Result<()> {
        let Some(status) = self.raw_status(slot) else {
            budget.poll()?;
            return Ok(());
        };
        let retirement = status.retirement_work_in(budget)?;
        budget.work(retirement)?;
        budget.poll()?;
        drop(self.slots[slot as usize].take());
        Ok(())
    }

    pub(super) fn len(&self) -> usize {
        self.slots.len()
    }

    pub(super) fn take_at(&mut self, index: usize) -> Option<Status<'slots>> {
        self.slots.get_mut(index).and_then(Option::take)
    }

    pub(super) fn put_at(&mut self, index: usize, status: Status<'slots>) {
        self.slots[index] = Some(status);
    }

    pub(super) fn status_at(&self, index: usize) -> Option<&Status<'slots>> {
        self.slots.get(index).and_then(Option::as_ref)
    }

    pub(super) fn status_mut_at(&mut self, index: usize) -> Option<&mut Status<'slots>> {
        self.slots.get_mut(index).and_then(Option::as_mut)
    }

    pub(super) fn finish(self, budget: &dyn Budget) -> Result<()> {
        retire::finish(budget, self.slots, Ok(()))
    }

    fn raw_status(&self, slot: u32) -> Option<&Status<'slots>> {
        self.slots.get(slot as usize).and_then(Option::as_ref)
    }

    fn raw_status_mut(&mut self, slot: u32) -> Option<&mut Status<'slots>> {
        self.slots.get_mut(slot as usize).and_then(Option::as_mut)
    }
}

impl Retirement for State<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        self.slots.retirement_work_in(budget)
    }
}

pub(super) struct DropList {
    values: Vec<Drop>,
    capacity: u64,
}

impl DropList {
    pub(super) fn into_values(self) -> Vec<Drop> {
        self.values
    }

    fn new(budget: &dyn Budget) -> Result<Self> {
        Ok(Self {
            values: empty_vec(budget)?,
            capacity: 0,
        })
    }

    fn append(&mut self, budget: &dyn Budget, mut other: Self) -> Result<()> {
        let required = self
            .values
            .len()
            .checked_add(other.values.len())
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.values, &mut self.capacity, required)?;
        budget.work(u64::try_from(other.values.len()).map_err(|_| budget.overflow_error())?)?;
        budget.poll()?;
        self.values.append(&mut other.values);
        other.finish(budget)
    }

    fn replace(&mut self, budget: &dyn Budget, next: Self) -> Result<()> {
        let retirement = self.retirement_work_in(budget)?;
        budget.work(retirement)?;
        budget.poll()?;
        let old = std::mem::replace(self, next);
        drop(old);
        Ok(())
    }

    fn finish(self, budget: &dyn Budget) -> Result<()> {
        retire::finish(budget, self.values, Ok(()))
    }
}

impl Deref for DropList {
    type Target = [Drop];

    fn deref(&self) -> &Self::Target {
        &self.values
    }
}

impl DerefMut for DropList {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.values
    }
}

impl Retirement for DropList {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        self.values.retirement_work_in(budget)
    }
}

pub(super) struct PlanMap<K> {
    pub(super) values: HashMap<K, DropList>,
    capacity: u64,
}

impl<K: PlanKey> PlanMap<K> {
    pub(super) fn new(budget: &dyn Budget) -> Result<Self> {
        budget.nodes(1)?;
        Ok(Self {
            values: admit(budget, 1, HashMap::new)?,
            capacity: 0,
        })
    }

    pub(super) fn append(&mut self, budget: &dyn Budget, key: K, drops: DropList) -> Result<()> {
        self.list(budget, key)?.append(budget, drops)
    }

    pub(super) fn set(&mut self, budget: &dyn Budget, key: K, drops: DropList) -> Result<()> {
        budget.lookup(K::BYTES)?;
        if let Some(target) = self.values.get_mut(&key) {
            return target.replace(budget, drops);
        }
        budget.nodes(1)?;
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_map(budget, &mut self.values, &mut self.capacity, required)?;
        let (key, drops) = admit(budget, 1 + K::RETIREMENT_WORK, || (key, drops))?;
        budget.lookup(K::BYTES)?;
        budget.poll()?;
        self.values.insert(key, drops);
        Ok(())
    }

    pub(super) fn remove(&mut self, budget: &dyn Budget, key: K) -> Result<()> {
        budget.lookup(K::BYTES)?;
        let Some(drops) = self.values.get(&key) else {
            budget.poll()?;
            return Ok(());
        };
        let retirement = add(
            budget,
            1 + K::RETIREMENT_WORK,
            drops.retirement_work_in(budget)?,
        )?;
        budget.lookup(K::BYTES)?;
        budget.work(retirement)?;
        budget.poll()?;
        drop(self.values.remove(&key));
        Ok(())
    }

    fn list(&mut self, budget: &dyn Budget, key: K) -> Result<&mut DropList> {
        budget.lookup(K::BYTES)?;
        if !self.values.contains_key(&key) {
            budget.nodes(1)?;
            let required = self
                .values
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_map(budget, &mut self.values, &mut self.capacity, required)?;
            let drops = DropList::new(budget)?;
            let (key, drops) = admit(budget, 1 + K::RETIREMENT_WORK, || (key, drops))?;
            budget.lookup(K::BYTES)?;
            budget.poll()?;
            self.values.insert(key, drops);
        }
        budget.lookup(K::BYTES)?;
        Ok(self.values.get_mut(&key).expect("prepared linear plan"))
    }

    fn rebound(
        &self,
        rebinding: &crate::check::definitions::rebind::Rebinding<'_>,
        key: impl Fn(K) -> Result<K>,
    ) -> Result<Self> {
        let mut rebound = Self::new(rebinding.budget)?;
        for (old, drops) in &self.values {
            rebinding.budget.work(1)?;
            let key = key(*old)?;
            let values = rebinding.drop_plan(drops)?;
            let capacity = crate::compiler_control::logical_capacity_growth(0, values.len() as u64)
                .ok_or_else(|| rebinding.budget.overflow_error())?;
            rebound.set(rebinding.budget, key, DropList { values, capacity })?;
        }
        rebinding.budget.poll()?;
        Ok(rebound)
    }

    fn merge(&mut self, budget: &dyn Budget, mut other: Self) -> Result<()> {
        append_map(
            budget,
            &mut self.values,
            &mut self.capacity,
            &mut other.values,
        )?;
        retire::finish(budget, other, Ok(()))
    }
}

impl<K: Eq + Hash + Retirement> Retirement for PlanMap<K> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        self.values.retirement_work_in(budget)
    }
}

pub(super) trait PlanKey: Copy + Eq + Hash + FixedRetirement + Retirement {
    const BYTES: u64;
}

impl PlanKey for ExprId {
    const BYTES: u64 = 4;
}

impl PlanKey for (ExprId, u32) {
    const BYTES: u64 = 8;
}

impl PlanKey for (ExprId, Site) {
    const BYTES: u64 = 16;
}

pub(super) struct BodyPatch {
    pub(super) key: ExprId,
    pub(super) slots: Vec<Ty>,
    capacity: u64,
    pub(super) captures: Vec<(u32, u32)>,
    capture_capacity: u64,
}

impl BodyPatch {
    pub(super) fn new(budget: &dyn Budget, key: ExprId) -> Result<Self> {
        let slots = empty_vec(budget)?;
        let captures = empty_vec(budget)?;
        admit(budget, 1, || Self {
            key,
            slots,
            capacity: 0,
            captures,
            capture_capacity: 0,
        })
    }

    pub(super) fn push_capture(
        &mut self,
        budget: &dyn Budget,
        capture: u32,
        slot: u32,
    ) -> Result<()> {
        budget.work(1)?;
        budget.nodes(1)?;
        reserve_one(budget, &mut self.captures, &mut self.capture_capacity)?;
        budget.poll()?;
        self.captures.push((capture, slot));
        Ok(())
    }

    pub(super) fn push(&mut self, budget: &dyn Budget, ty: Ty) -> Result<()> {
        budget.work(1)?;
        budget.nodes(1)?;
        reserve_one(budget, &mut self.slots, &mut self.capacity)?;
        budget.poll()?;
        self.slots.push(ty);
        Ok(())
    }
}

impl Retirement for BodyPatch {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        let work = add(budget, 1, self.slots.retirement_work_in(budget)?)?;
        add(budget, work, self.captures.retirement_work_in(budget)?)
    }
}

pub(super) struct TempPlan {
    pub(super) values: HashMap<ExprId, u32>,
    capacity: u64,
    pub(super) bodies: Vec<BodyPatch>,
    body_capacity: u64,
}

impl TempPlan {
    pub(super) fn new(budget: &dyn Budget) -> Result<Self> {
        budget.nodes(2)?;
        let values = admit(budget, 1, HashMap::new)?;
        let bodies = empty_vec(budget)?;
        admit(budget, 1, || Self {
            values,
            capacity: 0,
            bodies,
            body_capacity: 0,
        })
    }

    pub(super) fn get(&self, budget: &dyn Budget, expr: ExprId) -> Result<Option<u32>> {
        budget.lookup(4)?;
        Ok(self.values.get(&expr).copied())
    }

    /// The slot and type a spawned body gave one of its linear captures.
    pub(super) fn entry_capture(
        &self,
        budget: &dyn Budget,
        body: ExprId,
        base: u32,
        capture: u32,
    ) -> Result<Option<(u32, &Ty)>> {
        for patch in &self.bodies {
            budget.work(1)?;
            if patch.key != body {
                continue;
            }
            for (index, slot) in &patch.captures {
                budget.work(1)?;
                if *index == capture {
                    let offset = slot
                        .checked_sub(base)
                        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                    let ty = patch
                        .slots
                        .get(offset as usize)
                        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                    return Ok(Some((*slot, ty)));
                }
            }
            return Ok(None);
        }
        Ok(None)
    }

    pub(super) fn entry_capture_ty(
        &self,
        budget: &dyn Budget,
        body: ExprId,
        base: u32,
        capture: u32,
    ) -> Result<Option<&Ty>> {
        Ok(self
            .entry_capture(budget, body, base, capture)?
            .map(|(_, ty)| ty))
    }

    pub(super) fn start_body(&mut self, budget: &dyn Budget, key: ExprId) -> Result<usize> {
        budget.work(1)?;
        budget.nodes(1)?;
        reserve_one(budget, &mut self.bodies, &mut self.body_capacity)?;
        let patch = BodyPatch::new(budget, key)?;
        budget.poll()?;
        let index = self.bodies.len();
        self.bodies.push(patch);
        Ok(index)
    }

    pub(super) fn insert(
        &mut self,
        budget: &dyn Budget,
        body: usize,
        expr: ExprId,
        slot: u32,
        ty: Ty,
    ) -> Result<()> {
        budget.lookup(4)?;
        if self.values.contains_key(&expr) {
            return retire::finish(budget, ty, Ok(()));
        }
        budget.nodes(1)?;
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_map(budget, &mut self.values, &mut self.capacity, required)?;
        let (expr, slot) = admit(budget, 3, || (expr, slot))?;
        self.bodies[body].push(budget, ty)?;
        budget.lookup(4)?;
        budget.poll()?;
        self.values.insert(expr, slot);
        Ok(())
    }

    fn rebound(
        &self,
        rebinding: &crate::check::definitions::rebind::Rebinding<'_>,
    ) -> Result<Self> {
        let budget = rebinding.budget;
        let mut rebound = Self::new(budget)?;
        reserve_map(
            budget,
            &mut rebound.values,
            &mut rebound.capacity,
            self.values.len(),
        )?;
        for (expr, slot) in &self.values {
            budget.work(1)?;
            let expr = rebinding.expr(*expr)?;
            let entry = RetirementPermit::new(budget, 3)?;
            budget.nodes(1)?;
            let pair = entry.create(|| (expr, *slot)).into_inner();
            budget.lookup(4)?;
            if rebound.values.contains_key(&expr) {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
            budget.poll()?;
            rebound.values.insert(pair.0, pair.1);
        }
        for patch in &self.bodies {
            budget.work(1)?;
            let key = rebinding.expr(patch.key)?;
            let index = rebound.start_body(budget, key)?;
            for ty in &patch.slots {
                budget.work(1)?;
                rebound.bodies[index].push(budget, rebinding.ty(ty)?)?;
            }
            for (capture, slot) in &patch.captures {
                rebound.bodies[index].push_capture(budget, *capture, *slot)?;
            }
        }
        budget.poll()?;
        Ok(rebound)
    }

    fn append(&mut self, budget: &dyn Budget, mut other: Self) -> Result<()> {
        append_map(
            budget,
            &mut self.values,
            &mut self.capacity,
            &mut other.values,
        )?;
        let required = self
            .bodies
            .len()
            .checked_add(other.bodies.len())
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.bodies, &mut self.body_capacity, required)?;
        budget.work(other.bodies.len() as u64)?;
        budget.poll()?;
        self.bodies.append(&mut other.bodies);
        retire::finish(budget, other, Ok(()))
    }
}

impl Retirement for TempPlan {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        let work = add(budget, 1, self.values.retirement_work_in(budget)?)?;
        add(budget, work, self.bodies.retirement_work_in(budget)?)
    }
}

pub(in crate::check) struct ModuleOutput {
    pub(super) temps: TempPlan,
    pub(super) diagnostics: TransferredVec<Diagnostic>,
    pub(super) drops: PlanMap<(ExprId, Site)>,
    pub(super) unwind_drops: PlanMap<(ExprId, Site)>,
    pub(super) pre_call_drops: PlanMap<ExprId>,
    pub(super) writeback_drops: PlanMap<(ExprId, u32)>,
}

impl ModuleOutput {
    pub(in crate::check) fn rebound(
        &self,
        rebinding: &crate::check::definitions::rebind::Rebinding<'_>,
    ) -> Result<Self> {
        let budget = rebinding.budget;
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let temps = self.temps.rebound(rebinding)?;
        let mut diagnostics = TransferredVec::new(budget)?;
        for diagnostic in self.diagnostics.as_slice() {
            budget.work(1)?;
            diagnostics.try_push_with(budget, || rebinding.diagnostic_transferred(diagnostic))?;
        }
        let planned = |(body, site): (ExprId, Site)| -> Result<(ExprId, Site)> {
            Ok((rebinding.expr(body)?, rebinding.site(site)?))
        };
        let drops = self.drops.rebound(rebinding, planned)?;
        let unwind_drops = self.unwind_drops.rebound(rebinding, planned)?;
        let pre_call_drops = self
            .pre_call_drops
            .rebound(rebinding, |expr| rebinding.expr(expr))?;
        let writeback_drops = self.writeback_drops.rebound(rebinding, |(expr, ordinal)| {
            Ok((rebinding.expr(expr)?, ordinal))
        })?;
        budget.poll()?;
        Ok(owner
            .create(|| Self {
                temps,
                diagnostics,
                drops,
                unwind_drops,
                pre_call_drops,
                writeback_drops,
            })
            .into_inner())
    }

    pub(super) fn append(&mut self, budget: &dyn Budget, other: Self) -> Result<()> {
        budget.work(1)?;
        budget.poll()?;
        let Self {
            temps,
            diagnostics,
            drops,
            unwind_drops,
            pre_call_drops,
            writeback_drops,
        } = other;
        self.temps.append(budget, temps)?;
        self.diagnostics.extend(budget, diagnostics.finish())?;
        self.drops.merge(budget, drops)?;
        self.unwind_drops.merge(budget, unwind_drops)?;
        self.pre_call_drops.merge(budget, pre_call_drops)?;
        self.writeback_drops.merge(budget, writeback_drops)
    }

    pub(super) fn new(budget: &dyn Budget) -> Result<Self> {
        let temps = TempPlan::new(budget)?;
        let diagnostics = TransferredVec::new(budget)?;
        let drops = PlanMap::new(budget)?;
        let unwind_drops = PlanMap::new(budget)?;
        let pre_call_drops = PlanMap::new(budget)?;
        let writeback_drops = PlanMap::new(budget)?;
        admit(budget, 1, || Self {
            temps,
            diagnostics,
            drops,
            unwind_drops,
            pre_call_drops,
            writeback_drops,
        })
    }
}

impl Retirement for ModuleOutput {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64> {
        let mut work = retire::record(
            budget,
            [
                &self.temps as &dyn Retirement,
                &self.drops,
                &self.unwind_drops,
                &self.pre_call_drops,
                &self.writeback_drops,
            ],
        )?;
        budget.work(1)?;
        work = add(budget, work, 1)?;
        for diagnostic in self.diagnostics.as_slice() {
            work = add(budget, work, diagnostic.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}

pub(super) fn paths_overlap(budget: &dyn Budget, left: &[u32], right: &[u32]) -> Result<bool> {
    budget.work(1)?;
    let shared = left.len().min(right.len());
    for index in 0..shared {
        budget.work(1)?;
        if left[index] != right[index] {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn empty_drop_list(budget: &dyn Budget) -> Result<DropList> {
    DropList::new(budget)
}

pub(super) fn empty_path_list(budget: &dyn Budget) -> Result<Vec<Vec<u32>>> {
    empty_vec(budget)
}

pub(super) fn push_drop(budget: &dyn Budget, drops: &mut DropList, drop: Drop) -> Result<()> {
    let required = drops
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    budget.work(1)?;
    budget.nodes(1)?;
    reserve_vec(budget, &mut drops.values, &mut drops.capacity, required)?;
    budget.poll()?;
    drops.values.push(drop);
    Ok(())
}

pub(super) fn reverse<T>(budget: &dyn Budget, values: &mut [T]) -> Result<()> {
    budget.work(u64::try_from(values.len()).map_err(|_| budget.overflow_error())?)?;
    budget.poll()?;
    values.reverse();
    Ok(())
}

fn empty_vec<T>(budget: &dyn Budget) -> Result<Vec<T>> {
    budget.nodes(1)?;
    admit(budget, 1, Vec::new)
}

fn reserve_one<T>(budget: &dyn Budget, values: &mut Vec<T>, capacity: &mut u64) -> Result<()> {
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    reserve_vec(budget, values, capacity, required)
}

fn copy_path(budget: &dyn Budget, path: &[u32]) -> Result<Vec<u32>> {
    let mut copied = empty_vec(budget)?;
    let mut capacity = 0;
    reserve_vec(budget, &mut copied, &mut capacity, path.len())?;
    for part in path {
        budget.work(1)?;
        budget.nodes(1)?;
        copied.push(retire::admit_fixed(budget, || *part)?);
    }
    budget.poll()?;
    Ok(copied)
}

fn compare_path(budget: &dyn Budget, left: &[u32], right: &[u32]) -> Result<Ordering> {
    budget.work(1)?;
    for (left, right) in left.iter().zip(right) {
        budget.work(1)?;
        match left.cmp(right) {
            Ordering::Equal => {}
            order => return Ok(order),
        }
    }
    budget.work(1)?;
    Ok(left.len().cmp(&right.len()))
}

fn append_map<K: PlanKey, V>(
    budget: &dyn Budget,
    target: &mut HashMap<K, V>,
    capacity: &mut u64,
    source: &mut HashMap<K, V>,
) -> Result<()> {
    for key in source.keys() {
        budget.work(1)?;
        budget.lookup(K::BYTES)?;
        if target.contains_key(key) {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
    }
    let required = target
        .len()
        .checked_add(source.len())
        .ok_or_else(|| budget.overflow_error())?;
    reserve_map(budget, target, capacity, required)?;
    budget.work(source.len() as u64)?;
    budget.poll()?;
    target.extend(source.drain());
    Ok(())
}
