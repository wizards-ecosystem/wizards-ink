use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::project::{self, ModuleData};
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

const MAIN: ModuleId = ModuleId(STD_MODULES as u32);

const RELAY: &str = "resource Token {\n n: Int\n}\n\
fn close(token: Token) {\n match token { Token(n: _) => {} }\n}\n\
fn unbounded<T>(xs: List<T>) -> Int {\n xs.len()\n}\n\
fn relay<T>(xs: List<T>) -> Int {\n unbounded(xs)\n}\n\
fn main() {\n let names = [\"a\"]\n let _ = relay(names)\n let _ = unbounded(names)\n let _ = relay([Token(n: 1)])\n}\n";

fn fixture(source: &str) -> (Vec<ModuleData>, crate::check::Checked) {
    let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
    assert!(
        module.syntax_diagnostics().is_empty(),
        "{:?}",
        module.syntax_diagnostics()
    );
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.tables(MAIN).diagnostics
    );
    (modules, checked)
}

fn rebuild(
    budget: &dyn Budget,
    modules: &[ModuleData],
    checked: &crate::check::Checked,
) -> Result<Transferred<Plan>> {
    build(
        budget,
        checked.world(),
        &modules[..1],
        None,
        &checked.module_tables()[..1],
    )
}

fn named(checked: &crate::check::Checked, name: &str) -> FnId {
    let index = checked
        .world()
        .fns
        .iter()
        .position(|info| info.module == MAIN && info.name == name)
        .unwrap();
    FnId(index as u32)
}

fn plan(checked: &crate::check::Checked) -> &Plan {
    checked.copy_plan.as_ref().unwrap()
}

/// The calls to `callee` in the entry module, with their type arguments.
fn calls_to(checked: &crate::check::Checked, callee: FnId) -> Vec<(ExprId, Vec<crate::check::Ty>)> {
    let tables = checked.tables(MAIN);
    let mut calls = tables
        .call_res
        .iter()
        .filter(|(_, res)| res.target == CallTarget::Fn(callee))
        .map(|(expr, _)| (*expr, tables.call_type_args[expr].clone()))
        .collect::<Vec<_>>();
    calls.sort_by_key(|(expr, _)| expr.0);
    calls
}

#[test]
fn copy_arguments_enter_the_copy_plan_and_relays_pass_it_on() {
    let (_, checked) = fixture(RELAY);
    let plan = plan(&checked);
    let (unbounded, relay) = (named(&checked, "unbounded"), named(&checked, "relay"));
    for function in [unbounded, relay] {
        let bounds = plan.bounds(function).unwrap();
        assert_eq!(bounds.len(), 1);
        assert!(bounds[0].contains(&Trait::Copy));
    }
    assert!(plan.bounds(named(&checked, "main")).is_none());
    assert!(plan.bounds(named(&checked, "close")).is_none());

    let relays = calls_to(&checked, relay);
    assert_eq!(relays.len(), 2);
    assert_eq!(relays[0].1, vec![crate::check::Ty::Str]);
    assert!(plan.copy_call(MAIN, relays[0].0, false));
    assert!(!matches!(relays[1].1[0], crate::check::Ty::Str));
    assert!(!plan.copy_call(MAIN, relays[1].0, false));
    assert!(!plan.copy_call(MAIN, relays[1].0, true));

    let inner = calls_to(&checked, unbounded);
    assert_eq!(inner.len(), 2);
    let (from_relay, from_main): (Vec<_>, Vec<_>) = inner
        .into_iter()
        .partition(|(_, args)| args == &vec![crate::check::Ty::Param(0)]);
    assert!(!plan.copy_call(MAIN, from_relay[0].0, false));
    assert!(plan.copy_call(MAIN, from_relay[0].0, true));
    assert!(plan.copy_call(MAIN, from_main[0].0, false));
}

#[test]
fn the_copy_view_drops_nothing_that_only_a_parameter_made_linear() {
    let (modules, checked) = fixture(RELAY);
    let unbounded = named(&checked, "unbounded");
    let info = checked.world().fn_info(unbounded);
    let variant = plan(&checked).variant(unbounded).unwrap();
    assert!(!variant.exprs.is_empty());
    assert!(!variant.pats.is_empty());
    let general = checked.ownership(MAIN, None);
    let copy = checked.ownership(MAIN, Some(unbounded));
    for expr in &variant.exprs {
        assert!(general.linear_expr(*expr));
        assert!(!copy.linear_expr(*expr));
        assert_eq!(copy.linear_temp(*expr), None);
    }
    for pat in &variant.pats {
        assert!(general.linear_pat(*pat));
        assert!(!copy.linear_pat(*pat));
    }
    let body = modules[0].ast().expr(info.body).span;
    assert!(general.drops(body).is_some_and(|drops| !drops.is_empty()));
    assert!(copy.drops(body).is_none());
}

#[test]
fn closures_tasks_and_copy_bounds_keep_the_general_plan() {
    let (_, checked) = fixture(
        "fn captured<T>(xs: List<T>) -> Int {\n let count = fn() { 1 }\n xs.len() + count()\n}\n\
         fn bounded<T: Copy>(xs: List<T>) -> Int {\n xs.len()\n}\n\
         fn plain(xs: List<String>) -> Int {\n xs.len()\n}\n\
         fn scoped<T>(xs: List<T>) -> Int {\n scope {\n xs.len()\n }\n}\n\
         fn main() {\n let _ = captured([1])\n let _ = bounded([1])\n let _ = plain([\"a\"])\n let _ = scoped([1])\n}\n",
    );
    let plan = plan(&checked);
    for name in ["captured", "bounded", "plain", "scoped", "main"] {
        assert!(plan.bounds(named(&checked, name)).is_none(), "{name}");
    }
    assert!(plan.calls.is_empty(), "{plan:?}");
}

#[derive(Clone, Copy)]
enum Stop {
    AllocationFailure,
    Cancel,
    Panic,
}

struct StopBudget {
    control: CompilerControl,
    polls: Cell<usize>,
    target: usize,
    stop: Stop,
}

impl StopBudget {
    fn new(target: usize, stop: Stop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            polls: Cell::new(0),
            target,
            stop,
        }
    }
}

impl Budget for StopBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<()> {
        self.control.charge(usage)
    }
    fn poll(&self) -> Result<()> {
        let next = self.polls.get() + 1;
        self.polls.set(next);
        if next == self.target {
            match self.stop {
                Stop::AllocationFailure => {
                    return Err(self.control.stop_error(CompilerError::AllocationFailed));
                }
                Stop::Cancel => {
                    self.control.cancel_handle().cancel();
                }
                Stop::Panic => panic!("copy plan construction"),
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

#[test]
fn construction_and_retirement_have_exact_and_one_under_limits() {
    let (modules, checked) = fixture(RELAY);
    let measured = CompilerControl::new(CompilerProfile::default());
    let plan = rebuild(&measured, &modules, &checked).unwrap();
    assert_eq!(plan.as_ref().variants.len(), 2);
    plan.retire_in(&measured).unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0 && usage.storage > 0);
    let exact = control(usage.work, usage.storage);
    rebuild(&exact, &modules, &checked)
        .unwrap()
        .retire_in(&exact)
        .unwrap();
    assert_eq!(exact.usage(), usage);
    for budget in [
        control(usage.work - 1, usage.storage),
        control(usage.work, usage.storage - 1),
    ] {
        let result = rebuild(&budget, &modules, &checked).and_then(|plan| plan.retire_in(&budget));
        assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
    }
}

#[test]
fn construction_stops_on_allocation_failure_cancel_and_panic_without_publishing() {
    let (modules, checked) = fixture(RELAY);
    let published = format!("{:?}", plan(&checked));
    let measured = StopBudget::new(usize::MAX, Stop::Cancel);
    let built = rebuild(&measured, &modules, &checked).unwrap();
    let terminal = measured.polls.get();
    let expected = format!("{:?}", built.as_ref());
    built.retire_in(&measured).unwrap();
    assert!(terminal > 100);
    for point in [1, terminal / 4, terminal / 2, terminal - 1, terminal] {
        for stop in [Stop::AllocationFailure, Stop::Cancel, Stop::Panic] {
            let budget = StopBudget::new(point, stop);
            let result = catch_unwind(AssertUnwindSafe(|| rebuild(&budget, &modules, &checked)));
            match (stop, result) {
                (Stop::AllocationFailure, Ok(Err(CompilerError::AllocationFailed)))
                | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (Stop::Panic, Err(_)) => {}
                _ => panic!("unexpected copy plan outcome at poll {point}"),
            }
            assert_eq!(format!("{:?}", plan(&checked)), published);
        }
    }
    let retry = CompilerControl::new(CompilerProfile::default());
    let built = rebuild(&retry, &modules, &checked).unwrap();
    assert_eq!(format!("{:?}", built.as_ref()), expected);
    built.retire_in(&retry).unwrap();
}

#[test]
fn a_failed_publication_keeps_the_previous_copy_plan() {
    let (modules, checked) = fixture(RELAY);
    for stop in [Stop::AllocationFailure, Stop::Cancel, Stop::Panic] {
        let construction = CompilerControl::new(CompilerProfile::default());
        let first_modules =
            super::super::output::execution_modules(&construction, &modules[..1], None).unwrap();
        let first_replacement = super::super::replacement::build(
            &construction,
            checked.world(),
            &modules[..1],
            None,
            &checked.module_tables()[..1],
        )
        .unwrap();
        let first_copy = rebuild(&construction, &modules, &checked).unwrap();
        let mut target = Some(first_modules.into_inner());
        let mut target_replacement = Some(first_replacement.into_inner());
        let mut target_copy = Some(first_copy.into_inner());
        let variants = target_copy.as_ref().unwrap().variants.as_ptr();
        let contents = format!("{:?}", target_copy.as_ref().unwrap());
        let next_modules =
            super::super::output::execution_modules(&construction, &modules[..1], None).unwrap();
        let next_replacement = super::super::replacement::build(
            &construction,
            checked.world(),
            &modules[..1],
            None,
            &checked.module_tables()[..1],
        )
        .unwrap();
        let next_copy = rebuild(&construction, &modules, &checked).unwrap();
        assert_ne!(next_copy.as_ref().variants.as_ptr(), variants);
        let stopped = StopBudget::new(1, stop);
        let result = catch_unwind(AssertUnwindSafe(|| {
            super::super::output::replace_execution_modules(
                &stopped,
                super::super::output::ExecutionTargets {
                    modules: &mut target,
                    replacement: &mut target_replacement,
                    copy: &mut target_copy,
                },
                next_modules,
                next_replacement,
                next_copy,
            )
        }));
        match (stop, result) {
            (Stop::AllocationFailure, Ok(Err(CompilerError::AllocationFailed)))
            | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
            | (Stop::Panic, Err(_)) => {}
            _ => panic!("unexpected copy plan publication outcome"),
        }
        assert_eq!(target_copy.as_ref().unwrap().variants.as_ptr(), variants);
        assert_eq!(format!("{:?}", target_copy.as_ref().unwrap()), contents);
    }
}
