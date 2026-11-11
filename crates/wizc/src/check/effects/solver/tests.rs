use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::effects::tests::limited;
use crate::check::transaction::TransferredVec;
use crate::check::transaction::retire;
use crate::compiler_control::CompilerProfile;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::doubles::sampled_stops;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
use crate::diagnostics::Severity;
use crate::span::Span;

struct FaultBudget {
    control: CompilerControl,
    admission_target: Cell<Option<(usize, InjectedStop)>>,
    poll_target: Cell<Option<(usize, InjectedStop)>>,
    admissions: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    polls: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl FaultBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            admission_target: Cell::new(None),
            poll_target: Cell::new(None),
            admissions: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            polls: Cell::new(0),
            usage_at_stop: Cell::new(None),
        }
    }

    fn stop_at_admission(&self, target: usize, stop: InjectedStop) {
        self.admission_target.set(Some((target, stop)));
    }

    fn stop_at_poll(&self, target: usize, stop: InjectedStop) {
        self.poll_target.set(Some((target, stop)));
    }

    fn stop(&self, stop: InjectedStop, point: &str) -> Result<(), CompilerError> {
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            InjectedStop::Error => Err(CompilerError::Invalidated),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            InjectedStop::Panic => panic!("{point}"),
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn expect_stop<T>(
    budget: &FaultBudget,
    stop: InjectedStop,
    operation: impl FnOnce() -> Result<T, CompilerError>,
) {
    match stop {
        InjectedStop::Error => assert!(matches!(operation(), Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(operation(), Err(CompilerError::Cancelled))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(operation)).is_err()),
    }
    budget.assert_stopped();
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

fn recursive_component_lifecycle(budget: &dyn Budget) -> Result<(), CompilerError> {
    let mut graph = sequence(budget, 5)?;
    for edges in [&[1][..], &[2], &[1], &[2], &[]] {
        let mut row = OrderedSet::<FnId>::new_in(budget)?;
        for &edge in edges {
            row.insert_in(budget, FnId(edge))?;
        }
        graph.push(row);
    }
    let solved = strongly_connected(budget, &graph, |id| id.0 as usize)?;
    assert_eq!(solved.members.len(), 4);
    assert_eq!(solved.owners[1], solved.owners[2]);
    assert!(solved.owners[0] < solved.owners[1]);
    assert!(solved.owners[3] < solved.owners[1]);
    assert_eq!(solved.callers[1], [0, 2]);
    let mut progress = Progress::new(budget, 5, None)?;
    let mut queue = sequence(budget, 0)?;
    let mut capacity = 0;
    let mut queued = sequence(budget, 5)?;
    for _ in 0..5 {
        budget.nodes(1)?;
        queued.push(retire::admit(budget, 1, || false)?);
    }
    for group in solved.members.iter().rev() {
        for &index in group {
            wake(budget, index, &mut queue, &mut capacity, &mut queued)?;
            wake(budget, index, &mut queue, &mut capacity, &mut queued)?;
        }
        assert_eq!(queue.len(), group.len());
        while let Some(index) = pop_index(budget, &mut queue)? {
            queued[index] = false;
            let slots = SlotEffects::new_in(budget)?;
            progress.enter(budget, index)?;
            retire::finish(budget, slots, Ok(()))?;
        }
    }
    assert!(progress.observed.iter().all(|observed| *observed));
    assert!(queued.iter().all(|queued| !queued));
    retire::finish(budget, progress, Ok(()))?;
    retire::finish(budget, queue, Ok(()))?;
    retire::finish(budget, queued, Ok(()))?;
    retire::finish(budget, solved, Ok(()))?;
    retire::finish(budget, graph, Ok(()))
}

#[test]
fn mismatched_module_tables_invalidate_the_check_before_any_walk() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let world = World::new();
    let module = ast::Module::default();
    let modules = [(String::from("main"), &module)];
    let mut tables: [ModuleTables; 0] = [];
    let storage: [TableStorage; 0] = [];
    assert_eq!(
        check(&budget, &world, &modules, &mut tables, &storage, true, None).err(),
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
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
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

    for target in sampled_stops(polls) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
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
fn recursive_component_ownership_has_exact_and_every_abnormal_boundary() {
    let measured = CompilerControl::new(CompilerProfile::default());
    recursive_component_lifecycle(&measured).unwrap();
    let usage = measured.usage();
    exact_boundary(usage.work, usage.storage, recursive_component_lifecycle);
    let trace = FaultBudget::new();
    recursive_component_lifecycle(&trace).unwrap();
    for (admission, index) in sampled_stops(trace.admissions.get())
        .map(|index| (true, index))
        .chain(sampled_stops(trace.polls.get()).map(|index| (false, index)))
    {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = FaultBudget::new();
            if admission {
                budget.stop_at_admission(index, stop);
            } else {
                budget.stop_at_poll(index, stop);
            }
            expect_stop(&budget, stop, || recursive_component_lifecycle(&budget));
        }
    }
}

#[test]
fn component_discovery_handles_empty_and_deep_graphs_iteratively() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let empty = strongly_connected::<FnId>(&budget, &[], |id| id.0 as usize).unwrap();
    assert!(empty.members.is_empty());
    retire::finish(&budget, empty, Ok(())).unwrap();
    let count = 2048;
    let mut graph = sequence(&budget, count).unwrap();
    for index in 0..count {
        let mut row = OrderedSet::<FnId>::new_in(&budget).unwrap();
        if index + 1 < count {
            row.insert_in(&budget, FnId((index + 1) as u32)).unwrap();
        }
        graph.push(row);
    }
    let solved = strongly_connected(&budget, &graph, |id| id.0 as usize).unwrap();
    assert_eq!(solved.members.len(), count);
    assert!(solved.owners.windows(2).all(|pair| pair[0] < pair[1]));
    retire::finish(&budget, solved, Ok(())).unwrap();
    retire::finish(&budget, graph, Ok(())).unwrap();
}
