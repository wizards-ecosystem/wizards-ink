use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::types::materialize::Producer;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{
    CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage, LOGICAL_NODE_BYTES,
};

const WORLD_PREPARATION_WORK: u64 = 5_132 + 98;
const WORLD_PREPARATION_STORAGE: u64 = 928;
const MODULE_TABLES_FORMULA: (u64, u64, u64) = (1 + 29, 1 + 29, 0);
const CONST_TYS_FORMULA: (u64, u64, u64) = (2, 2, 0);
const EFFECTS_FORMULA: (u64, u64, u64) = (3, 3, 0);
const ENTRY_FORMULA: (u64, u64, u64) = (1, 1, 0);
const MAIN_FORMULA: (u64, u64, u64) = (1, 1, 0);
const CONST_GRAPH_FORMULA: (u64, u64, u64) = (3, 3, 0);
const EXECUTION_MODULES_FORMULA: (u64, u64, u64) = (10, 10, 0);
const REPLACEMENT_PLAN_FORMULA: (u64, u64, u64) = (3, 3, 0);
const COPY_PLAN_FORMULA: (u64, u64, u64) = (6, 6, 0);
const EXECUTION_IDENTITY_FORMULA: (u64, u64, u64) = (1, 1, 0);
const OUTER_RECORD_WORK: u64 = 1;
const FIELD_RETIREMENT_WORK: u64 = MODULE_TABLES_FORMULA.0
    + CONST_TYS_FORMULA.0
    + EFFECTS_FORMULA.0
    + ENTRY_FORMULA.0
    + MAIN_FORMULA.0
    + CONST_GRAPH_FORMULA.0
    + EXECUTION_MODULES_FORMULA.0
    + REPLACEMENT_PLAN_FORMULA.0
    + COPY_PLAN_FORMULA.0
    + EXECUTION_IDENTITY_FORMULA.0;
const FIELD_FORMULA_WORK: u64 = MODULE_TABLES_FORMULA.1
    + CONST_TYS_FORMULA.1
    + EFFECTS_FORMULA.1
    + ENTRY_FORMULA.1
    + MAIN_FORMULA.1
    + CONST_GRAPH_FORMULA.1
    + EXECUTION_MODULES_FORMULA.1
    + REPLACEMENT_PLAN_FORMULA.1
    + COPY_PLAN_FORMULA.1
    + EXECUTION_IDENTITY_FORMULA.1;
const FIELD_FORMULA_STORAGE: u64 = MODULE_TABLES_FORMULA.2
    + CONST_TYS_FORMULA.2
    + EFFECTS_FORMULA.2
    + ENTRY_FORMULA.2
    + MAIN_FORMULA.2
    + CONST_GRAPH_FORMULA.2
    + EXECUTION_MODULES_FORMULA.2
    + REPLACEMENT_PLAN_FORMULA.2
    + COPY_PLAN_FORMULA.2
    + EXECUTION_IDENTITY_FORMULA.2;
const CHECKED_RETIREMENT_FIXTURE_WORK: u64 = 2
    + WORLD_PREPARATION_WORK
    + OUTER_RECORD_WORK
    + FIELD_FORMULA_WORK
    + OUTER_RECORD_WORK
    + FIELD_RETIREMENT_WORK;
const CHECKED_RETIREMENT_FIXTURE_STORAGE: u64 = WORLD_PREPARATION_STORAGE + FIELD_FORMULA_STORAGE;

struct StopAtPollBudget {
    control: CompilerControl,
    stop_at: usize,
    stop: InjectedStop,
    polls: Cell<usize>,
}

impl StopAtPollBudget {
    fn passing() -> Self {
        Self::new(usize::MAX, InjectedStop::Error)
    }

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
                InjectedStop::Panic => panic!("injected checked-output publication panic"),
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct AdmissionBudget {
    control: CompilerControl,
    admissions: RefCell<Vec<u64>>,
}

impl AdmissionBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            admissions: RefCell::new(Vec::new()),
        }
    }
}

impl Budget for AdmissionBudget {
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
        self.admissions.borrow_mut().push(work);
        Ok(())
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn empty_effect_analysis(budget: &dyn Budget) -> Result<EffectAnalysis, CompilerError> {
    budget.nodes(3)?;
    Controlled(budget).prepay_retirement(3)?;
    let analysis = EffectAnalysis::default();
    budget.poll()?;
    Ok(analysis)
}

fn prepared_fixture(
    budget: &dyn Budget,
    table_count: usize,
) -> Result<PreparedChecked, CompilerError> {
    let producer = prepare_checked(budget)?;
    let world = freeze_world(budget, crate::check::world::World::new_in(budget)?)?;
    let mut tables = TransferredVec::new(budget)?;
    let mut storage = TransferredVec::new(budget)?;
    for _ in 0..table_count {
        tables.push(budget, module_table(budget)?)?;
        storage.push(budget, table_storage(budget)?)?;
    }
    let const_tys = const_tys(budget, 1)?;
    let effects = empty_effect_analysis(budget)?;
    let mut graph_tables = [];
    let graph_storage = [];
    let modules = [];
    let const_graph = crate::check::const_graph::check(
        budget,
        &world,
        &modules,
        &mut graph_tables,
        &graph_storage,
    )?;
    let entry = module_id(prepare_module_id(budget)?, crate::check::types::ModuleId(0))?;
    let main = no_main(budget)?;
    producer.create(CheckedParts {
        world,
        module_tables: tables.finish(),
        table_storage: storage.finish(),
        const_tys,
        effects,
        entry,
        main,
        const_graph,
    })
}

fn marked_table() -> ModuleTables {
    let mut table = ModuleTables::default();
    table.float_exprs.insert(crate::ast::ExprId(7));
    table
}

fn filename_candidates(
    budget: &dyn Budget,
    modules: [usize; 2],
) -> Result<FilenameDiagnostics, CompilerError> {
    let mut diagnostics = FilenameDiagnostics::new(budget)?;
    let result = (|| {
        diagnostics.push_noncanonical(
            budget,
            modules[0],
            "FirstName",
            Some(copy_text(budget, "first_name")?),
        )?;
        diagnostics.push_noncanonical(
            budget,
            modules[1],
            "SecondName",
            Some(copy_text(budget, "second_name")?),
        )
    })();
    match result {
        Ok(()) => Ok(diagnostics),
        Err(error) => Err(diagnostics.reject_error(budget, error)),
    }
}

fn empty_filename_targets() -> (Vec<ModuleTables>, Vec<TableStorage>) {
    (
        vec![ModuleTables::default(), ModuleTables::default()],
        vec![TableStorage::default(), TableStorage::default()],
    )
}

fn filename_publication_control(work: u64, storage: u64) -> CompilerControl {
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

fn prepared_with_execution(
    budget: &dyn Budget,
    module: &crate::project::ModuleData,
) -> PreparedChecked {
    prepared_fixture(budget, 1)
        .unwrap()
        .bind_execution_modules(budget, std::slice::from_ref(module), None)
        .unwrap()
}

fn published_with_execution(budget: &dyn Budget, module: &crate::project::ModuleData) -> Checked {
    prepared_with_execution(budget, module)
        .prepare_publish(budget, Ok(()))
        .unwrap()
        .publish()
}

fn assert_retirement_formula(value: &dyn Retirement, expected: (u64, u64, u64)) {
    let budget = CompilerControl::new(CompilerProfile::default());
    assert_eq!(value.retirement_work_in(&budget), Ok(expected.0));
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: expected.1,
            storage: expected.2,
            ..CompilerUsage::default()
        }
    );
}

fn empty_replacement_plan(budget: &dyn Budget) -> Transferred<crate::check::replacement::Plan> {
    crate::check::replacement::plan(budget, &crate::check::world::World::new(), &[], None, &[])
        .unwrap()
}

fn empty_copy_plan(budget: &dyn Budget) -> Transferred<crate::check::copy_variants::Plan> {
    crate::check::copy_variants::plan(budget, &crate::check::world::World::new(), &[], None, &[])
        .unwrap()
}

#[test]
fn checked_shell_admission_is_exact_and_one_under() {
    let exact = CompilerControl::new(
        CompilerLimits {
            work: 6,
            storage: 2 * LOGICAL_NODE_BYTES,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    drop(prepare_checked(&exact).unwrap());
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 6,
            storage: 2 * LOGICAL_NODE_BYTES,
            ..CompilerUsage::default()
        }
    );

    for (work, storage) in [(5, 2 * LOGICAL_NODE_BYTES), (6, 2 * LOGICAL_NODE_BYTES - 1)] {
        let one_under = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert!(matches!(
            prepare_checked(&one_under),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }

    let formula = CompilerControl::new(CompilerProfile::default());
    let execution_modules = None::<Vec<ExecutionModule>>;
    let replacement_plan = None::<crate::check::replacement::Plan>;
    let copy_plan = None::<crate::check::copy_variants::Plan>;
    let execution_identity = Arc::new(());
    assert_eq!(
        record(
            &formula,
            [
                &execution_modules,
                &replacement_plan,
                &copy_plan,
                &execution_identity
            ]
        ),
        Ok(CHECKED_ADDED_RETIREMENT_WORK)
    );
}

#[test]
fn checked_creation_final_poll_owns_error_cancel_and_panic() {
    let measured = StopAtPollBudget::passing();
    let prepared = prepared_fixture(&measured, 0).unwrap();
    let terminal = measured.polls.get();
    let identity = Arc::downgrade(&prepared.value.as_ref().execution_identity);
    assert!(matches!(
        prepared.reject::<()>(&measured, CompilerError::AllocationFailed),
        Err(CompilerError::AllocationFailed)
    ));
    assert!(identity.upgrade().is_none());

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopAtPollBudget::new(terminal, stop);
        let result = catch_unwind(AssertUnwindSafe(|| prepared_fixture(&budget, 0)));
        match (stop, result) {
            (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
            | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
            | (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected checked creation outcome"),
        }
        assert_eq!(
            budget.polls.get(),
            if matches!(stop, InjectedStop::Panic) {
                terminal
            } else {
                terminal + 1
            }
        );
    }
}

#[test]
fn table_handoff_owns_callback_error_cancel_and_panic() {
    let budget = AdmissionBudget::new();
    let mut target = marked_table();
    let saw_original = Cell::new(false);
    let result = with_module_table::<()>(&budget, &mut target, |previous| {
        saw_original.set(previous.float_exprs.contains(&crate::ast::ExprId(7)));
        assert_eq!(
            budget.admissions.borrow().as_slice(),
            [MODULE_TABLE_RETIREMENT_WORK]
        );
        Err(CompilerError::AllocationFailed)
    });
    assert_eq!(result, Err(CompilerError::AllocationFailed));
    assert!(saw_original.get());
    assert_eq!(target, ModuleTables::default());

    let budget = CompilerControl::new(CompilerProfile::default());
    let cancel = budget.cancel_handle();
    let mut target = marked_table();
    let result = with_module_table::<()>(&budget, &mut target, |previous| {
        assert!(previous.float_exprs.contains(&crate::ast::ExprId(7)));
        assert!(cancel.cancel());
        Err(CompilerError::AllocationFailed)
    });
    assert_eq!(result, Err(CompilerError::Cancelled));
    assert_eq!(target, ModuleTables::default());

    let budget = CompilerControl::new(CompilerProfile::default());
    let mut target = marked_table();
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            let _: Result<(), CompilerError> =
                with_module_table(&budget, &mut target, |previous| {
                    assert!(previous.float_exprs.contains(&crate::ast::ExprId(7)));
                    panic!("injected table-check panic")
                });
        }))
        .is_err()
    );
    assert_eq!(target, ModuleTables::default());
}

#[test]
fn table_handoff_final_poll_owns_error_cancel_and_panic() {
    let measured = StopAtPollBudget::passing();
    let mut target = marked_table();
    with_module_table(&measured, &mut target, |mut previous| {
        previous.float_exprs.insert(crate::ast::ExprId(8));
        Ok(((), previous))
    })
    .unwrap();
    let terminal = measured.polls.get();
    assert!(target.float_exprs.contains(&crate::ast::ExprId(8)));

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopAtPollBudget::new(terminal, stop);
        let mut target = marked_table();
        let checked = Cell::new(false);
        let result = catch_unwind(AssertUnwindSafe(|| {
            with_module_table(&budget, &mut target, |mut previous| {
                checked.set(true);
                previous.float_exprs.insert(crate::ast::ExprId(8));
                Ok(((), previous))
            })
        }));
        match (stop, result) {
            (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
            | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
            | (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected table handoff outcome"),
        }
        assert!(checked.get());
        assert_eq!(target, ModuleTables::default());
    }
}

#[test]
fn filename_publication_has_a_fixed_exact_bill() {
    let construction = CompilerControl::new(CompilerProfile::default());
    let diagnostics = filename_candidates(&construction, [0, 1]).unwrap();
    let (mut tables, storage) = empty_filename_targets();
    let exact = filename_publication_control(20, 64);
    publish_filename_diagnostics(&exact, &mut tables, &storage, diagnostics).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 20,
            storage: 64,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(tables[0].diagnostics.len(), 1);
    assert_eq!(tables[1].diagnostics.len(), 1);
    assert!(tables[0].diagnostics[0].message.contains("first_name.wzi"));
    assert!(tables[1].diagnostics[0].message.contains("second_name.wzi"));
    assert_eq!(storage[0].diagnostic_capacity(), 4);
    assert_eq!(storage[1].diagnostic_capacity(), 4);

    for budget in [
        filename_publication_control(19, 64),
        filename_publication_control(20, 63),
    ] {
        let construction = CompilerControl::new(CompilerProfile::default());
        let diagnostics = filename_candidates(&construction, [0, 1]).unwrap();
        let (mut tables, storage) = empty_filename_targets();
        assert!(matches!(
            publish_filename_diagnostics(&budget, &mut tables, &storage, diagnostics),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert!(tables.iter().all(|table| table.diagnostics.is_empty()));
        assert!(
            storage
                .iter()
                .all(|storage| storage.diagnostic_capacity() == 0)
        );
    }
}

#[test]
fn filename_publication_is_atomic_at_the_terminal_poll() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let construction = CompilerControl::new(CompilerProfile::default());
        let diagnostics = filename_candidates(&construction, [0, 1]).unwrap();
        let (mut tables, storage) = empty_filename_targets();
        let budget = StopAtPollBudget::new(3, stop);
        let result = catch_unwind(AssertUnwindSafe(|| {
            publish_filename_diagnostics(&budget, &mut tables, &storage, diagnostics)
        }));
        match (stop, result) {
            (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
            | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
            | (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected filename publication outcome"),
        }
        assert!(tables.iter().all(|table| table.diagnostics.is_empty()));
        assert!(
            storage
                .iter()
                .all(|storage| storage.diagnostic_capacity() == 0)
        );
    }
}

#[test]
fn duplicate_filename_targets_reject_without_publication() {
    let construction = CompilerControl::new(CompilerProfile::default());
    let diagnostics = filename_candidates(&construction, [0, 0]).unwrap();
    let (mut tables, storage) = empty_filename_targets();
    let budget = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        publish_filename_diagnostics(&budget, &mut tables, &storage, diagnostics),
        Err(CompilerError::Invalidated)
    );
    assert!(tables.iter().all(|table| table.diagnostics.is_empty()));
    assert!(
        storage
            .iter()
            .all(|storage| storage.diagnostic_capacity() == 0)
    );
}

#[test]
fn filename_builder_failure_rejects_the_whole_partial() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let prepared = prepared_fixture(&budget, 2).unwrap();
    let identity = Arc::downgrade(&prepared.value.as_ref().execution_identity);
    let result = prepared.with_filename_diagnostics(&budget, |diagnostics| {
        diagnostics.push_noncanonical(
            &budget,
            0,
            "BadName",
            Some(copy_text(&budget, "bad_name")?),
        )?;
        Err(CompilerError::AllocationFailed)
    });
    assert!(matches!(result, Err(CompilerError::AllocationFailed)));
    assert!(identity.upgrade().is_none());
}

#[test]
fn checked_publication_rejects_unsettled_storage() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let prepared = prepared_fixture(&budget, 1).unwrap();
    let identity = Arc::downgrade(&prepared.value.as_ref().execution_identity);
    let mut values = std::collections::HashMap::<u32, u32>::new();
    let credit = prepared.value.as_ref().table_storage[0]
        .linear_temps
        .prepare_remove(&budget, &mut values)
        .unwrap();
    let result = prepared.prepare_publish(&budget, Ok(()));
    assert!(matches!(result, Err(CompilerError::Invalidated)));
    assert!(identity.upgrade().is_none());
    drop(credit);
}

#[test]
fn checked_publication_terminal_owns_error_cancel_and_panic() {
    fn assert_send_sync<T: Send + Sync>(_: &T) {}
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let construction = CompilerControl::new(CompilerProfile::default());
        let prepared = prepared_fixture(&construction, 1).unwrap();
        let identity = Arc::downgrade(&prepared.value.as_ref().execution_identity);
        let budget = StopAtPollBudget::new(1, stop);
        let result = catch_unwind(AssertUnwindSafe(|| {
            prepared.prepare_publish(&budget, Ok(()))
        }));
        match (stop, result) {
            (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
            | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
            | (InjectedStop::Panic, Err(_)) => {}
            _ => panic!("unexpected checked publication outcome"),
        }
        assert!(identity.upgrade().is_none());
    }

    let budget = CompilerControl::new(CompilerProfile::default());
    let ready = prepared_fixture(&budget, 1)
        .unwrap()
        .prepare_publish(&budget, Ok(()))
        .unwrap();
    assert_send_sync(&ready);
    let checked = ready.publish();
    assert_send_sync(&checked);
    let checked = checked.prepare_temporary(&budget).unwrap();
    assert_send_sync(&checked);
    checked.finish(Ok::<(), CompilerError>(())).unwrap();
}

#[test]
fn temporary_checked_retirement_matches_every_owned_field() {
    let module =
        crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap();
    let construction = CompilerControl::new(CompilerProfile::default());
    let checked = published_with_execution(&construction, &module);
    let world = CompilerControl::new(CompilerProfile::default());
    checked.world.prepare_drop(&Controlled(&world)).unwrap();
    assert_eq!(
        world.usage(),
        CompilerUsage {
            work: WORLD_PREPARATION_WORK,
            storage: WORLD_PREPARATION_STORAGE,
            ..CompilerUsage::default()
        }
    );
    assert_retirement_formula(&checked.module_tables, MODULE_TABLES_FORMULA);
    assert_retirement_formula(&checked.const_tys, CONST_TYS_FORMULA);
    assert_retirement_formula(&checked.effects, EFFECTS_FORMULA);
    assert_retirement_formula(&checked.entry, ENTRY_FORMULA);
    assert_retirement_formula(&checked.main, MAIN_FORMULA);
    assert_retirement_formula(&checked.const_graph, CONST_GRAPH_FORMULA);
    assert_retirement_formula(&checked.execution_modules, EXECUTION_MODULES_FORMULA);
    assert_retirement_formula(&checked.replacement_plan, REPLACEMENT_PLAN_FORMULA);
    assert_retirement_formula(&checked.copy_plan, COPY_PLAN_FORMULA);
    assert_retirement_formula(&checked.execution_identity, EXECUTION_IDENTITY_FORMULA);
    assert_eq!(FIELD_RETIREMENT_WORK, 60);
    assert_eq!(FIELD_FORMULA_WORK, 60);
    assert_eq!(CHECKED_RETIREMENT_FIXTURE_WORK, 5_230 + 2 + 120 + 2);
    assert_eq!(CHECKED_RETIREMENT_FIXTURE_STORAGE, 928);

    let cleanup = CompilerControl::new(CompilerProfile::default());
    drop(checked.prepare_temporary(&cleanup).unwrap());
}

#[test]
fn temporary_checked_retirement_is_exact_and_one_under() {
    let module =
        crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap();

    let construction = CompilerControl::new(CompilerProfile::default());
    let checked = published_with_execution(&construction, &module);
    let identity = Arc::downgrade(checked.execution_identity());
    let measured = CompilerControl::new(CompilerProfile::default());
    let checked = checked.prepare_temporary(&measured).unwrap();
    assert_eq!(
        measured.usage(),
        CompilerUsage {
            work: CHECKED_RETIREMENT_FIXTURE_WORK,
            storage: CHECKED_RETIREMENT_FIXTURE_STORAGE,
            ..CompilerUsage::default()
        }
    );
    assert!(identity.upgrade().is_some());
    drop(checked);
    assert!(identity.upgrade().is_none());

    let construction = CompilerControl::new(CompilerProfile::default());
    let checked = published_with_execution(&construction, &module);
    let exact = CompilerRequest::new(
        CompilerLimits {
            work: CHECKED_RETIREMENT_FIXTURE_WORK,
            storage: CHECKED_RETIREMENT_FIXTURE_STORAGE,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    checked.retire_with_request(&exact).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: CHECKED_RETIREMENT_FIXTURE_WORK,
            storage: CHECKED_RETIREMENT_FIXTURE_STORAGE,
            ..CompilerUsage::default()
        }
    );

    for (work, storage) in [
        (
            CHECKED_RETIREMENT_FIXTURE_WORK - 1,
            CHECKED_RETIREMENT_FIXTURE_STORAGE,
        ),
        (
            CHECKED_RETIREMENT_FIXTURE_WORK,
            CHECKED_RETIREMENT_FIXTURE_STORAGE - 1,
        ),
    ] {
        let construction = CompilerControl::new(CompilerProfile::default());
        let checked = published_with_execution(&construction, &module);
        let identity = Arc::downgrade(checked.execution_identity());
        let one_under = CompilerRequest::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert!(matches!(
            checked.retire_with_request(&one_under),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert!(identity.upgrade().is_none());
    }
}

#[test]
fn temporary_checked_retirement_owns_every_poll_exit() {
    let module =
        crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap();
    let construction = CompilerControl::new(CompilerProfile::default());
    let checked = published_with_execution(&construction, &module);
    let passing = StopAtPollBudget::passing();
    let checked = checked.prepare_temporary(&passing).unwrap();
    let polls = passing.polls.get();
    assert!(polls > 1);
    drop(checked);

    for stop_at in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let construction = CompilerControl::new(CompilerProfile::default());
            let checked = published_with_execution(&construction, &module);
            let identity = Arc::downgrade(checked.execution_identity());
            let budget = StopAtPollBudget::new(stop_at, stop);
            let result = catch_unwind(AssertUnwindSafe(|| checked.prepare_temporary(&budget)));
            match (stop, result) {
                (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("unexpected temporary Checked retirement outcome"),
            }
            assert!(identity.upgrade().is_none());
        }
    }
}

#[test]
fn prepared_temporary_checked_drops_without_more_control_work() {
    let module =
        crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap();

    let construction = CompilerControl::new(CompilerProfile::default());
    let checked = published_with_execution(&construction, &module);
    let identity = Arc::downgrade(checked.execution_identity());
    let budget = CompilerControl::new(CompilerProfile::default());
    let checked = checked.prepare_temporary(&budget).unwrap();
    let usage = budget.usage();
    assert!(budget.cancel_handle().cancel());
    assert_eq!(
        checked.finish::<(), _>(Err(CompilerError::AllocationFailed)),
        Err(CompilerError::AllocationFailed)
    );
    assert_eq!(budget.usage(), usage);
    assert!(identity.upgrade().is_none());

    let construction = CompilerControl::new(CompilerProfile::default());
    let checked = published_with_execution(&construction, &module);
    let identity = Arc::downgrade(checked.execution_identity());
    let budget = CompilerControl::new(CompilerProfile::default());
    let checked = checked.prepare_temporary(&budget).unwrap();
    let usage = budget.usage();
    assert!(
        catch_unwind(AssertUnwindSafe(move || {
            let _checked = checked;
            panic!("injected post-publication consumer panic");
        }))
        .is_err()
    );
    assert_eq!(budget.usage(), usage);
    assert!(identity.upgrade().is_none());
}

#[test]
fn full_partial_rejection_owns_nested_graphs_on_every_exit() {
    let module =
        crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap();

    let ordinary = CompilerControl::new(CompilerProfile::default());
    let prepared = prepared_with_execution(&ordinary, &module);
    assert_eq!(prepared.value.as_ref().module_tables.len(), 1);
    assert_eq!(prepared.value.as_ref().table_storage.len(), 1);
    assert_eq!(prepared.value.as_ref().const_tys.len(), 1);
    assert!(prepared.value.as_ref().effects.fns.is_empty());
    assert!(prepared.value.as_ref().const_graph.order.is_empty());
    assert_eq!(
        prepared
            .value
            .as_ref()
            .execution_modules
            .as_ref()
            .unwrap()
            .len(),
        1
    );
    let identity = Arc::downgrade(&prepared.value.as_ref().execution_identity);
    assert!(matches!(
        prepared.reject::<()>(&ordinary, CompilerError::AllocationFailed),
        Err(CompilerError::AllocationFailed)
    ));
    assert!(identity.upgrade().is_none());

    let cancelled = CompilerControl::new(CompilerProfile::default());
    let prepared = prepared_with_execution(&cancelled, &module);
    let identity = Arc::downgrade(&prepared.value.as_ref().execution_identity);
    assert!(cancelled.cancel_handle().cancel());
    assert!(matches!(
        prepared.reject::<()>(&cancelled, CompilerError::AllocationFailed),
        Err(CompilerError::Cancelled)
    ));
    assert!(identity.upgrade().is_none());

    let construction = CompilerControl::new(CompilerProfile::default());
    let prepared = prepared_with_execution(&construction, &module);
    let identity = Arc::downgrade(&prepared.value.as_ref().execution_identity);
    let panicking = StopAtPollBudget::new(1, InjectedStop::Panic);
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            let _: Result<(), CompilerError> =
                prepared.reject(&panicking, CompilerError::AllocationFailed);
        }))
        .is_err()
    );
    assert!(identity.upgrade().is_none());
}

#[test]
fn module_table_owner_matches_the_retirement_formula() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let empty = ModuleTables::default();
    let empty_work = empty.retirement_work_in(&budget).unwrap();
    assert_eq!(MODULE_TABLE_RETIREMENT_WORK, empty_work);

    let table = module_table(&budget).unwrap();
    assert!(table.as_ref().diagnostics.is_empty());
    table.retire_in(&budget).unwrap();
}

#[test]
fn marked_name_provenance_participates_in_table_equality_and_retirement() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut first = ModuleTables::default();
    let mut second = ModuleTables::default();
    let name = crate::ast::ExprId(3);
    let mark = crate::check::MarkedName {
        declaration: crate::span::Span::new(4, 10),
        boundary: crate::span::Span::new(1, 30),
    };
    first.marked_names.insert(name, mark);
    assert_ne!(first, second);
    assert_eq!(
        first.retirement_work_in(&budget).unwrap(),
        MODULE_TABLE_RETIREMENT_WORK + 3
    );
    second.marked_names.insert(name, mark);
    assert_eq!(first, second);
    second.marked_names.get_mut(&name).unwrap().boundary.end += 1;
    assert_ne!(first, second);
}

#[test]
fn execution_module_owner_matches_its_retirement_formula() {
    let module =
        crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap();
    let budget = CompilerControl::new(CompilerProfile::default());
    let module = execution_module(&budget, &module).unwrap();
    assert_eq!(
        module.as_ref().retirement_work_in(&budget).unwrap(),
        EXECUTION_MODULE_RETIREMENT_WORK
    );
    module.retire_in(&budget).unwrap();
}

#[test]
fn replacement_preserves_the_original_until_publication() {
    let module =
        crate::project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap();
    let budget = CompilerControl::new(CompilerProfile::default());
    let first = execution_modules(&budget, std::slice::from_ref(&module), None).unwrap();
    let mut target = None;
    let mut target_plan = None;
    let mut target_copy = None;
    let first_plan = empty_replacement_plan(&budget);
    let first_copy = empty_copy_plan(&budget);
    replace_execution_modules(
        &budget,
        ExecutionTargets {
            modules: &mut target,
            replacement_plan: &mut target_plan,
            copy_plan: &mut target_copy,
        },
        first,
        first_plan,
        first_copy,
    )
    .unwrap();
    let original = target.as_ref().unwrap().as_ptr();
    let original_plan = std::ptr::from_ref(target_plan.as_ref().unwrap());

    let cancelled = CompilerControl::new(CompilerProfile::default());
    let replacement = execution_modules(&cancelled, std::slice::from_ref(&module), None).unwrap();
    let replacement_plan = empty_replacement_plan(&cancelled);
    let replacement_copy = empty_copy_plan(&cancelled);
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        replace_execution_modules(
            &cancelled,
            ExecutionTargets {
                modules: &mut target,
                replacement_plan: &mut target_plan,
                copy_plan: &mut target_copy,
            },
            replacement,
            replacement_plan,
            replacement_copy,
        ),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(target.as_ref().unwrap().as_ptr(), original);
    assert_eq!(
        std::ptr::from_ref(target_plan.as_ref().unwrap()),
        original_plan
    );
}

#[test]
fn paired_replacement_keeps_option_shells_and_retires_old_payloads() {
    let measured = CompilerControl::new(CompilerProfile::default());
    let (copy_build, copy_retirement) = {
        let plan = empty_copy_plan(&measured);
        let built = measured.usage().work;
        let counted = CompilerControl::new(CompilerProfile::default());
        let billed = plan.as_ref().retirement_work_in(&counted).unwrap();
        plan.retire_in(&measured).unwrap();
        (built, counted.usage().work + billed)
    };
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut target = None;
    let mut target_plan = None;
    let mut target_copy = None;

    let first = TransferredVec::<ExecutionModule>::new(&budget)
        .unwrap()
        .finish();
    let first_plan = empty_replacement_plan(&budget);
    let first_copy = empty_copy_plan(&budget);
    replace_execution_modules(
        &budget,
        ExecutionTargets {
            modules: &mut target,
            replacement_plan: &mut target_plan,
            copy_plan: &mut target_copy,
        },
        first,
        first_plan,
        first_copy,
    )
    .unwrap();
    assert_eq!(budget.usage().work, 5 + copy_build);

    let second = TransferredVec::<ExecutionModule>::new(&budget)
        .unwrap()
        .finish();
    let second_plan = empty_replacement_plan(&budget);
    let second_copy = empty_copy_plan(&budget);
    replace_execution_modules(
        &budget,
        ExecutionTargets {
            modules: &mut target,
            replacement_plan: &mut target_plan,
            copy_plan: &mut target_copy,
        },
        second,
        second_plan,
        second_copy,
    )
    .unwrap();
    assert_eq!(budget.usage().work, 16 + 2 * copy_build + copy_retirement);
}

#[test]
fn const_type_shells_and_elements_are_transferred() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let types = const_tys(&budget, 3).unwrap();
    assert_eq!(types.as_ref(), &[Ty::Error, Ty::Error, Ty::Error]);
    types.retire_in(&budget).unwrap();
}
