use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::ast::ExprKind;
use crate::check::effects::tests::limited;
use crate::check::types::BuiltinId;
use crate::compiler_control::CompilerProfile;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

const WALKER_ADMISSIONS: &[u64] = &[2, 3, 2, 2, 2, 2, 2, 1, 1, 2, 1];

struct Fixture {
    world: World,
    module: ast::Module,
    tables: ModuleTables,
    analysis: EffectAnalysis,
}

impl Fixture {
    fn new() -> Self {
        Self {
            world: World::new(),
            module: ast::Module::default(),
            tables: ModuleTables::default(),
            analysis: EffectAnalysis::default(),
        }
    }

    fn walker<'fixture>(
        &'fixture self,
        budget: &'fixture dyn Budget,
    ) -> Result<Walk<'fixture>, CompilerError> {
        let slots = SlotEffects::new_in(budget)?;
        Walk::new(
            WalkInputs {
                budget,
                world: &self.world,
                ast: &self.module,
                analysis: &self.analysis,
                tables: &self.tables,
                program: std::slice::from_ref(&self.tables),
            },
            false,
            slots,
        )
    }
}

struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, InjectedStop)>,
    admissions: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl AdmissionBudget {
    fn new(target: Option<(usize, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            admissions: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }

    fn assert_stopped(&self, target: usize, expected: &[u64]) {
        assert_eq!(self.admissions.get(), target);
        assert_eq!(self.admitted.borrow().as_slice(), &expected[..target]);
        assert_eq!(
            self.control.usage(),
            self.usage_at_stop.get().expect("stop usage")
        );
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
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            InjectedStop::Panic => panic!("retirement admission {target}"),
        }
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct PollBudget {
    control: CompilerControl,
    target: Option<(usize, InjectedStop)>,
    polls: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl PollBudget {
    fn new(target: Option<(usize, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            polls: Cell::new(0),
            usage_at_stop: Cell::new(None),
        }
    }

    fn assert_stopped(&self) {
        assert_eq!(
            self.control.usage(),
            self.usage_at_stop.get().expect("stop usage")
        );
    }
}

impl Budget for PollBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        let Some((target, stop)) = self.target else {
            return self.control.poll();
        };
        if poll != target {
            return self.control.poll();
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("poll {target}"),
        }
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

fn assert_error_or_cancel<T>(result: &Result<T, CompilerError>, stop: InjectedStop) {
    match stop {
        InjectedStop::Error => assert!(matches!(result, Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(result, Err(CompilerError::Cancelled))),
        InjectedStop::Panic => unreachable!("panic is caught at its boundary"),
    }
}

#[test]
fn walker_construction_scope_retirement_and_outcome_have_exact_bills() {
    let fixture = Fixture::new();

    let construction = limited(32, 768);
    let walker = fixture.walker(&construction).unwrap();
    assert!(walker.scopes.is_empty());
    assert_eq!(
        construction.usage(),
        CompilerUsage {
            work: 32,
            storage: 768,
            ..CompilerUsage::default()
        }
    );
    construction.cancel_handle().cancel();
    drop(walker);
    assert_eq!(construction.usage().work, 32);

    for (work, storage) in [(31, 768), (32, 767)] {
        let budget = limited(work, storage);
        assert!(matches!(
            fixture.walker(&budget),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }

    let empty = limited(37, 832);
    let outcome = fixture.walker(&empty).unwrap().finish().unwrap();
    assert!(outcome.diagnostics.as_ref().is_empty());
    assert_eq!(
        empty.usage(),
        CompilerUsage {
            work: 37,
            storage: 832,
            ..CompilerUsage::default()
        }
    );
    empty.cancel_handle().cancel();
    drop(outcome);

    for (work, storage) in [(36, 832), (37, 831)] {
        let budget = limited(work, storage);
        let result = fixture.walker(&budget).and_then(Walk::finish);
        assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
    }

    let populated = limited(41, 928);
    let mut walker = fixture.walker(&populated).unwrap();
    walker.enter_test().unwrap();
    let outcome = walker.finish().unwrap();
    assert_eq!(
        populated.usage(),
        CompilerUsage {
            work: 41,
            storage: 928,
            ..CompilerUsage::default()
        }
    );
    populated.cancel_handle().cancel();
    drop(outcome);

    for (work, storage) in [(40, 928), (41, 927)] {
        let budget = limited(work, storage);
        let result = fixture.walker(&budget).and_then(|mut walker| {
            walker.enter_test()?;
            walker.finish()
        });
        assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
    }
}

#[test]
fn scope_publication_and_pop_are_exact_and_atomic() {
    let fixture = Fixture::new();

    let budget = limited(36, 928);
    let mut walker = fixture.walker(&budget).unwrap();
    walker.enter_test().unwrap();
    assert_eq!(budget.usage().work, 34);
    assert_eq!(budget.usage().storage, 864);
    walker.push_scope(Some(ExprId(3)), &[], None).unwrap();
    assert_eq!(budget.usage().work, 36);
    assert_eq!(budget.usage().storage, 928);
    budget.cancel_handle().cancel();
    drop(walker);

    for (work, storage) in [(33, 864), (34, 863)] {
        let budget = limited(work, storage);
        let mut walker = fixture.walker(&budget).unwrap();
        assert!(matches!(
            walker.enter_test(),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert!(walker.scopes.is_empty());
    }

    for (work, storage) in [(35, 928), (36, 927)] {
        let budget = limited(work, storage);
        let mut walker = fixture.walker(&budget).unwrap();
        walker.enter_test().unwrap();
        assert!(matches!(
            walker.push_scope(Some(ExprId(3)), &[], None),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(walker.scopes.len(), 1);
    }

    let budget = limited(36, 864);
    let mut walker = fixture.walker(&budget).unwrap();
    walker.enter_test().unwrap();
    walker.pop_scope().unwrap();
    assert!(walker.scopes.is_empty());
    assert_eq!(budget.usage().work, 36);
    assert_eq!(budget.usage().storage, 864);
    budget.cancel_handle().cancel();
    drop(walker);

    let budget = limited(35, 864);
    let mut walker = fixture.walker(&budget).unwrap();
    walker.enter_test().unwrap();
    assert!(matches!(
        walker.pop_scope(),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(walker.scopes.len(), 1);
}

#[test]
fn every_walker_owner_is_admitted_before_construction() {
    let fixture = Fixture::new();
    let success = AdmissionBudget::new(None);
    let walker = fixture.walker(&success).unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), WALKER_ADMISSIONS);
    success.control.cancel_handle().cancel();
    drop(walker);

    for target in 1..=WALKER_ADMISSIONS.len() {
        for stop in [InjectedStop::Error, InjectedStop::Cancel] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            assert_error_or_cancel(&fixture.walker(&budget), stop);
            budget.assert_stopped(target, WALKER_ADMISSIONS);
        }

        let budget = AdmissionBudget::new(Some((target, InjectedStop::Panic)));
        assert!(catch_unwind(AssertUnwindSafe(|| fixture.walker(&budget))).is_err());
        budget.assert_stopped(target, WALKER_ADMISSIONS);
    }
}

#[test]
fn every_scope_owner_is_admitted_before_the_stack_changes() {
    let fixture = Fixture::new();
    let mut expected = WALKER_ADMISSIONS.to_vec();
    expected.extend([1, 1]);

    let success = AdmissionBudget::new(None);
    let mut walker = fixture.walker(&success).unwrap();
    walker.enter_test().unwrap();
    walker.push_scope(Some(ExprId(3)), &[], None).unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), expected);
    success.control.cancel_handle().cancel();
    drop(walker);

    for (target, before) in [
        (WALKER_ADMISSIONS.len() + 1, 0),
        (WALKER_ADMISSIONS.len() + 2, 1),
    ] {
        for stop in [InjectedStop::Error, InjectedStop::Cancel] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let mut walker = fixture.walker(&budget).unwrap();
            if before == 1 {
                walker.enter_test().unwrap();
            }
            let result = if before == 0 {
                walker.enter_test()
            } else {
                walker.push_scope(Some(ExprId(3)), &[], None)
            };
            assert_error_or_cancel(&result, stop);
            assert_eq!(walker.scopes.len(), before);
            drop(walker);
            budget.assert_stopped(target, &expected);
        }

        let budget = AdmissionBudget::new(Some((target, InjectedStop::Panic)));
        let mut walker = fixture.walker(&budget).unwrap();
        if before == 1 {
            walker.enter_test().unwrap();
        }
        let result = catch_unwind(AssertUnwindSafe(|| {
            if before == 0 {
                walker.enter_test()
            } else {
                walker.push_scope(Some(ExprId(3)), &[], None)
            }
        }));
        assert!(result.is_err());
        assert_eq!(walker.scopes.len(), before);
        drop(walker);
        budget.assert_stopped(target, &expected);
    }
}

#[test]
fn the_outcome_parent_is_admitted_before_finish_publishes_it() {
    let fixture = Fixture::new();
    let mut expected = WALKER_ADMISSIONS.to_vec();
    expected.push(1);
    let target = expected.len();

    let success = AdmissionBudget::new(None);
    let outcome = fixture.walker(&success).unwrap().finish().unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), expected);
    success.control.cancel_handle().cancel();
    drop(outcome);

    for stop in [InjectedStop::Error, InjectedStop::Cancel] {
        let budget = AdmissionBudget::new(Some((target, stop)));
        let result = fixture.walker(&budget).and_then(Walk::finish);
        assert_error_or_cancel(&result, stop);
        budget.assert_stopped(target, &expected);
    }

    let budget = AdmissionBudget::new(Some((target, InjectedStop::Panic)));
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            fixture.walker(&budget).unwrap().finish()
        }))
        .is_err()
    );
    budget.assert_stopped(target, &expected);
}

#[test]
fn final_polls_precede_constructor_scope_pop_and_outcome_publication() {
    let fixture = Fixture::new();

    let count = PollBudget::new(None);
    let walker = fixture.walker(&count).unwrap();
    let constructor_poll = count.polls.get();
    count.control.cancel_handle().cancel();
    drop(walker);
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = PollBudget::new(Some((constructor_poll, stop)));
        match stop {
            InjectedStop::Panic => {
                assert!(catch_unwind(AssertUnwindSafe(|| fixture.walker(&budget))).is_err());
            }
            _ => assert_error_or_cancel(&fixture.walker(&budget), stop),
        }
        budget.assert_stopped();
    }

    let count = PollBudget::new(None);
    let mut walker = fixture.walker(&count).unwrap();
    walker.enter_test().unwrap();
    let scope_poll = count.polls.get();
    count.control.cancel_handle().cancel();
    drop(walker);
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = PollBudget::new(Some((scope_poll, stop)));
        let mut walker = fixture.walker(&budget).unwrap();
        match stop {
            InjectedStop::Panic => {
                assert!(catch_unwind(AssertUnwindSafe(|| walker.enter_test())).is_err());
            }
            _ => assert_error_or_cancel(&walker.enter_test(), stop),
        }
        assert!(walker.scopes.is_empty());
        drop(walker);
        budget.assert_stopped();
    }

    let count = PollBudget::new(None);
    let mut walker = fixture.walker(&count).unwrap();
    walker.enter_test().unwrap();
    walker.pop_scope().unwrap();
    let pop_poll = count.polls.get();
    count.control.cancel_handle().cancel();
    drop(walker);
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = PollBudget::new(Some((pop_poll, stop)));
        let mut walker = fixture.walker(&budget).unwrap();
        walker.enter_test().unwrap();
        match stop {
            InjectedStop::Panic => {
                assert!(catch_unwind(AssertUnwindSafe(|| walker.pop_scope())).is_err());
            }
            _ => assert_error_or_cancel(&walker.pop_scope(), stop),
        }
        assert_eq!(walker.scopes.len(), 1);
        drop(walker);
        budget.assert_stopped();
    }

    let count = PollBudget::new(None);
    let outcome = fixture.walker(&count).unwrap().finish().unwrap();
    let outcome_poll = count.polls.get();
    count.control.cancel_handle().cancel();
    drop(outcome);
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = PollBudget::new(Some((outcome_poll, stop)));
        if stop == InjectedStop::Panic {
            assert!(
                catch_unwind(AssertUnwindSafe(|| {
                    fixture.walker(&budget).unwrap().finish()
                }))
                .is_err()
            );
        } else {
            let result = fixture.walker(&budget).and_then(Walk::finish);
            assert_error_or_cancel(&result, stop);
        }
        budget.assert_stopped();
    }
}

#[test]
fn silent_and_reporting_walks_preserve_erasure_and_unknown_semantics() {
    let world = World::new();
    let print = BuiltinId(
        world
            .builtins
            .iter()
            .position(|builtin| builtin.kind == world::Builtin::Print)
            .unwrap() as u32,
    );
    let mut module = ast::Module::default();
    module.exprs.push(ast::Expr {
        kind: ExprKind::Name("print".into()),
        span: Span::new(0, 5),
    });
    module.exprs.push(ast::Expr {
        kind: ExprKind::Hole,
        span: Span::new(6, 7),
    });
    let mut tables = ModuleTables::default();
    tables
        .name_resolutions
        .insert(ExprId(0), NameRes::Builtin(print));
    let analysis = EffectAnalysis::default();
    let mut outcomes = Vec::new();
    for report in [false, true] {
        let budget = CompilerControl::new(
            CompilerLimits {
                diagnostics: u64::from(report),
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut walker = Walk::new(
            WalkInputs {
                budget: &budget,
                world: &world,
                ast: &module,
                analysis: &analysis,
                tables: &tables,
                program: std::slice::from_ref(&tables),
            },
            report,
            SlotEffects::new_in(&budget).unwrap(),
        )
        .unwrap();
        walker.enter_test().unwrap();
        walker.expr(ExprId(0), Position::Value).unwrap();
        walker.expr(ExprId(1), Position::Value).unwrap();
        let outcome = walker.finish().unwrap();
        assert!(outcome.erased);
        assert!(outcome.effects.unknown);
        assert!(outcome.effects.ground.is_empty());
        assert!(outcome.calls.is_empty());
        assert_eq!(outcome.diagnostics.as_ref().len(), usize::from(report));
        assert_eq!(budget.usage().diagnostics, u64::from(report));
        if report {
            assert_eq!(
                outcome.diagnostics.as_ref()[0].code,
                "escaping-effectful-fn"
            );
        }
        outcomes.push(outcome);
    }
    assert_eq!(outcomes[0].effects, outcomes[1].effects);
}

#[test]
fn capture_chains_borrow_original_frames_and_stop_without_consuming_them() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let world = World::new();
    let module = ast::Module::default();
    let tables = ModuleTables::default();
    let analysis = EffectAnalysis::default();
    let locals = [CaptureSource::Local(7)];
    let captures = [CaptureSource::Capture(0)];
    let mut walker = Walk::new(
        WalkInputs {
            budget: &budget,
            world: &world,
            ast: &module,
            analysis: &analysis,
            tables: &tables,
            program: std::slice::from_ref(&tables),
        },
        false,
        SlotEffects::new_in(&budget).unwrap(),
    )
    .unwrap();
    walker.enter_test().unwrap();
    walker.push_scope(Some(ExprId(1)), &locals, None).unwrap();
    walker.push_scope(Some(ExprId(2)), &captures, None).unwrap();
    assert_eq!(walker.scopes[1].captures.as_ptr(), locals.as_ptr());
    assert_eq!(walker.scopes[2].captures.as_ptr(), captures.as_ptr());
    let before = budget.usage();
    assert_eq!(walker.resolve_capture(2, 0).unwrap(), Some((0, 7)));
    assert_eq!(budget.usage().work - before.work, 6);
    assert_eq!(budget.usage().storage, before.storage);
    budget.cancel_handle().cancel();
    assert_eq!(walker.resolve_capture(2, 0), Err(CompilerError::Cancelled));
    assert_eq!(walker.scopes.len(), 3);
    assert_eq!(walker.scopes[1].captures.as_ptr(), locals.as_ptr());
    assert_eq!(walker.scopes[2].captures.as_ptr(), captures.as_ptr());
}

const NATIVE: &str = "fn native() -> Int {
    1
}

interface Run {
    fn go(value: Self) -> Int
}

struct Wrapped {
    n: Int
}

conform Wrapped to Run {
    fn go(value: Wrapped) -> Int {
        native()
    }
}

struct Holder {
    run: fn() -> Int
}

fn direct() -> Int {
    native()
}

fn make() -> fn() -> Int {
    fn() { native() }
}

fn hold() -> Holder {
    Holder(run: fn() { native() })
}

fn bound() -> Int {
    let run = fn() { native() }
    run()
}

fn drive<T: Run>(value: T) -> Int {
    value.go()
}

fn instantiate(wrapped: Wrapped) -> Int {
    drive(wrapped)
}

fn plain() -> Int {
    1 + 2
}

fn main() {}
";

#[test]
fn evidence_travels_with_the_callable_wherever_it_is_created_stored_called_or_bound() {
    use crate::foreign::evidence::{EvidenceClass, EvidenceEntry, ForeignId};

    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", NATIVE.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let budget = CompilerControl::new(CompilerProfile::default());
    let id = |name: &str| {
        FnId(
            checked
                .world()
                .fns
                .iter()
                .position(|info| info.name == name)
                .unwrap() as u32,
        )
    };
    let entry = EvidenceEntry {
        class: EvidenceClass::TrustedNative,
        via: ForeignId {
            module: 1,
            item: 0,
            member: 0,
            method: None,
        },
    };
    let mut analysis = EffectAnalysis {
        fns: checked.effects().fns.clone(),
        tests: Vec::new(),
    };
    for reached in ["native", "go"] {
        analysis.fns[id(reached).0 as usize]
            .evidence
            .insert_in(&budget, entry)
            .unwrap();
    }
    let reach = |name: &str| {
        let function = id(name);
        let info = checked.world().fn_info(function);
        let tables = checked.module_tables();
        let mut walker = Walk::new(
            WalkInputs {
                budget: &budget,
                world: checked.world(),
                ast: modules[info.module.0 as usize - world::STD_MODULES]
                    .unit()
                    .ast,
                analysis: &analysis,
                tables: tables_of(tables, info.module),
                program: tables,
            },
            false,
            SlotEffects::new_in(&budget).unwrap(),
        )
        .unwrap();
        walker.enter_fn(function).unwrap();
        walker.expr(info.body, Position::Value).unwrap();
        let outcome = walker.finish().unwrap();
        outcome.effects.evidence.iter().copied().collect::<Vec<_>>()
    };
    for name in ["direct", "make", "hold", "bound", "instantiate"] {
        assert_eq!(reach(name), [entry], "{name}");
    }
    assert_eq!(
        reach("plain"),
        [],
        "a function with no foreign reach is proved"
    );
}
