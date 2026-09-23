use std::cell::Cell;
use std::hash::BuildHasherDefault;

use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits};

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

#[test]
fn empty_target_exact_duplicate_and_refusal_precede_set_membership() {
    let measured = generous();
    let mut targets: TargetRegistry = TargetRegistry::default();
    targets
        .admit(&measured, empty(&measured, 0).unwrap())
        .unwrap();
    let first_usage = measured.usage();
    targets
        .admit(&measured, empty(&measured, 0).unwrap())
        .unwrap();
    let total = measured.usage();
    assert_eq!(first_usage.program_targets, 1);
    assert_eq!(total.program_targets, 1);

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

#[derive(Default)]
struct Collision;

impl Hasher for Collision {
    fn finish(&self) -> u64 {
        0
    }
    fn write(&mut self, _: &[u8]) {}
}

struct CancelAt<'a> {
    control: &'a CompilerControl,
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

fn one_module_target(text: &str) -> AdmittedProgram {
    AdmittedProgram {
        modules: Arc::from([AdmittedModule {
            name: Arc::from("m"),
            original_path: Arc::from("p"),
            source: AdmittedSource {
                file: Arc::from("f"),
                text: Arc::from(text),
            },
            is_prelude: false,
        }]),
        entry: 0,
        implicit_prelude: None,
    }
}

type CollidingTargets = TargetRegistry<BuildHasherDefault<Collision>>;

#[test]
fn late_text_collision_is_metered_and_refusal_or_cancellation_preserves_membership() {
    let measured = generous();
    let mut targets = CollidingTargets::default();
    targets.admit(&measured, one_module_target("aaaa")).unwrap();
    targets.admit(&measured, one_module_target("aaab")).unwrap();
    let total = measured.usage();
    assert_eq!(total.program_targets, 2);
    assert_eq!((targets.len(), targets.buckets()), (2, 1));

    let plain = generous();
    let mut plain_targets: TargetRegistry = TargetRegistry::default();
    plain_targets
        .admit(&plain, one_module_target("aaaa"))
        .unwrap();
    plain_targets
        .admit(&plain, one_module_target("aaab"))
        .unwrap();
    // The colliding second admission additionally visits the first candidate,
    // compares entry, length and the one module, whose three one-byte texts
    // match and whose source differs at its fourth byte; the spread one pays
    // one unit for its fresh bucket's shell instead.
    assert_eq!(
        total.work - plain.usage().work,
        1 + 3 + 3 * (1 + 2) + (1 + 2 * 4) - 1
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

fn five_targets<S: BuildHasher + Default>(buckets: usize) -> CompilerUsage {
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
    assert_eq!(budget.usage().program_targets, 5);
    assert_eq!((targets.len(), targets.buckets()), (5, buckets));
    assert_eq!(targets.capacity(), 8);
    let repeated = targets.admit(&budget, empty(&budget, 0).unwrap()).unwrap();
    assert!(Arc::ptr_eq(&first.unwrap().modules, &repeated.modules));
    assert_eq!(budget.usage().program_targets, 5);
    budget.usage()
}

#[test]
fn forced_hash_collisions_preserve_full_equality_and_have_an_explicit_bill() {
    let spread = five_targets::<RandomState>(5);
    let colliding = five_targets::<BuildHasherDefault<Collision>>(1);
    assert!(colliding.work > spread.work);
    assert!(colliding.storage < spread.storage);
}
