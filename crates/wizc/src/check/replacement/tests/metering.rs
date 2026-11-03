use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use tests::MAIN;

use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

use super::super::*;

struct StopBudget {
    control: CompilerControl,
    polls: Cell<usize>,
    target: usize,
    stop: InjectedStop,
    admissions: Cell<u64>,
}

impl StopBudget {
    fn new(target: usize, stop: InjectedStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            polls: Cell::new(0),
            target,
            stop,
            admissions: Cell::new(0),
        }
    }
}

impl Budget for StopBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }
    fn poll(&self) -> Result<(), CompilerError> {
        let next = self.polls.get() + 1;
        self.polls.set(next);
        if next == self.target {
            match self.stop {
                InjectedStop::Error => {
                    return Err(self.control.stop_error(CompilerError::Invalidated));
                }
                InjectedStop::Cancel => {
                    self.control.cancel_handle().cancel();
                }
                InjectedStop::Panic => panic!("replacement proof publication"),
            }
        }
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
        self.admissions.set(self.admissions.get() + work);
        Ok(())
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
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

fn empty_copy_plan(budget: &dyn Budget) -> Transferred<crate::check::copy_variants::Plan> {
    crate::check::copy_variants::plan(budget, &World::new(), &[], None, &[]).unwrap()
}

#[test]
fn empty_plan_record_has_exact_work_node_storage_and_retirement_admission() {
    let world = World::new();
    let storage = crate::compiler_control::LOGICAL_NODE_BYTES;
    let exact = control(3, storage);
    let empty = plan(&exact, &world, &[], None, &[]).unwrap();
    assert!(empty.as_ref().transfers.is_empty());
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 3,
            storage,
            ..CompilerUsage::default()
        }
    );
    let retirement = CompilerControl::new(CompilerProfile::default());
    assert_eq!(empty.as_ref().retirement_work_in(&retirement), Ok(2));
    empty.retire_in(&retirement).unwrap();
    for budget in [control(2, storage), control(3, storage - 1)] {
        assert!(matches!(
            plan(&budget, &world, &[], None, &[]),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn construction_and_retirement_have_exact_and_one_under_limits() {
    let (modules, checked) = tests::fixture("fn main() {\n var value = 1\n value = value + 1\n}");
    let measured = CompilerControl::new(CompilerProfile::default());
    let plan = tests::rebuild(&measured, &modules, &checked).unwrap();
    assert_eq!(plan.as_ref().transfers.len(), 1);
    plan.retire_in(&measured).unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0 && usage.storage > 0);
    let exact = control(usage.work, usage.storage);
    tests::rebuild(&exact, &modules, &checked)
        .unwrap()
        .retire_in(&exact)
        .unwrap();
    assert_eq!(exact.usage(), usage);
    for budget in [
        control(usage.work - 1, usage.storage),
        control(usage.work, usage.storage - 1),
    ] {
        let result =
            tests::rebuild(&budget, &modules, &checked).and_then(|plan| plan.retire_in(&budget));
        assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
    }
}

#[test]
fn scratch_and_result_boundaries_retire_on_failure_cancel_and_panic() {
    let (modules, checked) = tests::fixture("fn main() {\n var value = 1\n value = value + 1\n}");
    let original = checked.replacement_plan.as_ref().unwrap().transfers.clone();
    let measured = StopBudget::new(usize::MAX, InjectedStop::Error);
    let plan = tests::rebuild(&measured, &modules, &checked).unwrap();
    let terminal = measured.polls.get();
    assert!(terminal > 20 && measured.admissions.get() > 10);
    plan.retire_in(&measured).unwrap();
    for point in [1, terminal / 4, terminal / 2, terminal - 1, terminal] {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopBudget::new(point, stop);
            let result = catch_unwind(AssertUnwindSafe(|| {
                tests::rebuild(&budget, &modules, &checked)
            }));
            match (stop, result) {
                (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("unexpected replacement outcome at poll {point}"),
            }
            assert_eq!(
                checked.replacement_plan.as_ref().unwrap().transfers,
                original
            );
        }
    }
    let retry = CompilerControl::new(CompilerProfile::default());
    let plan = tests::rebuild(&retry, &modules, &checked).unwrap();
    assert_eq!(
        plan.as_ref().transfers,
        original
            .iter()
            .copied()
            .filter(|entry| entry.module == MAIN)
            .collect::<Vec<_>>()
    );
    plan.retire_in(&retry).unwrap();
}

#[test]
fn deeply_nested_types_are_iterative_and_cancellable() {
    let world = World::new();
    let mut ty = Ty::Int;
    for _ in 0..1024 {
        ty = Ty::List(Box::new(ty));
    }
    let passing = StopBudget::new(usize::MAX, InjectedStop::Error);
    assert!(is_data_type(&passing, &world, MAIN, &ty, &[]).unwrap());
    assert!(passing.polls.get() > 100);
    let cancelled = StopBudget::new(100, InjectedStop::Cancel);
    assert_eq!(
        is_data_type(&cancelled, &world, MAIN, &ty, &[]),
        Err(CompilerError::Cancelled)
    );
}

#[test]
fn paired_publication_preserves_both_old_payloads_on_failure_cancel_and_panic() {
    let (modules, checked) = tests::fixture("fn main() {\n var value = 1\n value = value + 1\n}");
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let construction = CompilerControl::new(CompilerProfile::default());
        let first_modules =
            crate::check::output::execution_modules(&construction, &modules[..1], None).unwrap();
        let first_plan = tests::rebuild(&construction, &modules, &checked).unwrap();
        assert_eq!(first_plan.as_ref().transfers.len(), 1);
        let mut target = Some(first_modules.into_inner());
        let mut target_plan = Some(first_plan.into_inner());
        let mut target_copy = Some(empty_copy_plan(&construction).into_inner());
        let modules_pointer = target.as_ref().unwrap().as_ptr();
        let plan_pointer = target_plan.as_ref().unwrap().transfers.as_ptr();
        let plan_value = target_plan.as_ref().unwrap().transfers.clone();
        let next_modules =
            crate::check::output::execution_modules(&construction, &modules[..1], None).unwrap();
        let next_plan = tests::rebuild(&construction, &modules, &checked).unwrap();
        assert_ne!(next_plan.as_ref().transfers.as_ptr(), plan_pointer);
        let next_copy = empty_copy_plan(&construction);
        let stopped = StopBudget::new(1, stop);
        let result = catch_unwind(AssertUnwindSafe(|| {
            crate::check::output::replace_execution_modules(
                &stopped,
                crate::check::output::ExecutionTargets {
                    modules: &mut target,
                    replacement_plan: &mut target_plan,
                    copy_plan: &mut target_copy,
                },
                next_modules,
                next_plan,
                next_copy,
            )
        }));
        match (stop, result) {
            (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
            | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
            | (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected paired publication outcome"),
        }
        assert_eq!(target.as_ref().unwrap().as_ptr(), modules_pointer);
        assert_eq!(
            target_plan.as_ref().unwrap().transfers.as_ptr(),
            plan_pointer
        );
        assert_eq!(target_plan.as_ref().unwrap().transfers, plan_value);
    }
}
