use super::super::*;
use crate::check::types::materialize::{Controlled, PrepaidWorkspace, Producer};
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use std::cell::{Cell, RefCell};

struct Names;

#[test]
fn nominal_rebinding_uses_the_controlled_iterative_type_copier() {
    let source = Ty::Struct(
        StructId(3),
        vec![Ty::Enum(EnumId(5), vec![Ty::List(Box::new(Ty::Param(1)))])],
    );
    let budget = CompilerControl::new(CompilerProfile::default());
    let copied = source
        .copy_rebinding_in(
            &budget,
            |id| Ok(StructId(id.0 + 7)),
            |id| Ok(EnumId(id.0 + 11)),
            Ok,
        )
        .unwrap();
    assert_eq!(
        copied,
        Ty::Struct(
            StructId(10),
            vec![Ty::Enum(EnumId(16), vec![Ty::List(Box::new(Ty::Param(1)))])]
        )
    );
    assert_eq!(
        source,
        Ty::Struct(
            StructId(3),
            vec![Ty::Enum(EnumId(5), vec![Ty::List(Box::new(Ty::Param(1)))])]
        )
    );
}

#[test]
fn nominal_rebinding_keeps_the_source_on_callback_error_cancellation_and_panic() {
    let source = Ty::Struct(StructId(3), vec![Ty::Enum(EnumId(5), vec![Ty::Int])]);
    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = AdmissionBudget::new(None);
        let run = || {
            source.copy_rebinding_in(
                &budget,
                |_| match stop {
                    AdmissionStop::Error => Err(CompilerError::Invalidated),
                    AdmissionStop::Cancel => {
                        budget.control.cancel_handle().cancel();
                        Err(CompilerError::Cancelled)
                    }
                    AdmissionStop::Panic => panic!("nominal rebinding callback"),
                },
                Ok,
                Ok,
            )
        };
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err());
            }
        }
        assert!(budget.admissions.get() > 0);
        assert_eq!(
            source,
            Ty::Struct(StructId(3), vec![Ty::Enum(EnumId(5), vec![Ty::Int])])
        );
    }
}

impl TypeNames for Names {
    fn struct_name(&self, _: StructId) -> &str {
        "Record"
    }

    fn enum_name(&self, _: EnumId) -> &str {
        "Choice"
    }

    fn param_name(&self, index: u32) -> Option<&str> {
        (index == 2).then_some("Elem")
    }

    fn effect_path(&self, _id: crate::check::effects::EffectId) -> &str {
        "effect"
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

fn boundary<T>(
    work: u64,
    storage: u64,
    run: impl Fn(&dyn Budget) -> Result<T, CompilerError>,
    check: impl Fn(T),
) {
    for (work_limit, storage_limit) in [(work, storage), (work + 1, storage + 1)] {
        let budget = control(work_limit, storage_limit);
        check(run(&budget).unwrap());
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
    }
    for (work_limit, storage_limit) in [(work - 1, storage), (work, storage - 1)] {
        let budget = control(work_limit, storage_limit);
        assert!(matches!(
            run(&budget),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[derive(Clone, Copy)]
enum AdmissionStop {
    Cancel,
    Error,
    Panic,
}

struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, AdmissionStop)>,
    admissions: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    polls: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl AdmissionBudget {
    fn new(target: Option<(usize, AdmissionStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            admissions: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            polls: Cell::new(0),
            usage_at_stop: Cell::new(None),
        }
    }

    fn assert_unit_admissions(&self, expected: usize) {
        let admitted = self.admitted.borrow();
        assert_eq!(admitted.len(), expected);
        assert!(admitted.iter().all(|work| *work == 1));
    }
}

impl Budget for AdmissionBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.polls.set(self.polls.get() + 1);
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
        self.admitted.borrow_mut().push(work);
        let admission = self.admissions.get() + 1;
        self.admissions.set(admission);
        let Some((target, stop)) = self.target else {
            return Ok(());
        };
        if admission != target {
            return Ok(());
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            AdmissionStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            AdmissionStop::Error => Err(CompilerError::Invalidated),
            AdmissionStop::Panic => panic!("retirement admission {target}"),
        }
    }
}

struct StorageStopBudget {
    control: CompilerControl,
    storage: u64,
    stop: AdmissionStop,
    admissions: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

struct PollStopBudget {
    control: CompilerControl,
    target: usize,
    stop: AdmissionStop,
    polls: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl PollStopBudget {
    fn new(target: usize, stop: AdmissionStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            stop,
            polls: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }

    fn assert_unit_admissions(&self, expected: usize) {
        let admitted = self.admitted.borrow();
        assert_eq!(admitted.len(), expected);
        assert!(admitted.iter().all(|work| *work == 1));
    }
}

impl Budget for PollStopBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if poll != self.target {
            return self.control.poll();
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match self.stop {
            AdmissionStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            AdmissionStop::Cancel => {
                assert!(self.control.cancel_handle().cancel());
                self.control.poll()
            }
            AdmissionStop::Panic => panic!("poll {poll}"),
        }
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        self.admitted.borrow_mut().push(work);
        Ok(())
    }
}

impl StorageStopBudget {
    fn new(storage: u64, stop: AdmissionStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            storage,
            stop,
            admissions: Cell::new(0),
            usage_at_stop: Cell::new(None),
        }
    }
}

impl Budget for StorageStopBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().storage != self.storage {
            return Ok(());
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match self.stop {
            AdmissionStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            AdmissionStop::Error => Err(CompilerError::Invalidated),
            AdmissionStop::Panic => panic!("storage admission {}", self.storage),
        }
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
        self.admissions.set(self.admissions.get() + 1);
        Ok(())
    }
}

#[test]
fn workspace_shell_stops_before_construction_at_storage_and_retirement_admission() {
    let refused = control(1, 63);
    assert!(matches!(
        Ty::unit().retirement_work_in(&refused),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(refused.usage(), CompilerUsage::default());
    let stopped = refused.stop_reason().expect("storage refusal");
    assert_eq!(Ty::unit().retirement_work_in(&refused), Err(stopped));
    assert_eq!(refused.usage(), CompilerUsage::default());

    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = StorageStopBudget::new(64, stop);
        let run = || Ty::unit().retirement_work_in(&budget);
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        assert_eq!(budget.admissions.get(), 0);
        assert_eq!(
            budget.usage_at_stop.get(),
            Some(CompilerUsage {
                storage: 64,
                ..CompilerUsage::default()
            })
        );
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("shell storage stop")
        );
    }

    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = AdmissionBudget::new(Some((1, stop)));
        let run = || Ty::unit().retirement_work_in(&budget);
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        budget.assert_unit_admissions(1);
        assert_eq!(
            budget.usage_at_stop.get(),
            Some(CompilerUsage {
                work: 1,
                storage: 64,
                ..CompilerUsage::default()
            })
        );
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("shell retirement stop")
        );
    }
}

#[test]
fn workspace_push_with_constructs_after_the_exact_entry_bill() {
    let budget = AdmissionBudget::new(None);
    let meter = Controlled(&budget);
    let mut workspace = PrepaidWorkspace::new_for(&meter).unwrap();
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 1,
            storage: 64,
            ..CompilerUsage::default()
        }
    );
    budget.assert_unit_admissions(1);
    assert_eq!(budget.polls.get(), 1);

    let made = Cell::new(false);
    workspace
        .push_with(&meter, || {
            assert_eq!(
                budget.control.usage(),
                CompilerUsage {
                    work: 2,
                    storage: 96,
                    ..CompilerUsage::default()
                }
            );
            budget.assert_unit_admissions(2);
            assert_eq!(budget.polls.get(), 3);
            made.set(true);
            7_u32
        })
        .unwrap();
    assert!(made.get());
    assert_eq!(workspace.pop(&meter).unwrap(), Some(7));
    workspace
        .finish(&meter, Ok::<(), CompilerError>(()))
        .unwrap();
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 4,
            storage: 96,
            ..CompilerUsage::default()
        }
    );
    budget.assert_unit_admissions(2);
    assert_eq!(budget.polls.get(), 6);
}

#[test]
fn workspace_push_with_refuses_one_under_before_running_the_producer() {
    for (work, storage, expected) in [
        (
            1,
            96,
            CompilerUsage {
                work: 1,
                storage: 96,
                ..CompilerUsage::default()
            },
        ),
        (
            2,
            95,
            CompilerUsage {
                work: 1,
                storage: 64,
                ..CompilerUsage::default()
            },
        ),
    ] {
        let budget = control(work, storage);
        let meter = Controlled(&budget);
        let mut workspace = PrepaidWorkspace::new_for(&meter).unwrap();
        let made = Cell::new(false);
        assert!(matches!(
            workspace.push_with(&meter, || {
                made.set(true);
                7_u32
            }),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert!(!made.get());
        assert!(workspace.is_empty());
        assert_eq!(budget.usage(), expected);
    }
}

#[test]
fn workspace_push_with_keeps_error_cancellation_and_panic_before_the_producer() {
    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = AdmissionBudget::new(Some((2, stop)));
        let meter = Controlled(&budget);
        let mut workspace = PrepaidWorkspace::new_for(&meter).unwrap();
        let made = Cell::new(false);
        let mut run = || {
            workspace.push_with(&meter, || {
                made.set(true);
                7_u32
            })
        };
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        assert!(!made.get());
        assert!(workspace.is_empty());
        budget.assert_unit_admissions(2);
        assert_eq!(
            budget.usage_at_stop.get(),
            Some(CompilerUsage {
                work: 2,
                storage: 96,
                ..CompilerUsage::default()
            })
        );
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("workspace push stop")
        );
        assert_eq!(
            budget.polls.get(),
            match stop {
                AdmissionStop::Cancel => 3,
                AdmissionStop::Error | AdmissionStop::Panic => 2,
            }
        );
    }
}

#[test]
fn workspace_push_with_prepays_an_entry_before_a_panicking_producer() {
    let budget = AdmissionBudget::new(None);
    let meter = Controlled(&budget);
    let mut workspace = PrepaidWorkspace::<u32>::new_for(&meter).unwrap();
    let usage_at_panic = Cell::new(None);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        workspace.push_with(&meter, || {
            usage_at_panic.set(Some(budget.control.usage()));
            panic!("entry producer panic")
        })
    }));
    assert!(result.is_err());
    assert!(workspace.is_empty());
    budget.assert_unit_admissions(2);
    assert_eq!(budget.polls.get(), 3);
    assert_eq!(
        budget.control.usage(),
        usage_at_panic.get().expect("producer panic usage")
    );
    workspace
        .finish(&meter, Ok::<(), CompilerError>(()))
        .unwrap();
}

#[test]
fn workspace_pop_leaves_its_entry_on_work_refusal_and_abnormal_poll() {
    let limited = control(2, 96);
    let meter = Controlled(&limited);
    let mut workspace = PrepaidWorkspace::new_for(&meter).unwrap();
    workspace.push_with(&meter, || 7_u32).unwrap();
    assert!(matches!(
        workspace.pop(&meter),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(workspace.len(), 1);
    let expected = CompilerUsage {
        work: 2,
        storage: 96,
        ..CompilerUsage::default()
    };
    assert_eq!(limited.usage(), expected);
    drop(workspace);
    assert_eq!(limited.usage(), expected);

    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = PollStopBudget::new(4, stop);
        let meter = Controlled(&budget);
        let mut workspace = PrepaidWorkspace::new_for(&meter).unwrap();
        workspace.push_with(&meter, || 7_u32).unwrap();
        let mut run = || workspace.pop(&meter);
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        assert_eq!(workspace.len(), 1);
        budget.assert_unit_admissions(2);
        assert_eq!(budget.polls.get(), 4);
        let expected = CompilerUsage {
            work: 3,
            storage: 96,
            ..CompilerUsage::default()
        };
        assert_eq!(budget.usage_at_stop.get(), Some(expected));
        assert_eq!(budget.control.usage(), expected);
        match stop {
            AdmissionStop::Error => {
                assert_eq!(
                    budget.control.stop_reason(),
                    Some(CompilerError::Invalidated)
                );
                assert_eq!(budget.control.poll(), Err(CompilerError::Invalidated));
            }
            AdmissionStop::Cancel => {
                assert_eq!(budget.control.stop_reason(), Some(CompilerError::Cancelled));
                assert_eq!(budget.control.poll(), Err(CompilerError::Cancelled));
            }
            AdmissionStop::Panic => {
                assert_eq!(budget.control.stop_reason(), None);
                assert_eq!(budget.control.poll(), Ok(()));
            }
        }
        drop(workspace);
        assert_eq!(budget.control.usage(), expected);
    }
}

#[test]
fn prepaid_type_drain_leaves_its_range_on_work_refusal_and_abnormal_poll() {
    let limited = control(3, 160);
    let meter = Controlled(&limited);
    let mut workspace = PrepaidWorkspace::new_for(&meter).unwrap();
    let value = Ty::Int.copy_prepaid_in(&limited).unwrap();
    workspace.push_prepaid_ty(&meter, value).unwrap();
    assert!(matches!(
        workspace.drain_from(&meter, 0),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(workspace.len(), 1);
    let expected = CompilerUsage {
        work: 3,
        storage: 160,
        ..CompilerUsage::default()
    };
    assert_eq!(limited.usage(), expected);
    drop(workspace);
    assert_eq!(limited.usage(), expected);

    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = PollStopBudget::new(4, stop);
        let meter = Controlled(&budget);
        let mut workspace = PrepaidWorkspace::new_for(&meter).unwrap();
        let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
        workspace.push_prepaid_ty(&meter, value).unwrap();
        let mut run = || workspace.drain_from(&meter, 0).map(drop);
        match stop {
            AdmissionStop::Error => {
                assert!(matches!(run(), Err(CompilerError::Invalidated)))
            }
            AdmissionStop::Cancel => {
                assert!(matches!(run(), Err(CompilerError::Cancelled)))
            }
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        assert_eq!(workspace.len(), 1);
        budget.assert_unit_admissions(2);
        assert_eq!(budget.polls.get(), 4);
        let expected = CompilerUsage {
            work: 4,
            storage: 160,
            ..CompilerUsage::default()
        };
        assert_eq!(budget.usage_at_stop.get(), Some(expected));
        assert_eq!(budget.control.usage(), expected);
        match stop {
            AdmissionStop::Error => {
                assert_eq!(
                    budget.control.stop_reason(),
                    Some(CompilerError::Invalidated)
                )
            }
            AdmissionStop::Cancel => {
                assert_eq!(budget.control.stop_reason(), Some(CompilerError::Cancelled))
            }
            AdmissionStop::Panic => assert_eq!(budget.control.stop_reason(), None),
        }
        drop(workspace);
        assert_eq!(budget.control.usage(), expected);
    }
}

#[test]
fn prepaid_type_stack_and_box_transfers_keep_their_exact_additive_bills() {
    let budget = AdmissionBudget::new(None);
    let meter = Controlled(&budget);
    let mut completed = PrepaidWorkspace::new_for(&meter).unwrap();
    let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 3,
            storage: 128,
            ..CompilerUsage::default()
        }
    );
    budget.assert_unit_admissions(2);
    assert_eq!(budget.polls.get(), 2);

    completed.push_prepaid_ty(&meter, value).unwrap();
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 3,
            storage: 160,
            ..CompilerUsage::default()
        }
    );
    budget.assert_unit_admissions(2);
    assert_eq!(budget.polls.get(), 3);

    let value = completed.pop(&meter).unwrap().expect("completed type");
    let boxed = meter.box_prepaid_ty(value).unwrap();
    assert_eq!(*boxed, Ty::Int);
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 5,
            storage: 168,
            ..CompilerUsage::default()
        }
    );
    budget.assert_unit_admissions(3);
    assert_eq!(budget.polls.get(), 7);

    completed
        .finish(&meter, Ok::<(), CompilerError>(()))
        .unwrap();
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 6,
            storage: 168,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(budget.polls.get(), 9);

    let budget = control(3, 159);
    let meter = Controlled(&budget);
    let mut completed = PrepaidWorkspace::new_for(&meter).unwrap();
    let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
    assert!(matches!(
        completed.push_prepaid_ty(&meter, value),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(completed.is_empty());
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 3,
            storage: 128,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn prepaid_type_box_transfer_has_exact_success_and_one_under_boundaries() {
    let budget = AdmissionBudget::new(None);
    let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
    let boxed = Controlled(&budget).box_prepaid_ty(value).unwrap();
    assert_eq!(*boxed, Ty::Int);
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 3,
            storage: 72,
            ..CompilerUsage::default()
        }
    );
    budget.assert_unit_admissions(2);
    assert_eq!(budget.polls.get(), 4);

    for (work, storage, expected) in [
        (
            2,
            72,
            CompilerUsage {
                work: 2,
                storage: 64,
                ..CompilerUsage::default()
            },
        ),
        (
            3,
            71,
            CompilerUsage {
                work: 3,
                storage: 64,
                ..CompilerUsage::default()
            },
        ),
    ] {
        let budget = control(work, storage);
        let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
        assert!(matches!(
            Controlled(&budget).box_prepaid_ty(value),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(budget.usage(), expected);
    }
}

#[test]
fn prepaid_type_box_transfer_preserves_post_allocation_stops() {
    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = PollStopBudget::new(4, stop);
        let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
        let run = || Controlled(&budget).box_prepaid_ty(value);
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        budget.assert_unit_admissions(2);
        assert_eq!(budget.polls.get(), 4);
        let expected = CompilerUsage {
            work: 3,
            storage: 72,
            ..CompilerUsage::default()
        };
        assert_eq!(budget.usage_at_stop.get(), Some(expected));
        assert_eq!(budget.control.usage(), expected);
        match stop {
            AdmissionStop::Error => {
                assert_eq!(
                    budget.control.stop_reason(),
                    Some(CompilerError::Invalidated)
                );
                assert_eq!(budget.control.poll(), Err(CompilerError::Invalidated));
            }
            AdmissionStop::Cancel => {
                assert_eq!(budget.control.stop_reason(), Some(CompilerError::Cancelled));
                assert_eq!(budget.control.poll(), Err(CompilerError::Cancelled));
            }
            AdmissionStop::Panic => {
                assert_eq!(budget.control.stop_reason(), None);
                assert_eq!(budget.control.poll(), Ok(()));
            }
        }
        assert_eq!(budget.control.usage(), expected);
    }
}

#[test]
fn prepaid_type_transfers_drop_safely_on_error_cancellation_and_panic() {
    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = StorageStopBudget::new(160, stop);
        let meter = Controlled(&budget);
        let mut completed = PrepaidWorkspace::new_for(&meter).unwrap();
        let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
        let run = || completed.push_prepaid_ty(&meter, value);
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        assert!(completed.is_empty());
        assert_eq!(budget.admissions.get(), 2);
        assert_eq!(
            budget.usage_at_stop.get(),
            Some(CompilerUsage {
                work: 3,
                storage: 160,
                ..CompilerUsage::default()
            })
        );
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("completed push stop")
        );
    }

    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = AdmissionBudget::new(Some((2, stop)));
        let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
        let run = || Controlled(&budget).box_prepaid_ty(value);
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        budget.assert_unit_admissions(2);
        assert_eq!(
            budget.usage_at_stop.get(),
            Some(CompilerUsage {
                work: 3,
                storage: 64,
                ..CompilerUsage::default()
            })
        );
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("box admission stop")
        );
    }

    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = StorageStopBudget::new(72, stop);
        let value = Ty::Int.copy_prepaid_in(&budget).unwrap();
        let run = || Controlled(&budget).box_prepaid_ty(value);
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        assert_eq!(budget.admissions.get(), 2);
        assert_eq!(
            budget.usage_at_stop.get(),
            Some(CompilerUsage {
                work: 3,
                storage: 72,
                ..CompilerUsage::default()
            })
        );
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("box storage stop")
        );
    }
}

#[test]
fn copy_admits_the_exact_owned_type_formula() {
    for (ty, owners) in [
        (Ty::Int, 1),
        (Ty::unit(), 5),
        (Ty::List(Box::new(Ty::Int)), 7),
        (Ty::Tuple(vec![Ty::Int, Ty::Bool]), 9),
        (Ty::Map(Box::new(Ty::Int), Box::new(Ty::Int)), 10),
        (
            Ty::Fn(
                Vec::new(),
                Box::new(Ty::unit()),
                crate::check::types::Row::free(),
            ),
            10,
        ),
    ] {
        let budget = AdmissionBudget::new(None);
        let copied = ty.copy_in(&budget).unwrap();
        assert_eq!(copied, ty);
        budget.assert_unit_admissions(owners);
        let usage = budget.control.usage();
        drop(copied);
        assert_eq!(budget.control.usage(), usage);
    }
}

#[test]
fn every_owned_type_admission_is_safe_on_failure_cancellation_and_panic() {
    let ty = Ty::Map(Box::new(Ty::Int), Box::new(Ty::Int));
    const OWNERS: usize = 10;
    for target in 1..=OWNERS {
        for stop in [AdmissionStop::Error, AdmissionStop::Cancel] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let result = ty.copy_in(&budget);
            match stop {
                AdmissionStop::Error => assert_eq!(result, Err(CompilerError::Invalidated)),
                AdmissionStop::Cancel => assert_eq!(result, Err(CompilerError::Cancelled)),
                AdmissionStop::Panic => unreachable!(),
            }
            assert_eq!(budget.admissions.get(), target);
            assert_eq!(
                budget.control.usage(),
                budget.usage_at_stop.get().expect("stop usage")
            );
        }

        let budget = AdmissionBudget::new(Some((target, AdmissionStop::Panic)));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ty.copy_in(&budget)));
        assert!(result.is_err());
        assert_eq!(budget.admissions.get(), target);
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("panic usage")
        );
    }
}

#[test]
fn retirement_metadata_prepays_its_inspection_workspace_not_the_future_type() {
    let scalar = control(1, 0);
    assert_eq!(Ty::Int.retirement_work_in(&scalar), Ok(1));
    assert_eq!(
        scalar.usage(),
        CompilerUsage {
            work: 1,
            ..CompilerUsage::default()
        }
    );
    let scalar = AdmissionBudget::new(None);
    assert_eq!(Ty::Int.retirement_work_in(&scalar), Ok(1));
    scalar.assert_unit_admissions(0);
    for (ty, inspection, storage, retirement, workspace_owners) in [
        (Ty::unit(), 4, 160, 2, 2),
        (Ty::List(Box::new(Ty::Int)), 7, 224, 3, 3),
        (Ty::Tuple(vec![Ty::Int, Ty::Bool]), 10, 288, 4, 4),
        (
            Ty::Fn(
                Vec::new(),
                Box::new(Ty::unit()),
                crate::check::types::Row::free(),
            ),
            7,
            224,
            5,
            3,
        ),
    ] {
        boundary(
            inspection,
            storage,
            |budget| ty.retirement_work_in(budget),
            |work| assert_eq!(work, retirement),
        );
        let budget = AdmissionBudget::new(None);
        assert_eq!(ty.retirement_work_in(&budget).unwrap(), retirement);
        budget.assert_unit_admissions(workspace_owners);
    }
    let budget = CompilerControl::new(CompilerProfile::default());
    assert!(budget.cancel_handle().cancel());
    assert_eq!(
        Ty::Int.retirement_work_in(&budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(budget.usage(), CompilerUsage::default());
}

#[test]
fn scalar_retirement_inspection_preserves_full_payload_charging_without_scratch_owners() {
    for source in [
        Ty::Int,
        Ty::Float,
        Ty::Bool,
        Ty::Str,
        Ty::Never,
        Ty::Error,
        Ty::Param(u32::MAX),
        Ty::Var(u32::MAX),
    ] {
        let scalar = control(1, 0);
        let work = source.retirement_work_in(&scalar).unwrap();
        assert_eq!(work, 1);
        assert_eq!(scalar.usage().work, 1);
        let scalar = control(2, 0);
        assert_eq!(
            crate::check::transaction::retire::finish(&scalar, source.clone(), Ok(())),
            Ok(())
        );
        assert_eq!(
            scalar.usage(),
            CompilerUsage {
                work: 2,
                ..CompilerUsage::default()
            }
        );
        scalar.try_publish().unwrap();

        let composite = control(7, 224);
        let contained = Ty::List(Box::new(source.clone()));
        assert_eq!(contained.retirement_work_in(&composite), Ok(2 + work));
        assert_eq!(
            composite.usage(),
            CompilerUsage {
                work: 7,
                storage: 224,
                ..CompilerUsage::default()
            }
        );

        let inspected = AdmissionBudget::new(None);
        assert_eq!(source.retirement_work_in(&inspected), Ok(work));
        inspected.assert_unit_admissions(0);
        assert_eq!(inspected.polls.get(), 1);

        let refused = control(0, 0);
        let error = source.retirement_work_in(&refused).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.usage(), CompilerUsage::default());
        assert_eq!(refused.try_publish(), Err(error));

        let refused = control(1, 0);
        let error = crate::check::transaction::retire::finish(&refused, source.clone(), Ok(()))
            .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.usage().work, 1);
        assert_eq!(refused.try_publish(), Err(error));

        let cancelled = control(2, 0);
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            source.retirement_work_in(&cancelled),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), CompilerUsage::default());
        assert_eq!(contained, Ty::List(Box::new(source)));
    }
}

#[test]
fn scalar_retirement_preserves_source_at_charge_and_poll_abnormal_exits() {
    for source in [
        Ty::Int,
        Ty::Float,
        Ty::Bool,
        Ty::Str,
        Ty::Never,
        Ty::Error,
        Ty::Param(u32::MAX),
        Ty::Var(u32::MAX),
    ] {
        let original = source.clone();
        for stop in [
            AdmissionStop::Error,
            AdmissionStop::Cancel,
            AdmissionStop::Panic,
        ] {
            let charged = StorageStopBudget::new(0, stop);
            let run = || source.retirement_work_in(&charged);
            match stop {
                AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
                AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
                AdmissionStop::Panic => {
                    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err());
                }
            }
            assert_eq!(charged.admissions.get(), 0);
            assert_eq!(charged.control.usage().work, 1);
            assert_eq!(charged.control.usage().storage, 0);
            assert_eq!(source, original);

            let polled = PollStopBudget::new(1, stop);
            let run = || source.retirement_work_in(&polled);
            match stop {
                AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
                AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
                AdmissionStop::Panic => {
                    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err());
                }
            }
            polled.assert_unit_admissions(0);
            assert_eq!(polled.polls.get(), 1);
            assert_eq!(polled.control.usage().work, 1);
            assert_eq!(polled.control.usage().storage, 0);
            assert_eq!(source, original);
        }
    }
}

#[test]
fn variable_rewriting_uses_the_shared_walk_and_retains_callback_failures() {
    let input = Ty::Var(2);
    boundary(
        3,
        64,
        |budget| input.rewrite_vars_in(budget, |index| Ty::Param(index).copy_prepaid_in(budget)),
        |output| assert_eq!(output, Ty::Param(2)),
    );
    assert_eq!(input, Ty::Var(2));
    let budget = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        input.rewrite_vars_in(&budget, |_| {
            let value = Ty::Error.copy_prepaid_in(&budget)?;
            assert!(budget.cancel_handle().cancel());
            Ok(value)
        }),
        Err(CompilerError::Cancelled)
    );
    let fresh = CompilerControl::new(CompilerProfile::default());
    let mut calls = 0;
    assert_eq!(
        Ty::Param(4)
            .rewrite_vars_in(&fresh, |_| {
                calls += 1;
                Ty::Error.copy_prepaid_in(&fresh)
            })
            .unwrap(),
        Ty::Param(4)
    );
    assert_eq!(calls, 0);
}

#[test]
fn rebuild_polls_leaf_and_replacement_before_disarming_cleanup() {
    struct CancelAtWork {
        control: CompilerControl,
        work: u64,
    }

    impl Budget for CancelAtWork {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.control.charge(usage)?;
            if self.control.usage().work == self.work {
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

    let leaf = CancelAtWork {
        control: control(2, 64),
        work: 2,
    };
    assert_eq!(Ty::Int.copy_in(&leaf), Err(CompilerError::Cancelled));
    assert_eq!(
        leaf.control.usage(),
        CompilerUsage {
            work: 2,
            storage: 64,
            ..CompilerUsage::default()
        }
    );

    let replacement = CancelAtWork {
        control: control(2, 64),
        work: 2,
    };
    assert_eq!(
        walk::rebuild_with(&Ty::Var(0), &Controlled(&replacement), |_| {
            replacement.nodes(1)?;
            walk::Rewrite::materialized_error(&Controlled(&replacement))
        }),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        replacement.control.usage(),
        CompilerUsage {
            work: 2,
            storage: 64,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn copy_charges_nodes_frames_vector_slots_and_box_ownership() {
    boundary(
        2,
        64,
        |budget| Ty::Int.copy_in(budget),
        |ty| assert_eq!(ty, Ty::Int),
    );
    let list = Ty::List(Box::new(Ty::Int));
    // Construction and every temporary owner fit this exact combined bill.
    boundary(
        17,
        456,
        |budget| list.copy_in(budget),
        |ty| assert_eq!(ty, list),
    );
    let tuple = Ty::Tuple(vec![Ty::Int, Ty::Bool]);
    // Moving two completed children into the tuple adds two work.
    boundary(
        23,
        608,
        |budget| tuple.copy_in(budget),
        |ty| assert_eq!(ty, tuple),
    );
    boundary(
        11,
        320,
        |budget| Ty::unit().copy_in(budget),
        |ty| assert!(ty.is_unit()),
    );
}

#[test]
fn workspace_growth_and_box_materialization_stop_without_post_hoc_cleanup() {
    let list = Ty::List(Box::new(Ty::Int));
    for (storage, work) in [(448, 9), (456, 14)] {
        let budget = StorageStopBudget::new(storage, AdmissionStop::Cancel);
        assert_eq!(list.copy_in(&budget), Err(CompilerError::Cancelled));
        let usage = CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        };
        assert_eq!(budget.control.usage(), usage);
        assert_eq!(budget.usage_at_stop.get(), Some(usage));
        assert_eq!(budget.poll(), Err(CompilerError::Cancelled));
        assert_eq!(budget.control.usage(), usage);
    }
}

#[test]
fn rewrite_failure_drops_only_prepaid_workspace_owners() {
    let input = Ty::Tuple(vec![Ty::Int, Ty::Var(0)]);
    let budget = AdmissionBudget::new(None);
    let mut usage_at_failure = None;
    assert_eq!(
        input.rewrite_vars_in(&budget, |_| {
            usage_at_failure = Some(budget.control.usage());
            Err(CompilerError::Invalidated)
        }),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(budget.admissions.get(), 6);
    assert_eq!(
        budget.control.usage(),
        usage_at_failure.expect("failure usage")
    );
    assert_eq!(budget.control.stop_reason(), None);
}

#[test]
fn cancellation_precedes_a_recoverable_rewrite_error_without_a_cleanup_charge() {
    let input = Ty::Tuple(vec![Ty::Int, Ty::Var(0)]);
    let budget = AdmissionBudget::new(None);
    let mut usage_at_cancel = None;
    assert_eq!(
        input.rewrite_vars_in(&budget, |_| {
            usage_at_cancel = Some(budget.control.usage());
            assert!(budget.control.cancel_handle().cancel());
            Err(CompilerError::Invalidated)
        }),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(budget.admissions.get(), 6);
    assert_eq!(
        budget.control.usage(),
        usage_at_cancel.expect("callback usage")
    );
}

#[test]
fn panic_unwind_drops_exactly_prepaid_rebuild_workspaces() {
    let input = Ty::Tuple(vec![Ty::Int, Ty::Var(0)]);
    let budget = AdmissionBudget::new(None);
    let mut usage_at_panic = None;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        input.rewrite_vars_in(&budget, |_| {
            usage_at_panic = Some(budget.control.usage());
            panic!("rewrite panic")
        })
    }));
    assert!(result.is_err());
    assert_eq!(budget.admissions.get(), 6);
    assert_eq!(budget.control.usage(), usage_at_panic.expect("panic usage"));
    assert_eq!(budget.control.stop_reason(), None);
}

#[test]
fn successful_copy_retires_workspaces_before_returning_the_prepaid_type() {
    let list = Ty::List(Box::new(Ty::Int));
    let budget = control(17, 456);
    let copied = list.copy_in(&budget).unwrap();
    let usage = budget.usage();
    assert_eq!(usage.work, 17);
    drop(copied);
    assert_eq!(budget.usage(), usage);
}

#[test]
fn equality_bills_both_nodes_and_stops_at_the_first_mismatch() {
    boundary(
        6,
        160,
        |budget| walk::equal(&Ty::Int, &Ty::Int, &Controlled(budget)),
        |same| assert!(same),
    );
    boundary(
        6,
        160,
        |budget| walk::equal(&Ty::Int, &Ty::Bool, &Controlled(budget)),
        |same| assert!(!same),
    );
    let left = Ty::Tuple(vec![Ty::Int, Ty::List(Box::new(Ty::Str))]);
    let right = Ty::Tuple(vec![Ty::Bool, Ty::List(Box::new(Ty::Bool))]);
    boundary(
        16,
        288,
        |budget| walk::equal(&left, &right, &Controlled(budget)),
        |same| assert!(!same),
    );
}

#[test]
fn instantiation_copies_replacements_without_rewriting_their_parameters() {
    let argument = Ty::List(Box::new(Ty::Param(1)));
    let args = [argument.clone(), Ty::Int];
    boundary(
        19,
        456,
        |budget| Ty::Param(0).instantiate_in(&args, budget),
        |ty| {
            assert_eq!(ty, argument);
            assert_eq!(ty, Ty::Param(0).instantiate(&args));
        },
    );
    boundary(
        3,
        64,
        |budget| Ty::Param(1).instantiate_in(&[], budget),
        |ty| assert_eq!(ty, Ty::Error),
    );
}

#[test]
fn display_charges_text_growth_and_retains_unit_return_elision() {
    boundary(
        10,
        164,
        |budget| {
            with_display_in(&Ty::Int, &Names, budget, |text| {
                assert_eq!(text, "Int");
                Ok(())
            })
        },
        |_| {},
    );
    let list = Ty::List(Box::new(Ty::Int));
    boundary(
        26,
        298,
        |budget| {
            with_display_in(&list, &Names, budget, |text| {
                assert_eq!(text, "List<Int>");
                Ok(())
            })
        },
        |_| {},
    );
    let function = Ty::Fn(
        Vec::new(),
        Box::new(Ty::unit()),
        crate::check::types::Row::free(),
    );
    boundary(
        14,
        228,
        |budget| {
            with_display_in(&function, &Names, budget, |text| {
                assert_eq!(text, "fn()");
                Ok(())
            })
        },
        |_| {},
    );
    boundary(
        13,
        168,
        |budget| {
            with_display_in(&Ty::Param(0), &Names, budget, |text| {
                assert_eq!(text, "T");
                Ok(())
            })
        },
        |_| {},
    );
}

#[test]
fn display_admits_returned_workspace_and_anonymous_text_owners() {
    for (ty, expected, owners) in [
        (Ty::Int, "Int", 3),
        (Ty::List(Box::new(Ty::Int)), "List<Int>", 5),
        (
            Ty::Fn(
                Vec::new(),
                Box::new(Ty::unit()),
                crate::check::types::Row::free(),
            ),
            "fn()",
            4,
        ),
        (Ty::Param(0), "T", 4),
        (Ty::Param(2), "Elem", 3),
        (Ty::Param(7), "T7", 4),
    ] {
        let budget = AdmissionBudget::new(None);
        with_display_in(&ty, &Names, &budget, |output| {
            assert_eq!(output, expected);
            Ok(())
        })
        .unwrap();
        budget.assert_unit_admissions(owners);
    }
}

#[test]
fn displayed_text_drops_under_its_permit_on_callback_error_cancellation_and_panic() {
    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let budget = AdmissionBudget::new(None);
        let usage_at_callback = Cell::new(None);
        let run = || {
            with_display_in(
                &Ty::Int,
                &Names,
                &budget,
                |_| -> Result<(), CompilerError> {
                    usage_at_callback.set(Some(budget.control.usage()));
                    match stop {
                        AdmissionStop::Error => Err(CompilerError::Invalidated),
                        AdmissionStop::Cancel => {
                            assert!(budget.control.cancel_handle().cancel());
                            Err(CompilerError::Cancelled)
                        }
                        AdmissionStop::Panic => panic!("display callback"),
                    }
                },
            )
        };
        match stop {
            AdmissionStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => {
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err())
            }
        }
        budget.assert_unit_admissions(3);
        assert_eq!(
            budget.control.usage(),
            usage_at_callback.get().expect("display callback usage")
        );
    }
}

#[test]
fn anonymous_text_append_stops_without_post_hoc_retirement() {
    for stop in [AdmissionStop::Error, AdmissionStop::Cancel] {
        let budget = StorageStopBudget::new(168, stop);
        let result = with_display_in(&Ty::Param(0), &Names, &budget, |_| Ok(()));
        match stop {
            AdmissionStop::Error => assert_eq!(result, Err(CompilerError::Invalidated)),
            AdmissionStop::Cancel => assert_eq!(result, Err(CompilerError::Cancelled)),
            AdmissionStop::Panic => unreachable!(),
        }
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("append stop usage")
        );
    }

    let budget = StorageStopBudget::new(168, AdmissionStop::Panic);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_display_in(&Ty::Param(0), &Names, &budget, |_| Ok(()))
    }));
    assert!(result.is_err());
    assert_eq!(
        budget.control.usage(),
        budget.usage_at_stop.get().expect("append panic usage")
    );
}

#[test]
fn controlled_and_ordinary_operations_preserve_every_type_shape() {
    let cases = [
        (Ty::Int, "Int"),
        (Ty::Float, "Float"),
        (Ty::Bool, "Bool"),
        (Ty::Str, "String"),
        (Ty::Never, "Never"),
        (Ty::Error, "{error}"),
        (Ty::unit(), "()"),
        (Ty::Tuple(vec![Ty::Int, Ty::Str]), "(Int, String)"),
        (Ty::List(Box::new(Ty::Bool)), "List<Bool>"),
        (
            Ty::Map(Box::new(Ty::Str), Box::new(Ty::Int)),
            "Map<String, Int>",
        ),
        (Ty::Set(Box::new(Ty::Bool)), "Set<Bool>"),
        (Ty::Deque(Box::new(Ty::Int)), "Deque<Int>"),
        (Ty::Heap(Box::new(Ty::Int)), "Heap<Int>"),
        (Ty::Task(Box::new(Ty::Str)), "Task<String>"),
        (Ty::Chan(Box::new(Ty::Int)), "Channel<Int>"),
        (
            Ty::Fn(
                vec![Ty::Int, Ty::Bool],
                Box::new(Ty::Str),
                crate::check::types::Row::free(),
            ),
            "fn(Int, Bool) -> String",
        ),
        (
            Ty::Fn(
                vec![Ty::Int],
                Box::new(Ty::unit()),
                crate::check::types::Row::free(),
            ),
            "fn(Int)",
        ),
        (Ty::Struct(StructId(0), vec![Ty::Int]), "Record<Int>"),
        (Ty::Enum(EnumId(0), Vec::new()), "Choice"),
        (Ty::Param(0), "T"),
        (Ty::Param(2), "Elem"),
        (Ty::Param(7), "T7"),
        (Ty::Param(u32::MAX), "T4294967295"),
        (Ty::Var(3), "_"),
    ];
    for (ty, expected) in cases {
        let budget = CompilerControl::new(CompilerProfile::default());
        let copied = ty.copy_in(&budget).unwrap();
        assert_eq!(copied, ty.clone());
        assert!(walk::equal(&ty, &copied, &Controlled(&budget)).unwrap());
        with_display_in(&ty, &Names, &budget, |shown| {
            assert_eq!(shown, expected);
            Ok(())
        })
        .unwrap();
        assert_eq!(display(&ty, &Names), expected);
    }
    for (left, right) in [
        (
            Ty::Struct(StructId(0), Vec::new()),
            Ty::Struct(StructId(1), Vec::new()),
        ),
        (
            Ty::Enum(EnumId(0), Vec::new()),
            Ty::Enum(EnumId(1), Vec::new()),
        ),
        (Ty::Tuple(Vec::new()), Ty::Tuple(vec![Ty::Int])),
        (Ty::Param(0), Ty::Param(1)),
        (Ty::Var(0), Ty::Var(1)),
        (Ty::List(Box::new(Ty::Int)), Ty::Set(Box::new(Ty::Int))),
    ] {
        let budget = CompilerControl::new(CompilerProfile::default());
        assert!(!walk::equal(&left, &right, &Controlled(&budget)).unwrap());
        assert_ne!(left, right);
    }
}

#[test]
fn cancelled_control_refuses_even_leaf_operations() {
    let budget = CompilerControl::new(CompilerProfile::default());
    assert!(budget.cancel_handle().cancel());
    assert_eq!(Ty::Int.copy_in(&budget), Err(CompilerError::Cancelled));
    assert_eq!(
        walk::equal(&Ty::Int, &Ty::Int, &Controlled(&budget)),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        Ty::Param(0).instantiate_in(&[Ty::Int], &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        with_display_in(&Ty::Int, &Names, &budget, |_| Ok(())),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(budget.usage(), CompilerUsage::default());
}
