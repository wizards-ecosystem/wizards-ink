use crate::check::determinism::ExprId;
use crate::check::determinism::storage::{
    BindingBatch, CallableTarget, CallableValueId, CaptureSnapshot, Workspace,
};
use crate::check::transaction::retire;
use crate::check::types::{BuiltinId, FnId, ModuleId};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use std::cmp::Ordering;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CallableStorageState {
    targets: usize,
    target_capacity: u64,
    records: usize,
    record_capacity: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClosureStorageState {
    callables: CallableStorageState,
    bindings: (usize, u64, usize, u64),
}

fn callable_storage_state(workspace: &Workspace<'_>) -> CallableStorageState {
    CallableStorageState {
        targets: workspace.callable_targets.values.len(),
        target_capacity: workspace.callable_targets.capacity,
        records: workspace.callables.values.len(),
        record_capacity: workspace.callables.capacity,
    }
}

fn closure_storage_state(workspace: &Workspace<'_>) -> ClosureStorageState {
    ClosureStorageState {
        callables: callable_storage_state(workspace),
        bindings: workspace.bindings.logical_state(),
    }
}

fn capture_batch(workspace: &Workspace<'_>, budget: &dyn Budget) -> BindingBatch {
    let mut captures = workspace.begin_captures(budget).unwrap();
    workspace
        .push_capture(budget, &mut captures, None, None)
        .unwrap();
    captures
}

fn assert_single_closure(
    workspace: &Workspace<'_>,
    budget: &dyn Budget,
    callable: CallableValueId,
) {
    let (targets, unknown) = workspace.callable_info(callable);
    assert_eq!(targets.len, 1);
    assert!(!unknown);
    let CallableTarget::Closure {
        module,
        expr,
        captures,
    } = workspace.callable_target(targets, 0)
    else {
        panic!("expected a closure target")
    };
    assert_eq!(module, ModuleId(7));
    assert_eq!(expr, ExprId(11));
    assert_eq!(captures.len, 1);
    let binding = workspace
        .bindings
        .get(budget, captures.root, 0)
        .unwrap()
        .expect("the captured binding");
    assert_eq!(binding.value, None);
    assert_eq!(binding.callable, None);
    assert_eq!(binding.born, None);
}

fn named(workspace: &mut Workspace<'static>, budget: &dyn Budget, id: u32) -> CallableValueId {
    workspace
        .callable_single(budget, CallableTarget::Named(FnId(id)))
        .unwrap()
}

fn builtin(workspace: &mut Workspace<'static>, budget: &dyn Budget, id: u32) -> CallableValueId {
    workspace
        .callable_single(budget, CallableTarget::Builtin(BuiltinId(id)))
        .unwrap()
}

fn assert_named_builtin(workspace: &Workspace<'_>, callable: CallableValueId, unknown: bool) {
    let (targets, found_unknown) = workspace.callable_info(callable);
    assert_eq!(targets.len, 2);
    assert_eq!(found_unknown, unknown);
    assert!(matches!(
        workspace.callable_target(targets, 0),
        CallableTarget::Named(FnId(0))
    ));
    assert!(matches!(
        workspace.callable_target(targets, 1),
        CallableTarget::Builtin(BuiltinId(0))
    ));
}

fn merge_fixture() -> (Workspace<'static>, CallableValueId, CallableValueId) {
    let budget = unlimited();
    let mut workspace = Workspace::new(&budget).unwrap();
    let left = named(&mut workspace, &budget, 0);
    let right = builtin(&mut workspace, &budget, 0);
    (workspace, left, right)
}

#[test]
fn singleton_duplicates_collapse_to_the_existing_record() {
    let budget = unlimited();
    let mut workspace = Workspace::new(&budget).unwrap();
    let first = named(&mut workspace, &budget, 0);
    let second = named(&mut workspace, &budget, 0);
    let before = callable_storage_state(&workspace);

    assert_eq!(
        workspace.callable_merge(&budget, first, second).unwrap(),
        first
    );
    assert_eq!(callable_storage_state(&workspace), before);
    let (targets, unknown) = workspace.callable_info(first);
    assert_eq!(targets.len, 1);
    assert!(!unknown);
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

#[test]
fn alternating_unions_do_not_double_the_same_target_set() {
    let budget = unlimited();
    let (mut workspace, named, builtin) = merge_fixture();
    let mut left = workspace.callable_merge(&budget, named, builtin).unwrap();
    let mut right = workspace.callable_merge(&budget, builtin, named).unwrap();
    assert_named_builtin(&workspace, left, false);
    assert_named_builtin(&workspace, right, false);
    let stable = callable_storage_state(&workspace);

    for _ in 0..64 {
        left = workspace.callable_merge(&budget, left, right).unwrap();
        right = workspace.callable_merge(&budget, right, left).unwrap();
        assert_named_builtin(&workspace, left, false);
        assert_named_builtin(&workspace, right, false);
        assert_eq!(callable_storage_state(&workspace), stable);
    }
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

fn capture_snapshot(workspace: &mut Workspace<'static>, budget: &dyn Budget) -> CaptureSnapshot {
    let mut captures = workspace.begin_captures(budget).unwrap();
    workspace
        .push_capture(budget, &mut captures, None, None)
        .unwrap();
    workspace.finish_capture_build(budget, captures).unwrap()
}

fn closure(
    workspace: &mut Workspace<'static>,
    budget: &dyn Budget,
    captures: CaptureSnapshot,
) -> CallableValueId {
    closure_at(workspace, budget, ModuleId(7), ExprId(11), captures)
}

fn closure_at(
    workspace: &mut Workspace<'static>,
    budget: &dyn Budget,
    module: ModuleId,
    expr: ExprId,
    captures: CaptureSnapshot,
) -> CallableValueId {
    workspace
        .callable_single(
            budget,
            CallableTarget::Closure {
                module,
                expr,
                captures,
            },
        )
        .unwrap()
}

#[test]
fn callable_targets_have_one_total_canonical_order() {
    let budget = unlimited();
    let mut workspace = Workspace::new(&budget).unwrap();
    let captures = capture_snapshot(&mut workspace, &budget);
    let closure_high = closure_at(&mut workspace, &budget, ModuleId(8), ExprId(3), captures);
    let closure_low = closure_at(&mut workspace, &budget, ModuleId(7), ExprId(11), captures);
    let builtin_high = builtin(&mut workspace, &budget, 1);
    let builtin_low = builtin(&mut workspace, &budget, 0);
    let named_high = named(&mut workspace, &budget, 1);
    let named_low = named(&mut workspace, &budget, 0);

    let mut union = None;
    for callable in [
        closure_high,
        builtin_high,
        named_high,
        closure_low,
        builtin_low,
        named_low,
    ] {
        union = workspace.callable_merge(&budget, union, callable).unwrap();
    }
    let (targets, unknown) = workspace.callable_info(union);
    assert_eq!(targets.len, 6);
    assert!(!unknown);
    assert!(matches!(
        workspace.callable_target(targets, 0),
        CallableTarget::Named(FnId(0))
    ));
    assert!(matches!(
        workspace.callable_target(targets, 1),
        CallableTarget::Named(FnId(1))
    ));
    assert!(matches!(
        workspace.callable_target(targets, 2),
        CallableTarget::Builtin(BuiltinId(0))
    ));
    assert!(matches!(
        workspace.callable_target(targets, 3),
        CallableTarget::Builtin(BuiltinId(1))
    ));
    for index in 1..targets.len {
        let previous = workspace.callable_target(targets, index - 1);
        let current = workspace.callable_target(targets, index);
        assert_eq!(
            workspace
                .callable_target_cmp(&budget, previous, current)
                .unwrap(),
            Ordering::Less
        );
    }
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

#[test]
fn closure_targets_use_the_immutable_capture_snapshot_as_identity() {
    let budget = unlimited();
    let mut workspace = Workspace::new(&budget).unwrap();
    let shared = capture_snapshot(&mut workspace, &budget);
    let shared_left = closure(&mut workspace, &budget, shared);
    let shared_right = closure(&mut workspace, &budget, shared);
    assert_eq!(
        workspace
            .callable_merge(&budget, shared_left, shared_right)
            .unwrap(),
        shared_left
    );

    let distinct_left = capture_snapshot(&mut workspace, &budget);
    let distinct_right = capture_snapshot(&mut workspace, &budget);
    assert!(distinct_left.root != distinct_right.root);
    let distinct_left = closure(&mut workspace, &budget, distinct_left);
    let distinct_right = closure(&mut workspace, &budget, distinct_right);
    let merged = workspace
        .callable_merge(&budget, distinct_left, distinct_right)
        .unwrap();
    let (targets, unknown) = workspace.callable_info(merged);
    assert_eq!(targets.len, 2);
    assert!(!unknown);
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

#[test]
fn subset_and_unknown_unions_reuse_the_semantic_superset() {
    let budget = unlimited();
    let (mut workspace, named, builtin) = merge_fixture();
    let both = workspace.callable_merge(&budget, named, builtin).unwrap();
    let stable = callable_storage_state(&workspace);
    assert_eq!(
        workspace.callable_merge(&budget, both, named).unwrap(),
        both
    );
    assert_eq!(
        workspace.callable_merge(&budget, named, both).unwrap(),
        both
    );
    assert_eq!(callable_storage_state(&workspace), stable);

    let unknown = workspace.callable_unknown(&budget).unwrap();
    let unknown_both = workspace.callable_merge(&budget, both, unknown).unwrap();
    assert_named_builtin(&workspace, unknown_both, true);
    let stable = callable_storage_state(&workspace);
    for (left, right) in [
        (unknown_both, named),
        (named, unknown_both),
        (unknown_both, unknown),
        (unknown, unknown_both),
    ] {
        assert_eq!(
            workspace.callable_merge(&budget, left, right).unwrap(),
            unknown_both
        );
        assert_eq!(callable_storage_state(&workspace), stable);
    }
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

#[test]
fn canonical_union_has_exact_and_one_under_resource_boundaries() {
    let (mut measured_workspace, measured_left, measured_right) = merge_fixture();
    let measured = unlimited();
    measured_workspace
        .callable_merge(&measured, measured_left, measured_right)
        .unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0 && usage.storage > 0);
    retire::finish(&unlimited(), measured_workspace, Ok(())).unwrap();

    let (mut exact_workspace, exact_left, exact_right) = merge_fixture();
    let exact = limited(usage.work, usage.storage);
    exact_workspace
        .callable_merge(&exact, exact_left, exact_right)
        .unwrap();
    assert_eq!(exact.usage(), usage);
    retire::finish(&unlimited(), exact_workspace, Ok(())).unwrap();

    for budget in [
        limited(usage.work - 1, usage.storage),
        limited(usage.work, usage.storage - 1),
    ] {
        let (mut workspace, left, right) = merge_fixture();
        let before = callable_storage_state(&workspace);
        assert!(matches!(
            workspace.callable_merge(&budget, left, right),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(callable_storage_state(&workspace), before);
        retire::finish(&unlimited(), workspace, Ok(())).unwrap();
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
            InjectedStop::Panic => panic!("injected callable poll {target}"),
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
fn every_union_poll_preserves_callable_storage_on_abnormal_exit() {
    let (mut success_workspace, success_left, success_right) = merge_fixture();
    let success = PollBudget::new(None);
    success_workspace
        .callable_merge(&success, success_left, success_right)
        .unwrap();
    let polls = success.polls.get();
    assert!(polls > 0);
    retire::finish(&unlimited(), success_workspace, Ok(())).unwrap();

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let (mut workspace, left, right) = merge_fixture();
            let before = callable_storage_state(&workspace);
            let budget = PollBudget::new(Some((target, stop)));
            assert_stopped(stop, || workspace.callable_merge(&budget, left, right));
            assert!(budget.triggered.get());
            assert_eq!(callable_storage_state(&workspace), before);
            retire::finish(&unlimited(), workspace, Ok(())).unwrap();
        }
    }
}

#[test]
fn every_closure_poll_preserves_callable_and_capture_storage_on_abnormal_exit() {
    let seed = unlimited();
    let mut success_workspace = Workspace::new(&seed).unwrap();
    let success_captures = capture_batch(&success_workspace, &seed);
    let success = PollBudget::new(None);
    let callable = success_workspace
        .callable_closure(&success, ModuleId(7), ExprId(11), success_captures)
        .unwrap();
    let polls = success.polls.get();
    assert!(polls > 0);
    assert_single_closure(&success_workspace, &seed, callable);
    retire::finish(&seed, success_workspace, Ok(())).unwrap();

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let seed = unlimited();
            let mut workspace = Workspace::new(&seed).unwrap();
            let captures = capture_batch(&workspace, &seed);
            let before = closure_storage_state(&workspace);
            let budget = PollBudget::new(Some((target, stop)));
            assert_stopped(stop, || {
                workspace.callable_closure(&budget, ModuleId(7), ExprId(11), captures)
            });
            assert!(budget.triggered.get());
            assert_eq!(closure_storage_state(&workspace), before);

            let captures = capture_batch(&workspace, &seed);
            let callable = workspace
                .callable_closure(&seed, ModuleId(7), ExprId(11), captures)
                .unwrap();
            assert_single_closure(&workspace, &seed, callable);
            retire::finish(&seed, workspace, Ok(())).unwrap();
        }
    }
}

struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, InjectedStop)>,
    seen: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
}

impl AdmissionBudget {
    fn new(target: Option<(usize, InjectedStop)>) -> Self {
        Self {
            control: unlimited(),
            target,
            seen: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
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
        self.admitted.borrow_mut().push(work);
        let seen = self.seen.get() + 1;
        self.seen.set(seen);
        let Some((target, stop)) = self.target else {
            return Ok(());
        };
        if seen != target {
            return Ok(());
        }
        match stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected callable admission {target}"),
        }
    }
}

#[test]
fn every_union_admission_preserves_callable_storage_on_abnormal_exit() {
    let (mut success_workspace, success_left, success_right) = merge_fixture();
    let success = AdmissionBudget::new(None);
    success_workspace
        .callable_merge(&success, success_left, success_right)
        .unwrap();
    let expected = success.admitted.borrow().clone();
    assert_eq!(expected, [3, 1, 1, 1, 1, 3]);
    retire::finish(&unlimited(), success_workspace, Ok(())).unwrap();

    for target in 1..=expected.len() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let (mut workspace, left, right) = merge_fixture();
            let before = callable_storage_state(&workspace);
            let budget = AdmissionBudget::new(Some((target, stop)));
            assert_stopped(stop, || workspace.callable_merge(&budget, left, right));
            assert_eq!(budget.seen.get(), target);
            assert_eq!(budget.admitted.borrow().as_slice(), &expected[..target]);
            assert_eq!(callable_storage_state(&workspace), before);
            retire::finish(&unlimited(), workspace, Ok(())).unwrap();
        }
    }
}

#[test]
fn every_closure_admission_preserves_callable_and_capture_storage_on_abnormal_exit() {
    let seed = unlimited();
    let mut success_workspace = Workspace::new(&seed).unwrap();
    let success_captures = capture_batch(&success_workspace, &seed);
    let success = AdmissionBudget::new(None);
    let callable = success_workspace
        .callable_closure(&success, ModuleId(7), ExprId(11), success_captures)
        .unwrap();
    let expected = success.admitted.borrow().clone();
    assert!(expected.len() > 32);
    assert_eq!(expected[0], 2);
    assert_single_closure(&success_workspace, &seed, callable);
    retire::finish(&seed, success_workspace, Ok(())).unwrap();

    for target in 1..=expected.len() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let seed = unlimited();
            let mut workspace = Workspace::new(&seed).unwrap();
            let captures = capture_batch(&workspace, &seed);
            let before = closure_storage_state(&workspace);
            let budget = AdmissionBudget::new(Some((target, stop)));
            assert_stopped(stop, || {
                workspace.callable_closure(&budget, ModuleId(7), ExprId(11), captures)
            });
            assert_eq!(budget.seen.get(), target);
            assert_eq!(budget.admitted.borrow().as_slice(), &expected[..target]);
            assert_eq!(closure_storage_state(&workspace), before);

            let captures = capture_batch(&workspace, &seed);
            let callable = workspace
                .callable_closure(&seed, ModuleId(7), ExprId(11), captures)
                .unwrap();
            assert_single_closure(&workspace, &seed, callable);
            retire::finish(&seed, workspace, Ok(())).unwrap();
        }
    }
}

#[test]
fn repeated_environment_unions_stabilize_after_the_first_callable_union() {
    let budget = unlimited();
    let (mut workspace, named, builtin) = merge_fixture();
    let left = workspace
        .env_set_local_callable(&budget, None, 9, named)
        .unwrap();
    let right = workspace
        .env_set_local_callable(&budget, None, 9, builtin)
        .unwrap();
    let merged = workspace.env_merge(&budget, left, right).unwrap();
    assert_named_builtin(
        &workspace,
        workspace
            .env_local_callable(&budget, merged, 9)
            .unwrap()
            .unwrap(),
        false,
    );
    let stable = (
        callable_storage_state(&workspace),
        workspace.local_binding_count(),
        workspace.env_count(),
        workspace.env_capacities(),
    );

    for branch in [left, right].into_iter().cycle().take(128) {
        assert_eq!(
            workspace.env_merge(&budget, merged, branch).unwrap(),
            merged
        );
        assert_eq!(
            (
                callable_storage_state(&workspace),
                workspace.local_binding_count(),
                workspace.env_count(),
                workspace.env_capacities(),
            ),
            stable
        );
    }
    retire::finish(&budget, workspace, Ok(())).unwrap();
}
