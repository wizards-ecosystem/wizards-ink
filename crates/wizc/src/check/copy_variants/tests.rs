use super::*;

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::project::{self, ModuleData};

const MAIN: ModuleId = ModuleId(STD_MODULES as u32);

const RELAY: &str = "resource Token {\n n: Int\n}\n\
fn close(token: Token) {\n match token { Token(n: _) => {} }\n}\n\
fn unbounded<T>(xs: List<T>) -> Int {\n xs.len()\n}\n\
fn relay<T>(xs: List<T>) -> Int {\n unbounded(xs)\n}\n\
fn main() {\n let names = [\"a\"]\n let _ = relay(names)\n let _ = unbounded(names)\n let _ = relay([Token(n: 1)])\n}\n";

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

#[derive(Clone, Copy, Debug)]
enum Backend {
    Vm,
    Tree,
    Native,
}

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

/// Runs a cost template at `count` and returns what it printed with the heap
/// counters of the run, with the Copy plans or, for the control, without them.
fn counted(
    template: &str,
    count: u64,
    backend: Backend,
    copy: bool,
) -> (String, crate::interp::heap::RuntimeCounters) {
    let source = template.replace("COUNT", &count.to_string());
    let module = project::analyze_source("main", "main.wzi", source).unwrap();
    let modules = project::with_prelude(vec![module]).unwrap();
    let mut checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.tables(MAIN).diagnostics
    );
    if !copy {
        checked.drop_copy_plan();
    }
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let seed = crate::interp::eval::TEST_SEED;
    let mut out = Vec::new();
    let output = match backend {
        Backend::Vm | Backend::Tree => {
            crate::interp::heap::reset_counters();
            let result = match backend {
                Backend::Vm => crate::vm::run_main(&checked, &units, vec![], seed, &mut out),
                _ => crate::interp::run_main(&checked, &units, vec![], seed, &mut out),
            };
            result.unwrap();
            String::from_utf8(out).unwrap()
        }
        Backend::Native => {
            let program = crate::vm::compile(&checked, &units).unwrap();
            let native = crate::native::NativeProgram::compile(&program).unwrap();
            let launch = crate::authority::Launch::unflagged(&checked);
            let profile = crate::execution::ExecutionProfile::default();
            let mut driver = crate::runtime::SimulationDriver::with_profile(seed, profile);
            crate::interp::heap::reset_counters();
            let outcome = crate::vm::run_main_on(
                &checked,
                &units,
                &launch,
                &mut driver,
                profile,
                Some(crate::vm::NativeTier {
                    program: &program,
                    native: &native,
                }),
            );
            assert_eq!((outcome.code, outcome.failure), (0, None));
            driver.stdout.clone()
        }
    };
    let counters = crate::interp::heap::counters();
    crate::interp::heap::stop_counters();
    (output, counters)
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
fn closures_tasks_and_defaults_join_the_plan_and_requirements_decline_it() {
    let source = "interface Sized {\n fn size(value: Self) -> Int\n}\n\
         conform Int to Sized {\n fn size(value: Int) -> Int {\n value\n }\n}\n\
         fn mapped<T>(xs: List<T>) -> Int {\n let count = fn(ys: List<T>) -> Int { ys.len() }\n count(xs)\n}\n\
         fn padded<T>(xs: List<T>, extra: List<T> = []) -> Int {\n xs.len() + extra.len()\n}\n\
         fn tally<T>(xs: List<T>) -> Int {\n xs.len()\n}\n\
         fn scoped<T: Transfer>(xs: List<T>) -> Int {\n scope {\n let task = spawn tally(xs)\n task.join()\n }\n}\n\
         fn measured<T: Sized>(xs: List<T>, value: T) -> Int {\n xs.len() + value.size()\n}\n\
         fn bounded<T: Copy>(xs: List<T>) -> Int {\n xs.len()\n}\n\
         fn plain(xs: List<String>) -> Int {\n xs.len()\n}\n\
         fn main() {\n let _ = mapped([1])\n let _ = padded([1])\n let _ = scoped([1])\n let _ = measured([1], 2)\n let _ = bounded([1])\n let _ = plain([\"a\"])\n}\n";
    let (modules, checked) = fixture(source);
    let plan = plan(&checked);
    for name in ["mapped", "padded", "tally", "scoped", "measured"] {
        assert!(plan.bounds(named(&checked, name)).is_some(), "{name}");
    }
    for name in ["bounded", "plain", "main"] {
        assert!(plan.bounds(named(&checked, name)).is_none(), "{name}");
    }
    let ast = modules[0].ast();
    let closure = (0..ast.exprs.len())
        .map(|index| ExprId(index as u32))
        .find(|expr| {
            matches!(ast.expr(*expr).kind, ExprKind::Closure { .. })
                && plan.owner(MAIN, *expr).is_some()
        })
        .expect("the counting closure belongs to a plan");
    assert_eq!(plan.owner(MAIN, closure), Some(named(&checked, "mapped")));
    let padded = checked.world().fn_info(named(&checked, "padded"));
    let default = padded.params[1].default.unwrap();
    assert_eq!(plan.owner(MAIN, default), Some(named(&checked, "padded")));
    let defaulted = calls_to(&checked, named(&checked, "padded"));
    assert!(plan.copy_call(MAIN, defaulted[0].0, false));
    let requirements: Vec<_> = plan
        .declined
        .iter()
        .filter(|declined| declined.module == MAIN)
        .collect();
    assert_eq!(requirements.len(), 1, "{plan:?}");
    assert_eq!(requirements[0].reason, Decline::Requirement);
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

/// Every path a Copy instantiation slices a list on (a direct call, a closure it
/// creates, a task it spawns and a `try` conversion, one template each) shares
/// the list, on every backend that runs the path; without the Copy plans each
/// path's slice copies the list once per iteration. A parameter default is a
/// constant expression and never touches a list, so its path is about ownership
/// classes agreeing, which the verifier and the resource tests check, not cost.
#[test]
fn every_copy_path_shares_its_list_and_the_general_plan_copies_it() {
    let templates: [(&str, &[Backend]); 4] = [
        (
            include_str!(
                "../../../tests/fixtures/embedded/templates/resources/copy_instantiations_share_their_list_through_generic_calls-01.wzi"
            ),
            &[Backend::Vm, Backend::Tree, Backend::Native],
        ),
        (
            include_str!(
                "../../../tests/fixtures/embedded/templates/resources/copy_instantiations_share_their_list_through_generic_calls-02.wzi"
            ),
            &[Backend::Vm, Backend::Tree, Backend::Native],
        ),
        (
            include_str!(
                "../../../tests/fixtures/embedded/templates/resources/copy_instantiations_share_their_list_through_generic_calls-03.wzi"
            ),
            &[Backend::Vm, Backend::Native],
        ),
        (
            include_str!(
                "../../../tests/fixtures/embedded/templates/resources/copy_instantiations_share_their_list_through_generic_calls-04.wzi"
            ),
            &[Backend::Vm, Backend::Tree, Backend::Native],
        ),
    ];
    for (index, (template, backends)) in templates.into_iter().enumerate() {
        for &backend in backends {
            let runs = [32u64, 64, 128].map(|count| {
                let (out, counters) = counted(template, count, backend, true);
                let expected = match index {
                    0 => count * count + count,
                    _ => count,
                };
                assert_eq!(out, format!("{expected}\n"), "{index} {backend:?}");
                assert_eq!(counters.cow_clones, 0, "{index} {backend:?}: {counters:?}");
                assert_eq!(counters.live, 0, "{index} {backend:?}: {counters:?}");
                counters
            });
            for read in [
                (|c| c.allocations) as fn(&crate::interp::heap::RuntimeCounters) -> u64,
                |c| c.retains,
                |c| c.releases,
            ] {
                let [small, medium, large] = runs.each_ref().map(read);
                assert_eq!(
                    large - medium,
                    2 * (medium - small),
                    "{index} {backend:?}: {runs:?}"
                );
            }
            let (_, control) = counted(template, 32, backend, false);
            assert_eq!(control.cow_clones, 32, "{index} {backend:?}: {control:?}");
        }
    }
}

/// A requirement call declines the Copy plan even in a program with no Copy plan
/// to enter, and `Checked` names it.
#[test]
fn a_requirement_call_is_declined_without_any_variant() {
    let (modules, checked) = fixture(
        "interface Sized {\n fn size(value: Self) -> Int\n}\n\
         conform Int to Sized {\n fn size(value: Int) -> Int {\n value\n }\n}\n\
         fn measured<T: Copy + Sized>(value: T) -> Int {\n value.size()\n}\n\
         fn main() {\n let _ = measured(2)\n}\n",
    );
    let budget = CompilerControl::new(CompilerProfile::default());
    let plan = rebuild(&budget, &modules, &checked).unwrap();
    assert!(plan.as_ref().variants.is_empty());
    let declined: Vec<_> = plan.as_ref().declined().collect();
    assert_eq!(declined.len(), 1, "{declined:?}");
    assert_eq!(declined[0].2, Decline::Requirement);
    assert!(checked.copy_declines().any(|entry| entry == declined[0]));
    plan.retire_in(&budget).unwrap();
}
