use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::check::transaction::TransferredVec;
use crate::check::transaction::retire;
use crate::compiler_control::materialize::Budget;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
use crate::diagnostics::Severity;
use crate::span::Span;

#[derive(Clone, Copy, Debug)]
enum Stop {
    Error,
    Cancel,
    Panic,
}

struct FaultBudget {
    control: CompilerControl,
    admission_target: Cell<Option<(usize, Stop)>>,
    poll_target: Cell<Option<(usize, Stop)>>,
    admissions: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    polls: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl FaultBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(Default::default()),
            admission_target: Cell::new(None),
            poll_target: Cell::new(None),
            admissions: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            polls: Cell::new(0),
            usage_at_stop: Cell::new(None),
        }
    }

    fn stop_at_admission(&self, target: usize, stop: Stop) {
        self.admission_target.set(Some((target, stop)));
    }

    fn stop_at_poll(&self, target: usize, stop: Stop) {
        self.poll_target.set(Some((target, stop)));
    }

    fn stop(&self, stop: Stop, point: &str) -> Result<(), CompilerError> {
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            Stop::Error => Err(CompilerError::Invalidated),
            Stop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            Stop::Panic => panic!("{point}"),
        }
    }

    fn assert_stopped(&self) {
        assert_eq!(
            self.control.usage(),
            self.usage_at_stop.get().expect("stop usage")
        );
    }
}

impl Budget for FaultBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if let Some((target, stop)) = self.poll_target.get()
            && poll == target
        {
            self.stop(stop, "worklist poll")?;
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
        self.admitted.borrow_mut().push(work);
        let admission = self.admissions.get() + 1;
        self.admissions.set(admission);
        if let Some((target, stop)) = self.admission_target.get()
            && admission == target
        {
            self.stop(stop, "worklist owner admission")?;
        }
        Ok(())
    }
}

fn expect_stop<T>(
    budget: &FaultBudget,
    stop: Stop,
    operation: impl FnOnce() -> Result<T, CompilerError>,
) {
    match stop {
        Stop::Error => assert!(matches!(operation(), Err(CompilerError::Invalidated))),
        Stop::Cancel => assert!(matches!(operation(), Err(CompilerError::Cancelled))),
        Stop::Panic => assert!(catch_unwind(AssertUnwindSafe(operation)).is_err()),
    }
    budget.assert_stopped();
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

fn exact_boundary(
    work: u64,
    storage: u64,
    operation: impl Fn(&dyn Budget) -> Result<(), CompilerError>,
) {
    let exact = limited(work, storage);
    operation(&exact).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        }
    );

    let work_one_under = limited(work - 1, storage);
    assert!(matches!(
        operation(&work_one_under),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let storage_one_under = limited(work, storage - 1);
    assert!(matches!(
        operation(&storage_one_under),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

fn publish_two_diagnostics(
    budget: &dyn Budget,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<(), CompilerError> {
    let mut diagnostics = TransferredVec::new(budget)?;
    for (code, start) in [("first", 0), ("second", 1)] {
        diagnostics.try_push_with(budget, || {
            retire::prepare_diagnostic(budget, Severity::Error, code, Span::new(start, start + 1))?
                .try_create(|| Ok(String::new()))
        })?;
    }
    append_diagnostics(
        budget,
        diagnostics.finish(),
        ModuleId(world::STD_MODULES as u32),
        tables,
        storage,
    )
}

fn fresh_worklist(count: usize) -> Worklist {
    Worklist::new(&CompilerControl::new(Default::default()), count).unwrap()
}

fn pop_and_consume(
    budget: &dyn Budget,
    pending: &mut Worklist,
) -> Result<Option<usize>, CompilerError> {
    let output = pending.pop(budget)?;
    budget.work(1)?;
    budget.poll()?;
    Ok(output)
}

fn worklist_lifecycle(budget: &dyn Budget, count: usize) -> Result<(), CompilerError> {
    let mut pending = Worklist::new(budget, count)?;
    for expected in (0..count).rev() {
        let index = pop_and_consume(budget, &mut pending)?.expect("a queued function");
        assert_eq!(index, expected);
        let slots = pending.take_slots(budget, index)?;
        pending.put_slots(budget, index, slots)?;
    }
    assert_eq!(pop_and_consume(budget, &mut pending)?, None);
    pending.finish(budget)
}

fn requeue_lifecycle(budget: &dyn Budget) -> Result<(), CompilerError> {
    let mut pending = Worklist::new(budget, 1)?;
    assert_eq!(pop_and_consume(budget, &mut pending)?, Some(0));
    pending.wake(budget, 0)?;
    assert_eq!(pop_and_consume(budget, &mut pending)?, Some(0));
    assert_eq!(pop_and_consume(budget, &mut pending)?, None);
    pending.finish(budget)
}

#[test]
fn a_new_worklist_queues_every_function_and_pops_in_reverse_order() {
    let budget = CompilerControl::new(Default::default());
    let mut pending = Worklist::new(&budget, 3).unwrap();
    assert_eq!(pop_and_consume(&budget, &mut pending).unwrap(), Some(2));
    assert_eq!(pop_and_consume(&budget, &mut pending).unwrap(), Some(1));
    assert_eq!(pop_and_consume(&budget, &mut pending).unwrap(), Some(0));
    assert_eq!(pop_and_consume(&budget, &mut pending).unwrap(), None);
    assert!(pending.queued.iter().all(|queued| !queued));
    pending.finish(&budget).unwrap();
}

#[test]
fn waking_requeues_a_function_once_until_it_is_popped_again() {
    let budget = CompilerControl::new(Default::default());
    let mut pending = Worklist::new(&budget, 2).unwrap();
    assert_eq!(pop_and_consume(&budget, &mut pending).unwrap(), Some(1));
    pending.wake(&budget, 1).unwrap();
    pending.wake(&budget, 1).unwrap();
    assert_eq!(pending.queue, vec![0, 1]);
    pending.wake(&budget, 0).unwrap();
    assert_eq!(pending.queue, vec![0, 1]);
    assert_eq!(pop_and_consume(&budget, &mut pending).unwrap(), Some(1));
    assert_eq!(pop_and_consume(&budget, &mut pending).unwrap(), Some(0));
    assert_eq!(pop_and_consume(&budget, &mut pending).unwrap(), None);
    pending.finish(&budget).unwrap();
}

#[test]
fn slots_are_owned_by_one_walk_at_a_time() {
    let budget = CompilerControl::new(Default::default());
    let mut pending = Worklist::new(&budget, 1).unwrap();
    let slots = pending.take_slots(&budget, 0).unwrap();
    assert!(slots.get_in(&budget, &(None, 0)).unwrap().is_none());

    let invalid_take = CompilerControl::new(Default::default());
    assert_eq!(
        pending.take_slots(&invalid_take, 0).err(),
        Some(CompilerError::Invalidated)
    );
    pending.put_slots(&budget, 0, slots).unwrap();

    let replacement = SlotEffects::new_in(&budget).unwrap();
    let invalid_put = CompilerControl::new(Default::default());
    assert_eq!(
        pending.put_slots(&invalid_put, 0, replacement).err(),
        Some(CompilerError::Invalidated)
    );
    assert!(pending.slots[0].is_some());
    pending.finish(&budget).unwrap();
}

#[test]
fn mismatched_module_tables_invalidate_the_check_before_any_walk() {
    let budget = CompilerControl::new(Default::default());
    let world = World::new();
    let module = ast::Module::default();
    let modules = [(String::from("main"), &module)];
    let mut tables: [ModuleTables; 0] = [];
    let storage: [TableStorage; 0] = [];
    assert_eq!(
        check(&budget, &world, &modules, &mut tables, &storage, true).err(),
        Some(CompilerError::Invalidated)
    );
}

#[test]
fn diagnostic_batch_publication_has_exact_and_one_under_bills() {
    let operation = |budget: &dyn Budget| {
        let mut tables = [ModuleTables::default()];
        let storage = [TableStorage::default()];
        publish_two_diagnostics(budget, &mut tables, &storage)?;
        assert_eq!(
            tables[0]
                .diagnostics
                .iter()
                .map(|diagnostic| diagnostic.code)
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
        assert_eq!(storage[0].diagnostic_capacity(), 4);
        Ok::<(), CompilerError>(())
    };

    let exact = CompilerControl::new(
        CompilerLimits {
            work: 18,
            storage: 320,
            diagnostics: 2,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    operation(&exact).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 18,
            storage: 320,
            diagnostics: 2,
            ..CompilerUsage::default()
        }
    );

    for limits in [
        CompilerLimits {
            work: 17,
            storage: 320,
            diagnostics: 2,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            work: 18,
            storage: 319,
            diagnostics: 2,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            work: 18,
            storage: 320,
            diagnostics: 1,
            ..CompilerLimits::V1
        },
    ] {
        let budget = CompilerControl::new(limits.validate().unwrap());
        let mut tables = [ModuleTables::default()];
        let storage = [TableStorage::default()];
        assert!(matches!(
            publish_two_diagnostics(&budget, &mut tables, &storage),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert!(tables[0].diagnostics.is_empty());
        assert_eq!(storage[0].diagnostic_capacity(), 0);
    }
}

#[test]
fn diagnostic_batch_builder_and_every_terminal_poll_are_atomic() {
    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let budget = FaultBudget::new();
        let mut tables = [ModuleTables::default()];
        let storage = [TableStorage::default()];
        expect_stop(&budget, stop, || {
            let mut diagnostics = TransferredVec::new(&budget)?;
            diagnostics.try_push_with(&budget, || {
                retire::prepare_diagnostic(&budget, Severity::Error, "builder", Span::new(0, 1))?
                    .try_create(|| {
                        budget.stop(stop, "diagnostic builder")?;
                        budget.poll()?;
                        Ok(String::new())
                    })
            })?;
            append_diagnostics(
                &budget,
                diagnostics.finish(),
                ModuleId(world::STD_MODULES as u32),
                &mut tables,
                &storage,
            )
        });
        assert!(tables[0].diagnostics.is_empty());
        assert_eq!(storage[0].diagnostic_capacity(), 0);
    }

    let success = FaultBudget::new();
    let mut tables = [ModuleTables::default()];
    let storage = [TableStorage::default()];
    publish_two_diagnostics(&success, &mut tables, &storage).unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), &[1, 4, 4]);
    let polls = success.polls.get();
    assert_eq!(polls, 11);

    for target in 1..=polls {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = FaultBudget::new();
            budget.stop_at_poll(target, stop);
            let mut tables = [ModuleTables::default()];
            let storage = [TableStorage::default()];
            expect_stop(&budget, stop, || {
                publish_two_diagnostics(&budget, &mut tables, &storage)
            });
            assert!(tables[0].diagnostics.is_empty());
            assert_eq!(storage[0].diagnostic_capacity(), 0);
        }
    }
}

#[test]
fn worklist_construction_and_full_lifecycle_have_exact_bills() {
    for (count, work, storage) in [(0, 6, 320), (1, 18, 768), (3, 42, 1_408)] {
        exact_boundary(work, storage, |budget| {
            Worklist::new(budget, count).map(drop)
        });
    }

    for (count, work, storage) in [(0, 19, 384), (1, 51, 896), (3, 115, 1_664)] {
        exact_boundary(work, storage, |budget| worklist_lifecycle(budget, count));
    }

    exact_boundary(59, 1_024, requeue_lifecycle);
}

#[test]
fn worklist_retirement_formula_tracks_every_live_owner() {
    let empty = fresh_worklist(0);
    let exact = limited(5, 0);
    assert_eq!(empty.retirement_work_in(&exact), Ok(5));
    assert_eq!(exact.usage().work, 5);
    assert!(matches!(
        empty.retirement_work_in(&limited(4, 0)),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let mut pending = fresh_worklist(3);
    let exact = limited(26, 0);
    assert_eq!(pending.retirement_work_in(&exact), Ok(26));
    assert_eq!(exact.usage().work, 26);
    assert!(matches!(
        pending.retirement_work_in(&limited(25, 0)),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let transfer = CompilerControl::new(Default::default());
    assert_eq!(pop_and_consume(&transfer, &mut pending).unwrap(), Some(2));
    let slots = pending.take_slots(&transfer, 2).unwrap();
    let exact = limited(23, 0);
    assert_eq!(pending.retirement_work_in(&exact), Ok(23));
    pending.put_slots(&transfer, 2, slots).unwrap();
    pending.wake(&transfer, 2).unwrap();
    let exact = limited(26, 0);
    assert_eq!(pending.retirement_work_in(&exact), Ok(26));
}

#[test]
fn constructor_admits_root_shells_and_each_function_owner_before_construction() {
    const ADMISSIONS: &[u64] = &[5, 1, 2, 2, 1, 1, 1, 2, 2, 1, 1];

    let success = FaultBudget::new();
    Worklist::new(&success, 2).unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), ADMISSIONS);

    for target in 1..=ADMISSIONS.len() {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = FaultBudget::new();
            budget.stop_at_admission(target, stop);
            expect_stop(&budget, stop, || Worklist::new(&budget, 2));
            assert_eq!(budget.admissions.get(), target);
            assert_eq!(budget.admitted.borrow().as_slice(), &ADMISSIONS[..target]);
        }
    }
}

#[test]
fn constructor_final_poll_precedes_publication_on_every_abnormal_exit() {
    let success = FaultBudget::new();
    Worklist::new(&success, 2).unwrap();
    let final_poll = success.polls.get();
    let admissions = success.admitted.borrow().clone();

    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let budget = FaultBudget::new();
        budget.stop_at_poll(final_poll, stop);
        expect_stop(&budget, stop, || Worklist::new(&budget, 2));
        assert_eq!(budget.admitted.borrow().as_slice(), admissions.as_slice());
        assert_eq!(budget.polls.get(), final_poll);
    }
}

#[test]
fn take_and_put_wait_for_their_final_poll_before_replacing_the_option() {
    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let mut pending = fresh_worklist(1);
        let budget = FaultBudget::new();
        budget.stop_at_poll(1, stop);
        expect_stop(&budget, stop, || pending.take_slots(&budget, 0));
        assert!(pending.slots[0].is_some());

        let setup = CompilerControl::new(Default::default());
        let mut pending = fresh_worklist(1);
        let slots = pending.take_slots(&setup, 0).unwrap();
        let budget = FaultBudget::new();
        budget.stop_at_poll(1, stop);
        expect_stop(&budget, stop, || pending.put_slots(&budget, 0, slots));
        assert!(pending.slots[0].is_none());
    }
}

#[test]
fn wake_and_pop_cover_members_before_atomic_queue_changes() {
    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let mut pending = fresh_worklist(1);
        let admission = FaultBudget::new();
        admission.stop_at_admission(1, stop);
        expect_stop(&admission, stop, || pending.pop(&admission));
        assert_eq!(pending.queue, vec![0]);
        assert_eq!(pending.queued, vec![true]);

        let mut pending = fresh_worklist(1);
        let final_poll = FaultBudget::new();
        final_poll.stop_at_poll(2, stop);
        expect_stop(&final_poll, stop, || pending.pop(&final_poll));
        assert_eq!(pending.queue, vec![0]);
        assert_eq!(pending.queued, vec![true]);
    }

    let setup = CompilerControl::new(Default::default());
    let mut success_pending = fresh_worklist(1);
    assert_eq!(
        pop_and_consume(&setup, &mut success_pending).unwrap(),
        Some(0)
    );
    let success = FaultBudget::new();
    success_pending.wake(&success, 0).unwrap();
    let wake_final_poll = success.polls.get();
    assert_eq!(success.admitted.borrow().as_slice(), &[1]);

    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let setup = CompilerControl::new(Default::default());
        let mut pending = fresh_worklist(1);
        assert_eq!(pop_and_consume(&setup, &mut pending).unwrap(), Some(0));

        let admission = FaultBudget::new();
        admission.stop_at_admission(1, stop);
        expect_stop(&admission, stop, || pending.wake(&admission, 0));
        assert!(pending.queue.is_empty());
        assert_eq!(pending.queued, vec![false]);

        let setup = CompilerControl::new(Default::default());
        let mut pending = fresh_worklist(1);
        assert_eq!(pop_and_consume(&setup, &mut pending).unwrap(), Some(0));
        let final_poll = FaultBudget::new();
        final_poll.stop_at_poll(wake_final_poll, stop);
        expect_stop(&final_poll, stop, || pending.wake(&final_poll, 0));
        assert!(pending.queue.is_empty());
        assert_eq!(pending.queued, vec![false]);
    }

    let setup = CompilerControl::new(Default::default());
    let mut pending = fresh_worklist(1);
    assert_eq!(pop_and_consume(&setup, &mut pending).unwrap(), Some(0));
    let wake_budget = FaultBudget::new();
    pending.wake(&wake_budget, 0).unwrap();
    assert_eq!(wake_budget.admitted.borrow().as_slice(), &[1]);
    pending.wake(&wake_budget, 0).unwrap();
    assert_eq!(wake_budget.admitted.borrow().as_slice(), &[1]);
    assert_eq!(pending.queue, vec![0]);
    assert_eq!(pending.queued, vec![true]);
}

#[test]
fn pop_output_consumption_stops_while_its_wrapper_is_intact() {
    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let mut pending = fresh_worklist(1);
        let budget = FaultBudget::new();
        let output = pending.pop(&budget).unwrap();
        assert_eq!(budget.admitted.borrow().as_slice(), &[1]);
        budget.stop_at_poll(budget.polls.get() + 1, stop);
        expect_stop(&budget, stop, || {
            budget.work(1)?;
            budget.poll()?;
            assert_eq!(output, Some(0));
            Ok(())
        });
        assert_eq!(output, Some(0));
        assert!(pending.queue.is_empty());
        assert_eq!(pending.queued, vec![false]);
    }
}

#[test]
fn finish_charges_the_full_formula_and_polls_before_destruction() {
    for (count, work) in [(0, 10), (1, 24), (3, 52)] {
        let pending = fresh_worklist(count);
        let exact = limited(work, 0);
        pending.finish(&exact).unwrap();
        assert_eq!(exact.usage().work, work);

        let pending = fresh_worklist(count);
        assert!(matches!(
            pending.finish(&limited(work - 1, 0)),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }

    let success = FaultBudget::new();
    fresh_worklist(0).finish(&success).unwrap();
    let final_poll = success.polls.get();
    assert_eq!(success.control.usage().work, 10);

    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let pending = fresh_worklist(0);
        let budget = FaultBudget::new();
        budget.stop_at_poll(final_poll, stop);
        expect_stop(&budget, stop, || pending.finish(&budget));
        assert_eq!(budget.polls.get(), final_poll);
        assert_eq!(budget.control.usage().work, 10);
    }
}
