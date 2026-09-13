use std::cell::Cell;
use std::hash::{BuildHasherDefault, Hasher};

use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits};
use crate::db::accounting::SourceKey;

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

fn empty(budget: &dyn Budget, entry: usize) -> Result<ProgramKey, CompilerError> {
    prepare(budget, [], entry, None)
}

#[test]
fn empty_target_exact_duplicate_and_refusal_precede_set_membership() {
    let exact = control(86, 544);
    let mut targets: TargetRegistry = TargetRegistry::default();
    let first = targets.admit(&exact, empty(&exact, 0).unwrap()).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 44,
            storage: 336,
            program_targets: 1,
            ..CompilerUsage::default()
        }
    );
    let repeated = targets.admit(&exact, empty(&exact, 0).unwrap()).unwrap();
    assert!(Arc::ptr_eq(&first.modules, &repeated.modules));
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 86,
            storage: 544,
            program_targets: 1,
            ..CompilerUsage::default()
        }
    );

    for (work, storage) in [(43, 336), (44, 335)] {
        let stopped = control(work, storage);
        let mut targets: TargetRegistry = TargetRegistry::default();
        let error = targets
            .admit(&stopped, empty(&stopped, 0).unwrap())
            .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert!(targets.values.is_empty());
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

fn one_module_target(text: &str) -> ProgramKey {
    ProgramKey {
        modules: Arc::from([ModuleKey {
            name: Arc::from("m"),
            original_path: Arc::from("p"),
            source: SourceKey {
                file: Arc::from("f"),
                text: Arc::from(text),
            },
            is_prelude: false,
        }]),
        entry: 0,
        implicit_prelude: None,
    }
}

#[test]
fn late_text_collision_is_metered_and_refusal_or_cancellation_preserves_membership() {
    type CollidingTargets = TargetRegistry<BuildHasherDefault<Collision>>;

    let exact = control(197, 336);
    let mut targets = CollidingTargets::default();
    targets.admit(&exact, one_module_target("aaaa")).unwrap();
    targets.admit(&exact, one_module_target("aaab")).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 197,
            storage: 336,
            program_targets: 2,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(targets.len, 2);
    assert_eq!(targets.values.len(), 1);

    for (work, storage) in [(196, 336), (197, 335)] {
        let stopped = control(work, storage);
        let mut targets = CollidingTargets::default();
        targets.admit(&stopped, one_module_target("aaaa")).unwrap();
        let error = targets
            .admit(&stopped, one_module_target("aaab"))
            .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(targets.len, 1);
        assert_eq!(targets.values.values().next().unwrap().values.len(), 1);
        assert_eq!(stopped.try_publish(), Err(error));
    }

    let cancelled = control(1_000, 1_000);
    let mut targets = CollidingTargets::default();
    targets
        .admit(&cancelled, one_module_target("aaaa"))
        .unwrap();
    let cancelling = CancelAt {
        control: &cancelled,
        calls: Cell::new(0),
        at: 21,
    };
    assert_eq!(
        targets.admit(&cancelling, one_module_target("aaab")),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(targets.len, 1);
    assert_eq!(targets.values.values().next().unwrap().values.len(), 1);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

fn five_targets<S: BuildHasher + Default>(
    before_repeat: CompilerUsage,
    after_repeat: CompilerUsage,
    buckets: usize,
    capacity: u64,
    hash_work: u64,
) {
    let budget = control(1_000, 3_000);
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
    assert_eq!(budget.usage(), before_repeat);
    assert_eq!(targets.len, 5);
    assert_eq!(targets.values.len(), buckets);
    assert_eq!(targets.capacity, capacity);
    assert_eq!(targets.hash_work, hash_work);
    let repeated = targets.admit(&budget, empty(&budget, 0).unwrap()).unwrap();
    assert!(Arc::ptr_eq(&first.unwrap().modules, &repeated.modules));
    assert_eq!(budget.usage(), after_repeat);
}

#[test]
fn forced_hash_collisions_preserve_full_equality_and_have_an_explicit_bill() {
    five_targets::<RandomState>(
        CompilerUsage {
            work: 260,
            storage: 1584,
            program_targets: 5,
            ..CompilerUsage::default()
        },
        CompilerUsage {
            work: 302,
            storage: 1792,
            program_targets: 5,
            ..CompilerUsage::default()
        },
        5,
        8,
        45,
    );
    five_targets::<BuildHasherDefault<Collision>>(
        CompilerUsage {
            work: 248,
            storage: 1456,
            program_targets: 5,
            ..CompilerUsage::default()
        },
        CompilerUsage {
            work: 290,
            storage: 1664,
            program_targets: 5,
            ..CompilerUsage::default()
        },
        1,
        4,
        9,
    );
}
