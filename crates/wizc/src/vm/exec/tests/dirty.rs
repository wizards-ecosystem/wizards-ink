use super::*;

use crate::execution::{ExecutionOptions, FailureSite};
use crate::interp::value::FnValue;

const SOURCE: &str = "fn double(x: Int) -> Int {
    x * 2
}

fn burn(rounds: Int) -> Int {
    var total = 0
    for i in 0..rounds {
        total += 1
    }
    total
}

fn boom(x: Int) -> Int {
    let xs = [1, 2]
    xs[x]
}

fn deep(n: Int) -> Int {
    if n == 0 {
        0
    } else {
        deep(n - 1) + 1
    }
}

fn outer(n: Int) -> Int {
    let a = n + 1
    let b = a * 3
    a + b
}

fn scoped() -> Int {
    scope {
        let x = 1
    }
    1
}

fn opens() -> Int {
    let ch: Channel<Int> = channel(1)
    ch.close()
    1
}

fn parks() -> Int {
    let ch: Channel<Int> = channel(0)
    match ch.receive() {
        Some(v) => v
        None => 0
    }
}

fn churn() -> Int {
    var rows: List<List<Int>> = []
    for i in 0..3000 {
        rows.push([i])
    }
    rows.len()
}

fn main() {
}
";

struct Fixture {
    checked: crate::check::Checked,
    program: crate::vm::Program,
}

fn fixture() -> Fixture {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", SOURCE.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    Fixture { checked, program }
}

fn function(fixture: &Fixture, name: &str) -> (FnId, Value) {
    let id = FnId(
        fixture
            .checked
            .world
            .fns
            .iter()
            .position(|info| info.name == name)
            .unwrap() as u32,
    );
    let info = fixture.checked.world.fn_info(id);
    (
        id,
        Value::Fn(FnValue {
            module: info.module,
            site: info.site,
        }),
    )
}

fn open_outer(vm: &mut Vm<'_>, fixture: &Fixture, argument: i64) {
    let (id, _) = function(fixture, "outer");
    let body = fixture.program.fns[id.0 as usize];
    let info = fixture.program.body(body);
    vm.push_frame(
        body,
        vec![Value::Int(argument)],
        Vec::new(),
        Ret {
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: true,
            cache_const: None,
        },
        Site {
            module: info.module,
            span: info.span,
        },
        CallAdmission::Guest,
    )
    .unwrap();
    Rc::make_mut(&mut vm.stack).push(StackEntry {
        name: "outer".to_string(),
        module: info.module,
        span: info.span,
    });
}

fn finish(vm: &mut Vm<'_>) -> Trap<Value> {
    loop {
        match vm.step()? {
            Some(value) if vm.frames.is_empty() => return Ok(value),
            _ => {}
        }
    }
}

fn vm<'fixture>(
    fixture: &'fixture Fixture,
    driver: &'fixture mut dyn crate::runtime::RuntimeDriver,
) -> Vm<'fixture> {
    Vm::new(&fixture.program, &fixture.checked, driver).unwrap()
}

#[test]
fn a_dirty_entry_returns_to_the_live_frame_beneath_it() {
    let fixture = fixture();
    let mut driver = crate::runtime::SimulationDriver::new(1);
    let mut vm = vm(&fixture, &mut driver);
    open_outer(&mut vm, &fixture, 4);
    for _ in 0..3 {
        assert!(vm.step().unwrap().is_none());
    }
    let depth = vm.frames.len();
    let registers = vm.regs.len();
    let (_, double) = function(&fixture, "double");
    assert!(matches!(
        vm.enter_dirty(double, vec![Value::Int(21)]),
        Ok(Value::Int(42))
    ));
    assert_eq!((vm.frames.len(), vm.regs.len()), (depth, registers));
    assert!(vm.dirty.is_empty());
    assert!(matches!(finish(&mut vm), Ok(Value::Int(20))));
}

#[test]
fn a_panic_inside_is_the_callers_to_reraise_with_the_chain_intact() {
    let fixture = fixture();
    let mut driver = crate::runtime::SimulationDriver::new(1);
    let mut vm = vm(&fixture, &mut driver);
    open_outer(&mut vm, &fixture, 4);
    for _ in 0..3 {
        vm.step().unwrap();
    }
    let depth = vm.frames.len();
    let (_, boom) = function(&fixture, "boom");
    let failure = vm
        .enter_dirty(boom, vec![Value::Int(9)])
        .expect_err("an index past the list panics");
    assert!(failure.message.contains("out of bounds"), "{failure:?}");
    assert_eq!(vm.frames.len(), depth, "nothing unwound past the entry");
    assert!(vm.dirty.is_empty() && vm.unwind.is_none());
    let names: Vec<_> = failure
        .stack
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(names, ["outer", "boom"]);

    let site = vm.call_site().expect("the live frame beneath the entry");
    vm.reraise(failure);
    let reraised = finish(&mut vm).expect_err("the outer call site re-raises");
    assert!(reraised.message.contains("out of bounds"));
    assert_eq!(
        (reraised.unwind_module, reraised.unwind_span),
        (site.module, site.span),
        "raised again at the foreign call, not where it first failed"
    );
    assert!(vm.frames.is_empty());
}

#[test]
fn a_resource_limit_inside_is_the_callers_to_reraise() {
    let fixture = fixture();
    let profile = ExecutionOptions { max_call_depth: 6 }.validate().unwrap();
    let mut driver = crate::runtime::SimulationDriver::with_profile(1, profile);
    let mut vm =
        Vm::new_with_profile(&fixture.program, &fixture.checked, &mut driver, profile).unwrap();
    open_outer(&mut vm, &fixture, 4);
    vm.step().unwrap();
    let depth = vm.frames.len();
    let (_, deep) = function(&fixture, "deep");
    let failure = vm
        .enter_dirty(deep, vec![Value::Int(50)])
        .expect_err("fifty frames exceed a depth of six");
    assert!(
        matches!(failure.cause, FailureCause::ResourceLimit(_)),
        "{failure:?}"
    );
    assert_eq!(vm.frames.len(), depth);

    vm.reraise(failure);
    let reraised = finish(&mut vm).expect_err("the outer call site re-raises");
    assert!(matches!(reraised.cause, FailureCause::ResourceLimit(_)));
    assert!(reraised.stack.iter().any(|entry| entry.name == "deep"));
    assert!(vm.frames.is_empty());
}

#[test]
fn cancellation_requested_during_is_held_inside_and_delivered_after() {
    let fixture = fixture();
    let mut driver = crate::runtime::SimulationDriver::new(1);
    let mut vm = vm(&fixture, &mut driver);
    open_outer(&mut vm, &fixture, 4);
    vm.step().unwrap();
    vm.task_mut(0).cancelling = true;
    let (_, burn) = function(&fixture, "burn");
    let rounds = i64::from(FUEL) * 3;
    assert!(matches!(
        vm.enter_dirty(burn, vec![Value::Int(rounds)]),
        Ok(Value::Int(count)) if count == rounds
    ));
    assert!(vm.task(0).cancelling, "the request outlives the entry");
    let site = Site {
        module: fixture.program.body(fixture.program.fns[0]).module,
        span: Span::new(0, 0),
    };
    assert!(
        vm.cancellation_checkpoint(site, None),
        "the next checkpoint delivers it"
    );
}

#[test]
fn a_dirty_entry_within_a_dirty_entry_unwinds_to_its_own_floor() {
    let fixture = fixture();
    let mut driver = crate::runtime::SimulationDriver::new(1);
    let mut vm = vm(&fixture, &mut driver);
    let (_, boom) = function(&fixture, "boom");
    let (_, double) = function(&fixture, "double");
    vm.dirty.push(0);
    assert!(matches!(
        vm.enter_dirty(double.clone(), vec![Value::Int(4)]),
        Ok(Value::Int(8))
    ));
    assert!(vm.enter_dirty(boom, vec![Value::Int(7)]).is_err());
    assert!(matches!(
        vm.enter_dirty(double, vec![Value::Int(5)]),
        Ok(Value::Int(10))
    ));
    assert_eq!(vm.dirty, [0]);
}

#[test]
fn a_depth_refusal_at_entry_names_the_foreign_call_not_the_host() {
    let fixture = fixture();
    let profile = ExecutionOptions { max_call_depth: 1 }.validate().unwrap();
    let mut driver = crate::runtime::SimulationDriver::with_profile(1, profile);
    let mut vm =
        Vm::new_with_profile(&fixture.program, &fixture.checked, &mut driver, profile).unwrap();
    open_outer(&mut vm, &fixture, 4);
    vm.step().unwrap();
    let site = vm.call_site().expect("the live frame beneath the entry");
    let (_, double) = function(&fixture, "double");
    let failure = vm
        .enter_dirty(double, vec![Value::Int(1)])
        .expect_err("the outer frame holds the only allowance");
    let FailureCause::ResourceLimit(limit) = &failure.cause else {
        panic!("{failure:?}");
    };
    assert_eq!(
        limit.site,
        FailureSite::Source {
            module: site.module,
            span: site.span
        }
    );
}

#[test]
fn a_dirty_entry_holds_a_deadlock_and_an_outer_scope_failure_for_the_next_checkpoint() {
    let fixture = fixture();
    let mut driver = crate::runtime::SimulationDriver::new(1);
    let mut vm = vm(&fixture, &mut driver);
    open_outer(&mut vm, &fixture, 4);
    vm.step().unwrap();
    let (_, boom) = function(&fixture, "boom");
    let (_, scoped) = function(&fixture, "scoped");
    let (_, opens) = function(&fixture, "opens");

    vm.task_mut(0).deadlocked = true;
    for callable in [scoped.clone(), opens.clone()] {
        assert!(matches!(
            vm.enter_dirty(callable, Vec::new()),
            Ok(Value::Int(1))
        ));
        assert!(vm.task(0).deadlocked, "no scheduling checkpoint inside");
    }
    vm.task_mut(0).deadlocked = false;

    vm.open_scope();
    let outer = *vm.task(0).open.last().unwrap();
    let failure = vm.enter_dirty(boom, vec![Value::Int(9)]).unwrap_err();
    vm.scope_mut(outer).failure = Some(failure);
    for callable in [scoped, opens] {
        assert!(matches!(
            vm.enter_dirty(callable, Vec::new()),
            Ok(Value::Int(1))
        ));
        assert!(vm.scope(outer).failure.is_some());
        assert_eq!(vm.task(0).open, [outer]);
    }
}

#[test]
fn a_failing_dirty_entry_leaves_the_outer_tasks_detached_scopes_alone() {
    let fixture = fixture();
    let mut driver = crate::runtime::SimulationDriver::new(1);
    let mut vm = vm(&fixture, &mut driver);
    open_outer(&mut vm, &fixture, 4);
    vm.step().unwrap();
    vm.open_scope();
    let detached = *vm.task(0).open.last().unwrap();
    vm.scope_mut(detached).frame = None;
    let (_, boom) = function(&fixture, "boom");
    vm.enter_dirty(boom, vec![Value::Int(9)]).unwrap_err();
    assert_eq!(vm.task(0).open, [detached]);
}

#[test]
fn a_callable_that_parks_is_refused_where_it_parks() {
    let fixture = fixture();
    let mut driver = crate::runtime::SimulationDriver::new(1);
    let mut vm = vm(&fixture, &mut driver);
    open_outer(&mut vm, &fixture, 4);
    vm.step().unwrap();
    let depth = vm.frames.len();
    let (_, parks) = function(&fixture, "parks");
    let failure = vm
        .enter_dirty(parks, Vec::new())
        .expect_err("a foreign call enters Wizzy without a scheduler turn");
    assert!(
        failure.message.starts_with("callback-suspends"),
        "{failure:?}"
    );
    assert_eq!((vm.frames.len(), vm.dirty.len()), (depth, 0));
}

#[test]
fn a_callback_returning_is_not_the_program_exiting() {
    let fixture = fixture();
    let mut driver = crate::runtime::SimulationDriver::new(1);
    let mut vm = vm(&fixture, &mut driver);
    open_outer(&mut vm, &fixture, 4);
    vm.step().unwrap();
    let (_, churn) = function(&fixture, "churn");
    assert!(matches!(
        vm.enter_dirty(churn, Vec::new()),
        Ok(Value::Int(3000))
    ));
    assert!(
        crate::interp::heap::deferred_pending(),
        "the drops a callback leaves wait for the machine's own turns"
    );
}
