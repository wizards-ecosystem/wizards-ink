use crate::check::determinism::driver::Frame;
use crate::check::determinism::storage::Stack;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::materialize::doubles::PollBudget;
use crate::compiler_control::materialize::doubles::WorkAdmissionBudget;
use crate::compiler_control::materialize::doubles::assert_stopped;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile};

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

fn frame_stack_lifecycle(budget: &dyn Budget) -> Result<(), CompilerError> {
    let mut stack = Stack::<Frame<'static>>::new(budget)?;
    let result = (|| {
        stack.push(budget, Frame::SetUnit)?;
        assert!(matches!(stack.pop(budget)?, Some(Frame::SetUnit)));
        assert!(stack.pop(budget)?.is_none());
        Ok(())
    })();
    stack.finish(budget, result)
}

#[test]
fn frame_stack_lifecycle_has_exact_and_one_under_resource_boundaries() {
    let measured = unlimited();
    frame_stack_lifecycle(&measured).unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0 && usage.storage > 0);

    let exact = limited(usage.work, usage.storage);
    frame_stack_lifecycle(&exact).unwrap();
    assert_eq!(exact.usage(), usage);

    for budget in [
        limited(usage.work - 1, usage.storage),
        limited(usage.work, usage.storage - 1),
    ] {
        assert!(matches!(
            frame_stack_lifecycle(&budget),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn frame_stack_lifecycle_handles_every_abnormal_poll() {
    let success = PollBudget::new(None);
    frame_stack_lifecycle(&success).unwrap();
    let polls = success.polls.get();
    assert!(polls > 0);

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new(Some((target, stop)));
            assert_stopped(stop, || frame_stack_lifecycle(&budget));
            assert!(budget.triggered.get());
        }
    }
}

#[test]
fn frame_stack_lifecycle_handles_every_abnormal_admission() {
    let success = WorkAdmissionBudget::new(usize::MAX, InjectedStop::Error);
    frame_stack_lifecycle(&success).unwrap();
    let admissions = success.seen.get();
    assert_eq!(admissions, 2);

    for target in 1..=admissions {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = WorkAdmissionBudget::new(target, stop);
            assert_stopped(stop, || frame_stack_lifecycle(&budget));
            assert!(budget.triggered.get());
        }
    }
}
