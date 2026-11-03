use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use crate::check::transaction::retire::{Publication, Transferred, prepare_transfer};
use crate::check::types::Ty;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

use super::super::*;

struct SplitProbe {
    control: CompilerControl,
    polls: Cell<usize>,
    stop_at: usize,
    stop: InjectedStop,
}

impl Budget for SplitProbe {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if poll == self.stop_at {
            match self.stop {
                InjectedStop::Error => {
                    return Err(self.control.stop_error(CompilerError::AllocationFailed));
                }
                InjectedStop::Cancel => {
                    assert!(self.control.cancel_handle().cancel());
                }
                InjectedStop::Panic => panic!("injected transferred-list split panic"),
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct PublicationOwner {
    dropped: Rc<Cell<bool>>,
}

impl Retirement for PublicationOwner {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

impl Publication for PublicationOwner {
    const ADMISSION_WORK: u64 = 1;
}

impl Drop for PublicationOwner {
    fn drop(&mut self) {
        assert!(!self.dropped.replace(true));
    }
}

struct FailingPublicationOwner {
    dropped: Rc<Cell<bool>>,
}

impl Retirement for FailingPublicationOwner {
    fn retirement_work_in(&self, _budget: &dyn Budget) -> Result<u64, CompilerError> {
        Err(CompilerError::AllocationFailed)
    }
}

impl Publication for FailingPublicationOwner {
    const ADMISSION_WORK: u64 = 1;
}

impl Drop for FailingPublicationOwner {
    fn drop(&mut self) {
        assert!(!self.dropped.replace(true));
    }
}

struct PublicationProbe {
    control: CompilerControl,
    armed: Cell<bool>,
    armed_polls: Cell<usize>,
    stop: InjectedStop,
}

impl Budget for PublicationProbe {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        if self.armed.get() {
            let poll = self.armed_polls.get() + 1;
            self.armed_polls.set(poll);
            if poll == 1 {
                match self.stop {
                    InjectedStop::Error => {
                        return Err(self.control.stop_error(CompilerError::AllocationFailed));
                    }
                    InjectedStop::Cancel => {
                        assert!(self.control.cancel_handle().cancel());
                    }
                    InjectedStop::Panic => panic!("injected journal publication panic"),
                }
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct JournalExtendProbe {
    control: CompilerControl,
    polls: Cell<usize>,
    stop: InjectedStop,
}

impl Budget for JournalExtendProbe {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if poll == 14 {
            match self.stop {
                InjectedStop::Error => {
                    return Err(self.control.stop_error(CompilerError::AllocationFailed));
                }
                InjectedStop::Cancel => {
                    assert!(self.control.cancel_handle().cancel());
                }
                InjectedStop::Panic => panic!("injected journal extend panic"),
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct CancelOnReservation(CompilerControl);

impl Budget for CancelOnReservation {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.0.charge(usage)
    }
    fn poll(&self) -> Result<(), CompilerError> {
        if self.0.usage().storage == 264 {
            self.0.cancel_handle().cancel();
        }
        self.0.poll()
    }
    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.0.stop_error(error)
    }
    fn overflow_error(&self) -> CompilerError {
        Budget::overflow_error(&self.0)
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.0.speculation()
    }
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

fn usage(work: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    }
}

fn transferred_values(
    budget: &dyn Budget,
    values: impl IntoIterator<Item = u32>,
) -> Transferred<Vec<u32>> {
    let mut output = TransferredVec::new(budget).unwrap();
    for value in values {
        let value = prepare_transfer::<u32>(budget)
            .unwrap()
            .create(|| value)
            .unwrap();
        output.push(budget, value).unwrap();
    }
    output.finish()
}

fn publication_probe(stop: InjectedStop) -> PublicationProbe {
    PublicationProbe {
        control: CompilerControl::new(CompilerProfile::default()),
        armed: Cell::new(false),
        armed_polls: Cell::new(0),
        stop,
    }
}

#[test]
fn transferred_list_batch_has_exact_and_one_under_bills() {
    let exact = limited(15, 320);
    let values = transferred_values(&exact, [2, 3]);
    let mut merged = TransferredVec::new(&exact).unwrap();
    merged.extend(&exact, values).unwrap();
    assert_eq!(merged.logical_capacity(), 4);
    let merged = merged.finish();
    assert_eq!(merged.as_ref(), &[2, 3]);
    merged.retire_in(&exact).unwrap();
    assert_eq!(exact.usage(), usage(15, 320));

    let publication_one_under = limited(8, 320);
    let values = transferred_values(&publication_one_under, [2, 3]);
    let mut merged = TransferredVec::new(&publication_one_under).unwrap();
    assert!(matches!(
        merged.extend(&publication_one_under, values),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(merged.logical_capacity(), 0);
    assert!(merged.finish().as_ref().is_empty());
    assert_eq!(publication_one_under.usage(), usage(8, 320));

    let storage_one_under = limited(15, 319);
    let values = transferred_values(&storage_one_under, [2, 3]);
    let mut merged = TransferredVec::new(&storage_one_under).unwrap();
    assert!(matches!(
        merged.extend(&storage_one_under, values),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(merged.logical_capacity(), 0);
    assert!(merged.finish().as_ref().is_empty());
    assert_eq!(storage_one_under.usage(), usage(8, 288));

    let retirement_one_under = limited(14, 320);
    let values = transferred_values(&retirement_one_under, [2, 3]);
    let mut merged = TransferredVec::new(&retirement_one_under).unwrap();
    merged.extend(&retirement_one_under, values).unwrap();
    assert!(matches!(
        merged.finish().retire_in(&retirement_one_under),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(retirement_one_under.usage(), usage(12, 320));
}

#[test]
fn transferred_list_batch_is_atomic_at_preparation_and_final_poll() {
    for (stop_at, stopped_usage) in [(11, usage(8, 320)), (12, usage(9, 320))] {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = SplitProbe {
                control: CompilerControl::new(CompilerProfile::default()),
                polls: Cell::new(0),
                stop_at,
                stop,
            };
            let dropped = [Rc::new(Cell::new(false)), Rc::new(Cell::new(false))];
            let mut values = TransferredVec::new(&budget).unwrap();
            for dropped in &dropped {
                let value = prepare_transfer::<PublicationOwner>(&budget)
                    .unwrap()
                    .create(|| PublicationOwner {
                        dropped: Rc::clone(dropped),
                    })
                    .unwrap();
                values.push(&budget, value).unwrap();
            }
            let values = values.finish();
            let mut merged = TransferredVec::new(&budget).unwrap();
            let result = catch_unwind(AssertUnwindSafe(|| merged.extend(&budget, values)));
            match (stop, result) {
                (InjectedStop::Error, Ok(Err(error))) => {
                    assert_eq!(error, CompilerError::AllocationFailed);
                }
                (InjectedStop::Cancel, Ok(Err(error))) => {
                    assert_eq!(error, CompilerError::Cancelled);
                }
                (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("unexpected transferred-list batch outcome"),
            }
            assert_eq!(
                budget.polls.get(),
                stop_at + usize::from(!matches!(stop, InjectedStop::Panic))
            );
            assert_eq!(budget.control.usage(), stopped_usage);
            assert_eq!(merged.logical_capacity(), 0);
            assert!(merged.finish().as_ref().is_empty());
            assert!(dropped.iter().all(|dropped| dropped.get()));
        }
    }
}

#[test]
fn append_publication_has_exact_admission_and_one_under_refusals() {
    for (work, storage, succeeds) in [(2, 96, true), (3, 97, true), (1, 96, false), (2, 95, false)]
    {
        let budget = limited(work, storage);
        let mut values = Append::<u32>::default();
        let mut capacity = 0;
        let result = values
            .prepare_push_in(&budget, &mut capacity)
            .and_then(super::super::PreparedAppend::producer)
            .and_then(|producer| producer.publish(|| 7));
        if succeeds {
            assert_eq!(result, Ok(0));
            assert_eq!(values.as_slice(), [7]);
            assert_eq!(capacity, 4);
            assert_eq!(budget.usage(), usage(2, 96));
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(values.is_empty());
            assert_eq!(capacity, 0);
        }
    }
}

#[test]
fn journal_push_final_poll_retires_the_owner_without_mutation() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = publication_probe(stop);
        let dropped = Rc::new(Cell::new(false));
        let value = prepare_transfer::<PublicationOwner>(&budget)
            .unwrap()
            .create(|| PublicationOwner {
                dropped: Rc::clone(&dropped),
            })
            .unwrap();
        let mut journal = Journal::new(Vec::<PublicationOwner>::new());
        let mut storage = JournalStorage::new(&journal);
        let mut capacity = 0;
        let saved = journal.open(journal.prepare_in(&budget).unwrap());
        let prepared = journal
            .prepare_push_in(&budget, |values| values, &mut storage, &mut capacity)
            .unwrap();
        budget.armed.set(true);
        let result = catch_unwind(AssertUnwindSafe(|| prepared.publish_transferred(value)));
        match (stop, result) {
            (InjectedStop::Error, Ok(Err(error))) => {
                assert_eq!(error, CompilerError::AllocationFailed);
            }
            (InjectedStop::Cancel, Ok(Err(error))) => assert_eq!(error, CompilerError::Cancelled),
            (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected journal publication outcome"),
        }
        assert!(dropped.get());
        assert_eq!(
            budget.armed_polls.get(),
            if matches!(stop, InjectedStop::Panic) {
                1
            } else {
                2
            }
        );
        assert!(journal.is_empty());
        assert!(journal.undo.is_empty());
        journal.restore(saved);
        assert!(journal.settled());
    }
}

#[test]
fn append_construction_error_is_atomic_and_keeps_a_sticky_cancellation() {
    for cancel in [false, true] {
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut values = Append::<PublicationOwner>::default();
        let mut capacity = 0;
        let prepared = values.prepare_push_in(&budget, &mut capacity).unwrap();
        let result = prepared.producer().unwrap().try_publish(|| {
            if cancel {
                budget.cancel_handle().cancel();
            }
            Err(CompilerError::AllocationFailed)
        });
        assert_eq!(
            result,
            Err(if cancel {
                CompilerError::Cancelled
            } else {
                CompilerError::AllocationFailed
            })
        );
        assert!(values.is_empty());
        assert_eq!(capacity, 0);
    }

    let budget = CompilerControl::new(CompilerProfile::default());
    let mut values = Append::<PublicationOwner>::default();
    let mut capacity = 0;
    let prepared = values.prepare_push_in(&budget, &mut capacity).unwrap();
    let result = catch_unwind(AssertUnwindSafe(|| {
        prepared
            .producer()
            .unwrap()
            .try_publish(|| panic!("injected append builder panic"))
    }));
    assert!(result.is_err());
    assert!(values.is_empty());
    assert_eq!(capacity, 0);
}

#[test]
fn journal_transferred_builder_error_cancel_or_panic_is_atomic() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = CompilerControl::new(CompilerProfile::default());
        let dropped = Rc::new(Cell::new(false));
        let mut journal = Journal::new(Vec::<PublicationOwner>::new());
        let mut storage = JournalStorage::new(&journal);
        let mut capacity = 0;
        let marker = journal.open(journal.prepare_in(&budget).unwrap());
        let prepared = journal
            .prepare_push_in(&budget, |values| values, &mut storage, &mut capacity)
            .unwrap();
        let dropped_in_builder = Rc::clone(&dropped);
        let result = catch_unwind(AssertUnwindSafe(|| {
            prepared.try_publish_transferred(|| {
                let _value =
                    prepare_transfer::<PublicationOwner>(&budget)?.create(|| PublicationOwner {
                        dropped: Rc::clone(&dropped_in_builder),
                    })?;
                match stop {
                    InjectedStop::Error => Err(CompilerError::AllocationFailed),
                    InjectedStop::Cancel => {
                        assert!(budget.cancel_handle().cancel());
                        Err(CompilerError::AllocationFailed)
                    }
                    InjectedStop::Panic => panic!("injected journal builder panic"),
                }
            })
        }));
        match (stop, result) {
            (InjectedStop::Error, Ok(Err(error))) => {
                assert_eq!(error, CompilerError::AllocationFailed);
            }
            (InjectedStop::Cancel, Ok(Err(error))) => assert_eq!(error, CompilerError::Cancelled),
            (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected journal builder outcome"),
        }
        assert!(dropped.get());
        assert!(journal.is_empty());
        assert!(journal.undo.is_empty());
        journal.restore(marker);
        assert!(journal.settled());
    }
}

#[test]
fn rollback_measurement_error_is_atomic_and_keeps_a_sticky_cancellation() {
    for cancel in [false, true] {
        let budget = CompilerControl::new(CompilerProfile::default());
        let dropped = Rc::new(Cell::new(false));
        let value = prepare_transfer::<FailingPublicationOwner>(&budget)
            .unwrap()
            .create(|| FailingPublicationOwner {
                dropped: Rc::clone(&dropped),
            })
            .unwrap();
        let mut journal = Journal::new(Vec::<FailingPublicationOwner>::new());
        let mut storage = JournalStorage::new(&journal);
        let mut capacity = 0;
        let marker = journal.open(journal.prepare_in(&budget).unwrap());
        let prepared = journal
            .prepare_push_in(&budget, |values| values, &mut storage, &mut capacity)
            .unwrap();
        if cancel {
            budget.cancel_handle().cancel();
        }
        assert_eq!(
            prepared.publish_transferred(value),
            Err(if cancel {
                CompilerError::Cancelled
            } else {
                CompilerError::AllocationFailed
            })
        );
        assert!(dropped.get());
        assert!(journal.is_empty());
        assert!(journal.undo.is_empty());
        journal.restore(marker);
        assert!(journal.settled());
    }
}

#[test]
fn cloned_snapshot_copies_each_owned_text_and_container_before_opening() {
    let value = vec!["ab".to_owned(), "c".to_owned()];
    for (work, storage) in [(8, 232), (9, 233)] {
        let budget = limited(work, storage);
        let prepared = Cloned::prepare_in(&budget, &value).unwrap();
        assert_eq!(prepared, value);
        assert_eq!(budget.usage(), usage(8, 232));
    }
    for (work, storage) in [(7, 232), (8, 231)] {
        let budget = limited(work, storage);
        assert!(matches!(
            Cloned::prepare_in(&budget, &value),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(value, ["ab", "c"]);
    }
}

#[test]
fn journal_marker_and_append_have_exact_pre_mutation_bills() {
    for (work, storage) in [(4, 264), (5, 265), (3, 264), (4, 263)] {
        let budget = limited(work, storage);
        let mut journal = Journal::new(Vec::<u32>::new());
        let mut retained = JournalStorage::new(&journal);
        let mut capacity = 0;
        let marker = journal.prepare_in(&budget).unwrap();
        assert!(journal.settled());
        let marker = journal.open(marker);
        let result = journal
            .prepare_push_in(&budget, |values| values, &mut retained, &mut capacity)
            .and_then(|prepared| prepared.producer())
            .and_then(|producer| producer.publish(|| 7));
        if work >= 4 && storage >= 264 {
            result.unwrap();
            assert_eq!(*journal, [7]);
            assert_eq!(budget.usage(), usage(4, 264));
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(journal.is_empty());
            assert!(journal.undo.is_empty());
        }
        let before_cleanup = budget.usage();
        journal.restore(marker);
        assert!(journal.is_empty());
        assert!(journal.settled());
        assert_eq!(budget.usage(), before_cleanup);
    }
}

#[test]
fn journal_extend_has_exact_pre_mutation_bills() {
    for (work, storage, succeeds) in [
        (12, 424, true),
        (13, 425, true),
        (11, 424, false),
        (12, 423, false),
    ] {
        let budget = limited(work, storage);
        let values = transferred_values(&budget, [2, 3]);
        let mut journal = Journal::new(Vec::<u32>::new());
        let mut retained = JournalStorage::new(&journal);
        let mut capacity = 0;
        let marker = journal.open(journal.prepare_in(&budget).unwrap());
        let result = journal
            .prepare_extend_in(
                &budget,
                |values| values,
                values.as_ref().len(),
                &mut retained,
                &mut capacity,
            )
            .and_then(|prepared| prepared.publish_transferred(values));
        if succeeds {
            result.unwrap();
            assert_eq!(*journal, [2, 3]);
            assert_eq!(budget.usage(), usage(12, 424));
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(journal.is_empty());
            assert!(journal.undo.is_empty());
        }
        let before_cleanup = budget.usage();
        journal.restore(marker);
        assert!(journal.settled());
        assert_eq!(budget.usage(), before_cleanup);
    }
}

#[test]
fn journal_extend_source_retirement_is_atomic_on_error_cancellation_and_panic() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = JournalExtendProbe {
            control: CompilerControl::new(CompilerProfile::default()),
            polls: Cell::new(0),
            stop,
        };
        let dropped = [Rc::new(Cell::new(false)), Rc::new(Cell::new(false))];
        let mut values = TransferredVec::new(&budget).unwrap();
        for owner in &dropped {
            let owner = prepare_transfer::<PublicationOwner>(&budget)
                .unwrap()
                .create(|| PublicationOwner {
                    dropped: Rc::clone(owner),
                })
                .unwrap();
            values.push(&budget, owner).unwrap();
        }
        let values = values.finish();
        let mut journal = Journal::new(Vec::<PublicationOwner>::new());
        let mut retained = JournalStorage::new(&journal);
        let mut capacity = 0;
        let marker = journal.open(journal.prepare_in(&budget).unwrap());
        let prepared = journal
            .prepare_extend_in(
                &budget,
                |values| values,
                values.as_ref().len(),
                &mut retained,
                &mut capacity,
            )
            .unwrap();
        let result = catch_unwind(AssertUnwindSafe(|| prepared.publish_transferred(values)));
        match (stop, result) {
            (InjectedStop::Error, Ok(Err(error))) => {
                assert_eq!(error, CompilerError::AllocationFailed);
            }
            (InjectedStop::Cancel, Ok(Err(error))) => assert_eq!(error, CompilerError::Cancelled),
            (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected journal extend outcome"),
        }
        assert!(journal.is_empty());
        assert!(journal.undo.is_empty());
        assert!(dropped.iter().all(|owner| owner.get()));
        assert_eq!(
            budget.polls.get(),
            if matches!(stop, InjectedStop::Panic) {
                14
            } else {
                15
            }
        );
        assert_eq!(budget.control.usage(), usage(12, 424));
        journal.restore(marker);
        assert!(journal.settled());
    }
}

#[test]
fn type_beforeimage_refusal_cannot_pop_the_original_value() {
    for (work, storage, succeeds) in [
        (26, 912, true),
        (27, 913, true),
        (25, 912, false),
        (26, 911, false),
    ] {
        let budget = limited(work, storage);
        let original = Ty::List(Box::new(Ty::Int));
        let mut journal = Journal::new(vec![original.clone()]);
        let mut retained = JournalStorage::new(&journal);
        let marker = journal.open(journal.prepare_in(&budget).unwrap());
        let result = journal.pop_in(|values| values, &budget, &mut retained);
        if succeeds {
            assert_eq!(result.unwrap(), Some(original.clone()));
            assert!(journal.is_empty());
            assert_eq!(budget.usage(), usage(26, 912));
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(*journal, std::slice::from_ref(&original));
            assert!(journal.undo.is_empty());
        }
        journal.restore(marker);
        assert_eq!(*journal, [original]);
    }
}

#[test]
fn a_stopped_update_keeps_the_registered_beforeimage_until_restoration() {
    let budget = limited(5, 296);
    let cancel = budget.cancel_handle();
    let mut journal = Journal::new(false);
    let mut retained = JournalStorage::new(&journal);
    let marker = journal.open(journal.prepare_in(&budget).unwrap());
    let result = journal.modify_in(
        |value| value,
        |value| {
            budget.work(1)?;
            *value = true;
            assert!(cancel.cancel());
            budget.poll()
        },
        &budget,
        &mut retained,
    );
    assert_eq!(result, Err(CompilerError::Cancelled));
    assert!(*journal);
    assert_eq!(journal.undo.len(), 1);
    assert_eq!(budget.usage(), usage(5, 296));
    journal.restore(marker);
    assert!(!*journal);
    assert!(journal.settled());
    assert_eq!(budget.usage(), usage(5, 296));
}

#[test]
fn post_reservation_cancellation_keeps_capacities_without_publishing_a_mutation() {
    let budget = CancelOnReservation(CompilerControl::new(CompilerProfile::default()));
    let mut journal = Journal::new(Vec::<u32>::new());
    let mut retained = JournalStorage::new(&journal);
    let mut capacity = 0;
    let marker = journal.open(journal.prepare_in(&budget).unwrap());
    assert_eq!(
        journal
            .prepare_push_in(&budget, |values| values, &mut retained, &mut capacity,)
            .and_then(|prepared| prepared.producer())
            .and_then(|producer| producer.publish(|| 7)),
        Err(CompilerError::Cancelled)
    );
    assert!(journal.is_empty());
    assert!(journal.undo.is_empty());
    assert_eq!((retained.undo, capacity), (4, 4));
    journal.restore(marker);
    assert!(journal.settled());
    assert_eq!(budget.0.usage(), usage(2, 264));
}

#[test]
fn nested_prepared_edits_restore_in_reverse_without_refunding_storage() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut journal = Journal::new(Vec::<u32>::new());
    let mut retained = JournalStorage::new(&journal);
    let mut capacity = 0;
    let outer = journal.open(journal.prepare_in(&budget).unwrap());
    journal
        .prepare_push_in(&budget, |value| value, &mut retained, &mut capacity)
        .unwrap()
        .producer()
        .unwrap()
        .publish(|| 1)
        .unwrap();
    let inner = journal.open(journal.prepare_in(&budget).unwrap());
    let values = transferred_values(&budget, [2, 3]);
    journal
        .prepare_extend_in(
            &budget,
            |value| value,
            values.as_ref().len(),
            &mut retained,
            &mut capacity,
        )
        .unwrap()
        .publish_transferred(values)
        .unwrap();
    assert_eq!(
        journal
            .pop_in(|value| value, &budget, &mut retained)
            .unwrap(),
        Some(3)
    );
    journal.commit(inner);
    assert_eq!(*journal, [1, 2]);
    let before_cleanup = budget.usage();
    journal.restore(outer);
    assert!(journal.is_empty());
    assert!(journal.settled());
    assert_eq!(budget.usage(), before_cleanup);
    assert_eq!((retained.undo, capacity), (4, 4));
}

#[test]
fn map_and_set_inverses_are_prepared_before_their_membership_changes() {
    for storage in [392, 391] {
        let budget = limited(21, storage);
        let mut journal = Journal::new(HashMap::<u32, bool>::new());
        let mut retained = JournalStorage::new(&journal);
        let capacity = MapStorage::default();
        let marker = journal.open(journal.prepare_in(&budget).unwrap());
        let result = journal.insert_in(|value| value, 1, true, &budget, &mut retained, &capacity);
        if storage == 392 {
            result.unwrap();
            assert_eq!(budget.usage(), usage(21, 392));
            assert_eq!(journal.get(&1), Some(&true));
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(journal.is_empty());
            assert!(journal.undo.is_empty());
        }
        journal.restore(marker);
        assert!(journal.is_empty());
    }
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut map = Journal::new(HashMap::from([(1u32, "old".to_owned())]));
    let mut retained = JournalStorage::new(&map);
    let capacity = MapStorage::default();
    let marker = map.open(map.prepare_in(&budget).unwrap());
    map.insert_in(
        |value| value,
        1,
        "new".to_owned(),
        &budget,
        &mut retained,
        &capacity,
    )
    .unwrap();
    map.remove_in(|value| value, 1, &budget, &mut retained, &capacity)
        .unwrap();
    assert!(map.is_empty());
    map.restore(marker);
    assert_eq!(map.get(&1).map(String::as_str), Some("old"));
    let mut set = Journal::new(HashSet::new());
    let mut retained = JournalStorage::new(&set);
    let mut capacity = 0;
    let marker = set.open(set.prepare_in(&budget).unwrap());
    set.include_in(|value| value, 7u32, &budget, &mut retained, &mut capacity)
        .unwrap();
    set.include_in(|value| value, 7u32, &budget, &mut retained, &mut capacity)
        .unwrap();
    assert_eq!(set.len(), 1);
    assert_eq!(set.undo.len(), 1);
    set.restore(marker);
    assert!(set.is_empty());
}

#[test]
fn selected_metadata_does_not_dereference_targets_removed_by_later_inverses() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut journal = Journal::new(vec![vec!["old".to_owned()]]);
    let mut storage = JournalStorage::new(&journal);
    let saved = journal.open(journal.prepare_in(&budget).unwrap());
    journal
        .modify_in(
            |rows| &mut rows[0][0],
            |value| {
                let discarded = value.retirement_work_in(&budget)?;
                budget.work(discarded)?;
                *value = "new".to_owned();
                Ok(())
            },
            &budget,
            &mut storage,
        )
        .unwrap();
    let removed = journal.pop_in(|rows| rows, &budget, &mut storage).unwrap();
    assert_eq!(removed, Some(vec!["new".to_owned()]));
    assert!(journal.is_empty());
    assert_eq!(journal.settlement_work(&budget, &saved, true).unwrap(), 7);
    assert_eq!(journal.settlement_work(&budget, &saved, false).unwrap(), 9);
    budget.work(7).unwrap();
    journal.restore(saved);
    assert_eq!(*journal, [vec!["old".to_owned()]]);
    assert!(journal.settled());
}

#[test]
fn nested_commit_keeps_inverse_debt_for_its_parent() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut journal = Journal::new(Vec::<u32>::new());
    let mut storage = JournalStorage::new(&journal);
    let mut capacity = 0;
    let outer = journal.open(journal.prepare_in(&budget).unwrap());
    journal
        .prepare_push_in(&budget, |value| value, &mut storage, &mut capacity)
        .unwrap()
        .producer()
        .unwrap()
        .publish(|| 1)
        .unwrap();
    let inner = journal.open(journal.prepare_in(&budget).unwrap());
    let values = transferred_values(&budget, [2, 3]);
    journal
        .prepare_extend_in(
            &budget,
            |value| value,
            values.as_ref().len(),
            &mut storage,
            &mut capacity,
        )
        .unwrap()
        .publish_transferred(values)
        .unwrap();
    assert_eq!(
        journal
            .pop_in(|value| value, &budget, &mut storage)
            .unwrap(),
        Some(3)
    );
    assert!(journal.nested_after_commit());
    assert_eq!(journal.settlement_work(&budget, &inner, false).unwrap(), 2);
    budget.work(2).unwrap();
    journal.commit(inner);
    assert!(!journal.nested_after_commit());
    assert_eq!(journal.settlement_work(&budget, &outer, true).unwrap(), 13);
    budget.work(13).unwrap();
    journal.restore(outer);
    assert!(journal.is_empty());
    assert!(journal.settled());
}

#[test]
fn selected_disposal_refusal_keeps_the_live_inverse_available_for_cleanup() {
    let budget = limited(12, 296);
    let mut journal = Journal::new(false);
    let mut storage = JournalStorage::new(&journal);
    let saved = journal.open(journal.prepare_in(&budget).unwrap());
    journal
        .modify_in(
            |value| value,
            |value| {
                budget.work(1)?;
                *value = true;
                Ok(())
            },
            &budget,
            &mut storage,
        )
        .unwrap();
    let future = journal.settlement_work(&budget, &saved, true).unwrap();
    assert_eq!(future, 5);
    assert_eq!(budget.usage(), usage(8, 296));
    assert!(matches!(
        budget.work(future),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(*journal);
    assert_eq!(journal.undo.len(), 1);
    journal.restore(saved);
    assert!(!*journal);
    assert!(journal.settled());
}

#[test]
fn ordinary_inverse_metadata_cannot_be_used_as_controlled_zero_debt() {
    let mut journal = Journal::new(Vec::<u32>::new());
    let saved = journal.save();
    journal.push(|values| values, 7);
    let budget = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        journal.settlement_work(&budget, &saved, true),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(*journal, [7]);
    journal.restore(saved);
    assert!(journal.is_empty());
}

#[test]
fn immediate_map_disposals_are_refused_before_the_membership_changes() {
    for remove in [false, true] {
        let budget = limited(if remove { 17 } else { 14 }, 32);
        let mut journal = Journal::new(HashMap::from([(1u32, true)]));
        let mut storage = JournalStorage::new(&journal);
        let capacity = MapStorage::default();
        let result = if remove {
            journal.remove_in(|map| map, 1, &budget, &mut storage, &capacity)
        } else {
            journal.insert_in(|map| map, 1, false, &budget, &mut storage, &capacity)
        };
        assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        assert_eq!(journal.get(&1), Some(&true));
        assert!(journal.settled());
    }
}

#[test]
fn snapshots_count_only_the_selected_discarded_payload_and_retained_tail() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let saved = vec!["old".to_owned()];
    let current = vec!["new".to_owned(), "second".to_owned()];
    assert_eq!(
        Cloned::settlement_work(&budget, &current, &saved, true).unwrap(),
        4
    );
    assert_eq!(
        Cloned::settlement_work(&budget, &current, &saved, false).unwrap(),
        3
    );
    let mut appended = Append::default();
    appended.push(Ty::Int);
    let saved = Appended::save(&mut appended);
    appended.push(Ty::List(Box::new(Ty::Bool)));
    assert_eq!(
        Appended::settlement_work(&budget, &appended, &saved, false).unwrap(),
        2
    );
    assert_eq!(
        Appended::settlement_work(&budget, &appended, &saved, true).unwrap(),
        5
    );
    Appended::restore(&mut appended, saved);
    assert_eq!(appended.as_slice(), [Ty::Int]);
}

#[test]
fn map_and_set_debt_tracks_moved_and_discarded_keys_on_each_selected_branch() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut map = Journal::new(HashMap::from([(
        "key".to_owned(),
        Ty::List(Box::new(Ty::Int)),
    )]));
    let mut storage = JournalStorage::new(&map);
    let capacity = MapStorage::default();
    let saved = map.open(map.prepare_in(&budget).unwrap());
    map.insert_in(
        |m| m,
        "key".to_owned(),
        Ty::Tuple(vec![Ty::Bool, Ty::Str]),
        &budget,
        &mut storage,
        &capacity,
    )
    .unwrap();
    assert_eq!(map.settlement_work(&budget, &saved, true).unwrap(), 15);
    assert_eq!(map.settlement_work(&budget, &saved, false).unwrap(), 10);
    map.remove_in(|m| m, "key".to_owned(), &budget, &mut storage, &capacity)
        .unwrap();
    assert!(map.is_empty());
    assert_eq!(map.settlement_work(&budget, &saved, true).unwrap(), 26);
    assert_eq!(map.settlement_work(&budget, &saved, false).unwrap(), 22);
    budget.work(26).unwrap();
    map.restore(saved);
    assert_eq!(map.get("key"), Some(&Ty::List(Box::new(Ty::Int))));
    let mut empty = Journal::new(HashMap::<String, Ty>::new());
    let mut storage = JournalStorage::new(&empty);
    let capacity = MapStorage::default();
    let saved = empty.open(empty.prepare_in(&budget).unwrap());
    empty
        .insert_in(
            |m| m,
            "key".to_owned(),
            Ty::Int,
            &budget,
            &mut storage,
            &capacity,
        )
        .unwrap();
    assert_eq!(empty.settlement_work(&budget, &saved, true).unwrap(), 14);
    assert_eq!(empty.settlement_work(&budget, &saved, false).unwrap(), 7);
    budget.work(14).unwrap();
    empty.restore(saved);
    assert!(empty.is_empty());
    let mut set = Journal::new(HashSet::<String>::new());
    let mut storage = JournalStorage::new(&set);
    let mut capacity = 0;
    let saved = set.open(set.prepare_in(&budget).unwrap());
    set.include_in(
        |set| set,
        "key".to_owned(),
        &budget,
        &mut storage,
        &mut capacity,
    )
    .unwrap();
    assert_eq!(set.settlement_work(&budget, &saved, true).unwrap(), 11);
    assert_eq!(set.settlement_work(&budget, &saved, false).unwrap(), 5);
    budget.work(11).unwrap();
    set.restore(saved);
    assert!(set.is_empty());
}
