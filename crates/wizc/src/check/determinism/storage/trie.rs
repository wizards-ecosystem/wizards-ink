use std::cmp::Ordering;
use std::marker::PhantomData;

use crate::check::transaction::retire::{self, Retirement};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{self, Budget, RetirementPermit};

const LEVELS: usize = u32::BITS as usize;
const UPDATE_NODES: u64 = u32::BITS as u64 + 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct TrieRoot<T: Copy> {
    branch: Option<usize>,
    value: PhantomData<fn() -> T>,
}

impl<T: Copy> TrieRoot<T> {
    pub(super) const EMPTY: Self = Self {
        branch: None,
        value: PhantomData,
    };

    pub(super) fn identity_cmp(self, other: Self) -> Ordering {
        self.branch.cmp(&other.branch)
    }
}

impl<T: Copy> Default for TrieRoot<T> {
    fn default() -> Self {
        Self::EMPTY
    }
}

#[derive(Clone, Copy)]
struct Branch {
    zero: Option<usize>,
    one: Option<usize>,
}

impl Branch {
    const EMPTY: Self = Self {
        zero: None,
        one: None,
    };

    fn child(self, one: bool) -> Option<usize> {
        if one { self.one } else { self.zero }
    }

    #[must_use]
    fn with_child(self, one: bool, child: usize) -> Self {
        if one {
            Self {
                one: Some(child),
                ..self
            }
        } else {
            Self {
                zero: Some(child),
                ..self
            }
        }
    }
}

#[derive(Clone, Copy)]
enum ChildSource {
    Existing,
    PlannedBranch,
    PlannedLeaf,
}

#[derive(Clone, Copy)]
struct PlanChild {
    index: Option<usize>,
    source: ChildSource,
}

impl PlanChild {
    const EMPTY: Self = Self {
        index: None,
        source: ChildSource::Existing,
    };

    fn existing(index: Option<usize>) -> Self {
        Self {
            index,
            source: ChildSource::Existing,
        }
    }

    fn planned_branch(index: usize) -> Self {
        Self {
            index: Some(index),
            source: ChildSource::PlannedBranch,
        }
    }

    fn planned_leaf(index: usize) -> Self {
        Self {
            index: Some(index),
            source: ChildSource::PlannedLeaf,
        }
    }

    fn remap(
        &mut self,
        budget: &dyn Budget,
        branch_start: usize,
        branch_limit: usize,
        leaf_start: usize,
        leaf_limit: usize,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        let Some(index) = self.index else {
            self.source = ChildSource::Existing;
            return Ok(());
        };
        self.index =
            Some(match self.source {
                ChildSource::Existing => index,
                ChildSource::PlannedBranch if index < branch_limit => branch_start
                    .checked_add(index)
                    .ok_or_else(|| budget.overflow_error())?,
                ChildSource::PlannedLeaf if index < leaf_limit => leaf_start
                    .checked_add(index)
                    .ok_or_else(|| budget.overflow_error())?,
                ChildSource::PlannedBranch | ChildSource::PlannedLeaf => {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
            });
        self.source = ChildSource::Existing;
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct PlanRoot {
    index: Option<usize>,
    planned: bool,
}

impl PlanRoot {
    fn existing(index: Option<usize>) -> Self {
        Self {
            index,
            planned: false,
        }
    }

    fn planned(index: usize) -> Self {
        Self {
            index: Some(index),
            planned: true,
        }
    }

    fn child(self) -> PlanChild {
        match (self.index, self.planned) {
            (Some(index), true) => PlanChild::planned_branch(index),
            (index, false) => PlanChild::existing(index),
            (None, true) => unreachable!("a planned trie root names a branch"),
        }
    }

    fn remap(
        &mut self,
        budget: &dyn Budget,
        branch_start: usize,
        branch_limit: usize,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        if !self.planned {
            return Ok(());
        }
        let index = self
            .index
            .filter(|index| *index < branch_limit)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        self.index = Some(
            branch_start
                .checked_add(index)
                .ok_or_else(|| budget.overflow_error())?,
        );
        self.planned = false;
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct PlannedBranch {
    zero: PlanChild,
    one: PlanChild,
}

#[derive(Clone, Copy)]
enum UpdateStage {
    BuildZero,
    WaitForZero,
    BuildOne,
    WaitForOne,
    Complete,
}

#[derive(Clone, Copy)]
struct UpdateFrame {
    old: Branch,
    depth: usize,
    start: usize,
    split: usize,
    end: usize,
    zero: PlanChild,
    one: PlanChild,
    stage: UpdateStage,
}

#[derive(Clone, Copy)]
struct UpdateSubtree {
    old: Option<usize>,
    depth: usize,
    start: usize,
    end: usize,
}

struct UpdateStack {
    values: Vec<UpdateFrame>,
    capacity: u64,
}

impl UpdateStack {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(1)?;
        retire::admit(budget, 2, || Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    fn push<T: Copy>(
        &mut self,
        budget: &dyn Budget,
        trie: &Trie<T>,
        updates: &[(u32, T)],
        subtree: UpdateSubtree,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        let UpdateSubtree {
            old,
            depth,
            start,
            end,
        } = subtree;
        if depth >= LEVELS || start >= end || end > updates.len() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        let old = match old {
            Some(index) => trie.branch(budget, index)?,
            None => Branch::EMPTY,
        };
        let relative_split = partition_by_bit(budget, &updates[start..end], depth)?;
        let split = start
            .checked_add(relative_split)
            .filter(|split| *split <= end)
            .ok_or_else(|| budget.overflow_error())?;
        let index = self.values.len();
        let required = index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        materialize::reserve_vec(budget, &mut self.values, &mut self.capacity, required)?;
        budget.nodes(1)?;
        let frame = retire::admit(budget, 1, || UpdateFrame {
            old,
            depth,
            start,
            split,
            end,
            zero: PlanChild::EMPTY,
            one: PlanChild::EMPTY,
            stage: UpdateStage::BuildZero,
        })?;
        self.values.push(frame);
        Ok(())
    }

    fn pop(&mut self, budget: &dyn Budget) -> Result<UpdateFrame, CompilerError> {
        budget.work(1)?;
        let frame = self
            .values
            .last()
            .copied()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.poll()?;
        self.values.pop();
        Ok(frame)
    }

    fn finish<R: Copy>(
        self,
        budget: &dyn Budget,
        result: Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        retire::finish(budget, self, result)
    }
}

impl Retirement for UpdateStack {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(2)?;
        let entries = u64::try_from(self.values.len()).map_err(|_| budget.overflow_error())?;
        budget.work(entries)?;
        retire::add(budget, 2, entries)
    }
}

struct Plan<T: Copy> {
    branches: Vec<PlannedBranch>,
    branch_capacity: u64,
    leaves: Vec<T>,
    leaf_capacity: u64,
}

impl<T: Copy> Plan<T> {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(1)?;
        retire::admit(budget, 4, || Self {
            branches: Vec::new(),
            branch_capacity: 0,
            leaves: Vec::new(),
            leaf_capacity: 0,
        })
    }

    fn push_branch(
        &mut self,
        budget: &dyn Budget,
        zero: PlanChild,
        one: PlanChild,
    ) -> Result<PlanRoot, CompilerError> {
        let index = self.branches.len();
        for child in [zero, one] {
            if matches!(child.source, ChildSource::PlannedBranch)
                && !child.index.is_some_and(|child| child < index)
            {
                return Err(budget.stop_error(CompilerError::Invalidated));
            }
        }
        let required = index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        materialize::reserve_vec(
            budget,
            &mut self.branches,
            &mut self.branch_capacity,
            required,
        )?;
        budget.nodes(1)?;
        let branch = retire::admit(budget, 1, || PlannedBranch { zero, one })?;
        self.branches.push(branch);
        Ok(PlanRoot::planned(index))
    }

    fn push_leaf(&mut self, budget: &dyn Budget, value: T) -> Result<PlanChild, CompilerError> {
        let index = self.leaves.len();
        let required = index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        materialize::reserve_vec(budget, &mut self.leaves, &mut self.leaf_capacity, required)?;
        budget.nodes(1)?;
        let value = retire::admit(budget, 1, || value)?;
        self.leaves.push(value);
        Ok(PlanChild::planned_leaf(index))
    }

    fn apply_updates(
        &mut self,
        budget: &dyn Budget,
        trie: &Trie<T>,
        old: Option<usize>,
        updates: &[(u32, T)],
        stack: &mut UpdateStack,
    ) -> Result<PlanRoot, CompilerError> {
        budget.work(1)?;
        if !stack.values.is_empty() || updates.is_empty() {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
        stack.push(
            budget,
            trie,
            updates,
            UpdateSubtree {
                old,
                depth: 0,
                start: 0,
                end: updates.len(),
            },
        )?;

        loop {
            budget.work(1)?;
            let index = stack
                .values
                .len()
                .checked_sub(1)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            let frame = stack.values[index];
            let last = frame.depth + 1 == LEVELS;
            match frame.stage {
                UpdateStage::BuildZero => {
                    if frame.start == frame.split {
                        stack.values[index].zero = PlanChild::existing(frame.old.zero);
                        stack.values[index].stage = UpdateStage::BuildOne;
                    } else if last {
                        let value = updates
                            .get(frame.start)
                            .map(|update| update.1)
                            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                        stack.values[index].zero = self.push_leaf(budget, value)?;
                        stack.values[index].stage = UpdateStage::BuildOne;
                    } else {
                        stack.values[index].stage = UpdateStage::WaitForZero;
                        stack.push(
                            budget,
                            trie,
                            updates,
                            UpdateSubtree {
                                old: frame.old.zero,
                                depth: frame.depth + 1,
                                start: frame.start,
                                end: frame.split,
                            },
                        )?;
                    }
                }
                UpdateStage::BuildOne => {
                    if frame.split == frame.end {
                        stack.values[index].one = PlanChild::existing(frame.old.one);
                        stack.values[index].stage = UpdateStage::Complete;
                    } else if last {
                        let value = updates
                            .get(frame.split)
                            .map(|update| update.1)
                            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                        stack.values[index].one = self.push_leaf(budget, value)?;
                        stack.values[index].stage = UpdateStage::Complete;
                    } else {
                        stack.values[index].stage = UpdateStage::WaitForOne;
                        stack.push(
                            budget,
                            trie,
                            updates,
                            UpdateSubtree {
                                old: frame.old.one,
                                depth: frame.depth + 1,
                                start: frame.split,
                                end: frame.end,
                            },
                        )?;
                    }
                }
                UpdateStage::Complete => {
                    let root = self.push_branch(budget, frame.zero, frame.one)?;
                    stack.pop(budget)?;
                    if !hand_root_to_parent(budget, root, stack)? {
                        return Ok(root);
                    }
                }
                UpdateStage::WaitForZero | UpdateStage::WaitForOne => {
                    return Err(budget.stop_error(CompilerError::Invalidated));
                }
            }
        }
    }

    fn remap<const N: usize>(
        &mut self,
        budget: &dyn Budget,
        roots: &mut [PlanRoot; N],
        branch_start: usize,
        leaf_start: usize,
    ) -> Result<(), CompilerError> {
        let branch_limit = self.branches.len();
        let leaf_limit = self.leaves.len();
        for (index, branch) in self.branches.iter_mut().enumerate() {
            branch
                .zero
                .remap(budget, branch_start, index, leaf_start, leaf_limit)?;
            branch
                .one
                .remap(budget, branch_start, index, leaf_start, leaf_limit)?;
        }
        for root in roots {
            root.remap(budget, branch_start, branch_limit)?;
        }
        Ok(())
    }

    fn finish<R: Copy>(
        self,
        budget: &dyn Budget,
        result: Result<R, CompilerError>,
    ) -> Result<R, CompilerError> {
        retire::finish(budget, self, result)
    }
}

impl<T: Copy> Retirement for Plan<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(4)?;
        let entries = self
            .branches
            .len()
            .checked_add(self.leaves.len())
            .ok_or_else(|| budget.overflow_error())?;
        let entries = u64::try_from(entries).map_err(|_| budget.overflow_error())?;
        budget.work(entries)?;
        retire::add(budget, 4, entries)
    }
}

#[cfg(test)]
struct MergeBuild<'budget, 'plan, T: Copy, F> {
    budget: &'budget dyn Budget,
    trie: &'budget Trie<T>,
    plan: &'plan mut Plan<T>,
    combine: F,
}

#[cfg(test)]
impl<T: Copy, F> MergeBuild<'_, '_, T, F>
where
    F: FnMut(u32, T, T) -> Result<T, CompilerError>,
{
    fn branches(
        &mut self,
        left: Option<usize>,
        right: Option<usize>,
        depth: usize,
        key: u32,
    ) -> Result<PlanRoot, CompilerError> {
        let (left_index, right_index) = match (left, right) {
            (None, right) => return Ok(PlanRoot::existing(right)),
            (left, None) => return Ok(PlanRoot::existing(left)),
            (Some(left), Some(right)) => (left, right),
        };
        self.budget.work(1)?;
        let left = self.trie.branch(self.budget, left_index)?;
        let right = self.trie.branch(self.budget, right_index)?;
        let last = depth + 1 == LEVELS;
        let zero = if last {
            self.leaves(left.zero, right.zero, key)?
        } else {
            self.branches(left.zero, right.zero, depth + 1, key)?
                .child()
        };
        let one_key = key | (1u32 << (u32::BITS as usize - depth - 1));
        let one = if last {
            self.leaves(left.one, right.one, one_key)?
        } else {
            self.branches(left.one, right.one, depth + 1, one_key)?
                .child()
        };
        self.plan.push_branch(self.budget, zero, one)
    }

    fn leaves(
        &mut self,
        left: Option<usize>,
        right: Option<usize>,
        key: u32,
    ) -> Result<PlanChild, CompilerError> {
        let (left, right) = match (left, right) {
            (None, None) => return Ok(PlanChild::EMPTY),
            (Some(index), None) | (None, Some(index)) => {
                return Ok(PlanChild::existing(Some(index)));
            }
            (Some(left), Some(right)) => (left, right),
        };
        self.budget.work(1)?;
        let left = self.trie.leaf(self.budget, left)?;
        let right = self.trie.leaf(self.budget, right)?;
        self.budget.poll()?;
        let value = (self.combine)(key, left, right)?;
        self.plan.push_leaf(self.budget, value)
    }
}

pub(super) struct Trie<T: Copy> {
    branches: Vec<Branch>,
    branch_capacity: u64,
    leaves: Vec<T>,
    leaf_capacity: u64,
}

impl<T: Copy> Trie<T> {
    pub(super) fn new() -> Self {
        Self {
            branches: Vec::new(),
            branch_capacity: 0,
            leaves: Vec::new(),
            leaf_capacity: 0,
        }
    }

    pub(super) fn get(
        &self,
        budget: &dyn Budget,
        root: TrieRoot<T>,
        key: u32,
    ) -> Result<Option<T>, CompilerError> {
        let Some(mut branch_index) = root.branch else {
            budget.work(1)?;
            budget.poll()?;
            return Ok(None);
        };

        for depth in 0..LEVELS {
            budget.work(1)?;
            let branch = self.branch(budget, branch_index)?;
            let Some(child) = branch.child(key_bit(key, depth)) else {
                budget.poll()?;
                return Ok(None);
            };
            if depth + 1 == LEVELS {
                budget.work(1)?;
                let value = self
                    .leaves
                    .get(child)
                    .copied()
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                budget.poll()?;
                return Ok(Some(value));
            }
            branch_index = child;
        }

        unreachable!("a u32 trie lookup has exactly 32 branch levels")
    }

    pub(super) fn insert(
        &mut self,
        budget: &dyn Budget,
        root: TrieRoot<T>,
        key: u32,
        value: T,
    ) -> Result<TrieRoot<T>, CompilerError> {
        let mut old_path = [Branch::EMPTY; LEVELS];
        let mut old_index = root.branch;
        for (depth, old_branch) in old_path.iter_mut().enumerate() {
            budget.work(1)?;
            let Some(index) = old_index else {
                continue;
            };
            *old_branch = self.branch(budget, index)?;
            old_index = if depth + 1 == LEVELS {
                None
            } else {
                old_branch.child(key_bit(key, depth))
            };
        }

        let leaf_index = self.leaves.len();
        let leaf_required = leaf_index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        let mut leaf_capacity = self.leaf_capacity;
        materialize::reserve_vec(budget, &mut self.leaves, &mut leaf_capacity, leaf_required)?;

        let branch_start = self.branches.len();
        let branch_required = branch_start
            .checked_add(LEVELS)
            .ok_or_else(|| budget.overflow_error())?;
        let mut branch_capacity = self.branch_capacity;
        materialize::reserve_vec(
            budget,
            &mut self.branches,
            &mut branch_capacity,
            branch_required,
        )?;

        budget.nodes(UPDATE_NODES)?;
        let permit = RetirementPermit::new(budget, UPDATE_NODES)?;
        budget.work(UPDATE_NODES)?;

        let mut staged = [Branch::EMPTY; LEVELS];
        let mut child = leaf_index;
        for depth in (0..LEVELS).rev() {
            let offset = LEVELS - depth - 1;
            staged[offset] = old_path[depth].with_child(key_bit(key, depth), child);
            child = branch_start
                .checked_add(offset)
                .ok_or_else(|| budget.overflow_error())?;
        }
        let new_root = TrieRoot {
            branch: Some(child),
            value: PhantomData,
        };

        budget.poll()?;
        Ok(permit
            .create(|| {
                self.leaves.push(value);
                self.branches.extend(staged);
                self.leaf_capacity = leaf_capacity;
                self.branch_capacity = branch_capacity;
                new_root
            })
            .into_inner())
    }

    #[cfg(test)]
    pub(super) fn insert_sorted(
        &mut self,
        budget: &dyn Budget,
        root: TrieRoot<T>,
        updates: &[(u32, T)],
    ) -> Result<TrieRoot<T>, CompilerError> {
        self.insert_sorted_many(budget, [root], [updates])
            .map(|roots| roots[0])
    }

    #[cfg(test)]
    pub(super) fn insert_sorted_many<const N: usize>(
        &mut self,
        budget: &dyn Budget,
        roots: [TrieRoot<T>; N],
        updates: [&[(u32, T)]; N],
    ) -> Result<[TrieRoot<T>; N], CompilerError> {
        self.insert_sorted_many_retiring(budget, roots, updates, 0)
    }

    pub(super) fn insert_sorted_many_retiring<const N: usize>(
        &mut self,
        budget: &dyn Budget,
        roots: [TrieRoot<T>; N],
        updates: [&[(u32, T)]; N],
        source_retirement: u64,
    ) -> Result<[TrieRoot<T>; N], CompilerError> {
        for update in updates {
            validate_sorted_unique(budget, update)?;
        }
        budget.poll()?;
        if updates.iter().all(|updates| updates.is_empty()) {
            budget.work(source_retirement)?;
            budget.poll()?;
            return Ok(roots);
        }

        let mut plan = Plan::new(budget)?;
        let mut stack = match UpdateStack::new(budget) {
            Ok(stack) => stack,
            Err(error) => return plan.finish(budget, Err(error)),
        };
        let built = (|| {
            let mut planned = roots.map(|root| PlanRoot::existing(root.branch));
            for index in 0..N {
                if !updates[index].is_empty() {
                    planned[index] = plan.apply_updates(
                        budget,
                        self,
                        roots[index].branch,
                        updates[index],
                        &mut stack,
                    )?;
                }
            }
            Ok(planned)
        })();
        let built = stack.finish(budget, built);
        self.complete_plan_many(budget, plan, built, source_retirement)
    }

    #[cfg(test)]
    pub(super) fn merge_with(
        &mut self,
        budget: &dyn Budget,
        left: TrieRoot<T>,
        right: TrieRoot<T>,
        combine: impl FnMut(u32, T, T) -> Result<T, CompilerError>,
    ) -> Result<TrieRoot<T>, CompilerError> {
        let mut plan = Plan::new(budget)?;
        let built = MergeBuild {
            budget,
            trie: self,
            plan: &mut plan,
            combine,
        }
        .branches(left.branch, right.branch, 0, 0);
        self.complete_plan(budget, plan, built)
    }

    pub(super) fn for_each(
        &self,
        budget: &dyn Budget,
        root: TrieRoot<T>,
        mut visit: impl FnMut(u32, T) -> Result<(), CompilerError>,
    ) -> Result<(), CompilerError> {
        let Some(root) = root.branch else {
            budget.work(1)?;
            return budget.poll();
        };
        self.walk_branch(budget, root, 0, 0, &mut visit)?;
        budget.poll()
    }

    #[cfg(test)]
    pub(super) fn logical_state(&self) -> (usize, u64, usize, u64) {
        (
            self.branches.len(),
            self.branch_capacity,
            self.leaves.len(),
            self.leaf_capacity,
        )
    }

    #[cfg(test)]
    pub(super) fn leaf_count(&self) -> usize {
        self.leaves.len()
    }

    #[cfg(test)]
    pub(super) fn logical_capacities(&self) -> (u64, u64) {
        (self.branch_capacity, self.leaf_capacity)
    }

    fn branch(&self, budget: &dyn Budget, index: usize) -> Result<Branch, CompilerError> {
        self.branches
            .get(index)
            .copied()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
    }

    fn complete_plan_many<const N: usize>(
        &mut self,
        budget: &dyn Budget,
        mut plan: Plan<T>,
        built: Result<[PlanRoot; N], CompilerError>,
        source_retirement: u64,
    ) -> Result<[TrieRoot<T>; N], CompilerError> {
        let root = match built {
            Ok(root) => root,
            Err(error) => return plan.finish(budget, Err(error)),
        };
        let retirement = match plan.retirement_work_in(budget) {
            Ok(retirement) => retirement,
            Err(error) => return plan.finish(budget, Err(error)),
        };
        match self.publish_plan_many(budget, &mut plan, root, retirement, source_retirement) {
            Ok(root) => {
                drop(plan);
                Ok(root)
            }
            Err(error) => plan.finish(budget, Err(error)),
        }
    }

    #[cfg(test)]
    fn complete_plan(
        &mut self,
        budget: &dyn Budget,
        plan: Plan<T>,
        built: Result<PlanRoot, CompilerError>,
    ) -> Result<TrieRoot<T>, CompilerError> {
        self.complete_plan_many(budget, plan, built.map(|root| [root]), 0)
            .map(|roots| roots[0])
    }

    fn walk_branch(
        &self,
        budget: &dyn Budget,
        branch_index: usize,
        depth: usize,
        key: u32,
        visit: &mut impl FnMut(u32, T) -> Result<(), CompilerError>,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        let branch = self.branch(budget, branch_index)?;
        if depth + 1 == LEVELS {
            if let Some(leaf) = branch.zero {
                self.visit_leaf(budget, leaf, key, visit)?;
            }
            if let Some(leaf) = branch.one {
                self.visit_leaf(budget, leaf, key | 1, visit)?;
            }
            return Ok(());
        }

        if let Some(zero) = branch.zero {
            self.walk_branch(budget, zero, depth + 1, key, visit)?;
        }
        if let Some(one) = branch.one {
            let bit = 1u32 << (u32::BITS as usize - depth - 1);
            self.walk_branch(budget, one, depth + 1, key | bit, visit)?;
        }
        Ok(())
    }

    fn publish_plan_many<const N: usize>(
        &mut self,
        budget: &dyn Budget,
        plan: &mut Plan<T>,
        mut roots: [PlanRoot; N],
        plan_retirement: u64,
        source_retirement: u64,
    ) -> Result<[TrieRoot<T>; N], CompilerError> {
        let branch_start = self.branches.len();
        let branch_required = branch_start
            .checked_add(plan.branches.len())
            .ok_or_else(|| budget.overflow_error())?;
        let leaf_start = self.leaves.len();
        let leaf_required = leaf_start
            .checked_add(plan.leaves.len())
            .ok_or_else(|| budget.overflow_error())?;
        plan.remap(budget, &mut roots, branch_start, leaf_start)?;
        let published = roots.map(|root| TrieRoot {
            branch: root.index,
            value: PhantomData,
        });

        if plan.branches.is_empty() && plan.leaves.is_empty() {
            budget.work(plan_retirement)?;
            budget.work(source_retirement)?;
            budget.poll()?;
            return Ok(published);
        }

        let mut branch_capacity = self.branch_capacity;
        if branch_required != branch_start {
            materialize::reserve_vec(
                budget,
                &mut self.branches,
                &mut branch_capacity,
                branch_required,
            )?;
        }
        let mut leaf_capacity = self.leaf_capacity;
        if leaf_required != leaf_start {
            materialize::reserve_vec(budget, &mut self.leaves, &mut leaf_capacity, leaf_required)?;
        }

        let nodes = plan
            .branches
            .len()
            .checked_add(plan.leaves.len())
            .ok_or_else(|| budget.overflow_error())?;
        let nodes = u64::try_from(nodes).map_err(|_| budget.overflow_error())?;
        budget.nodes(nodes)?;
        let permit = RetirementPermit::new(budget, nodes)?;
        budget.work(nodes)?;
        budget.work(plan_retirement)?;
        budget.work(source_retirement)?;
        budget.poll()?;

        Ok(permit
            .create(|| {
                self.leaves.extend(plan.leaves.iter().copied());
                self.branches
                    .extend(plan.branches.iter().map(|branch| Branch {
                        zero: branch.zero.index,
                        one: branch.one.index,
                    }));
                self.leaf_capacity = leaf_capacity;
                self.branch_capacity = branch_capacity;
                published
            })
            .into_inner())
    }

    #[cfg(test)]
    fn leaf(&self, budget: &dyn Budget, index: usize) -> Result<T, CompilerError> {
        self.leaves
            .get(index)
            .copied()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
    }

    fn visit_leaf(
        &self,
        budget: &dyn Budget,
        index: usize,
        key: u32,
        visit: &mut impl FnMut(u32, T) -> Result<(), CompilerError>,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        let value = self
            .leaves
            .get(index)
            .copied()
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.poll()?;
        visit(key, value)
    }
}

impl<T: Copy> Default for Trie<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy> Retirement for Trie<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(4)?;
        let entries = self
            .branches
            .len()
            .checked_add(self.leaves.len())
            .ok_or_else(|| budget.overflow_error())?;
        let entries = u64::try_from(entries).map_err(|_| budget.overflow_error())?;
        budget.work(entries)?;
        retire::add(budget, 4, entries)
    }
}

fn partition_by_bit<T: Copy>(
    budget: &dyn Budget,
    updates: &[(u32, T)],
    depth: usize,
) -> Result<usize, CompilerError> {
    let mut start = 0usize;
    let mut end = updates.len();
    while start < end {
        budget.work(1)?;
        let middle = start + (end - start) / 2;
        if key_bit(updates[middle].0, depth) {
            end = middle;
        } else {
            start = middle + 1;
        }
    }
    Ok(start)
}

fn hand_root_to_parent(
    budget: &dyn Budget,
    root: PlanRoot,
    stack: &mut UpdateStack,
) -> Result<bool, CompilerError> {
    let Some(parent) = stack.values.last_mut() else {
        return Ok(false);
    };
    match parent.stage {
        UpdateStage::WaitForZero => {
            parent.zero = root.child();
            parent.stage = UpdateStage::BuildOne;
        }
        UpdateStage::WaitForOne => {
            parent.one = root.child();
            parent.stage = UpdateStage::Complete;
        }
        UpdateStage::BuildZero | UpdateStage::BuildOne | UpdateStage::Complete => {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
    }
    Ok(true)
}

fn key_bit(key: u32, depth: usize) -> bool {
    let shift = u32::BITS as usize - depth - 1;
    key & (1u32 << shift) != 0
}

fn validate_sorted_unique<T: Copy>(
    budget: &dyn Budget,
    updates: &[(u32, T)],
) -> Result<(), CompilerError> {
    budget.work(1)?;
    for pair in updates.windows(2) {
        budget.work(1)?;
        if pair[0].0 >= pair[1].0 {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
