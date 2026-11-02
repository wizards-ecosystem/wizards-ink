use super::*;

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::types::Ty;
use crate::check::world::Builtin;
use crate::check::world::resources::cleanup::tests::{
    AdmissionBudget, CancelAt, exact, limited, world_with,
};
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

#[test]
fn carriable_paths_preserve_sorting_duplicates_and_exact_collection_bills() {
    let empty = world_with(&[]);
    exact(3, 64, &Vec::<&str>::new(), |budget| {
        empty.carriable_effects_in(budget)
    });
    let one = world_with(&[Builtin::Print]);
    exact(6, 96, &vec!["io"], |budget| {
        one.carriable_effects_in(budget)
    });
    let duplicate = world_with(&[Builtin::TimeNowMs, Builtin::TimeSleepMs]);
    exact(41, 96, &vec!["time"], |budget| {
        duplicate.carriable_effects_in(budget)
    });
    let mixed = world_with(&[Builtin::TimeNowMs, Builtin::Print, Builtin::TimeSleepMs]);
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert_eq!(mixed.carriable_effects_in(&budget).unwrap(), ["io", "time"]);
    assert_eq!(mixed.carriable_effects(), ["io", "time"]);
}

#[test]
fn forbidden_paths_keep_exact_and_dotted_prefix_semantics_with_typed_refusal() {
    let empty = world_with(&[]);
    exact(1, 0, &false, |budget| {
        empty.deterministically_forbidden_in(budget, "time")
    });
    let print = world_with(&[Builtin::Print]);
    exact(3, 0, &false, |budget| {
        print.deterministically_forbidden_in(budget, "io")
    });
    let time = world_with(&[Builtin::TimeNowMs]);
    for (path, work, expected) in [
        ("time", 13, true),
        ("time.extra", 17, true),
        ("timer", 17, false),
        ("ti", 6, false),
    ] {
        exact(work, 0, &expected, |budget| {
            time.deterministically_forbidden_in(budget, path)
        });
    }
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    for (path, expected) in [
        ("", false),
        ("time.", true),
        ("time..extra", true),
        ("time.\u{e9}", true),
        ("time\u{e9}", false),
        ("ti\u{e9}me", false),
        ("ti\u{1f600}", false),
        ("TIME", false),
    ] {
        assert_eq!(
            time.deterministically_forbidden_in(&budget, path).unwrap(),
            expected
        );
        assert_eq!(time.deterministically_forbidden(path), expected);
    }
}

#[test]
fn cancelled_world_queries_never_return_partial_success() {
    let world = world_with(&[Builtin::TimeNowMs]);
    let stopped = limited(12, 448);
    assert!(stopped.cancel_handle().cancel());
    assert_eq!(
        world.cleanup_fns_in(&stopped, &Ty::Int),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        world.carriable_effects_in(&stopped),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        world.deterministically_forbidden_in(&stopped, "time"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(stopped.usage(), CompilerUsage::default());
    let cleanup = CancelAt {
        control: limited(21, 352),
        work: 21,
        fired: Cell::new(false),
    };
    assert_eq!(
        world.cleanup_fns_in(&cleanup, &Ty::Int),
        Err(CompilerError::Cancelled)
    );
    assert!(cleanup.fired.get());
    assert_eq!(cleanup.control.usage().work, 21);
    assert_eq!(cleanup.control.usage().storage, 352);
    assert_eq!(cleanup.control.poll(), Err(CompilerError::Cancelled));
    let print = world_with(&[Builtin::Print]);
    let paths = CancelAt {
        control: limited(6, 96),
        work: 6,
        fired: Cell::new(false),
    };
    assert_eq!(
        print.carriable_effects_in(&paths),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(paths.control.usage().work, 6);
    assert_eq!(paths.control.usage().storage, 96);
    let forbidden = CancelAt {
        control: limited(13, 0),
        work: 13,
        fired: Cell::new(false),
    };
    assert_eq!(
        world.deterministically_forbidden_in(&forbidden, "time"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(forbidden.control.usage().work, 13);
    assert_eq!(
        world.deterministically_forbidden_in(&limited(13, 0), "time"),
        Ok(true)
    );
}

#[test]
fn every_carriable_path_owner_is_admitted_before_failure_cancellation_and_panic() {
    const ADMISSIONS: usize = 3;
    let world = world_with(&[Builtin::TimeNowMs, Builtin::TimeSleepMs]);
    let success = AdmissionBudget::new(None);
    assert_eq!(world.carriable_effects_in(&success).unwrap(), ["time"]);
    assert_eq!(success.admitted.borrow().as_slice(), vec![1; ADMISSIONS]);

    for target in 1..=ADMISSIONS {
        for stop in [InjectedStop::Error, InjectedStop::Cancel] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let result = world.carriable_effects_in(&budget);
            match stop {
                InjectedStop::Error => assert_eq!(result, Err(CompilerError::Invalidated)),
                InjectedStop::Cancel => assert_eq!(result, Err(CompilerError::Cancelled)),
                InjectedStop::Panic => unreachable!(),
            }
            budget.assert_stopped_without_cleanup_charge(target);
        }

        let budget = AdmissionBudget::new(Some((target, InjectedStop::Panic)));
        let result = catch_unwind(AssertUnwindSafe(|| world.carriable_effects_in(&budget)));
        assert!(result.is_err());
        budget.assert_stopped_without_cleanup_charge(target);
    }
    assert_eq!(world.carriable_effects(), ["time"]);
}
