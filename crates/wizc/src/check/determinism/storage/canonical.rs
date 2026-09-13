use std::cmp::Ordering;

use crate::check::transaction::retire;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{self, Budget};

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
mod tests {
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::super::*;
    use super::*;
    use crate::check::transaction::retire;
    use crate::check::types::ModuleId;
    use crate::check::world;
    use crate::compiler_control::{
        CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage,
    };
    use crate::span::Span;

    #[test]
    fn fallible_sort_is_canonical_and_keeps_duplicate_source_order() {
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut values = CanonicalCandidates::new(&budget).unwrap();
        for value in [(2, 'a'), (1, 'a'), (2, 'b'), (0, 'a'), (1, 'b')] {
            values.push(&budget, value).unwrap();
        }
        values
            .sort_by(&budget, |left, right| Ok(left.0.cmp(&right.0)))
            .unwrap();
        values
            .dedup_by(&budget, |left, right| Ok(left.0 == right.0))
            .unwrap();
        assert_eq!(
            (0..values.len())
                .map(|index| values.get(index).unwrap())
                .collect::<Vec<_>>(),
            [(0, 'a'), (1, 'a'), (2, 'a')]
        );
        values.finish(&budget, Ok(())).unwrap();
    }

    fn unlimited() -> CompilerControl {
        CompilerControl::new(CompilerProfile::default())
    }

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

    fn return_value(
        workspace: &mut Workspace<'static>,
        budget: &dyn Budget,
        offset: u32,
    ) -> ValueId {
        let module = ModuleId(world::STD_MODULES as u32);
        workspace
            .value_created(
                budget,
                Site::new(module, Span::new(offset, offset + 1)),
                None,
            )
            .unwrap()
    }

    fn frame_values(workspace: &Workspace<'_>, frame: ReturnStackId) -> ValueListId {
        workspace.return_frames.values[frame.unwrap()].values
    }

    fn joined_sites(
        workspace: &Workspace<'_>,
        budget: &dyn Budget,
        value: ValueId,
    ) -> (Vec<u32>, bool) {
        let sites = workspace
            .value_known_entries(value)
            .map(|(_, channel)| match channel {
                ChannelId::Created { site, .. } => site.start,
                ChannelId::External { .. } => panic!("an unexpected external return channel"),
            })
            .collect();
        let (_, unknown) = workspace.value_direct(budget, value).unwrap();
        (sites, unknown)
    }

    fn empty_return_case(
        budget: &dyn Budget,
    ) -> (Workspace<'static>, ReturnStackId, ValueId, ValueId) {
        let mut workspace = Workspace::new(budget).unwrap();
        let first = return_value(&mut workspace, budget, 1);
        let second = return_value(&mut workspace, budget, 2);
        let frame = workspace.return_frame_push(budget, None).unwrap();
        (workspace, frame, first, second)
    }

    fn populated_return_case(
        budget: &dyn Budget,
    ) -> (Workspace<'static>, ReturnStackId, ValueListId) {
        let (mut workspace, frame, first, second) = empty_return_case(budget);
        let unknown = workspace.value_unknown(budget).unwrap();
        workspace.return_frame_add(budget, frame, second).unwrap();
        workspace.return_frame_add(budget, frame, first).unwrap();
        workspace.return_frame_add(budget, frame, first).unwrap();
        workspace.return_frame_add(budget, frame, unknown).unwrap();
        workspace.return_frame_add(budget, frame, None).unwrap();
        let values = frame_values(&workspace, frame);
        (workspace, frame, values)
    }

    #[test]
    fn return_frames_collect_join_and_isolate_nested_returns() {
        let budget = unlimited();
        let (mut workspace, parent, first, second) = empty_return_case(&budget);
        workspace.return_frame_add(&budget, parent, first).unwrap();
        let child = workspace.return_frame_push(&budget, parent).unwrap();
        let unknown = workspace.value_unknown(&budget).unwrap();
        for value in [second, first, first, unknown, None] {
            workspace.return_frame_add(&budget, child, value).unwrap();
        }

        let (joined, found_parent) = workspace.return_frame_pop(&budget, child).unwrap();
        assert_eq!(found_parent, parent);
        assert_eq!(
            joined_sites(&workspace, &budget, joined),
            (vec![1, 2], true)
        );
        let (joined_again, found_parent) = workspace.return_frame_pop(&budget, child).unwrap();
        assert_eq!(found_parent, parent);
        assert_eq!(
            joined_sites(&workspace, &budget, joined_again),
            (vec![1, 2], true)
        );

        let (parent_value, end) = workspace.return_frame_pop(&budget, parent).unwrap();
        assert_eq!(end, None);
        assert_eq!(
            joined_sites(&workspace, &budget, parent_value),
            (vec![1], false)
        );
        let discarded = workspace.return_frame_push(&budget, parent).unwrap();
        workspace
            .return_frame_add(&budget, discarded, second)
            .unwrap();
        assert_eq!(
            workspace.return_frame_discard(&budget, discarded).unwrap(),
            parent
        );
        let (parent_value, _) = workspace.return_frame_pop(&budget, parent).unwrap();
        assert_eq!(
            joined_sites(&workspace, &budget, parent_value),
            (vec![1], false)
        );
        retire::finish(&budget, workspace, Ok(())).unwrap();
    }

    #[test]
    fn return_frame_push_has_exact_and_one_under_resource_boundaries() {
        let seed = unlimited();
        let mut measured_workspace = Workspace::new(&seed).unwrap();
        let measured = unlimited();
        let frame = measured_workspace
            .return_frame_push(&measured, None)
            .unwrap();
        assert_eq!(frame, Some(0));
        let usage = measured.usage();
        assert!(usage.work > 0 && usage.storage > 0);
        retire::finish(&seed, measured_workspace, Ok(())).unwrap();

        let mut exact_workspace = Workspace::new(&seed).unwrap();
        let exact = limited(usage.work, usage.storage);
        assert_eq!(
            exact_workspace.return_frame_push(&exact, None).unwrap(),
            Some(0)
        );
        assert_eq!(exact.usage(), usage);
        retire::finish(&seed, exact_workspace, Ok(())).unwrap();

        for budget in [
            limited(usage.work - 1, usage.storage),
            limited(usage.work, usage.storage - 1),
        ] {
            let mut workspace = Workspace::new(&seed).unwrap();
            assert!(matches!(
                workspace.return_frame_push(&budget, None),
                Err(CompilerError::BudgetExceeded { .. })
            ));
            assert!(workspace.return_frames.values.is_empty());
            assert_eq!(workspace.return_frame_push(&seed, None).unwrap(), Some(0));
            retire::finish(&seed, workspace, Ok(())).unwrap();
        }
    }

    #[test]
    fn return_frame_discard_has_an_exact_work_boundary() {
        let seed = unlimited();
        let (measured_workspace, measured_frame, _, _) = empty_return_case(&seed);
        let measured = unlimited();
        assert_eq!(
            measured_workspace
                .return_frame_discard(&measured, measured_frame)
                .unwrap(),
            None
        );
        let usage = measured.usage();
        assert!(usage.work > 0);
        assert_eq!(usage.storage, 0);
        retire::finish(&seed, measured_workspace, Ok(())).unwrap();

        let (exact_workspace, exact_frame, _, _) = empty_return_case(&seed);
        let exact = limited(usage.work, 0);
        assert_eq!(
            exact_workspace
                .return_frame_discard(&exact, exact_frame)
                .unwrap(),
            None
        );
        assert_eq!(exact.usage(), usage);
        retire::finish(&seed, exact_workspace, Ok(())).unwrap();

        let (workspace, frame, _, _) = empty_return_case(&seed);
        let one_under = limited(usage.work - 1, 0);
        assert!(matches!(
            workspace.return_frame_discard(&one_under, frame),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(workspace.return_frame_discard(&seed, frame).unwrap(), None);
        retire::finish(&seed, workspace, Ok(())).unwrap();
    }

    #[test]
    fn return_frame_add_has_exact_and_one_under_resource_boundaries() {
        let seed = unlimited();
        let (mut measured_workspace, measured_frame, measured_value, _) = empty_return_case(&seed);
        let measured = unlimited();
        measured_workspace
            .return_frame_add(&measured, measured_frame, measured_value)
            .unwrap();
        let usage = measured.usage();
        assert!(usage.work > 0 && usage.storage > 0);
        retire::finish(&seed, measured_workspace, Ok(())).unwrap();

        let (mut exact_workspace, exact_frame, exact_value, _) = empty_return_case(&seed);
        let exact = limited(usage.work, usage.storage);
        exact_workspace
            .return_frame_add(&exact, exact_frame, exact_value)
            .unwrap();
        assert_eq!(exact.usage(), usage);
        retire::finish(&seed, exact_workspace, Ok(())).unwrap();

        for budget in [
            limited(usage.work - 1, usage.storage),
            limited(usage.work, usage.storage - 1),
        ] {
            let (mut workspace, frame, value, _) = empty_return_case(&seed);
            let before = frame_values(&workspace, frame);
            let list_len = workspace.value_list_entry_count();
            assert!(matches!(
                workspace.return_frame_add(&budget, frame, value),
                Err(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(frame_values(&workspace, frame), before);
            assert_eq!(workspace.value_list_entry_count(), list_len);
            workspace.return_frame_add(&seed, frame, value).unwrap();
            let (joined, _) = workspace.return_frame_pop(&seed, frame).unwrap();
            assert_eq!(joined_sites(&workspace, &seed, joined), (vec![1], false));
            retire::finish(&seed, workspace, Ok(())).unwrap();
        }
    }

    #[test]
    fn return_frame_join_has_exact_and_one_under_resource_boundaries() {
        let seed = unlimited();
        let (mut measured_workspace, measured_frame, _) = populated_return_case(&seed);
        let measured = unlimited();
        measured_workspace
            .return_frame_pop(&measured, measured_frame)
            .unwrap();
        let usage = measured.usage();
        assert!(usage.work > 0 && usage.storage > 0);
        retire::finish(&seed, measured_workspace, Ok(())).unwrap();

        let (mut exact_workspace, exact_frame, _) = populated_return_case(&seed);
        let exact = limited(usage.work, usage.storage);
        exact_workspace
            .return_frame_pop(&exact, exact_frame)
            .unwrap();
        assert_eq!(exact.usage(), usage);
        retire::finish(&seed, exact_workspace, Ok(())).unwrap();

        for budget in [
            limited(usage.work - 1, usage.storage),
            limited(usage.work, usage.storage - 1),
        ] {
            let (mut workspace, frame, values) = populated_return_case(&seed);
            assert!(matches!(
                workspace.return_frame_pop(&budget, frame),
                Err(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(frame_values(&workspace, frame), values);
            let (joined, parent) = workspace.return_frame_pop(&seed, frame).unwrap();
            assert_eq!(parent, None);
            assert_eq!(joined_sites(&workspace, &seed, joined), (vec![1, 2], true));
            retire::finish(&seed, workspace, Ok(())).unwrap();
        }
    }

    #[derive(Clone, Copy)]
    enum InjectedStop {
        Error,
        Cancel,
        Panic,
    }

    struct PollBudget {
        control: CompilerControl,
        target: Option<(usize, InjectedStop)>,
        polls: Cell<usize>,
        triggered: Cell<bool>,
    }

    impl PollBudget {
        fn new(target: Option<(usize, InjectedStop)>) -> Self {
            Self {
                control: unlimited(),
                target,
                polls: Cell::new(0),
                triggered: Cell::new(false),
            }
        }
    }

    impl Budget for PollBudget {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.control.charge(usage)
        }

        fn poll(&self) -> Result<(), CompilerError> {
            let poll = self.polls.get() + 1;
            self.polls.set(poll);
            let Some((target, stop)) = self.target else {
                return self.control.poll();
            };
            if poll != target {
                return self.control.poll();
            }
            self.triggered.set(true);
            match stop {
                InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
                InjectedStop::Cancel => {
                    self.control.cancel_handle().cancel();
                    self.control.poll()
                }
                InjectedStop::Panic => panic!("injected return-frame poll {target}"),
            }
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }
    }

    fn assert_stopped<R>(stop: InjectedStop, run: impl FnOnce() -> Result<R, CompilerError>) {
        match stop {
            InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
            InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
            InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
        }
    }

    #[test]
    fn return_frame_add_keeps_its_head_on_every_abnormal_poll() {
        let seed = unlimited();
        let (mut success_workspace, success_frame, success_value, _) = empty_return_case(&seed);
        let success = PollBudget::new(None);
        success_workspace
            .return_frame_add(&success, success_frame, success_value)
            .unwrap();
        let polls = success.polls.get();
        assert!(polls > 0);
        retire::finish(&seed, success_workspace, Ok(())).unwrap();

        for target in 1..=polls {
            for stop in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let (mut workspace, frame, value, _) = empty_return_case(&seed);
                let before = frame_values(&workspace, frame);
                let budget = PollBudget::new(Some((target, stop)));
                assert_stopped(stop, || workspace.return_frame_add(&budget, frame, value));
                assert!(budget.triggered.get());
                assert_eq!(frame_values(&workspace, frame), before);
                workspace.return_frame_add(&seed, frame, value).unwrap();
                let (joined, _) = workspace.return_frame_pop(&seed, frame).unwrap();
                assert_eq!(joined_sites(&workspace, &seed, joined), (vec![1], false));
                retire::finish(&seed, workspace, Ok(())).unwrap();
            }
        }
    }

    #[test]
    fn return_frame_join_is_retryable_after_every_abnormal_poll() {
        let seed = unlimited();
        let (mut success_workspace, success_frame, _) = populated_return_case(&seed);
        let success = PollBudget::new(None);
        success_workspace
            .return_frame_pop(&success, success_frame)
            .unwrap();
        let polls = success.polls.get();
        assert!(polls > 0);
        retire::finish(&seed, success_workspace, Ok(())).unwrap();

        for target in 1..=polls {
            for stop in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let (mut workspace, frame, values) = populated_return_case(&seed);
                let budget = PollBudget::new(Some((target, stop)));
                assert_stopped(stop, || workspace.return_frame_pop(&budget, frame));
                assert!(budget.triggered.get());
                assert_eq!(frame_values(&workspace, frame), values);
                let (joined, parent) = workspace.return_frame_pop(&seed, frame).unwrap();
                assert_eq!(parent, None);
                assert_eq!(joined_sites(&workspace, &seed, joined), (vec![1, 2], true));
                retire::finish(&seed, workspace, Ok(())).unwrap();
            }
        }
    }

    #[test]
    fn return_frame_discard_is_retryable_after_every_abnormal_poll() {
        let seed = unlimited();
        let (success_workspace, success_frame, _, _) = empty_return_case(&seed);
        let success = PollBudget::new(None);
        assert_eq!(
            success_workspace
                .return_frame_discard(&success, success_frame)
                .unwrap(),
            None
        );
        let polls = success.polls.get();
        assert_eq!(polls, 1);
        retire::finish(&seed, success_workspace, Ok(())).unwrap();

        for target in 1..=polls {
            for stop in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let (workspace, frame, _, _) = empty_return_case(&seed);
                let budget = PollBudget::new(Some((target, stop)));
                assert_stopped(stop, || workspace.return_frame_discard(&budget, frame));
                assert!(budget.triggered.get());
                assert_eq!(workspace.return_frame_discard(&seed, frame).unwrap(), None);
                retire::finish(&seed, workspace, Ok(())).unwrap();
            }
        }
    }

    struct AdmissionBudget {
        control: CompilerControl,
        target: usize,
        stop: InjectedStop,
        seen: Cell<usize>,
        triggered: Cell<bool>,
    }

    impl AdmissionBudget {
        fn new(target: usize, stop: InjectedStop) -> Self {
            Self {
                control: unlimited(),
                target,
                stop,
                seen: Cell::new(0),
                triggered: Cell::new(false),
            }
        }
    }

    impl Budget for AdmissionBudget {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.control.charge(usage)
        }

        fn poll(&self) -> Result<(), CompilerError> {
            self.control.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }

        fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
            self.control.work(work)?;
            let seen = self.seen.get() + 1;
            self.seen.set(seen);
            if seen != self.target {
                return Ok(());
            }
            self.triggered.set(true);
            match self.stop {
                InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
                InjectedStop::Cancel => {
                    self.control.cancel_handle().cancel();
                    self.control.poll()
                }
                InjectedStop::Panic => panic!("injected return-frame retirement admission"),
            }
        }
    }

    #[test]
    fn return_frame_push_is_retryable_after_every_abnormal_admission() {
        let seed = unlimited();
        let mut success_workspace = Workspace::new(&seed).unwrap();
        let success = AdmissionBudget::new(usize::MAX, InjectedStop::Error);
        assert_eq!(
            success_workspace.return_frame_push(&success, None).unwrap(),
            Some(0)
        );
        let admissions = success.seen.get();
        assert_eq!(admissions, 1);
        retire::finish(&seed, success_workspace, Ok(())).unwrap();

        for target in 1..=admissions {
            for stop in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let mut workspace = Workspace::new(&seed).unwrap();
                let budget = AdmissionBudget::new(target, stop);
                assert_stopped(stop, || workspace.return_frame_push(&budget, None));
                assert!(budget.triggered.get());
                assert!(workspace.return_frames.values.is_empty());
                assert_eq!(workspace.return_frame_push(&seed, None).unwrap(), Some(0));
                retire::finish(&seed, workspace, Ok(())).unwrap();
            }
        }
    }
}
