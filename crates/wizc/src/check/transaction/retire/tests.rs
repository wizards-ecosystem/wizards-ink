use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

struct Owner {
    dropped: Rc<Cell<bool>>,
    work: u64,
}

impl Owner {
    fn new(dropped: Rc<Cell<bool>>, work: u64) -> Self {
        Self { dropped, work }
    }
}

impl Retirement for Owner {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(self.work)
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        assert!(!self.dropped.replace(true));
    }
}

struct ProbeBudget {
    control: CompilerControl,
    dropped: Rc<Cell<bool>>,
    polls: RefCell<Vec<bool>>,
    panic_at: Option<usize>,
}

impl ProbeBudget {
    fn new(dropped: Rc<Cell<bool>>, panic_at: Option<usize>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            dropped,
            polls: RefCell::new(Vec::new()),
            panic_at,
        }
    }
}

impl Budget for ProbeBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = {
            let mut polls = self.polls.borrow_mut();
            polls.push(self.dropped.get());
            polls.len()
        };
        assert_ne!(self.panic_at, Some(poll), "injected retirement panic");
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

struct StopAtPollBudget {
    control: CompilerControl,
    stop_at: usize,
    stop: InjectedStop,
    polls: Cell<usize>,
}

impl StopAtPollBudget {
    fn new(stop_at: usize, stop: InjectedStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            stop_at,
            stop,
            polls: Cell::new(0),
        }
    }
}

impl Budget for StopAtPollBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if poll == self.stop_at {
            return match self.stop {
                InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
                InjectedStop::Cancel => {
                    self.control.cancel_handle().cancel();
                    self.control.poll()
                }
                InjectedStop::Panic => panic!("injected publication panic"),
            };
        }
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

fn admitted_owner(budget: &ProbeBudget, dropped: &Rc<Cell<bool>>) -> Owner {
    admit(budget, 3, || Owner::new(Rc::clone(dropped), 3)).unwrap()
}

fn publish_number_and_retire(budget: &dyn Budget, built: &Cell<bool>) -> Result<(), CompilerError> {
    let mut values = TransferredVec::new(budget)?;
    values.try_push_with(budget, || {
        built.set(true);
        prepare_transfer::<u32>(budget)?.create(|| 17)
    })?;
    assert_eq!(values.values.as_mut().as_slice(), &[17]);
    assert_eq!(values.capacity, 4);
    values.finish().retire_in(budget)
}

fn push_pop_and_retire(
    budget: &dyn Budget,
    built: &Cell<bool>,
) -> Result<Option<u32>, CompilerError> {
    let mut values = TransferredVec::new(budget)?;
    values.try_push_with(budget, || {
        prepare_transfer::<u32>(budget)?.create(|| {
            built.set(true);
            17
        })
    })?;
    let value = values.pop_retired_scratch(budget)?.into_inner();
    values.finish().retire_in(budget)?;
    Ok(value)
}

fn admit_optional_none(
    budget: &dyn Budget,
) -> Result<Transferred<Option<Diagnostic>>, CompilerError> {
    prepare_optional_diagnostic(budget)?.try_create(|| Ok(None))
}

#[test]
fn remap_adds_only_the_new_owner_bill_before_mapping() {
    let exact = CompilerControl::new(
        CompilerLimits {
            work: 11,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let dropped = Rc::new(Cell::new(false));
    let mapped = Cell::new(false);
    let source = prepare_transfer_with(&exact, 3)
        .unwrap()
        .create(|| Owner::new(Rc::clone(&dropped), 3))
        .unwrap();
    let owner = remap(&exact, source, 2, |mut owner| {
        mapped.set(true);
        owner.work = 5;
        owner
    })
    .unwrap();
    assert!(mapped.get());
    assert!(!dropped.get());
    owner.retire_in(&exact).unwrap();
    assert!(dropped.get());
    assert_eq!(exact.usage().work, 11);

    let one_under = CompilerControl::new(
        CompilerLimits {
            work: 4,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let dropped = Rc::new(Cell::new(false));
    let mapped = Cell::new(false);
    let source = prepare_transfer_with(&one_under, 3)
        .unwrap()
        .create(|| Owner::new(Rc::clone(&dropped), 3))
        .unwrap();
    assert!(matches!(
        remap(&one_under, source, 2, |owner| {
            mapped.set(true);
            owner
        }),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(!mapped.get());
    assert!(dropped.get());
    assert_eq!(one_under.usage().work, 3);
}

#[test]
fn remap_owns_cancellation_and_mapper_panic() {
    let dropped = Rc::new(Cell::new(false));
    let budget = ProbeBudget::new(Rc::clone(&dropped), None);
    let source = Transferred(admitted_owner(&budget, &dropped));
    budget.control.cancel_handle().cancel();
    let mapped = Cell::new(false);
    assert!(matches!(
        remap(&budget, source, 2, |owner| {
            mapped.set(true);
            owner
        }),
        Err(CompilerError::Cancelled)
    ));
    assert!(!mapped.get());
    assert!(dropped.get());

    let dropped = Rc::new(Cell::new(false));
    let budget = ProbeBudget::new(Rc::clone(&dropped), None);
    let source = Transferred(admitted_owner(&budget, &dropped));
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            let _: Result<Transferred<Owner>, CompilerError> =
                remap(&budget, source, 2, |_| panic!("injected remap panic"));
        }))
        .is_err()
    );
    assert!(dropped.get());
}

#[test]
fn remap_final_poll_never_publishes_on_error_cancel_or_panic() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let dropped = Rc::new(Cell::new(false));
        let budget = StopAtPollBudget::new(3, stop);
        let source = Transferred(admit(&budget, 3, || Owner::new(Rc::clone(&dropped), 3)).unwrap());
        let mapped = Cell::new(false);
        let result = catch_unwind(AssertUnwindSafe(|| {
            remap(&budget, source, 2, |mut owner| {
                mapped.set(true);
                owner.work = 5;
                owner
            })
        }));

        match (stop, result) {
            (InjectedStop::Error, Ok(result)) => {
                assert!(matches!(result, Err(CompilerError::Invalidated)));
            }
            (InjectedStop::Cancel, Ok(result)) => {
                assert!(matches!(result, Err(CompilerError::Cancelled)));
            }
            (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected remap publication outcome"),
        }
        assert!(mapped.get());
        assert!(dropped.get());
        assert_eq!(
            budget.polls.get(),
            if matches!(stop, InjectedStop::Panic) {
                3
            } else {
                4
            }
        );
    }
}

#[test]
fn finish_charges_exact_retirement_before_drop_and_publication() {
    let dropped = Rc::new(Cell::new(false));
    let budget = ProbeBudget::new(Rc::clone(&dropped), None);
    let owner = admitted_owner(&budget, &dropped);

    assert_eq!(finish(&budget, owner, Ok(17)), Ok(17));
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 7,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(budget.polls.borrow().as_slice(), [false, false]);
    assert!(dropped.get());
}

#[test]
fn finish_rescues_prepaid_owner_and_preserves_sticky_stop() {
    let dropped = Rc::new(Cell::new(false));
    let budget = ProbeBudget::new(Rc::clone(&dropped), None);
    let owner = admitted_owner(&budget, &dropped);

    assert_eq!(
        finish::<_, ()>(&budget, owner, Err(CompilerError::AllocationFailed)),
        Err(CompilerError::AllocationFailed)
    );
    assert_eq!(budget.control.usage().work, 3);
    assert_eq!(budget.polls.borrow().as_slice(), [false, false]);
    assert!(dropped.get());

    let dropped = Rc::new(Cell::new(false));
    let budget = ProbeBudget::new(Rc::clone(&dropped), None);
    let owner = admitted_owner(&budget, &dropped);
    budget.control.cancel_handle().cancel();

    assert_eq!(
        finish::<_, ()>(&budget, owner, Err(CompilerError::AllocationFailed)),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(budget.control.usage().work, 3);
    assert_eq!(budget.polls.borrow().as_slice(), [false, false]);
    assert!(dropped.get());
}

#[test]
fn transferred_rejection_returns_the_sticky_error_and_always_drops() {
    let dropped = Rc::new(Cell::new(false));
    let budget = ProbeBudget::new(Rc::clone(&dropped), None);
    let owner = Transferred(admitted_owner(&budget, &dropped));
    assert_eq!(
        owner.reject_in(&budget, CompilerError::AllocationFailed),
        CompilerError::AllocationFailed
    );
    assert!(dropped.get());

    let dropped = Rc::new(Cell::new(false));
    let budget = ProbeBudget::new(Rc::clone(&dropped), None);
    let owner = Transferred(admitted_owner(&budget, &dropped));
    budget.control.cancel_handle().cancel();
    assert_eq!(
        owner.reject_in(&budget, CompilerError::AllocationFailed),
        CompilerError::Cancelled
    );
    assert!(dropped.get());

    let dropped = Rc::new(Cell::new(false));
    let budget = ProbeBudget::new(Rc::clone(&dropped), Some(2));
    let owner = Transferred(admitted_owner(&budget, &dropped));
    assert!(
        catch_unwind(AssertUnwindSafe(
            || owner.reject_in(&budget, CompilerError::AllocationFailed,)
        ))
        .is_err()
    );
    assert!(dropped.get());
}

#[test]
fn finish_unwinds_prepaid_owner_when_final_poll_panics() {
    let dropped = Rc::new(Cell::new(false));
    let budget = ProbeBudget::new(Rc::clone(&dropped), Some(2));
    let owner = admitted_owner(&budget, &dropped);

    assert!(catch_unwind(AssertUnwindSafe(|| finish(&budget, owner, Ok(17)))).is_err());
    assert_eq!(budget.control.usage().work, 7);
    assert_eq!(budget.polls.borrow().as_slice(), [false, false]);
    assert!(dropped.get());
}

#[test]
fn transferred_continuation_owns_success_error_cancel_and_panic() {
    let dropped = Rc::new(Cell::new(false));
    let budget = ProbeBudget::new(Rc::clone(&dropped), None);
    let owner = Transferred(admitted_owner(&budget, &dropped));
    let owner = owner
        .try_continue(&budget, |owner| {
            owner.work = 3;
            Ok(())
        })
        .unwrap();
    assert!(!dropped.get());
    owner.retire_in(&budget).unwrap();
    assert!(dropped.get());
    assert_eq!(budget.control.usage().work, 7);

    let dropped = Rc::new(Cell::new(false));
    let budget = ProbeBudget::new(Rc::clone(&dropped), None);
    let owner = Transferred(admitted_owner(&budget, &dropped));
    assert!(matches!(
        owner.try_continue(&budget, |_| Err(CompilerError::AllocationFailed)),
        Err(CompilerError::AllocationFailed)
    ));
    assert!(dropped.get());
    assert_eq!(budget.control.usage().work, 3);

    let dropped = Rc::new(Cell::new(false));
    let budget = ProbeBudget::new(Rc::clone(&dropped), None);
    let owner = Transferred(admitted_owner(&budget, &dropped));
    assert!(matches!(
        owner.try_continue(&budget, |_| {
            budget.control.cancel_handle().cancel();
            Err(CompilerError::AllocationFailed)
        }),
        Err(CompilerError::Cancelled)
    ));
    assert!(dropped.get());
    assert_eq!(budget.control.usage().work, 3);

    let dropped = Rc::new(Cell::new(false));
    let budget = ProbeBudget::new(Rc::clone(&dropped), None);
    let owner = Transferred(admitted_owner(&budget, &dropped));
    assert!(
        catch_unwind(AssertUnwindSafe(|| owner.try_continue(&budget, |_| {
            panic!("injected continuation panic")
        })))
        .is_err()
    );
    assert!(dropped.get());
    assert_eq!(budget.control.usage().work, 3);
}

#[test]
fn transferred_vec_try_push_with_has_exact_and_one_under_accounting() {
    let exact = CompilerControl::new(
        CompilerLimits {
            work: 7,
            storage: 96,
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let built = Cell::new(false);
    assert_eq!(publish_number_and_retire(&exact, &built), Ok(()));
    assert!(built.get());
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 7,
            storage: 96,
            ..CompilerUsage::default()
        }
    );

    let retirement_one_under = CompilerControl::new(
        CompilerLimits {
            work: 6,
            storage: 96,
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let built = Cell::new(false);
    assert!(matches!(
        publish_number_and_retire(&retirement_one_under, &built),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(built.get());

    for storage in [63, 95] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work: 7,
                storage,
                diagnostics: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let built = Cell::new(false);
        assert!(matches!(
            publish_number_and_retire(&budget, &built),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert!(!built.get());
    }
}

#[test]
fn transferred_vec_pop_retires_after_exact_preparation() {
    let exact = CompilerControl::new(
        CompilerLimits {
            work: 9,
            storage: 96,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let built = Cell::new(false);
    assert_eq!(push_pop_and_retire(&exact, &built), Ok(Some(17)));
    assert!(built.get());
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 9,
            storage: 96,
            ..CompilerUsage::default()
        }
    );

    for (work, storage, built) in [(8, 96, true), (9, 95, false)] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let was_built = Cell::new(false);
        assert!(matches!(
            push_pop_and_retire(&budget, &was_built),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(was_built.get(), built);
    }
}

#[test]
fn transferred_vec_pop_keeps_the_value_on_error_cancel_or_panic() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopAtPollBudget::new(7, stop);
        let mut values = TransferredVec::new(&budget).unwrap();
        values
            .try_push_with(&budget, || prepare_transfer::<u32>(&budget)?.create(|| 17))
            .unwrap();
        let result = catch_unwind(AssertUnwindSafe(|| values.pop_retired_scratch(&budget)));

        match (stop, result) {
            (InjectedStop::Error, Ok(result)) => {
                assert!(matches!(result, Err(CompilerError::Invalidated)));
            }
            (InjectedStop::Cancel, Ok(result)) => {
                assert!(matches!(result, Err(CompilerError::Cancelled)));
            }
            (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected pop outcome"),
        }
        assert_eq!(values.as_slice(), [17]);
        assert_eq!(values.capacity, 4);
        assert_eq!(
            budget.control.usage(),
            CompilerUsage {
                work: 7,
                storage: 96,
                ..CompilerUsage::default()
            }
        );
    }
}

#[test]
fn transferred_vec_final_poll_never_publishes_on_error_cancel_or_panic() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopAtPollBudget::new(5, stop);
        let mut values = TransferredVec::new(&budget).unwrap();
        let result = catch_unwind(AssertUnwindSafe(|| {
            values.try_push_with(&budget, || prepare_transfer::<u32>(&budget)?.create(|| 17))
        }));

        match (stop, result) {
            (InjectedStop::Error, Ok(result)) => {
                assert_eq!(result, Err(CompilerError::Invalidated));
            }
            (InjectedStop::Cancel, Ok(result)) => {
                assert_eq!(result, Err(CompilerError::Cancelled));
            }
            (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected publication outcome"),
        }
        assert!(values.values.as_mut().is_empty());
        assert_eq!(values.capacity, 0);
        assert_eq!(
            budget.polls.get(),
            if matches!(stop, InjectedStop::Panic) {
                5
            } else {
                6
            }
        );
        assert_eq!(
            budget.control.usage(),
            CompilerUsage {
                work: 3,
                storage: 96,
                ..CompilerUsage::default()
            }
        );
    }
}

#[test]
fn transferred_vec_push_retires_its_carrier_when_slot_preparation_stops() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopAtPollBudget::new(4, stop);
        let mut values = TransferredVec::new(&budget).unwrap();
        let value = prepare_transfer::<u32>(&budget)
            .unwrap()
            .create(|| 17)
            .unwrap();
        let result = catch_unwind(AssertUnwindSafe(|| values.push(&budget, value)));

        match (stop, result) {
            (InjectedStop::Error, Ok(result)) => {
                assert_eq!(result, Err(CompilerError::Invalidated));
            }
            (InjectedStop::Cancel, Ok(result)) => {
                assert_eq!(result, Err(CompilerError::Cancelled));
            }
            (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected slot preparation outcome"),
        }
        assert!(values.values.as_mut().is_empty());
        assert_eq!(values.capacity, 0);
        assert_eq!(
            budget.polls.get(),
            if matches!(stop, InjectedStop::Panic) {
                4
            } else {
                5
            }
        );
        assert_eq!(
            budget.control.usage(),
            CompilerUsage {
                work: 3,
                storage: 96,
                ..CompilerUsage::default()
            }
        );
    }
}

#[test]
fn diagnostic_producer_admits_quota_before_calling_the_message_builder() {
    for (work, storage, diagnostics, succeeds) in [
        (13, 64, 1, true),
        (4, 64, 1, false),
        (13, 63, 1, false),
        (13, 64, 0, false),
    ] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                diagnostics,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let built = Cell::new(false);
        let result = prepare_diagnostic(&budget, Severity::Error, "fixture", Span::new(0, 1))
            .and_then(|producer| {
                producer.try_create(|| {
                    built.set(true);
                    Ok(String::new())
                })
            });
        if succeeds {
            let diagnostic = result.unwrap();
            assert_eq!(diagnostic.as_ref().message, "");
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 5,
                    storage: 64,
                    diagnostics: 1,
                    ..CompilerUsage::default()
                }
            );
            diagnostic.retire_in(&budget).unwrap();
            assert_eq!(budget.usage().work, 13);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
        assert_eq!(built.get(), succeeds);
    }
}

#[test]
fn diagnostic_producer_preserves_error_cancel_and_panic_from_the_message_builder() {
    let error_budget = CompilerControl::new(CompilerProfile::default());
    let error = prepare_diagnostic(&error_budget, Severity::Error, "fixture", Span::new(0, 1))
        .unwrap()
        .try_create(|| Err(CompilerError::Invalidated));
    assert!(matches!(error, Err(CompilerError::Invalidated)));

    let cancel_budget = CompilerControl::new(CompilerProfile::default());
    let cancel = cancel_budget.cancel_handle();
    let cancelled = prepare_diagnostic(&cancel_budget, Severity::Error, "fixture", Span::new(0, 1))
        .unwrap()
        .try_create(|| {
            cancel.cancel();
            Err(CompilerError::Invalidated)
        });
    assert!(matches!(cancelled, Err(CompilerError::Cancelled)));

    let panic_budget = CompilerControl::new(CompilerProfile::default());
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        prepare_diagnostic(&panic_budget, Severity::Error, "fixture", Span::new(0, 1))
            .unwrap()
            .try_create(|| panic!("message builder"))
    }));
    assert!(panicked.is_err());

    for budget in [&error_budget, &cancel_budget, &panic_budget] {
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work: 5,
                storage: 64,
                diagnostics: 1,
                ..CompilerUsage::default()
            }
        );
    }
}

#[test]
fn optional_diagnostic_producer_has_exact_and_one_under_shell_accounting() {
    let exact = CompilerControl::new(
        CompilerLimits {
            work: 4,
            storage: 64,
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    admit_optional_none(&exact)
        .unwrap()
        .retire_in(&exact)
        .unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 4,
            storage: 64,
            ..CompilerUsage::default()
        }
    );

    let work_one_under = CompilerControl::new(
        CompilerLimits {
            work: 3,
            storage: 64,
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert!(matches!(
        admit_optional_none(&work_one_under)
            .and_then(|diagnostic| diagnostic.retire_in(&work_one_under)),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(
        work_one_under.usage(),
        CompilerUsage {
            work: 3,
            storage: 64,
            ..CompilerUsage::default()
        }
    );

    let storage_one_under = CompilerControl::new(
        CompilerLimits {
            work: 4,
            storage: 63,
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert!(matches!(
        admit_optional_none(&storage_one_under),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(
        storage_one_under.usage(),
        CompilerUsage {
            work: 1,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn optional_diagnostic_final_poll_owns_error_cancel_and_panic() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopAtPollBudget::new(2, stop);
        let result = catch_unwind(AssertUnwindSafe(|| admit_optional_none(&budget)));
        match (stop, result) {
            (InjectedStop::Error, Ok(result)) => {
                assert!(matches!(result, Err(CompilerError::Invalidated)));
            }
            (InjectedStop::Cancel, Ok(result)) => {
                assert!(matches!(result, Err(CompilerError::Cancelled)));
            }
            (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected optional diagnostic outcome"),
        }
        assert_eq!(
            budget.control.usage(),
            CompilerUsage {
                work: 2,
                storage: 64,
                ..CompilerUsage::default()
            }
        );
        assert_eq!(
            budget.polls.get(),
            if matches!(stop, InjectedStop::Panic) {
                2
            } else {
                3
            }
        );
    }
}

#[test]
fn optional_diagnostic_builder_preserves_error_cancel_and_panic() {
    let error_budget = CompilerControl::new(CompilerProfile::default());
    let error = prepare_optional_diagnostic(&error_budget)
        .unwrap()
        .try_create(|| Err(CompilerError::Invalidated));
    assert!(matches!(error, Err(CompilerError::Invalidated)));

    let cancel_budget = CompilerControl::new(CompilerProfile::default());
    let cancel = cancel_budget.cancel_handle();
    let cancelled = prepare_optional_diagnostic(&cancel_budget)
        .unwrap()
        .try_create(|| {
            cancel.cancel();
            Err(CompilerError::Invalidated)
        });
    assert!(matches!(cancelled, Err(CompilerError::Cancelled)));

    let panic_budget = CompilerControl::new(CompilerProfile::default());
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        prepare_optional_diagnostic(&panic_budget)
            .unwrap()
            .try_create(|| panic!("optional diagnostic builder"))
    }));
    assert!(panicked.is_err());

    for budget in [&error_budget, &cancel_budget, &panic_budget] {
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work: 2,
                storage: 64,
                ..CompilerUsage::default()
            }
        );
    }
}
