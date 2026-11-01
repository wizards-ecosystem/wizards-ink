use super::*;
use crate::compiler_control::CompilerProfile;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::effects::walker::WalkInputs;
use crate::check::effects::{EffectAnalysis, EffectSet, SlotEffects};
use crate::check::types::BuiltinId;
use crate::check::world::{self, World};
use crate::check::{CallRes, ModuleTables};
use crate::compiler_control::materialize::Budget;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

struct AdmissionBudget {
    control: CompilerControl,
    target: Cell<Option<(usize, InjectedStop)>>,
    admissions: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl AdmissionBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target: Cell::new(None),
            admissions: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }

    fn arm(&self, target: usize, stop: InjectedStop) {
        self.target.set(Some((target, stop)));
        self.admissions.set(0);
        self.admitted.borrow_mut().clear();
        self.usage_at_stop.set(None);
    }

    fn reset(&self) {
        self.target.set(None);
        self.admissions.set(0);
        self.admitted.borrow_mut().clear();
        self.usage_at_stop.set(None);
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
        let Some((target, stop)) = self.target.get() else {
            return Ok(());
        };
        if admission != target {
            return Ok(());
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            InjectedStop::Error => Err(CompilerError::Invalidated),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            InjectedStop::Panic => panic!("retirement admission {target}"),
        }
    }
}

struct PollBudget {
    control: CompilerControl,
    target: Cell<Option<(usize, InjectedStop)>>,
    polls: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl PollBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target: Cell::new(None),
            polls: Cell::new(0),
            usage_at_stop: Cell::new(None),
        }
    }

    fn arm(&self, target: usize, stop: InjectedStop) {
        self.target.set(Some((target, stop)));
        self.polls.set(0);
        self.usage_at_stop.set(None);
    }

    fn assert_stopped(&self, target: usize) {
        assert_eq!(self.polls.get(), target);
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
        let Some((target, stop)) = self.target.get() else {
            return self.control.poll();
        };
        if poll != target {
            return self.control.poll();
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            InjectedStop::Error => Err(CompilerError::Invalidated),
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
}

fn expect_stop(stop: InjectedStop, operation: impl FnOnce() -> Result<(), CompilerError>) {
    match stop {
        InjectedStop::Error => assert_eq!(operation(), Err(CompilerError::Invalidated)),
        InjectedStop::Cancel => assert_eq!(operation(), Err(CompilerError::Cancelled)),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(operation)).is_err()),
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

    let short_work = limited(work - 1, storage);
    assert!(matches!(
        operation(&short_work),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let short_storage = limited(work, storage - 1);
    assert!(matches!(
        operation(&short_storage),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

fn pending_lifecycle(budget: &dyn Budget, count: u32, extend: bool) -> Result<(), CompilerError> {
    let mut pending = Pending::new(budget)?;
    if extend {
        pending.extend((0..count).map(|value| Step::Expr(ExprId(value), Position::Value)))?;
    } else {
        for value in 0..count {
            pending.push(|| Step::Expr(ExprId(value), Position::Value))?;
        }
    }
    for value in (0..count).rev() {
        let step = pending.next()?;
        budget.work(1)?;
        budget.poll()?;
        assert!(matches!(step, Some(Step::Expr(ExprId(found), Position::Value)) if found == value));
    }
    let step = pending.next()?;
    budget.work(1)?;
    budget.poll()?;
    assert!(step.is_none());
    pending.finish()
}

fn resolved_poly_call(count: u32) -> (CallRes, Vec<u32>) {
    use crate::check::types::FnId;

    let params = (0..count).collect::<Vec<_>>();
    let resolved = CallRes {
        inout_sources: Vec::new(),
        target: CallTarget::Fn(FnId(0)),
        args: (0..count).map(crate::check::ArgSource::Given).collect(),
    };
    (resolved, params)
}

fn poly_args_lifecycle(budget: &dyn Budget, count: u32) -> Result<(), CompilerError> {
    let (resolved, params) = resolved_poly_call(count);
    let values = poly_args(budget, Some(&resolved), Some(&params))?;
    assert_eq!(values, (0..count as usize).collect::<Vec<_>>());
    let retirement = u64::try_from(values.len() + 1).map_err(|_| budget.overflow_error())?;
    budget.work(retirement)?;
    budget.work(retirement)?;
    budget.poll()?;
    drop(values);
    Ok(())
}

fn append(module: &mut ast::Module, kind: ExprKind) -> ExprId {
    let id = ExprId(module.exprs.len() as u32);
    module.exprs.push(ast::Expr {
        kind,
        span: Span::new(0, 0),
    });
    id
}

#[test]
fn nested_closures_and_blocks_keep_effects_on_an_ordinary_stack() {
    std::thread::spawn(|| {
        let world = World::new();
        let print = BuiltinId(
            world
                .builtins
                .iter()
                .position(|builtin| matches!(builtin.kind, world::Builtin::Print))
                .expect("print builtin") as u32,
        );
        let mut module = ast::Module::default();
        let mut tables = ModuleTables::default();
        let callee = append(&mut module, ExprKind::Name("print".into()));
        let text = append(
            &mut module,
            ExprKind::Str(vec![ast::StrPart::Text("value".into())]),
        );
        let mut expr = append(
            &mut module,
            ExprKind::Call {
                callee,
                type_args: Vec::new(),
                args: vec![ast::Arg {
                    label: None,
                    value: text,
                    by_ref: false,
                    base: false,
                }],
            },
        );
        tables.call_resolutions.insert(
            expr,
            CallRes {
                inout_sources: Vec::new(),
                target: CallTarget::Builtin(print),
                args: vec![crate::check::ArgSource::Given(0)],
            },
        );
        for _ in 0..20_000 {
            let body = append(
                &mut module,
                ExprKind::Block(ast::Block {
                    statements: Vec::new(),
                    tail: Some(expr),
                }),
            );
            let closure = append(
                &mut module,
                ExprKind::Closure {
                    params: Vec::new(),
                    return_type: None,
                    body,
                },
            );
            expr = append(&mut module, ExprKind::Spawn(closure));
        }
        let analysis = EffectAnalysis {
            fns: Vec::new(),
            tests: Vec::new(),
        };
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut walker = Walker::new(
            WalkInputs {
                budget: &budget,
                world: &world,
                module: &module,
                analysis: &analysis,
                tables: &tables,
                program: std::slice::from_ref(&tables),
            },
            true,
            SlotEffects::new_in(&budget).unwrap(),
        )
        .unwrap();
        walker.enter_test().unwrap();
        walker.expr(expr, Position::Value).unwrap();
        assert_eq!(walker.scopes.len(), 1);
        assert_eq!(walker.diagnostics.logical_capacity(), 0);
        assert!(!walker.effects.unknown);
        assert_eq!(
            walker.effects.ground,
            EffectSet::of([world.effects.lookup("io").unwrap()])
        );
    })
    .join()
    .expect("effect traversal fits the ordinary thread stack");
}

#[test]
fn a_closure_summary_returns_to_its_binding_before_a_later_call() {
    let world = World::new();
    let print = BuiltinId(
        world
            .builtins
            .iter()
            .position(|builtin| matches!(builtin.kind, world::Builtin::Print))
            .expect("print builtin") as u32,
    );
    let mut module = ast::Module::default();
    let mut tables = ModuleTables::default();
    let print_name = append(&mut module, ExprKind::Name("print".into()));
    tables
        .name_resolutions
        .insert(print_name, NameRes::Builtin(print));
    let body = append(
        &mut module,
        ExprKind::Call {
            callee: print_name,
            type_args: Vec::new(),
            args: Vec::new(),
        },
    );
    tables.call_resolutions.insert(
        body,
        CallRes {
            inout_sources: Vec::new(),
            target: CallTarget::Builtin(print),
            args: Vec::new(),
        },
    );
    let closure = append(
        &mut module,
        ExprKind::Closure {
            params: Vec::new(),
            return_type: None,
            body,
        },
    );
    let stored = append(&mut module, ExprKind::Name("stored".into()));
    tables.name_resolutions.insert(stored, NameRes::Local(7));
    let call = append(
        &mut module,
        ExprKind::Call {
            callee: stored,
            type_args: Vec::new(),
            args: Vec::new(),
        },
    );
    tables.call_resolutions.insert(
        call,
        CallRes {
            inout_sources: Vec::new(),
            target: CallTarget::Value,
            args: Vec::new(),
        },
    );
    let analysis = EffectAnalysis {
        fns: Vec::new(),
        tests: Vec::new(),
    };
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut walker = Walker::new(
        WalkInputs {
            budget: &budget,
            world: &world,
            module: &module,
            analysis: &analysis,
            tables: &tables,
            program: std::slice::from_ref(&tables),
        },
        true,
        SlotEffects::new_in(&budget).unwrap(),
    )
    .unwrap();
    walker.enter_test().unwrap();
    walker.expr(closure, Position::Bind(0, 7)).unwrap();
    let io = EffectSet::of([world.effects.lookup("io").unwrap()]);
    assert!(walker.effects.is_empty_in(&budget).unwrap());
    assert_eq!(
        walker
            .slots
            .effects_in(&budget, &(None, 7))
            .unwrap()
            .unwrap()
            .ground,
        io
    );
    walker.expr(call, Position::Value).unwrap();
    assert_eq!(walker.scopes.len(), 1);
    assert_eq!(walker.effects.ground, io);
    assert!(!walker.effects.unknown);
    assert_eq!(walker.diagnostics.logical_capacity(), 0);
}

#[test]
fn pending_frames_have_exact_growth_transfer_and_disposal_bills() {
    for extend in [false, true] {
        for (count, work, storage) in [(0, 8, 128), (1, 15, 288), (5, 47, 832)] {
            exact_boundary(work, storage, |budget| {
                pending_lifecycle(budget, count, extend)
            });
        }
    }
}

#[test]
fn poly_argument_scratch_has_exact_build_and_selected_disposal_bills() {
    for (count, work, storage) in [(0, 4, 64), (1, 10, 160), (5, 38, 448)] {
        exact_boundary(work, storage, |budget| poly_args_lifecycle(budget, count));
    }
}

#[test]
fn pending_root_is_admitted_before_construction_on_every_abnormal_exit() {
    const ADMISSIONS: &[u64] = &[2];
    let success = AdmissionBudget::new();
    let pending = Pending::new(&success).unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), ADMISSIONS);
    drop(pending);

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = AdmissionBudget::new();
        budget.arm(1, stop);
        expect_stop(stop, || Pending::new(&budget).map(drop));
        budget.assert_stopped(1, ADMISSIONS);
    }
}

#[test]
fn push_admits_the_step_before_construction_and_preserves_existing_capacity() {
    let success = AdmissionBudget::new();
    let mut pending = Pending::new(&success).unwrap();
    pending
        .push(|| Step::Expr(ExprId(0), Position::Value))
        .unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), &[2, 1]);
    let step = pending.next().unwrap();
    success.work(1).unwrap();
    success.poll().unwrap();
    assert!(step.is_some());
    pending.finish().unwrap();

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = AdmissionBudget::new();
        let mut pending = Pending::new(&budget).unwrap();
        pending
            .push(|| Step::Expr(ExprId(0), Position::Value))
            .unwrap();
        let step = pending.next().unwrap();
        budget.work(1).unwrap();
        budget.poll().unwrap();
        assert!(step.is_some());
        let before = (pending.steps.len(), pending.capacity);
        let constructed = Cell::new(0);
        budget.arm(1, stop);
        expect_stop(stop, || {
            pending.push(|| {
                constructed.set(constructed.get() + 1);
                Step::Expr(ExprId(1), Position::Value)
            })
        });
        assert_eq!(constructed.get(), 0);
        assert_eq!((pending.steps.len(), pending.capacity), before);
        drop(pending);
        budget.assert_stopped(1, &[1]);
    }
}

#[test]
fn extend_admits_each_step_before_advancing_its_iterator() {
    let success = AdmissionBudget::new();
    let mut pending = Pending::new(&success).unwrap();
    pending
        .extend((0..2).map(|value| Step::Expr(ExprId(value), Position::Value)))
        .unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), &[2, 1, 1]);
    let step = pending.next().unwrap();
    success.work(1).unwrap();
    success.poll().unwrap();
    assert!(step.is_some());
    let step = pending.next().unwrap();
    success.work(1).unwrap();
    success.poll().unwrap();
    assert!(step.is_some());
    pending.finish().unwrap();

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = AdmissionBudget::new();
        let mut pending = Pending::new(&budget).unwrap();
        pending
            .push(|| Step::Expr(ExprId(0), Position::Value))
            .unwrap();
        let step = pending.next().unwrap();
        budget.work(1).unwrap();
        budget.poll().unwrap();
        assert!(step.is_some());
        let before = (pending.steps.len(), pending.capacity);
        let constructed = Cell::new(0);
        budget.arm(1, stop);
        expect_stop(stop, || {
            pending.extend((0..1).map(|value| {
                constructed.set(constructed.get() + 1);
                Step::Expr(ExprId(value), Position::Value)
            }))
        });
        assert_eq!(constructed.get(), 0);
        assert_eq!((pending.steps.len(), pending.capacity), before);
        drop(pending);
        budget.assert_stopped(1, &[1]);
    }
}

#[test]
fn closure_and_deterministic_steps_transfer_existing_effect_owners() {
    for deterministic in [false, true] {
        let budget = AdmissionBudget::new();
        let mut outer = FnEffects::new_in(&budget).unwrap();
        outer.unknown = true;
        let mut pending = Pending::new(&budget).unwrap();
        budget.reset();
        if deterministic {
            pending
                .push(move || Step::Deterministic {
                    expr: ExprId(3),
                    outer,
                })
                .unwrap();
        } else {
            pending
                .push(move || Step::Closure {
                    expr: ExprId(3),
                    position: None,
                    outer,
                })
                .unwrap();
        }
        assert_eq!(budget.admitted.borrow().as_slice(), &[1]);
        let transferred = pending.next().unwrap();
        budget.work(1).unwrap();
        budget.poll().unwrap();
        let transferred = transferred.expect("an effect step");
        match transferred {
            Step::Closure { outer, .. } | Step::Deterministic { outer, .. } => {
                assert!(outer.unknown);
            }
            _ => panic!("an effect-owner step"),
        }
        assert_eq!(budget.admitted.borrow().as_slice(), &[1, 1]);
        pending.finish().unwrap();
    }
}

#[test]
fn next_admits_one_output_wrapper_before_empty_and_populated_results() {
    let empty_budget = AdmissionBudget::new();
    let mut empty = Pending::new(&empty_budget).unwrap();
    empty_budget.reset();
    let output = empty.next().unwrap();
    assert_eq!(empty_budget.admitted.borrow().as_slice(), &[1]);
    empty_budget.work(1).unwrap();
    empty_budget.poll().unwrap();
    assert!(output.is_none());
    empty.finish().unwrap();

    for deterministic in [false, true] {
        let budget = AdmissionBudget::new();
        let mut outer = FnEffects::new_in(&budget).unwrap();
        outer.unknown = true;
        let mut pending = Pending::new(&budget).unwrap();
        if deterministic {
            pending
                .push(move || Step::Deterministic {
                    expr: ExprId(3),
                    outer,
                })
                .unwrap();
        } else {
            pending
                .push(move || Step::Closure {
                    expr: ExprId(3),
                    position: None,
                    outer,
                })
                .unwrap();
        }
        budget.reset();
        let output = pending.next().unwrap();
        assert_eq!(budget.admitted.borrow().as_slice(), &[1]);
        budget.work(1).unwrap();
        budget.poll().unwrap();
        match output.expect("an owned effect step") {
            Step::Closure { outer, .. } | Step::Deterministic { outer, .. } => {
                assert!(outer.unknown);
            }
            _ => panic!("an effect-owner step"),
        }
        pending.finish().unwrap();
    }
}

#[test]
fn next_output_admission_stops_without_popping_or_cleanup_work() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = AdmissionBudget::new();
        let mut pending = Pending::new(&budget).unwrap();
        budget.arm(1, stop);
        expect_stop(stop, || pending.next().map(drop));
        assert!(pending.steps.is_empty());
        drop(pending);
        budget.assert_stopped(1, &[1]);
    }

    for deterministic in [false, true] {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new();
            let mut outer = FnEffects::new_in(&budget).unwrap();
            outer.unknown = true;
            let mut pending = Pending::new(&budget).unwrap();
            if deterministic {
                pending
                    .push(move || Step::Deterministic {
                        expr: ExprId(3),
                        outer,
                    })
                    .unwrap();
            } else {
                pending
                    .push(move || Step::Closure {
                        expr: ExprId(3),
                        position: None,
                        outer,
                    })
                    .unwrap();
            }
            budget.arm(1, stop);
            expect_stop(stop, || pending.next().map(drop));
            assert_eq!(pending.steps.len(), 1);
            match pending.steps.last().expect("the unpopped effect step") {
                Step::Closure { outer, .. } | Step::Deterministic { outer, .. } => {
                    assert!(outer.unknown);
                }
                _ => panic!("an effect-owner step"),
            }
            drop(pending);
            budget.assert_stopped(1, &[1]);
        }
    }
}

#[test]
fn next_output_consumption_stops_while_the_wrapper_is_intact() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = PollBudget::new();
        let mut pending = Pending::new(&budget).unwrap();
        let output = pending.next().unwrap();
        budget.arm(1, stop);
        expect_stop(stop, || {
            budget.work(1)?;
            budget.poll()?;
            assert!(output.is_none());
            Ok(())
        });
        assert!(pending.steps.is_empty());
        drop(pending);
        budget.assert_stopped(1);
    }

    for deterministic in [false, true] {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            let mut outer = FnEffects::new_in(&budget).unwrap();
            outer.unknown = true;
            let mut pending = Pending::new(&budget).unwrap();
            if deterministic {
                pending
                    .push(move || Step::Deterministic {
                        expr: ExprId(3),
                        outer,
                    })
                    .unwrap();
            } else {
                pending
                    .push(move || Step::Closure {
                        expr: ExprId(3),
                        position: None,
                        outer,
                    })
                    .unwrap();
            }
            let output = pending.next().unwrap();
            assert!(pending.steps.is_empty());
            budget.arm(1, stop);
            expect_stop(stop, || {
                budget.work(1)?;
                budget.poll()?;
                match output.expect("an owned effect step") {
                    Step::Closure { outer, .. } | Step::Deterministic { outer, .. } => {
                        assert!(outer.unknown);
                    }
                    _ => panic!("an effect-owner step"),
                }
                Ok(())
            });
            drop(pending);
            budget.assert_stopped(1);
        }
    }
}

#[test]
fn poly_argument_shell_and_members_have_distinct_admission_boundaries() {
    let (resolved, params) = resolved_poly_call(2);
    let success = AdmissionBudget::new();
    let values = poly_args(&success, Some(&resolved), Some(&params)).unwrap();
    assert_eq!(values, vec![0, 1]);
    assert_eq!(success.admitted.borrow().as_slice(), &[1, 1, 1]);
    drop(values);

    for target in 1..=2 {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let (resolved, params) = resolved_poly_call(1);
            let budget = AdmissionBudget::new();
            budget.arm(target, stop);
            expect_stop(stop, || {
                poly_args(&budget, Some(&resolved), Some(&params)).map(drop)
            });
            budget.assert_stopped(target, &[1, 1]);
        }
    }
}

#[test]
fn constructor_iterator_and_poly_scratch_panics_need_no_cleanup_charge() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut pending = Pending::new(&budget).unwrap();
    assert!(
        catch_unwind(AssertUnwindSafe(
            || pending.push(|| panic!("step constructor"))
        ))
        .is_err()
    );
    assert!(pending.steps.is_empty());
    assert_eq!(pending.capacity, 4);
    let usage = budget.usage();
    drop(pending);
    assert_eq!(budget.usage(), usage);

    let budget = CompilerControl::new(CompilerProfile::default());
    let mut pending = Pending::new(&budget).unwrap();
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            pending.extend((0..1).map(|_| -> Step<'_> { panic!("step iterator") }))
        }))
        .is_err()
    );
    assert!(pending.steps.is_empty());
    assert_eq!(pending.capacity, 4);
    let usage = budget.usage();
    drop(pending);
    assert_eq!(budget.usage(), usage);
}

#[test]
fn pending_final_polls_precede_construction_publication_and_destructive_moves() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = PollBudget::new();
        budget.arm(2, stop);
        expect_stop(stop, || Pending::new(&budget).map(drop));
        budget.assert_stopped(2);
    }

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = PollBudget::new();
        let mut pending = Pending::new(&budget).unwrap();
        pending
            .push(|| Step::Expr(ExprId(0), Position::Value))
            .unwrap();
        let step = pending.next().unwrap();
        budget.work(1).unwrap();
        budget.poll().unwrap();
        assert!(step.is_some());
        let before = (pending.steps.len(), pending.capacity);
        let constructed = Cell::new(0);
        budget.arm(3, stop);
        expect_stop(stop, || {
            pending.push(|| {
                constructed.set(constructed.get() + 1);
                Step::Expr(ExprId(1), Position::Value)
            })
        });
        assert_eq!(constructed.get(), 1);
        assert_eq!((pending.steps.len(), pending.capacity), before);
        drop(pending);
        budget.assert_stopped(3);
    }

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = PollBudget::new();
        let mut pending = Pending::new(&budget).unwrap();
        let before = (pending.steps.len(), pending.capacity);
        budget.arm(1, stop);
        expect_stop(stop, || pending.extend(std::iter::empty()));
        assert_eq!((pending.steps.len(), pending.capacity), before);
        drop(pending);
        budget.assert_stopped(1);
    }

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = PollBudget::new();
        let mut pending = Pending::new(&budget).unwrap();
        pending
            .push(|| Step::Expr(ExprId(0), Position::Value))
            .unwrap();
        let step = pending.next().unwrap();
        budget.work(1).unwrap();
        budget.poll().unwrap();
        assert!(step.is_some());
        let before = (pending.steps.len(), pending.capacity);
        let constructed = Cell::new(0);
        budget.arm(3, stop);
        expect_stop(stop, || {
            pending.extend((0..1).map(|value| {
                constructed.set(constructed.get() + 1);
                Step::Expr(ExprId(value), Position::Value)
            }))
        });
        assert_eq!(constructed.get(), 1);
        assert_eq!((pending.steps.len(), pending.capacity), before);
        drop(pending);
        budget.assert_stopped(3);
    }

    for target in [1, 2] {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            let mut pending = Pending::new(&budget).unwrap();
            pending
                .push(|| Step::Expr(ExprId(0), Position::Value))
                .unwrap();
            let before = (pending.steps.len(), pending.capacity);
            budget.arm(target, stop);
            expect_stop(stop, || pending.next().map(drop));
            assert_eq!((pending.steps.len(), pending.capacity), before);
            drop(pending);
            budget.assert_stopped(target);
        }
    }

    for target in [1, 2] {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            let mut pending = Pending::new(&budget).unwrap();
            pending
                .push(|| Step::Expr(ExprId(0), Position::Value))
                .unwrap();
            let step = pending.next().unwrap();
            budget.work(1).unwrap();
            budget.poll().unwrap();
            assert!(step.is_some());
            let before = (pending.steps.len(), pending.capacity);
            budget.arm(target, stop);
            expect_stop(stop, || pending.next().map(drop));
            assert_eq!((pending.steps.len(), pending.capacity), before);
            drop(pending);
            budget.assert_stopped(target);
        }
    }

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = PollBudget::new();
        let pending = Pending::new(&budget).unwrap();
        budget.arm(1, stop);
        expect_stop(stop, || pending.finish());
        budget.assert_stopped(1);
    }
}

#[test]
fn poly_argument_final_polls_precede_each_return_push_and_disposal() {
    for target in [2, 3] {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.arm(target, stop);
            expect_stop(stop, || poly_args(&budget, None, None).map(drop));
            budget.assert_stopped(target);
        }
    }

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        use crate::check::types::FnId;

        let resolved = CallRes {
            inout_sources: Vec::new(),
            target: CallTarget::Fn(FnId(0)),
            args: vec![crate::check::ArgSource::Receiver],
        };
        let budget = PollBudget::new();
        budget.arm(3, stop);
        expect_stop(stop, || {
            poly_args(&budget, Some(&resolved), Some(&[0])).map(drop)
        });
        budget.assert_stopped(3);
    }

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let (resolved, params) = resolved_poly_call(1);
        let budget = PollBudget::new();
        budget.arm(5, stop);
        expect_stop(stop, || {
            poly_args(&budget, Some(&resolved), Some(&params)).map(drop)
        });
        budget.assert_stopped(5);
    }

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let (resolved, params) = resolved_poly_call(1);
        let budget = PollBudget::new();
        let values = poly_args(&budget, Some(&resolved), Some(&params)).unwrap();
        let retirement = u64::try_from(values.len() + 1).unwrap();
        budget.arm(1, stop);
        expect_stop(stop, || {
            budget.work(retirement)?;
            budget.work(retirement)?;
            budget.poll()?;
            drop(values);
            Ok(())
        });
        budget.assert_stopped(1);
    }
}

#[test]
fn receiver_given_and_default_arguments_keep_original_execution_order() {
    use crate::check::types::FnId;
    let budget = CompilerControl::new(CompilerProfile::default());
    let world = World::new();
    let module = ast::Module::default();
    let mut tables = ModuleTables::default();
    tables.call_resolutions.insert(
        ExprId(9),
        CallRes {
            inout_sources: Vec::new(),
            target: CallTarget::Fn(FnId(0)),
            args: vec![
                crate::check::ArgSource::Default(ExprId(3)),
                crate::check::ArgSource::Given(0),
                crate::check::ArgSource::Receiver,
            ],
        },
    );
    let mut summary = FnEffects::new_in(&budget).unwrap();
    for param in [0, 1, 2] {
        summary.params.insert_in(&budget, param).unwrap();
    }
    let analysis = EffectAnalysis {
        fns: vec![summary],
        tests: Vec::new(),
    };
    let args = [
        ast::Arg {
            label: None,
            value: ExprId(1),
            by_ref: false,
            base: false,
        },
        ast::Arg {
            label: None,
            value: ExprId(2),
            by_ref: false,
            base: false,
        },
    ];
    let mut walker = Walker::new(
        WalkInputs {
            budget: &budget,
            world: &world,
            module: &module,
            analysis: &analysis,
            tables: &tables,
            program: std::slice::from_ref(&tables),
        },
        false,
        SlotEffects::new_in(&budget).unwrap(),
    )
    .unwrap();
    let mut pending = Pending::new(&budget).unwrap();
    walker
        .schedule_call(ExprId(9), None, &args, Some(ExprId(0)), &mut pending)
        .unwrap();
    let step = pending.next().unwrap();
    budget.work(1).unwrap();
    budget.poll().unwrap();
    assert!(matches!(
        step,
        Some(Step::Expr(ExprId(0), Position::PolyArg))
    ));
    let step = pending.next().unwrap();
    budget.work(1).unwrap();
    budget.poll().unwrap();
    assert!(matches!(
        step,
        Some(Step::Expr(ExprId(1), Position::PolyArg))
    ));
    let step = pending.next().unwrap();
    budget.work(1).unwrap();
    budget.poll().unwrap();
    assert!(matches!(step, Some(Step::Expr(ExprId(2), Position::Value))));
    let step = pending.next().unwrap();
    budget.work(1).unwrap();
    budget.poll().unwrap();
    assert!(matches!(step, Some(Step::Default(FnId(0), ExprId(3)))));
    let step = pending.next().unwrap();
    budget.work(1).unwrap();
    budget.poll().unwrap();
    assert!(matches!(
        step,
        Some(Step::CallTarget(
            ExprId(9),
            None,
            Some(CallTarget::Fn(FnId(0)))
        ))
    ));
    let step = pending.next().unwrap();
    budget.work(1).unwrap();
    budget.poll().unwrap();
    assert!(step.is_none());
    pending.finish().unwrap();
    assert!(walker.finish().unwrap().diagnostics.as_ref().is_empty());
}
