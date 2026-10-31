use super::*;

use std::cell::Cell;
use std::hash::BuildHasherDefault;

use crate::compiler_control::{CompilerControl, CompilerLimits};
use crate::db::intern::tests::Collision;
use crate::db::operation::source::tests::{FOUR_SLOTS, FRESH_BUCKET_WORK, bill};

/// A target's receipt and retained copy: records of no slot and of one.
const COPIES_WORK: u64 = 1 + 1;
const COPIES_STORAGE: u64 = 64 + (64 + LOGICAL_SLOT_BYTES);
/// The fingerprint of a target with no modules: its length and entry, then
/// its fallback.
const EMPTY_FINGERPRINT: u64 = 2 + 1;
/// Finding an equal target with no modules: its visit and its entry, length
/// and fallback comparisons.
const EMPTY_MATCH: u64 = 1 + 3;

type CollidingTargets = TargetRegistry<BuildHasherDefault<Collision>>;

struct CancelAt<'control> {
    control: &'control CompilerControl,
    calls: Cell<u64>,
    at: u64,
}

impl Budget for CancelAt<'_> {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        let calls = self.calls.get() + 1;
        self.calls.set(calls);
        if calls == self.at {
            self.control.cancel_handle().cancel();
        }
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.stop_error(self.control.budget_error())
    }
}

fn control(work: u64, storage: u64) -> CompilerControl {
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

fn generous() -> CompilerControl {
    control(1_000_000, 1_000_000)
}

fn empty(budget: &dyn Budget, entry: usize) -> Result<AdmittedProgram, CompilerError> {
    prepare(budget, [], entry, None)
}

/// Preparing a target with no modules: its records of no slot and of one, the
/// loop's end, and its admitted count's unit.
fn empty_prepare() -> CompilerUsage {
    bill(1 + 1 + 1 + 1, 64 + (64 + LOGICAL_SLOT_BYTES))
}

/// A new target beside its fingerprint and lookup: its receipt and copy, a
/// fresh bucket, and the commit.
fn new_target(fingerprint: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work: fingerprint + 9 + COPIES_WORK + FRESH_BUCKET_WORK + 1,
        storage: COPIES_STORAGE + storage,
        program_targets: 1,
        ..CompilerUsage::default()
    }
}

/// A duplicate target with no modules: its fingerprint and lookup, the match,
/// the copy it is handed, and the retirement of the key it replaces.
fn duplicate_empty() -> CompilerUsage {
    bill(
        EMPTY_FINGERPRINT + 9 + EMPTY_MATCH + 1 + (1 + 3),
        64 + LOGICAL_SLOT_BYTES,
    )
}

fn one_module_target(text: &str) -> AdmittedProgram {
    AdmittedProgram {
        modules: Arc::from([AdmittedModule {
            name: Arc::from("m"),
            original_path: Arc::from("p"),
            source: AdmittedSource {
                file: Arc::from("f"),
                text: Arc::from(text),
            },
            is_standard: false,
        }]),
        entry: 0,
        implicit_prelude: None,
    }
}

/// Admits empty targets for five entries, then entry 0 again; the bills
/// before and after the repeat.
fn five_targets<S: BuildHasher + Default>(buckets: usize) -> (CompilerUsage, CompilerUsage) {
    let budget = generous();
    let mut targets = TargetRegistry::<S>::default();
    let mut first = None;
    for entry in [0, 1, 2, 3, usize::MAX] {
        let key = targets
            .admit(&budget, empty(&budget, entry).unwrap())
            .unwrap();
        assert_eq!(key.entry, entry);
        if first.is_none() {
            first = Some(key);
        }
    }
    assert_eq!((targets.len(), targets.buckets()), (5, buckets));
    assert_eq!(targets.capacity(), 8);
    let before = budget.usage();
    let repeated = targets.admit(&budget, empty(&budget, 0).unwrap()).unwrap();
    assert!(Arc::ptr_eq(&first.unwrap().modules, &repeated.modules));
    (before, budget.usage())
}

#[test]
fn empty_target_exact_duplicate_and_refusal_precede_set_membership() {
    // The first opens the value table, the bucket map and a bucket.
    let first_usage = empty_prepare()
        .checked_add(new_target(EMPTY_FINGERPRINT, 3 * FOUR_SLOTS))
        .unwrap();
    let total = first_usage
        .checked_add(empty_prepare())
        .and_then(|usage| usage.checked_add(duplicate_empty()))
        .unwrap();

    let exact = control(total.work, total.storage);
    let mut targets: TargetRegistry = TargetRegistry::default();
    let first = targets.admit(&exact, empty(&exact, 0).unwrap()).unwrap();
    assert_eq!(exact.usage(), first_usage);
    let repeated = targets.admit(&exact, empty(&exact, 0).unwrap()).unwrap();
    assert!(Arc::ptr_eq(&first.modules, &repeated.modules));
    assert_eq!(exact.usage(), total);
    assert_eq!(targets.len(), 1);

    for (work, storage) in [
        (first_usage.work - 1, first_usage.storage),
        (first_usage.work, first_usage.storage - 1),
    ] {
        let stopped = control(work, storage);
        let mut targets: TargetRegistry = TargetRegistry::default();
        let error = targets
            .admit(&stopped, empty(&stopped, 0).unwrap())
            .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(targets.len(), 0);
        assert_eq!(stopped.try_publish(), Err(error));
    }
}

#[test]
fn late_text_collision_is_metered_and_refusal_or_cancellation_preserves_membership() {
    let measured = generous();
    let mut targets = CollidingTargets::default();
    targets.admit(&measured, one_module_target("aaaa")).unwrap();
    targets.admit(&measured, one_module_target("aaab")).unwrap();
    // A one-module fingerprint: the length and entry, the module's visit, its
    // four texts' lengths and bytes and its origin, then the fallback.
    let fingerprint = 2 + (1 + ((1 + 1) + (1 + 1) + (1 + 1) + (1 + 4) + 1)) + 1;
    let text_owners = bill(4 * (9 + 1), 4 * (64 + LOGICAL_SLOT_BYTES) + FOUR_SLOTS);
    let first = new_target(fingerprint, 3 * FOUR_SLOTS)
        .checked_add(text_owners)
        .unwrap();
    // The second visits the first, compares entry, length and the module,
    // whose three one-byte texts match and whose source differs at its fourth
    // byte, then pushes into the bucket's free slots.
    let second = CompilerUsage {
        work: fingerprint
            + 9
            + (1 + 3 + 3 * (1 + 2) + (1 + 2 * 4))
            + COPIES_WORK
            + 9
            + 1
            + 4 * (9 + 1)
            + 4
            + 4,
        storage: COPIES_STORAGE + text_owners.storage,
        program_targets: 1,
        ..CompilerUsage::default()
    };
    let total = first.checked_add(second).unwrap();
    assert_eq!(measured.usage(), total);
    assert_eq!((targets.len(), targets.buckets()), (2, 1));

    let plain = generous();
    let mut plain_targets: TargetRegistry = TargetRegistry::default();
    plain_targets
        .admit(&plain, one_module_target("aaaa"))
        .unwrap();
    plain_targets
        .admit(&plain, one_module_target("aaab"))
        .unwrap();
    // Spread, the second opens its own bucket instead of comparing.
    assert_eq!(
        plain.usage(),
        first
            .checked_add(
                new_target(fingerprint, FOUR_SLOTS)
                    .checked_add(text_owners)
                    .unwrap()
                    .checked_add(bill(4, 0))
                    .unwrap()
            )
            .unwrap()
    );
    assert_eq!((plain_targets.len(), plain_targets.buckets()), (2, 2));

    for (work, storage) in [
        (total.work - 1, total.storage),
        (total.work, total.storage - 1),
    ] {
        let stopped = control(work, storage);
        let mut targets = CollidingTargets::default();
        targets.admit(&stopped, one_module_target("aaaa")).unwrap();
        let error = targets
            .admit(&stopped, one_module_target("aaab"))
            .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!((targets.len(), targets.buckets()), (1, 1));
        assert_eq!(stopped.try_publish(), Err(error));
    }

    let counting = generous();
    let mut targets = CollidingTargets::default();
    targets.admit(&counting, one_module_target("aaaa")).unwrap();
    let probe = CancelAt {
        control: &counting,
        calls: Cell::new(0),
        at: u64::MAX,
    };
    targets.admit(&probe, one_module_target("aaab")).unwrap();
    let charges = probe.calls.get();
    for at in 1..=charges {
        let cancelled = generous();
        let mut targets = CollidingTargets::default();
        targets
            .admit(&cancelled, one_module_target("aaaa"))
            .unwrap();
        let cancelling = CancelAt {
            control: &cancelled,
            calls: Cell::new(0),
            at,
        };
        assert_eq!(
            targets.admit(&cancelling, one_module_target("aaab")),
            Err(CompilerError::Cancelled)
        );
        assert_eq!((targets.len(), targets.buckets()), (1, 1));
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }
}

#[test]
fn forced_hash_collisions_preserve_full_equality_and_have_an_explicit_bill() {
    let prepares = bill(5 * empty_prepare().work, 5 * empty_prepare().storage);
    // Entry 0 is the first target in its bucket either way.
    let repeat = empty_prepare().checked_add(duplicate_empty()).unwrap();

    // Spread, each target opens its own bucket; the first opens the value table
    // and the bucket map, and the fifth moves both from four slots to eight.
    let mut spread = prepares
        .checked_add(bill(2 * 4, 2 * FOUR_SLOTS + 2 * FOUR_SLOTS))
        .unwrap();
    for _ in 0..5 {
        spread = spread
            .checked_add(new_target(EMPTY_FINGERPRINT, FOUR_SLOTS))
            .unwrap();
    }
    let (before, after) = five_targets::<RandomState>(5);
    assert_eq!(before, spread);
    assert_eq!(after, spread.checked_add(repeat).unwrap());

    // Colliding, each later target visits the ones before it and stops at
    // their entries, then pushes into the one bucket; the fifth moves the value
    // table and the bucket from four slots to eight.
    let mut colliding = prepares
        .checked_add(new_target(EMPTY_FINGERPRINT, 3 * FOUR_SLOTS))
        .and_then(|usage| usage.checked_add(bill(2 * 4, 2 * FOUR_SLOTS)))
        .unwrap();
    for earlier in 1..=4 {
        colliding = colliding
            .checked_add(CompilerUsage {
                work: EMPTY_FINGERPRINT + 9 + earlier * (1 + 1) + COPIES_WORK + 9 + 1,
                storage: COPIES_STORAGE,
                program_targets: 1,
                ..CompilerUsage::default()
            })
            .unwrap();
    }
    let (before, after) = five_targets::<BuildHasherDefault<Collision>>(1);
    assert_eq!(before, colliding);
    assert_eq!(after, colliding.checked_add(repeat).unwrap());
}

#[test]
fn repeated_target_uses_owned_text_fingerprints_without_scanning_source() {
    let budget = generous();
    let mut targets: TargetRegistry = TargetRegistry::default();
    let first = targets
        .admit(&budget, one_module_target(&"x".repeat(65_536)))
        .unwrap();
    let before = budget.usage();
    let repeated = targets.admit(&budget, first.clone()).unwrap();
    let warm = budget.usage().work - before.work;
    assert!(Arc::ptr_eq(&first.modules, &repeated.modules));
    assert!(warm < 200, "warm work: {warm}");
    assert_eq!(targets.texts.len(), 4);
    assert_eq!(targets.len(), 1);
    let changed = targets
        .admit(&budget, one_module_target("different"))
        .unwrap();
    assert_eq!(&*changed.modules[0].source.text, "different");
    assert_eq!(targets.len(), 2);
}

#[test]
fn text_fingerprint_owners_unwind_at_every_admission_and_poll_boundary() {
    use crate::db::operation::source::tests::AliasBoundary;
    let control = generous();
    let measured = AliasBoundary {
        control: &control,
        calls: Cell::new(0),
        stop: None,
    };
    let mut targets: TargetRegistry = TargetRegistry::default();
    targets
        .admit(&measured, one_module_target("source"))
        .unwrap();
    for at in 1..=measured.calls.get() {
        let control = generous();
        let boundary = AliasBoundary {
            control: &control,
            calls: Cell::new(0),
            stop: Some((at, 2)),
        };
        let mut targets: TargetRegistry = TargetRegistry::default();
        let key = one_module_target("source");
        let weak = Arc::downgrade(&key.modules[0].source.text);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            targets.admit(&boundary, key)
        }));
        assert!(result.is_err());
        assert_eq!(targets.len(), 0, "at {at}");
        drop(targets);
        assert!(weak.upgrade().is_none(), "at {at}");
    }
}
