use super::*;

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::LOGICAL_NODE_BYTES;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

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
            InjectedStop::Panic => panic!("injected trie poll {target}"),
        }
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

struct SecondRootPollBudget {
    control: CompilerControl,
    stop: InjectedStop,
    node_calls: Cell<usize>,
    armed: Cell<bool>,
    triggered: Cell<bool>,
}

impl SecondRootPollBudget {
    fn new(stop: InjectedStop) -> Self {
        Self {
            control: unlimited(),
            stop,
            node_calls: Cell::new(0),
            armed: Cell::new(false),
            triggered: Cell::new(false),
        }
    }
}

impl Budget for SecondRootPollBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        if !self.armed.replace(false) {
            return self.control.poll();
        }
        self.triggered.set(true);
        match self.stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected second-root plan poll"),
        }
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn nodes(&self, count: u64) -> Result<(), CompilerError> {
        let calls = self.node_calls.get() + 1;
        self.node_calls.set(calls);
        let storage = count
            .checked_mul(LOGICAL_NODE_BYTES)
            .ok_or_else(|| self.overflow_error())?;
        self.control.charge(CompilerUsage {
            storage,
            ..CompilerUsage::default()
        })?;
        if calls == 3 + LEVELS + UPDATE_NODES as usize {
            self.armed.set(true);
        }
        Ok(())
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
            InjectedStop::Panic => panic!("injected trie retirement admission"),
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

fn path_depth<T: Copy>(trie: &Trie<T>, root: TrieRoot<T>, key: u32) -> usize {
    let mut branch = root.branch;
    for depth in 0..LEVELS {
        let found = trie.branches[branch.expect("an existing trie branch")];
        let child = found.child(key_bit(key, depth));
        if depth + 1 == LEVELS {
            assert!(child.is_some_and(|index| index < trie.leaves.len()));
            return depth + 1;
        }
        branch = child;
    }
    unreachable!("a u32 path has exactly 32 branches")
}

fn branch_at<T: Copy>(trie: &Trie<T>, root: TrieRoot<T>, key: u32, depth: usize) -> usize {
    let mut branch = root.branch.expect("a nonempty trie root");
    for level in 0..depth {
        branch = trie.branches[branch]
            .child(key_bit(key, level))
            .expect("an existing trie path");
    }
    branch
}

fn batch_seeded() -> (Trie<u32>, TrieRoot<u32>) {
    let budget = unlimited();
    let mut trie = Trie::new();
    let root = trie.insert(&budget, TrieRoot::EMPTY, 7, 11).unwrap();
    (trie, root)
}

fn overlapping_roots() -> (Trie<u32>, TrieRoot<u32>, TrieRoot<u32>) {
    let budget = unlimited();
    let mut trie = Trie::new();
    let left = trie.insert(&budget, TrieRoot::EMPTY, 7, 10).unwrap();
    let right = trie.insert(&budget, TrieRoot::EMPTY, 7, 20).unwrap();
    (trie, left, right)
}

fn seeded() -> (Trie<u32>, TrieRoot<u32>) {
    let budget = unlimited();
    let mut trie = Trie::new();
    let root = trie.insert(&budget, TrieRoot::EMPTY, 7, 11).unwrap();
    (trie, root)
}

fn stopped_update(stop: InjectedStop, target: usize) {
    let (mut trie, root) = seeded();
    let before = trie.logical_state();
    let budget = PollBudget::new(Some((target, stop)));
    let mut run = || trie.insert(&budget, root, 9, 13);
    match stop {
        InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
    assert!(budget.triggered.get());
    assert_eq!(trie.logical_state(), before);
    assert_eq!(trie.get(&unlimited(), root, 7), Ok(Some(11)));
    assert_eq!(trie.get(&unlimited(), root, 9), Ok(None));
}

fn stopped_batch(stop: InjectedStop, target: usize) {
    let (mut trie, root) = batch_seeded();
    let before = trie.logical_state();
    let budget = PollBudget::new(Some((target, stop)));
    let mut run = || trie.insert_sorted(&budget, root, &[(8, 12)]);
    match stop {
        InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
    assert!(budget.triggered.get());
    assert_eq!(trie.logical_state(), before);
    assert_eq!(trie.get(&unlimited(), root, 7), Ok(Some(11)));
    assert_eq!(trie.get(&unlimited(), root, 8), Ok(None));
}

fn stopped_merge_poll(stop: InjectedStop, target: usize) {
    let (mut trie, left, right) = overlapping_roots();
    let before = trie.logical_state();
    let budget = PollBudget::new(Some((target, stop)));
    let mut run = || trie.merge_with(&budget, left, right, |_, left, right| Ok(left + right));
    match stop {
        InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
    assert!(budget.triggered.get());
    assert_eq!(trie.logical_state(), before);
    assert_eq!(trie.get(&unlimited(), left, 7), Ok(Some(10)));
    assert_eq!(trie.get(&unlimited(), right, 7), Ok(Some(20)));
}

fn stopped_batch_admission(stop: InjectedStop, target: usize) {
    let (mut trie, root) = batch_seeded();
    let before = trie.logical_state();
    let budget = AdmissionBudget::new(target, stop);
    let mut run = || trie.insert_sorted(&budget, root, &[(8, 12)]);
    match stop {
        InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
    assert!(budget.triggered.get());
    assert_eq!(trie.logical_state(), before);
    assert_eq!(trie.get(&unlimited(), root, 7), Ok(Some(11)));
}

fn stopped_merge_admission(stop: InjectedStop, target: usize) {
    let (mut trie, left, right) = overlapping_roots();
    let before = trie.logical_state();
    let budget = AdmissionBudget::new(target, stop);
    let mut run = || trie.merge_with(&budget, left, right, |_, left, right| Ok(left + right));
    match stop {
        InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
    assert!(budget.triggered.get());
    assert_eq!(trie.logical_state(), before);
    assert_eq!(trie.get(&unlimited(), left, 7), Ok(Some(10)));
    assert_eq!(trie.get(&unlimited(), right, 7), Ok(Some(20)));
}

#[test]
fn point_updates_have_exact_shape_and_preserve_every_snapshot() {
    let budget = unlimited();
    let mut trie = Trie::new();
    let empty = TrieRoot::EMPTY;
    let low = trie.insert(&budget, empty, u32::MIN, 10).unwrap();
    let both = trie.insert(&budget, low, u32::MAX, 20).unwrap();
    let replaced = trie.insert(&budget, both, u32::MIN, 30).unwrap();

    assert_eq!(trie.logical_state().0, 3 * LEVELS);
    assert_eq!(trie.logical_state().2, 3);
    assert_eq!(path_depth(&trie, low, u32::MIN), LEVELS);
    assert_eq!(path_depth(&trie, both, u32::MAX), LEVELS);
    assert_eq!(path_depth(&trie, replaced, u32::MIN), LEVELS);

    assert_eq!(trie.get(&budget, empty, u32::MIN), Ok(None));
    assert_eq!(trie.get(&budget, low, u32::MIN), Ok(Some(10)));
    assert_eq!(trie.get(&budget, low, u32::MAX), Ok(None));
    assert_eq!(trie.get(&budget, both, u32::MIN), Ok(Some(10)));
    assert_eq!(trie.get(&budget, both, u32::MAX), Ok(Some(20)));
    assert_eq!(trie.get(&budget, replaced, u32::MIN), Ok(Some(30)));
    assert_eq!(trie.get(&budget, replaced, u32::MAX), Ok(Some(20)));
}

#[test]
fn a_stored_none_is_distinct_from_an_absent_key() {
    let budget = unlimited();
    let mut trie = Trie::<Option<u32>>::new();
    let empty = TrieRoot::EMPTY;
    let none = trie.insert(&budget, empty, 17, None).unwrap();
    let some = trie.insert(&budget, none, 17, Some(8)).unwrap();

    assert_eq!(trie.get(&budget, empty, 17), Ok(None));
    assert_eq!(trie.get(&budget, none, 17), Ok(Some(None)));
    assert_eq!(trie.get(&budget, none, 18), Ok(None));
    assert_eq!(trie.get(&budget, some, 17), Ok(Some(Some(8))));
    assert_eq!(trie.get(&budget, none, 17), Ok(Some(None)));
}

#[test]
fn walking_uses_numeric_zero_before_one_order() {
    let budget = unlimited();
    let mut trie = Trie::new();
    let mut root = TrieRoot::EMPTY;
    for key in [u32::MAX, 1 << 31, 1, u32::MAX - 1, 0] {
        root = trie.insert(&budget, root, key, key).unwrap();
    }

    let mut found = Vec::new();
    trie.for_each(&budget, root, |key, value| {
        found.push((key, value));
        Ok(())
    })
    .unwrap();
    assert_eq!(
        found,
        [
            (0, 0),
            (1, 1),
            (1 << 31, 1 << 31),
            (u32::MAX - 1, u32::MAX - 1),
            (u32::MAX, u32::MAX),
        ]
    );
}

#[test]
fn a_dense_batch_builds_only_unique_prefixes_and_shares_untouched_subtrees() {
    let budget = unlimited();
    let mut trie = Trie::new();
    let updates: Vec<_> = (0..8).map(|key| (key, key + 10)).collect();
    let dense = trie
        .insert_sorted(&budget, TrieRoot::EMPTY, &updates)
        .unwrap();

    assert_eq!(trie.logical_state().0, 36);
    assert_eq!(trie.logical_state().2, 8);
    for (key, value) in updates {
        assert_eq!(trie.get(&budget, dense, key), Ok(Some(value)));
    }

    let before = trie.logical_state();
    let replaced = trie.insert_sorted(&budget, dense, &[(0, 99)]).unwrap();
    assert_eq!(trie.logical_state().0 - before.0, LEVELS);
    assert_eq!(trie.logical_state().2 - before.2, 1);
    let old_split = trie.branches[branch_at(&trie, dense, 0, 29)];
    let new_split = trie.branches[branch_at(&trie, replaced, 0, 29)];
    assert_eq!(new_split.one, old_split.one);
    assert_eq!(trie.get(&budget, dense, 0), Ok(Some(10)));
    assert_eq!(trie.get(&budget, replaced, 0), Ok(Some(99)));
    assert_eq!(trie.get(&budget, replaced, 7), Ok(Some(17)));
}

#[test]
fn two_dense_roots_publish_from_one_shared_plan() {
    let budget = unlimited();
    let mut trie = Trie::new();
    let low: Vec<_> = (0..8).map(|key| (key, key + 10)).collect();
    let high: Vec<_> = (16..24).map(|key| (key, key + 20)).collect();
    let [low_root, high_root] = trie
        .insert_sorted_many(&budget, [TrieRoot::EMPTY, TrieRoot::EMPTY], [&low, &high])
        .unwrap();

    assert_eq!(trie.logical_state().0, 72);
    assert_eq!(trie.logical_state().2, 16);
    for (key, value) in low {
        assert_eq!(trie.get(&budget, low_root, key), Ok(Some(value)));
        assert_eq!(trie.get(&budget, high_root, key), Ok(None));
    }
    for (key, value) in high {
        assert_eq!(trie.get(&budget, high_root, key), Ok(Some(value)));
        assert_eq!(trie.get(&budget, low_root, key), Ok(None));
    }
}

#[test]
fn sorted_batches_validate_uniqueness_and_include_the_last_key() {
    let mut trie = Trie::new();
    let before = trie.logical_state();
    for updates in [[(1, 10), (1, 11)], [(2, 10), (1, 11)]] {
        let budget = unlimited();
        assert!(matches!(
            trie.insert_sorted(&budget, TrieRoot::EMPTY, &updates),
            Err(CompilerError::Invalidated)
        ));
        assert_eq!(trie.logical_state(), before);
    }

    let budget = unlimited();
    let root = trie
        .insert_sorted(&budget, TrieRoot::EMPTY, &[(1, 10), (u32::MAX, 20)])
        .unwrap();
    assert_eq!(trie.get(&budget, root, 1), Ok(Some(10)));
    assert_eq!(trie.get(&budget, root, u32::MAX), Ok(Some(20)));
}

#[test]
fn invalid_second_root_updates_reject_the_whole_batch() {
    let budget = unlimited();
    let mut trie = Trie::new();
    let first = trie.insert(&budget, TrieRoot::EMPTY, 0, 10).unwrap();
    let second = trie.insert(&budget, TrieRoot::EMPTY, u32::MAX, 20).unwrap();
    let before = trie.logical_state();
    let stopped = unlimited();
    assert!(matches!(
        trie.insert_sorted_many(&stopped, [first, second], [&[(1, 11)], &[(7, 21), (7, 22)]],),
        Err(CompilerError::Invalidated)
    ));
    assert_eq!(trie.logical_state(), before);
    assert_eq!(trie.get(&budget, first, 0), Ok(Some(10)));
    assert_eq!(trie.get(&budget, first, 1), Ok(None));
    assert_eq!(trie.get(&budget, second, u32::MAX), Ok(Some(20)));
}

#[test]
fn merging_disjoint_roots_shares_both_subtrees() {
    let budget = unlimited();
    let mut trie = Trie::new();
    let left = trie.insert(&budget, TrieRoot::EMPTY, 0, 10).unwrap();
    let right = trie.insert(&budget, TrieRoot::EMPTY, u32::MAX, 20).unwrap();
    let before = trie.logical_state();
    let merged = trie
        .merge_with(&budget, left, right, |_, _, _| {
            panic!("disjoint leaves cannot require a combiner")
        })
        .unwrap();

    assert_eq!(trie.logical_state().0 - before.0, 1);
    assert_eq!(trie.logical_state().2, before.2);
    let merged_root = trie.branches[merged.branch.unwrap()];
    assert_eq!(merged_root.zero, trie.branches[left.branch.unwrap()].zero);
    assert_eq!(merged_root.one, trie.branches[right.branch.unwrap()].one);
    assert_eq!(trie.get(&budget, merged, 0), Ok(Some(10)));
    assert_eq!(trie.get(&budget, merged, u32::MAX), Ok(Some(20)));
}

#[test]
fn merging_overlaps_combines_once_and_never_assumes_equal_roots_are_idempotent() {
    let budget = unlimited();
    let mut trie = Trie::new();
    let left = trie
        .insert_sorted(&budget, TrieRoot::EMPTY, &[(0, 1), (7, 10)])
        .unwrap();
    let right = trie
        .insert_sorted(&budget, TrieRoot::EMPTY, &[(7, 20), (9, 3)])
        .unwrap();
    let combined = Cell::new(0);
    let merged = trie
        .merge_with(&budget, left, right, |key, left, right| {
            assert_eq!(key, 7);
            combined.set(combined.get() + 1);
            Ok(left + right)
        })
        .unwrap();
    assert_eq!(combined.get(), 1);
    assert_eq!(trie.get(&budget, merged, 0), Ok(Some(1)));
    assert_eq!(trie.get(&budget, merged, 7), Ok(Some(30)));
    assert_eq!(trie.get(&budget, merged, 9), Ok(Some(3)));

    let combined = Cell::new(0);
    let transformed = trie
        .merge_with(&budget, left, left, |_, left, right| {
            assert_eq!(left, right);
            combined.set(combined.get() + 1);
            Ok(left + 1)
        })
        .unwrap();
    assert_eq!(combined.get(), 2);
    assert_eq!(trie.get(&budget, transformed, 0), Ok(Some(2)));
    assert_eq!(trie.get(&budget, transformed, 7), Ok(Some(11)));
    assert_eq!(trie.get(&budget, left, 7), Ok(Some(10)));
}

#[test]
fn exact_and_one_under_limits_never_publish_a_partial_update() {
    let measured = unlimited();
    let mut measured_trie = Trie::new();
    let measured_root = measured_trie
        .insert(&measured, TrieRoot::EMPTY, 7, 11)
        .unwrap();
    let usage = measured.usage();
    assert_eq!(
        measured_trie.get(&unlimited(), measured_root, 7),
        Ok(Some(11))
    );

    let exact = limited(usage.work, usage.storage);
    let mut exact_trie = Trie::new();
    exact_trie.insert(&exact, TrieRoot::EMPTY, 7, 11).unwrap();
    assert_eq!(exact.usage(), usage);

    for budget in [
        limited(usage.work - 1, usage.storage),
        limited(usage.work, usage.storage - 1),
    ] {
        let mut trie = Trie::new();
        let before = trie.logical_state();
        assert!(matches!(
            trie.insert(&budget, TrieRoot::EMPTY, 7, 11),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(trie.logical_state(), before);
    }
}

#[test]
fn batch_exact_and_one_under_limits_preserve_the_target_store() {
    let (mut measured_trie, measured_root) = batch_seeded();
    let measured = unlimited();
    measured_trie
        .insert_sorted(&measured, measured_root, &[(8, 12), (9, 13)])
        .unwrap();
    let usage = measured.usage();

    let (mut exact_trie, exact_root) = batch_seeded();
    let exact = limited(usage.work, usage.storage);
    exact_trie
        .insert_sorted(&exact, exact_root, &[(8, 12), (9, 13)])
        .unwrap();
    assert_eq!(exact.usage(), usage);

    for budget in [
        limited(usage.work - 1, usage.storage),
        limited(usage.work, usage.storage - 1),
    ] {
        let (mut trie, root) = batch_seeded();
        let before = trie.logical_state();
        assert!(matches!(
            trie.insert_sorted(&budget, root, &[(8, 12), (9, 13)]),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(trie.logical_state(), before);
        assert_eq!(trie.get(&unlimited(), root, 7), Ok(Some(11)));
    }
}

#[test]
fn merge_exact_and_one_under_limits_preserve_both_roots() {
    let (mut measured_trie, measured_left, measured_right) = overlapping_roots();
    let measured = unlimited();
    measured_trie
        .merge_with(
            &measured,
            measured_left,
            measured_right,
            |_, left, right| Ok(left + right),
        )
        .unwrap();
    let usage = measured.usage();

    let (mut exact_trie, exact_left, exact_right) = overlapping_roots();
    let exact = limited(usage.work, usage.storage);
    exact_trie
        .merge_with(&exact, exact_left, exact_right, |_, left, right| {
            Ok(left + right)
        })
        .unwrap();
    assert_eq!(exact.usage(), usage);

    for budget in [
        limited(usage.work - 1, usage.storage),
        limited(usage.work, usage.storage - 1),
    ] {
        let (mut trie, left, right) = overlapping_roots();
        let before = trie.logical_state();
        assert!(matches!(
            trie.merge_with(&budget, left, right, |_, left, right| Ok(left + right)),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(trie.logical_state(), before);
        assert_eq!(trie.get(&unlimited(), left, 7), Ok(Some(10)));
        assert_eq!(trie.get(&unlimited(), right, 7), Ok(Some(20)));
    }
}

#[test]
fn a_poll_while_building_the_second_root_cannot_publish_the_first() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let seed = unlimited();
        let mut trie = Trie::new();
        let first = trie.insert(&seed, TrieRoot::EMPTY, 0, 10).unwrap();
        let second = trie.insert(&seed, TrieRoot::EMPTY, u32::MAX, 20).unwrap();
        let before = trie.logical_state();
        let budget = SecondRootPollBudget::new(stop);
        let mut run = || {
            trie.insert_sorted_many(
                &budget,
                [first, second],
                [&[(1, 11)], &[(u32::MAX - 1, 21)]],
            )
        };
        match stop {
            InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
            InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
            InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
        }
        assert_eq!(budget.node_calls.get(), 3 + LEVELS + UPDATE_NODES as usize);
        assert!(budget.triggered.get());
        assert_eq!(trie.logical_state(), before);
        assert_eq!(trie.get(&unlimited(), first, 0), Ok(Some(10)));
        assert_eq!(trie.get(&unlimited(), first, 1), Ok(None));
        assert_eq!(trie.get(&unlimited(), second, u32::MAX), Ok(Some(20)));
    }
}

#[test]
fn every_update_poll_keeps_the_logical_store_unchanged_on_abnormal_exit() {
    let (mut trie, root) = seeded();
    let success = PollBudget::new(None);
    trie.insert(&success, root, 9, 13).unwrap();
    let polls = success.polls.get();
    assert!(polls >= 4);

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            stopped_update(stop, target);
        }
    }
}

#[test]
fn every_batch_poll_keeps_the_target_unchanged_on_abnormal_exit() {
    let (mut trie, root) = batch_seeded();
    let success = PollBudget::new(None);
    trie.insert_sorted(&success, root, &[(8, 12)]).unwrap();
    let polls = success.polls.get();
    assert!(polls > 4);

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            stopped_batch(stop, target);
        }
    }
}

#[test]
fn every_merge_poll_keeps_both_roots_unchanged_on_abnormal_exit() {
    let (mut trie, left, right) = overlapping_roots();
    let success = PollBudget::new(None);
    trie.merge_with(&success, left, right, |_, left, right| Ok(left + right))
        .unwrap();
    let polls = success.polls.get();
    assert!(polls > 4);

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            stopped_merge_poll(stop, target);
        }
    }
}

#[test]
fn a_failing_or_panicking_combiner_never_publishes_merge_nodes() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let (mut trie, left, right) = overlapping_roots();
        let before = trie.logical_state();
        let budget = unlimited();
        let mut run = || {
            trie.merge_with(&budget, left, right, |_, _, _| match stop {
                InjectedStop::Error => Err(budget.stop_error(CompilerError::Invalidated)),
                InjectedStop::Cancel => {
                    budget.cancel_handle().cancel();
                    budget.poll()?;
                    unreachable!("a cancelled merge combiner cannot continue")
                }
                InjectedStop::Panic => panic!("injected merge combiner panic"),
            })
        };
        match stop {
            InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
            InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
            InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
        }
        assert_eq!(trie.logical_state(), before);
        assert_eq!(trie.get(&unlimited(), left, 7), Ok(Some(10)));
        assert_eq!(trie.get(&unlimited(), right, 7), Ok(Some(20)));
    }
}

#[test]
fn every_batch_retirement_admission_precedes_publication() {
    let (mut trie, root) = batch_seeded();
    let success = AdmissionBudget::new(usize::MAX, InjectedStop::Error);
    trie.insert_sorted(&success, root, &[(8, 12)]).unwrap();
    let admissions = success.seen.get();
    assert!(admissions > 2);

    for target in 1..=admissions {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            stopped_batch_admission(stop, target);
        }
    }
}

#[test]
fn every_merge_retirement_admission_precedes_publication() {
    let (mut trie, left, right) = overlapping_roots();
    let success = AdmissionBudget::new(usize::MAX, InjectedStop::Error);
    trie.merge_with(&success, left, right, |_, left, right| Ok(left + right))
        .unwrap();
    let admissions = success.seen.get();
    assert!(admissions > 2);

    for target in 1..=admissions {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            stopped_merge_admission(stop, target);
        }
    }
}

#[test]
fn retirement_admission_stops_before_any_node_is_published() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let mut trie = Trie::new();
        let before = trie.logical_state();
        let budget = AdmissionBudget::new(1, stop);
        let mut run = || trie.insert(&budget, TrieRoot::EMPTY, 7, 11);
        match stop {
            InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
            InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
            InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
        }
        assert!(budget.triggered.get());
        assert_eq!(trie.logical_state(), before);
    }
}
