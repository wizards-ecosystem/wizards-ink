use super::*;

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::determinism::storage::*;
use crate::check::transaction::retire;
use crate::check::types::ModuleId;
use crate::check::world;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::span::Span;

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

fn return_value(workspace: &mut Workspace<'static>, budget: &dyn Budget, offset: u32) -> ValueId {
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

fn empty_return_case(budget: &dyn Budget) -> (Workspace<'static>, ReturnStackId, ValueId, ValueId) {
    let mut workspace = Workspace::new(budget).unwrap();
    let first = return_value(&mut workspace, budget, 1);
    let second = return_value(&mut workspace, budget, 2);
    let frame = workspace.return_frame_push(budget, None).unwrap();
    (workspace, frame, first, second)
}

fn populated_return_case(budget: &dyn Budget) -> (Workspace<'static>, ReturnStackId, ValueListId) {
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

fn assert_stopped<R>(stop: InjectedStop, run: impl FnOnce() -> Result<R, CompilerError>) {
    match stop {
        InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
}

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
