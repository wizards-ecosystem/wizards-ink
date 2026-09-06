use super::*;
use crate::check::types::ModuleId;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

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

fn exact<T: std::fmt::Debug + PartialEq>(
    work: u64,
    storage: u64,
    expected: T,
    run: impl Fn(&dyn Budget) -> Result<T, CompilerError>,
) {
    for (work_limit, storage_limit, succeeds) in [
        (work, storage, true),
        (work - 1, storage, false),
        (work, storage - 1, false),
    ] {
        let budget = limited(work_limit, storage_limit);
        let result = run(&budget);
        if succeeds {
            assert_eq!(result.unwrap(), expected);
            assert_eq!(budget.usage().work, work);
            assert_eq!(budget.usage().storage, storage);
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(budget.poll(), Err(error));
        }
    }
}

#[test]
fn controlled_canonicalization_preserves_authority_nominality_and_sorted_text() {
    let mut effects = Effects::default();
    let z = effects.declare("z");
    let io = effects.declare("io");
    let extra = effects.declare("io.extra");
    let read = effects.declare("fs.read");
    let write = effects.declare("fs.write");
    let fs = effects.lookup("fs").unwrap();
    let first = effects.declare_in("cache", ModuleId(6), true).unwrap();
    let second = effects.declare_in("cache", ModuleId(7), false).unwrap();
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    for (set, members, rendered) in [
        (EffectSet::of([extra]), EffectSet::of([extra]), "io.extra"),
        (EffectSet::of([io, extra]), EffectSet::of([io]), "io"),
        (
            EffectSet::of([read, write, z]),
            EffectSet::of([fs, z]),
            "fs, z",
        ),
        (
            EffectSet::of([read, z]),
            EffectSet::of([read, z]),
            "fs.read, z",
        ),
        (
            EffectSet::of([first, second]),
            EffectSet::of([first, second]),
            "cache, cache",
        ),
    ] {
        assert_eq!(effects.canonical_in(&budget, &set).unwrap(), members);
        assert_eq!(effects.canonical(&set), members);
        assert_eq!(effects.render_in(&budget, &set).unwrap(), rendered);
        assert_eq!(effects.render(&set), rendered);
        assert_eq!(
            effects.clause_in(&budget, &set).unwrap(),
            format!("uses {rendered}")
        );
        assert_eq!(effects.clause(&set), format!("uses {rendered}"));
    }
}

#[test]
fn canonical_membership_and_temporary_disposal_have_exact_bills() {
    let effects = Effects::default();
    let empty = EffectSet::new();
    exact(3, 64, EffectSet::new(), |budget| {
        effects.canonical_in(budget, &empty)
    });
    let mut effects = Effects::default();
    let root = effects.declare("a");
    let set = EffectSet::of([root]);
    exact(16, 256, set.clone(), |budget| {
        effects.canonical_in(budget, &set)
    });
    exact(11, 160, EffectSet::new(), |budget| {
        effects.canonical_in(budget, &empty)
    });
    let mut namespace = Effects::default();
    let leaf = namespace.declare("fs.read");
    let root = namespace.lookup("fs").unwrap();
    let leaves = EffectSet::of([leaf]);
    exact(28, 320, EffectSet::of([root]), |budget| {
        namespace.canonical_in(budget, &leaves)
    });
}

#[test]
fn rendering_bills_sorted_keys_each_row_and_shared_output_growth() {
    let effects = Effects::default();
    let empty = EffectSet::new();
    exact(9, 64, String::new(), |budget| {
        effects.render_in(budget, &empty)
    });
    for work in [0, 1] {
        let budget = limited(work, 0);
        let result = effects.clause_in(&budget, &empty);
        if work == 1 {
            assert_eq!(result, Ok(String::new()));
            assert_eq!(budget.usage().work, 1);
            assert_eq!(budget.usage().storage, 0);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let mut effects = Effects::default();
    let root = effects.declare("a");
    let set = EffectSet::of([root]);
    exact(30, 292, "a".to_owned(), |budget| {
        effects.render_in(budget, &set)
    });
    exact(41, 298, "uses a".to_owned(), |budget| {
        effects.clause_in(budget, &set)
    });
    let mut effects = Effects::default();
    let b = effects.declare("b");
    let a = effects.declare("a");
    let set = EffectSet::of([b, a]);
    exact(61, 420, "a, b".to_owned(), |budget| {
        effects.render_in(budget, &set)
    });
}

struct CancelAtFinalRender {
    control: CompilerControl,
}

impl Budget for CancelAtFinalRender {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().work == 30 {
            self.control.cancel_handle().cancel();
        }
        Ok(())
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
}

#[test]
fn stopped_or_late_cancelled_rendering_never_returns_partial_success() {
    let mut effects = Effects::default();
    let root = effects.declare("a");
    let set = EffectSet::of([root]);
    let stopped = limited(30, 292);
    assert!(stopped.cancel_handle().cancel());
    assert_eq!(
        effects.render_in(&stopped, &set),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(stopped.usage(), CompilerUsage::default());
    let late = CancelAtFinalRender {
        control: limited(30, 292),
    };
    assert_eq!(
        effects.render_in(&late, &set),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(late.control.usage().work, 30);
    assert_eq!(late.control.usage().storage, 292);
    assert_eq!(set, EffectSet::of([root]));
    assert_eq!(effects.path(root), "a");
    assert_eq!(effects.render_in(&limited(30, 292), &set).unwrap(), "a");
}
