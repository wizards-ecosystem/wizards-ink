use super::*;

use std::cell::Cell;

use crate::check::effects::tests::limited;
use crate::check::types::ModuleId;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

struct CancelAtFinalRender {
    control: CompilerControl,
}

impl Budget for CancelAtFinalRender {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().work == 39 {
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct CancelAtScratchAllocation {
    control: CompilerControl,
}

impl Budget for CancelAtScratchAllocation {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().storage != 0 {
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct CancelAtAdmission {
    control: CompilerControl,
    at: usize,
    admissions: Cell<usize>,
}

impl Budget for CancelAtAdmission {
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
        self.control.admit_retirement(work)?;
        let admissions = self.admissions.get() + 1;
        self.admissions.set(admissions);
        if admissions == self.at {
            self.control.cancel_handle().cancel();
        }
        Ok(())
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn exact<T: std::fmt::Debug + PartialEq>(
    work: u64,
    storage: u64,
    expected: &T,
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
            assert_eq!(&result.unwrap(), expected);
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
    exact(7, 64, &EffectSet::new(), |budget| {
        effects.canonical_in(budget, &empty)
    });
    let mut effects = Effects::default();
    let root = effects.declare("a");
    let set = EffectSet::of([root]);
    exact(22, 256, &set.clone(), |budget| {
        effects.canonical_in(budget, &set)
    });
    exact(16, 160, &EffectSet::new(), |budget| {
        effects.canonical_in(budget, &empty)
    });
    let mut namespace = Effects::default();
    let leaf = namespace.declare("fs.read");
    let root = namespace.lookup("fs").unwrap();
    let leaves = EffectSet::of([leaf]);
    exact(35, 320, &EffectSet::of([root]), |budget| {
        namespace.canonical_in(budget, &leaves)
    });
}

#[test]
fn rendering_bills_sorted_keys_each_row_and_shared_output_growth() {
    let effects = Effects::default();
    let empty = EffectSet::new();
    exact(15, 64, &String::new(), |budget| {
        effects.render_in(budget, &empty)
    });
    for work in [1, 2] {
        let budget = limited(work, 0);
        let result = effects.clause_in(&budget, &empty);
        if work == 2 {
            assert_eq!(result, Ok(String::new()));
            assert_eq!(budget.usage().work, 2);
            assert_eq!(budget.usage().storage, 0);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let mut effects = Effects::default();
    let root = effects.declare("a");
    let set = EffectSet::of([root]);
    exact(39, 292, &"a".to_owned(), |budget| {
        effects.render_in(budget, &set)
    });
    exact(50, 298, &"uses a".to_owned(), |budget| {
        effects.clause_in(budget, &set)
    });
    let mut effects = Effects::default();
    let b = effects.declare("b");
    let a = effects.declare("a");
    let set = EffectSet::of([b, a]);
    exact(73, 420, &"a, b".to_owned(), |budget| {
        effects.render_in(budget, &set)
    });
}

#[test]
fn covered_scratch_prepays_its_shell_before_allocation() {
    let mut effects = Effects::default();
    effects.declare("a");
    let budget = CancelAtScratchAllocation {
        control: limited(1, 32),
    };
    assert!(matches!(
        effects.canonical_in(&budget, &EffectSet::new()),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 1,
            storage: 32,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn stopped_or_late_cancelled_rendering_never_returns_partial_success() {
    let mut effects = Effects::default();
    let root = effects.declare("a");
    let set = EffectSet::of([root]);
    let stopped = limited(39, 292);
    assert!(stopped.cancel_handle().cancel());
    assert_eq!(
        effects.render_in(&stopped, &set),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(stopped.usage(), CompilerUsage::default());
    let late = CancelAtFinalRender {
        control: limited(39, 292),
    };
    assert_eq!(
        effects.render_in(&late, &set),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(late.control.usage().work, 39);
    assert_eq!(late.control.usage().storage, 292);
    assert_eq!(set, EffectSet::of([root]));
    assert_eq!(effects.path(root), "a");
    assert_eq!(effects.render_in(&limited(39, 292), &set).unwrap(), "a");
}

#[test]
fn scratch_and_returned_text_use_producer_admission_before_allocation() {
    let mut effects = Effects::default();
    let root = effects.declare("a");
    let set = EffectSet::of([root]);

    let scratch = CancelAtAdmission {
        control: CompilerControl::new(CompilerLimits::V1.validate().unwrap()),
        at: 1,
        admissions: Cell::new(0),
    };
    assert_eq!(
        effects.canonical_in(&scratch, &set),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(scratch.control.usage().work, 1);
    assert_eq!(scratch.control.usage().storage, 0);

    let output = CancelAtAdmission {
        control: CompilerControl::new(CompilerLimits::V1.validate().unwrap()),
        at: 7,
        admissions: Cell::new(0),
    };
    assert_eq!(
        effects.render_in(&output, &set),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(output.admissions.get(), 7);
    assert_eq!(output.control.usage().work, 33);
    assert_eq!(output.control.usage().storage, 288);
}
