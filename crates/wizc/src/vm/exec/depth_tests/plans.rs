//! Every plan transition of [ADR-0147] on its abnormal exit, beside the same
//! program exiting normally.

use crate::vm::code::{Mode as OperandMode, Operand};

use super::cancellation::{call, stage_at};
use super::*;

const TAKEN_OWNER_TRAP: [&str; 2] = [
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/final_preflight_failure_keeps_every_owner_in_the_pending_plan-01.wzi"
    ),
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/final_preflight_failure_keeps_every_owner_in_the_pending_plan-02.wzi"
    ),
];
const CALLEE_FAILURE: [&str; 2] = [
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/a_callee_failure_after_dispatch_runs_the_callers_resume_plan-01.wzi"
    ),
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/a_callee_failure_after_dispatch_runs_the_callers_resume_plan-02.wzi"
    ),
];
const RELEASE_CANCELLATION: [&str; 2] = [
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/cancellation_at_an_inserted_release_runs_the_realigned_plan-01.wzi"
    ),
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/cancellation_at_an_inserted_release_runs_the_realigned_plan-02.wzi"
    ),
];
const NATIVE_TRAP: [&str; 2] = [
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/a_native_trap_hands_the_frames_back_with_their_resume_plans-01.wzi"
    ),
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/a_native_trap_hands_the_frames_back_with_their_resume_plans-02.wzi"
    ),
];
const NATIVE_LIMIT: [&str; 2] = [
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/a_native_resource_limit_hands_the_frames_back_with_their_resume_plans-01.wzi"
    ),
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/a_native_resource_limit_hands_the_frames_back_with_their_resume_plans-02.wzi"
    ),
];
const DEFAULT_FAILURE: &str = include_str!(
    "../../../../tests/fixtures/embedded/programs/guest_depth_calls/a_failed_later_default_cleans_completed_defaults_and_caller_owners-01.wzi"
);
const DEFAULT_SUCCESS: &str = include_str!(
    "../../../../tests/fixtures/embedded/programs/guest_depth_calls/an_explicit_argument_skips_its_default_and_preserves_successful_writeback-01.wzi"
);

/// A root frame pushed with `args` and stepped on the VM alone to `pc`.
struct Staged {
    root: BodyId,
    args: Vec<Value>,
    pc: usize,
}

fn compile(source: &str) -> (Vec<ModuleData>, Checked, Program) {
    let (modules, checked) = load(source);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let program = crate::vm::compile(&checked, &units).expect("executable fixture");
    (modules, checked, program)
}

fn staged(root: BodyId, pc: usize) -> Staged {
    Staged {
        root,
        args: Vec::new(),
        pc,
    }
}

/// Stages the root on a fresh machine, hands the native tier the staged
/// bytecode when asked, runs `body`, and returns what the program printed.
fn exercise<R>(
    program: &Program,
    checked: &Checked,
    limit: u32,
    use_native: bool,
    staged: Staged,
    body: impl FnOnce(&mut Vm<'_>, Site) -> R,
) -> (String, R) {
    #[cfg(not(target_family = "wasm"))]
    let native = use_native
        .then(|| crate::native::NativeProgram::compile(program).expect("native compilation"));
    #[cfg(target_family = "wasm")]
    assert!(!use_native);
    let mut output = Vec::new();
    let mut stderr = Vec::new();
    let result = {
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), 41, &mut output, &mut stderr);
        let result = {
            let mut vm = Vm::new_with_profile(program, checked, &mut driver, profile(limit))
                .expect("valid profile");
            let root_site = stage_at(&mut vm, staged.root, staged.args, staged.pc);
            #[cfg(not(target_family = "wasm"))]
            {
                vm.native = native.as_ref();
            }
            let result = body(&mut vm, root_site);
            assert!(vm.frames.is_empty());
            assert_eq!(vm.task(0).depth.active(), 0);
            result
        };
        crate::runtime::RuntimeDriver::finish(&mut driver);
        result
    };
    assert!(stderr.is_empty());
    (String::from_utf8(output).expect("text output"), result)
}

fn kind(program: &Program, plan: u32) -> PlanKind {
    program.cleanups[plan as usize].kind
}

fn slots(program: &Program, plan: u32) -> Vec<Reg> {
    program.cleanups[plan as usize]
        .entries
        .iter()
        .map(|drop| drop.slot)
        .collect()
}

/// Unwinds `failure` from the staged frames and returns what escaped.
fn unwind(vm: &mut Vm<'_>, root_site: Site, failure: Box<Panic>) -> Box<Panic> {
    let cause = failure.cause.clone();
    vm.begin_unwind(failure);
    let escaped = vm
        .run_scheduled(root_site)
        .expect_err("the primary unwinds");
    assert_eq!(escaped.cause, cause);
    escaped
}

fn stack(failure: &Panic) -> Vec<&str> {
    failure
        .stack
        .iter()
        .map(|entry| entry.name.as_str())
        .collect()
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn final_preflight_failure_keeps_every_owner_in_the_pending_plan() {
    for (source, callee, trace, normal) in [
        (
            TAKEN_OWNER_TRAP[0],
            "pair",
            "closed first\nclosed outer\n",
            "entered\nafter\nclosed second\nclosed first\nclosed outer\n",
        ),
        (
            TAKEN_OWNER_TRAP[1],
            "triple",
            "closed value\nclosed first\nclosed outer\n",
            "entered\nclosed value\nafter\nclosed second\nclosed first\nclosed outer\n",
        ),
    ] {
        let (_, checked, program) = compile(source);
        let root = program.fns[named(&checked, "main").0 as usize];
        let call = call(&program, &checked, root, callee);
        let PlanKind::PendingCall { resume } = kind(&program, program.body(root).unwind[call.pc])
        else {
            panic!("the call holds its argument owners before dispatch")
        };
        assert_eq!(slots(&program, resume), [2, 1, 0]);
        assert!(
            program.cleanups[program.body(root).unwind[call.pc] as usize]
                .vacancies
                .is_empty()
        );
        let writebacks = &program.writebacks[call.writebacks as usize];
        assert_eq!(writebacks.len(), 2);
        let tables = checked.tables(program.body(root).module);
        let expr = tables.call_resolutions.iter().find_map(|(expr, resolution)| {
            matches!(resolution.target, crate::check::CallTarget::Fn(id) if checked.world.fn_info(id).name == callee).then_some(*expr)
        }).expect("resolved call");
        for (ordinal, writeback) in writebacks.iter().enumerate() {
            let place: Vec<_> = tables.writeback_drops[&(expr, ordinal as u32)]
                .iter()
                .map(|drop| CleanupDrop {
                    slot: drop.slot,
                    moved: drop.moved.clone(),
                })
                .collect();
            let plan = &program.cleanups[writeback.return_plan as usize];
            assert_eq!(plan.entries, place);
            assert_eq!(plan.kind, PlanKind::Scope);
            let vacancies = writebacks[ordinal..]
                .iter()
                .filter(|entry| {
                    entry.source.mode == OperandMode::Move
                        && matches!(
                            program.paths[entry.source.place.path as usize].last(),
                            Some(Proj::Index(_))
                        )
                })
                .map(|entry| entry.source.place)
                .collect::<Vec<_>>();
            assert_eq!(plan.vacancies, vacancies);
        }
        let Root::Local(seconds) = writebacks[1].source.place.root else {
            panic!("the second inout argument lives in a local list")
        };
        let (output, failure) = exercise(
            &program,
            &checked,
            3,
            false,
            staged(root, call.pc),
            |vm, root_site| {
                let base = vm.frames[0].base;
                vm.set_reg(
                    base,
                    seconds,
                    Value::List(WzList::from_values(std::iter::empty())),
                );
                let failure = vm.step_instruction().expect_err(
                    "final preflight rejects the invalid second place before taking either",
                );
                assert!(failure.message.contains("out of bounds"), "{failure:?}");
                assert_eq!(vm.frames.len(), 1);
                let frame = &vm.frames[0];
                assert_eq!(frame.plan, program.body(root).unwind[call.pc]);
                assert!(matches!(
                    kind(&program, frame.plan),
                    PlanKind::PendingCall { .. }
                ));
                assert!(frame.taken.is_empty());
                unwind(vm, root_site, failure)
            },
        );
        assert_eq!(failure.cause, FailureCause::Panic);
        assert_eq!(output, trace);
        for &native in backends() {
            let (output, result) = run(source, 3, "main", native);
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(output, normal);
        }
    }
}

#[test]
fn a_call_names_a_scope_plan_only_without_writebacks() {
    // Under a scope plan, an owner taken from the first place before the second
    // take traps would be named by no plan and dropped unclosed.
    let (_, checked, mut program) = compile(TAKEN_OWNER_TRAP[0]);
    let root = program.fns[named(&checked, "main").0 as usize];
    let pair = call(&program, &checked, root, "pair");
    let PlanKind::PendingCall { resume } = kind(&program, program.body(root).unwind[pair.pc])
    else {
        panic!("lowering gives the call a pending-call plan")
    };
    program.bodies[root.0 as usize].unwind[pair.pc] = resume;
    assert_eq!(
        crate::vm::verify::verify(&program),
        Err(crate::interp::ExecutionError::InvalidBytecode {
            body: Some(root.0),
            pc: Some(pair.pc as u32),
            invariant: "a call with writebacks names a pending-call plan",
        })
    );

    // A call that seats no owner and writes nothing back may name its scope
    // plan, as the `Range` constructor does; that plan is its own resume plan.
    let (_, checked, mut program) = compile(NATIVE_TRAP[0]);
    let mut calls = Vec::new();
    for name in ["trapping", "main"] {
        let root = program.fns[named(&checked, name).0 as usize];
        let call = call(&program, &checked, root, "divide");
        let pending = program.body(root).unwind[call.pc];
        let PlanKind::PendingCall { resume } = kind(&program, pending) else {
            panic!("lowering gives the call a pending-call plan")
        };
        assert_eq!(slots(&program, pending), slots(&program, resume));
        program.bodies[root.0 as usize].unwind[call.pc] = resume;
        calls.push((root, call.pc, call.target, resume));
    }
    assert_eq!(crate::vm::verify::verify(&program), Ok(()));
    let (root, pc, target, plan) = calls[0];
    let (output, failure) = exercise(
        &program,
        &checked,
        3,
        false,
        staged(root, pc),
        |vm, root_site| {
            assert!(vm.step_instruction().expect("dispatch").is_none());
            assert_eq!(vm.frames.len(), 2);
            assert_eq!(vm.frames[1].body, target);
            assert_eq!(vm.frames[0].plan, plan);
            assert!(vm.frames[0].taken.is_empty());
            let failure = loop {
                match vm.step_instruction() {
                    Ok(_) => assert_eq!(vm.frames.len(), 2, "the callee fails in place"),
                    Err(failure) => break failure,
                }
            };
            assert_eq!(failure.message, "division by zero");
            unwind(vm, root_site, failure)
        },
    );
    assert_eq!(failure.cause, FailureCause::Panic);
    assert_eq!(stack(&failure), ["divide"]);
    assert_eq!(output, "closed held\n");
    let (root, pc, _, _) = calls[1];
    let (output, result) = exercise(
        &program,
        &checked,
        3,
        false,
        staged(root, pc),
        |vm, root_site| vm.run_scheduled(root_site),
    );
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(output, "7\nclosed held\n");
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_callee_failure_after_dispatch_runs_the_callers_resume_plan() {
    for (source, callee, normal) in [
        (
            CALLEE_FAILURE[0],
            "fail",
            "entered\nclosed value\nafter\nclosed outer\n",
        ),
        (
            CALLEE_FAILURE[1],
            "abandon",
            "entered\nafter\nclosed value\nclosed outer\n",
        ),
    ] {
        let (_, checked, program) = compile(source);
        let root = program.fns[named(&checked, "failing").0 as usize];
        let call = call(&program, &checked, root, callee);
        let pending = program.body(root).unwind[call.pc];
        let PlanKind::PendingCall { resume } = kind(&program, pending) else {
            panic!("a call holds its argument owners before dispatch")
        };
        assert_ne!(pending, resume);
        let (output, failure) = exercise(
            &program,
            &checked,
            3,
            false,
            staged(root, call.pc),
            |vm, root_site| {
                assert!(vm.step_instruction().expect("dispatch").is_none());
                assert_eq!(vm.frames.len(), 2);
                assert_eq!(vm.frames[1].body, call.target);
                let caller = &vm.frames[0];
                assert_eq!(caller.plan, resume);
                assert!(matches!(kind(&program, resume), PlanKind::Scope));
                assert!(caller.taken.is_empty());
                let failure = loop {
                    match vm.step_instruction() {
                        Ok(_) => assert_eq!(vm.frames.len(), 2, "the callee fails in place"),
                        Err(failure) => break failure,
                    }
                };
                assert_eq!(failure.message, "callee failed");
                unwind(vm, root_site, failure)
            },
        );
        assert_eq!(stack(&failure), [callee]);
        assert_eq!(output, "entered\nclosed value\nclosed outer\n");
        for &native in backends() {
            let (output, result) = run(source, 3, "failing", native);
            let failure = result.expect_err("the callee panics after dispatch");
            assert_eq!(failure.cause, FailureCause::Panic);
            assert_eq!(stack(&failure), ["failing", callee]);
            assert_eq!(output, "entered\nclosed value\nclosed outer\n");
            let (output, result) = run(source, 3, "main", native);
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(output, normal);
        }
    }
}

fn defaults(program: &Program, root: BodyId) -> Vec<usize> {
    program
        .body(root)
        .code
        .iter()
        .enumerate()
        .filter_map(|(pc, op)| matches!(op, Op::CallDefault(..)).then_some(pc))
        .collect()
}

/// Steps from the staged `CallDefault` through its body, asserting the caller
/// keeps the pending-call plan while the default runs.
fn run_default(vm: &mut Vm<'_>, program: &Program, root: BodyId, pc: usize) -> Trap<()> {
    let pending = program.body(root).unwind[pc];
    assert!(matches!(
        kind(program, pending),
        PlanKind::PendingCall { .. }
    ));
    assert_eq!(vm.frames[0].pc, pc);
    vm.step_instruction()?;
    assert_eq!(vm.frames.len(), 2, "the default body runs in its own frame");
    while vm.frames.len() == 2 {
        assert_eq!(vm.frames[0].plan, pending);
        assert!(vm.frames[0].taken.is_empty());
        vm.step_instruction()?;
    }
    assert_eq!(vm.frames.len(), 1);
    assert_eq!(vm.frames[0].pc, pc + 1);
    Ok(())
}

#[test]
fn a_default_body_failure_runs_the_callers_pending_plan() {
    let (_, checked, program) = compile(DEFAULT_FAILURE);
    let root = program.fns[named(&checked, "main").0 as usize];
    let [made, count] = defaults(&program, root)[..] else {
        panic!("two defaults are compiled")
    };
    let call = call(&program, &checked, root, "take");
    assert_eq!(call.pc, count + 1);
    let (output, failure) = exercise(
        &program,
        &checked,
        3,
        false,
        staged(root, made),
        |vm, root_site| {
            run_default(vm, &program, root, made).expect("the first default succeeds");
            let failure =
                run_default(vm, &program, root, count).expect_err("the second default traps");
            assert_eq!(failure.message, "division by zero");
            assert_eq!(vm.frames.len(), 2);
            assert_eq!(vm.frames[0].plan, program.body(root).unwind[count]);
            unwind(vm, root_site, failure)
        },
    );
    assert_eq!(failure.cause, FailureCause::Panic);
    assert_eq!(
        output,
        "closed default\nclosed supplied\nclosed borrowed\nclosed outer\n"
    );

    let (_, checked, program) = compile(DEFAULT_SUCCESS);
    let root = program.fns[named(&checked, "main").0 as usize];
    let [made] = defaults(&program, root)[..] else {
        panic!("the explicit count leaves one default")
    };
    let (output, result) = exercise(
        &program,
        &checked,
        3,
        false,
        staged(root, made),
        |vm, root_site| {
            run_default(vm, &program, root, made).expect("the default succeeds");
            vm.run_scheduled(root_site)
        },
    );
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        output,
        "entered\nvalue 7\nclosed default\nclosed supplied\nafter\nclosed changed\nclosed outer\n"
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_failed_writeback_switches_the_caller_to_its_return_plan() {
    // The rejected empty plan is exercised only as a runtime fault injection.
    for case in 0..3 {
        let replaced = case == 1;
        let (_, checked, mut program) = compile(RETURN_DELIVERY);
        let root = program.fns[named(&checked, "main").0 as usize];
        let call = call(&program, &checked, root, "transfer");
        assert_eq!(program.writebacks[call.writebacks as usize].len(), 1);
        let writeback = program.writebacks[call.writebacks as usize][0];
        let Root::Local(slot) = writeback.source.place.root else {
            panic!("a local list owns this place")
        };
        let PlanKind::PendingCall { resume } = kind(&program, program.body(root).unwind[call.pc])
        else {
            panic!("the call holds its taken argument before dispatch")
        };
        assert!(matches!(
            kind(&program, writeback.return_plan),
            PlanKind::Scope
        ));
        assert_eq!(
            writeback.return_plan, resume,
            "this place plan is the call's"
        );
        let return_plan = if replaced {
            program.writebacks[call.writebacks as usize][0].return_plan = 0;
            let error = crate::vm::verify::verify(&program)
                .expect_err("empty return plan omits live caller ownership");
            assert_eq!(
                error,
                crate::interp::ExecutionError::InvalidBytecode {
                    body: Some(root.0),
                    pc: Some(call.pc as u32),
                    invariant: "cleanup claims equal independently derived linear ownership",
                }
            );
            assert_ne!(resume, 0);
            0
        } else if case == 2 {
            let replacement = u32::try_from(program.cleanups.len()).unwrap();
            program
                .cleanups
                .push(program.cleanups[resume as usize].clone());
            program.writebacks[call.writebacks as usize][0].return_plan = replacement;
            assert_ne!(replacement, resume);
            assert_eq!(crate::vm::verify::verify(&program), Ok(()));
            replacement
        } else {
            assert_eq!(crate::vm::verify::verify(&program), Ok(()));
            resume
        };
        let (output, failure) = exercise(
            &program,
            &checked,
            2,
            false,
            staged(root, call.pc),
            |vm, root_site| {
                assert!(vm.step_instruction().expect("dispatch").is_none());
                assert_eq!(vm.frames.len(), 2);
                assert_eq!(vm.frames[0].plan, resume);
                let base = vm.frames[0].base;
                vm.set_reg(
                    base,
                    slot,
                    Value::List(WzList::from_values(std::iter::empty())),
                );
                while !(vm.frames.len() == 1 && vm.frames[0].deferred.is_some()) {
                    vm.step()
                        .expect("the callee returns and the delivery starts");
                }
                assert_eq!(vm.frames[0].plan, return_plan);
                assert!(vm.frames[0].taken.is_empty());
                vm.run_scheduled(root_site)
                    .expect_err("the host-invalidated writeback fails")
            },
        );
        assert_eq!(failure.cause, FailureCause::Panic);
        assert!(failure.message.contains("out of bounds"), "{failure:?}");
        assert_eq!(
            failure.suppressed.len(),
            if replaced { 2 } else { 3 },
            "{failure:?}"
        );
        for cleanup in &failure.suppressed[..2] {
            assert_eq!(limit(cleanup, 2, 3).callee.name, "helper");
        }
        if !replaced {
            assert_eq!(failure.suppressed[2].cause, FailureCause::Panic);
            assert_eq!(failure.suppressed[2].message, "invalid list vacancy");
        }
        assert_eq!(output, "closed argument\nclosed result\n");
    }
    for &native in backends() {
        let (output, result) = run(RETURN_DELIVERY, 3, "main", native);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            output,
            "after delivery\nclosed result\nhelper body\nclosed argument\nhelper body\n"
        );
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn cancellation_at_an_inserted_release_runs_the_realigned_plan() {
    for (source, after_call, normal) in [
        (
            RELEASE_CANCELLATION[0],
            true,
            "closed value\ndescribed\nclosed outer\n",
        ),
        (
            RELEASE_CANCELLATION[1],
            false,
            "hello wizzy\nafter\nclosed outer\n",
        ),
    ] {
        let (_, checked, program) = compile(source);
        let root = program.fns[named(&checked, "main").0 as usize];
        let body = program.body(root);
        let (staged_at, release, expected) = if after_call {
            let call = body
                .code
                .iter()
                .position(|op| matches!(op, Op::Call(_, Callee::Value(_), _, _, _)))
                .expect("the function value is called");
            assert!(matches!(body.code[call + 1], Op::Release(_)));
            assert!(matches!(
                kind(&program, body.unwind[call + 1]),
                PlanKind::Scope
            ));
            let pending = body.unwind[call];
            let resume = resume_plan(&program.cleanups, pending);
            assert_ne!(slots(&program, pending), slots(&program, resume));
            (call, call + 1, resume)
        } else {
            let seat = (2..body.code.len())
                .find(|&pc| {
                    matches!(
                        body.code[pc],
                        Op::Assign(
                            _,
                            Operand {
                                mode: OperandMode::Move,
                                ..
                            }
                        )
                    ) && matches!(body.code[pc - 1], Op::Release(_))
                        && matches!(body.code[pc - 2], Op::Release(_))
                        && matches!(
                            kind(&program, body.unwind[pc]),
                            PlanKind::PendingCall { .. }
                        )
                })
                .expect("two releases precede a pending seat");
            (seat - 2, seat - 2, body.unwind[seat])
        };
        assert_eq!(body.unwind[release], expected);
        assert_eq!(slots(&program, expected), [0]);
        let (output, failure) = exercise(
            &program,
            &checked,
            3,
            false,
            staged(root, staged_at),
            |vm, root_site| {
                while !(vm.frames.len() == 1 && vm.frames[0].pc == release) {
                    vm.step_instruction().expect("the value call returns");
                }
                vm.cancel_task(TaskKey::ROOT);
                vm.fuel = 0;
                let failure = vm
                    .step_instruction()
                    .expect_err("the release's checkpoint cancels");
                assert_eq!(failure.cause, FailureCause::Cancellation);
                assert_eq!(vm.frames[0].pc, release);
                assert_eq!(vm.frames[0].plan, expected);
                unwind(vm, root_site, failure)
            },
        );
        assert!(failure.suppressed.is_empty());
        assert_eq!(
            output,
            if after_call {
                "closed value\nclosed outer\n"
            } else {
                "closed outer\n"
            }
        );
        for &native in backends() {
            let (output, result) = run(source, 3, "main", native);
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(output, normal);
        }
    }
}

/// The pcs of `root`'s calls to `callee`, in code order.
#[cfg(not(target_family = "wasm"))]
fn call_sites(program: &Program, checked: &Checked, root: BodyId, callee: &str) -> Vec<usize> {
    let id = named(checked, callee);
    program
        .body(root)
        .code
        .iter()
        .enumerate()
        .filter_map(|(pc, op)| {
            matches!(op, Op::Call(_, Callee::Fn(target), ..) if *target == id).then_some(pc)
        })
        .collect()
}

/// Stages `reentered(argument)` at `first`, the call its native region
/// follows, and lets the VM alone run that call, so the next step enters
/// native code at the instruction after it, with `held` still owned in register 1.
#[cfg(not(target_family = "wasm"))]
fn reenter<R>(
    program: &Program,
    checked: &Checked,
    root: BodyId,
    first: usize,
    argument: i64,
    body: impl FnOnce(&mut Vm<'_>, Site) -> R,
) -> (String, R) {
    let native = crate::native::NativeProgram::compile(program).expect("native compilation");
    assert!(native.supports_region(root, first + 1));
    let entry = resume_plan(&program.cleanups, program.body(root).unwind[first + 1]);
    assert_eq!(slots(program, entry), [1]);
    exercise(
        program,
        checked,
        3,
        true,
        Staged {
            root,
            args: vec![Value::Int(argument)],
            pc: first,
        },
        |vm, root_site| {
            let native = vm.native.take();
            while !(vm.frames.len() == 1 && vm.frames[0].pc == first + 1) {
                vm.step_instruction().expect("the call returns on the VM");
            }
            vm.native = native;
            body(vm, root_site)
        },
    )
}

#[cfg(not(target_family = "wasm"))]
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_native_trap_hands_the_frames_back_with_their_resume_plans() {
    for (source, chain, normal) in [
        (NATIVE_TRAP[0], vec!["divide"], "7\nclosed held\n"),
        (NATIVE_TRAP[1], vec!["relay", "divide"], "8\nclosed held\n"),
    ] {
        let (_, checked, program) = compile(source);
        let native = crate::native::NativeProgram::compile(&program).expect("native compilation");
        let root = program.fns[named(&checked, "trapping").0 as usize];
        let call = call(&program, &checked, root, chain[0]);
        for callee in &chain {
            assert!(native.supports(program.fns[named(&checked, callee).0 as usize]));
        }
        let (output, failure) = exercise(
            &program,
            &checked,
            3,
            true,
            staged(root, call.pc),
            |vm, root_site| {
                let fuel = vm.fuel;
                assert_eq!(vm.task(0).depth.active(), 1);
                let mut steps = 0;
                let failure = loop {
                    steps += 1;
                    match vm.step_instruction() {
                        Ok(_) => assert!(steps < chain.len(), "the trap reaches the VM"),
                        Err(failure) => break failure,
                    }
                };
                assert_eq!(failure.cause, FailureCause::Panic);
                assert_eq!(failure.message, "division by zero");
                assert!(failure.suppressed.is_empty());
                assert_eq!(vm.fuel, fuel - chain.len() as u32);
                assert_eq!(vm.task(0).depth.active(), chain.len() as u32 + 1);
                assert_eq!(vm.frames.len(), chain.len() + 1);
                let bodies = std::iter::once(root)
                    .chain(
                        chain
                            .iter()
                            .map(|name| program.fns[named(&checked, name).0 as usize]),
                    )
                    .collect::<Vec<_>>();
                assert_eq!(
                    vm.frames.iter().map(|frame| frame.body).collect::<Vec<_>>(),
                    bodies
                );
                assert!(vm.frames.iter().all(|frame| {
                    !frame.native_resident && matches!(frame.ownership, CallOwnership::Guest(_))
                }));
                for (index, pair) in bodies.windows(2).enumerate() {
                    let original = call_sites(&program, &checked, pair[0], chain[index]);
                    assert_eq!(original.len(), 1);
                    let pc = original[0];
                    let parent = &vm.frames[index];
                    let child = &vm.frames[index + 1];
                    assert_eq!(parent.pc, pc + 1);
                    assert_eq!(child.caller_base, parent.base);
                    assert_eq!(child.call_site.module, program.body(parent.body).module);
                    assert_eq!(child.call_site.span, program.body(parent.body).spans[pc]);
                    let Op::Call(dst, _, _, _, writebacks) = program.body(parent.body).code[pc]
                    else {
                        panic!("the retained caller instruction is its original call")
                    };
                    assert_eq!(child.dst, dst);
                    assert_eq!(child.writebacks, writebacks);
                }
                assert_eq!(
                    vm.frames[0].plan,
                    resume_plan(&program.cleanups, program.body(root).unwind[call.pc])
                );
                assert_eq!(slots(&program, vm.frames[0].plan), [0]);
                for frame in &vm.frames[1..chain.len()] {
                    let call = program.body(frame.body).unwind[frame.pc - 1];
                    assert!(matches!(kind(&program, call), PlanKind::PendingCall { .. }));
                    assert_eq!(frame.plan, resume_plan(&program.cleanups, call));
                }
                let active = vm.frames.last().expect("the trapping frame");
                assert!(matches!(
                    program.body(active.body).code[active.pc],
                    Op::DivInt(..)
                ));
                assert_eq!(active.plan, program.body(active.body).unwind[active.pc]);
                assert_eq!(failure.module, program.body(active.body).module);
                assert_eq!(failure.span, program.body(active.body).spans[active.pc]);
                unwind(vm, root_site, failure)
            },
        );
        assert_eq!(stack(&failure), chain);
        assert_eq!(output, "closed held\n");
        let mut expected = vec!["trapping"];
        expected.extend(&chain);
        for &use_native in backends() {
            let (output, result) = run(source, 3, "trapping", use_native);
            let failure = result.expect_err("the division traps");
            assert_eq!(failure.cause, FailureCause::Panic);
            assert_eq!(stack(&failure), expected);
            assert_eq!(output, "closed held\n");
            let (output, result) = run(source, 3, "main", use_native);
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(output, normal);
        }
    }

    // Entry and handback both retain the physical owner across the native region.
    let (_, checked, program) = compile(NATIVE_TRAP[0]);
    let root = program.fns[named(&checked, "reentered").0 as usize];
    let [first] = call_sites(&program, &checked, root, "divide")[..] else {
        panic!("the region follows one call to divide")
    };
    let (output, failure) = reenter(&program, &checked, root, first, 0, |vm, root_site| {
        let failure = vm
            .step_instruction()
            .expect_err("the root divides by zero inside native code");
        assert_eq!(failure.message, "division by zero");
        assert_eq!(vm.frames.len(), 1);
        let frame = &vm.frames[0];
        assert!(!frame.native_resident);
        assert!(matches!(program.body(root).code[frame.pc], Op::DivInt(..)));
        assert_eq!(frame.plan, program.body(root).unwind[frame.pc]);
        assert_eq!(slots(&program, frame.plan), [1]);
        unwind(vm, root_site, failure)
    });
    assert_eq!(failure.cause, FailureCause::Panic);
    assert!(stack(&failure).is_empty());
    assert_eq!(output, "closed held\n");
    let (output, result) = reenter(&program, &checked, root, first, 1, |vm, root_site| {
        vm.run_scheduled(root_site)
    });
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(output, "7\nclosed held\n");
}

#[cfg(not(target_family = "wasm"))]
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_native_resource_limit_hands_the_frames_back_with_their_resume_plans() {
    let (_, checked, program) = compile(NATIVE_LIMIT[0]);
    let native = crate::native::NativeProgram::compile(&program).expect("native compilation");
    let root = program.fns[named(&checked, "main").0 as usize];
    let call = call(&program, &checked, root, "countdown");
    assert!(native.supports_region(root, call.pc));
    assert!(native.supports(call.target));
    let (output, failure) = exercise(
        &program,
        &checked,
        3,
        true,
        staged(root, call.pc),
        |vm, root_site| {
            let failure = vm
                .step_instruction()
                .expect_err("the fourth entry exceeds three inside native code");
            limit(&failure, 3, 4);
            assert_eq!(vm.frames.len(), 4);
            assert!(vm.frames.iter().all(|frame| !frame.native_resident));
            assert_eq!(
                vm.frames[0].plan,
                resume_plan(&program.cleanups, program.body(root).unwind[call.pc])
            );
            assert_eq!(slots(&program, vm.frames[0].plan), [0]);
            for frame in &vm.frames[1..3] {
                assert_eq!(frame.body, call.target);
                let call = program.body(frame.body).unwind[frame.pc - 1];
                assert!(matches!(kind(&program, call), PlanKind::PendingCall { .. }));
                assert_eq!(frame.plan, resume_plan(&program.cleanups, call));
            }
            let refused = &vm.frames[3];
            assert!(matches!(refused.ownership, CallOwnership::Refused));
            assert_eq!(refused.entry_params, Some(1));
            unwind(vm, root_site, failure)
        },
    );
    assert_eq!(limit(&failure, 3, 4).callee.name, "countdown");
    assert_eq!(output, "closed held\n");
    for (source, trace, normal) in [
        (NATIVE_LIMIT[0], "closed held\n", "7\nclosed held\n"),
        (
            NATIVE_LIMIT[1],
            "closed inner\nclosed outer\n",
            "closed inner\n7\nclosed outer\n",
        ),
    ] {
        for &use_native in backends() {
            let (output, result) = run(source, 3, "main", use_native);
            let failure = result.expect_err("the fourth entry exceeds three");
            assert_eq!(limit(&failure, 3, 4).callee.name, "countdown");
            assert_eq!(output, trace);
            let (output, result) = run(source, 8, "main", use_native);
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(output, normal);
        }
    }

    // Entered after a call the VM ran, the root runs native code on the empty
    // plan of a `let` store; only the handback gives the root, retained as
    // the caller of the refused chain, the plan naming `held`.
    let root = program.fns[named(&checked, "reentered").0 as usize];
    let [first, second] = call_sites(&program, &checked, root, "countdown")[..] else {
        panic!("the region follows one call to countdown and makes another")
    };
    let (output, failure) = reenter(&program, &checked, root, first, 3, |vm, root_site| {
        let failure = vm
            .step_instruction()
            .expect_err("the fourth entry exceeds three inside native code");
        limit(&failure, 3, 4);
        assert_eq!(vm.frames.len(), 4);
        assert!(vm.frames.iter().all(|frame| !frame.native_resident));
        let held = resume_plan(&program.cleanups, program.body(root).unwind[second]);
        assert_eq!(vm.frames[0].plan, held);
        assert_eq!(slots(&program, held), [1]);
        unwind(vm, root_site, failure)
    });
    assert_eq!(limit(&failure, 3, 4).callee.name, "countdown");
    assert_eq!(output, "closed held\n");
    let (output, result) = reenter(&program, &checked, root, first, 1, |vm, root_site| {
        vm.run_scheduled(root_site)
    });
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(output, "14\nclosed held\n");
}

#[test]
fn builtin_failed_writeback_selects_the_declared_return_plan() {
    let source = r#"
resource Marker { name: String }
fn close(value: Marker) uses io {
    match value { Marker(name: name) => print("closed {name}") }
}
fn main() uses io {
    let held = Marker(name: "held")
    var values = [[1]]
    values[0].push(7)
    print("after delivery")
}
"#;
    for case in 0..3 {
        let replaced = case == 1;
        let (_, checked, mut program) = compile(source);
        let root = program.fns[named(&checked, "main").0 as usize];
        let (pc, writebacks) = program
            .body(root)
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, op)| match *op {
                Op::Call(_, Callee::Builtin(id), _, _, writebacks)
                    if program.builtins[id.0 as usize].kind
                        == crate::check::world::Builtin::ListPush =>
                {
                    Some((pc, writebacks))
                }
                _ => None,
            })
            .expect("one list push");
        let entry = program.writebacks[writebacks as usize][0];
        let Root::Local(slot) = entry.source.place.root else {
            panic!("local list")
        };
        let resume = resume_plan(&program.cleanups, program.body(root).unwind[pc]);
        assert_ne!(resume, 0);
        let expected = if replaced {
            program.writebacks[writebacks as usize][0].return_plan = 0;
            0
        } else if case == 2 {
            let replacement = u32::try_from(program.cleanups.len()).unwrap();
            program
                .cleanups
                .push(program.cleanups[entry.return_plan as usize].clone());
            program.writebacks[writebacks as usize][0].return_plan = replacement;
            assert_ne!(replacement, entry.return_plan);
            replacement
        } else {
            entry.return_plan
        };
        if replaced {
            let error = crate::vm::verify::verify(&program)
                .expect_err("empty return plan omits held caller resource");
            assert_eq!(
                error,
                crate::interp::ExecutionError::InvalidBytecode {
                    body: Some(root.0),
                    pc: Some(pc as u32),
                    invariant: "cleanup claims equal independently derived linear ownership",
                }
            );
        } else {
            assert_eq!(crate::vm::verify::verify(&program), Ok(()));
        }
        let (output, failure) = exercise(
            &program,
            &checked,
            3,
            false,
            staged(root, pc),
            |vm, root_site| {
                let base = vm.frames[0].base;
                let Op::Call(dst, callee, start, count, _) = program.body(root).code[pc] else {
                    unreachable!()
                };
                let site = Site {
                    module: program.body(root).module,
                    span: program.body(root).spans[pc],
                };
                let mut target = vm.take_root(0, entry.source.place.root);
                let taken = vm
                    .take_projected(
                        &mut target,
                        &program.paths[entry.source.place.path as usize],
                        base,
                        site,
                    )
                    .expect("argument transfer");
                vm.write_root(entry.source.place.root, target);
                vm.set_reg(base, start + entry.param, taken);
                vm.set_reg(
                    base,
                    slot,
                    Value::List(WzList::from_values(std::iter::empty())),
                );
                vm.frames[0].plan = resume;
                let step = vm.call(
                    0,
                    base,
                    Invocation {
                        dst,
                        callee,
                        start,
                        count,
                        writebacks,
                        copy: false,
                    },
                    site,
                    CallAdmission::Guest,
                );
                assert_eq!(vm.frames[0].plan, expected);
                match step {
                    Err(failure) => unwind(vm, root_site, failure),
                    Ok(_) => vm
                        .run_scheduled(root_site)
                        .expect_err("invalidated builtin destination"),
                }
            },
        );
        assert!(failure.message.contains("out of bounds"), "{failure:?}");
        assert_eq!(output, if replaced { "" } else { "closed held\n" });
    }
    let (output, result) = run(source, 3, "main", false);
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(output, "after delivery\nclosed held\n");
}

#[test]
fn cleanup_dispatch_keeps_pending_owners_until_the_continuation_takes_them() {
    let source = r#"
resource Ledger { name: String }
fn close(value: Ledger) uses io { match value { Ledger(name: name) => print("closed {name}") } }
fn main() uses io {
 let outer = Ledger(name: "outer")
 { let inner = Ledger(name: "inner") }
 print("after")
}

"#;
    for (pending, before, after) in [
        (
            false,
            "closed inner\nclosed outer\n",
            "closed inner\nclosed outer\n",
        ),
        (
            true,
            "closed pending\nclosed inner\nclosed outer\n",
            "closed inner\nclosed pending\nclosed outer\n",
        ),
    ] {
        let source = if pending {
            source.replace(
                "{ let inner = Ledger(name: \"inner\") }",
                "let _ = { let inner = Ledger(name: \"inner\")\n Ledger(name: \"pending\") }",
            )
        } else {
            source.to_owned()
        };
        let (_, checked, program) = compile(&source);
        let root = program.fns[named(&checked, "main").0 as usize];
        let body = program.body(root);
        let pc = body
            .code
            .iter()
            .position(|op| matches!(op, Op::Cleanup(..)))
            .unwrap();
        let PlanKind::PendingCall { resume } = kind(&program, body.unwind[pc]) else {
            panic!("cleanup predispatch owners")
        };
        let Op::Cleanup(_, cleanup) = body.code[pc] else {
            unreachable!()
        };
        let owned = slots(&program, cleanup);
        assert!(!owned.is_empty());
        assert!(
            owned
                .iter()
                .all(|slot| slots(&program, body.unwind[pc]).contains(slot))
        );
        assert!(
            owned
                .iter()
                .all(|slot| !slots(&program, resume).contains(slot))
        );
        for dispatch in [false, true] {
            let (output, failure) = exercise(
                &program,
                &checked,
                32,
                false,
                staged(root, pc),
                |vm, root_site| {
                    if dispatch {
                        vm.step_instruction()
                            .expect("cleanup publishes its continuation");
                        assert_eq!(vm.frames[0].plan, resume);
                        assert!(vm.frames[0].cleanup.is_some());
                    }
                    vm.cancel_task(TaskKey::ROOT);
                    if dispatch {
                        for _ in 0..1000 {
                            if vm.frames[0].cleanup.is_none() {
                                break;
                            }
                            vm.fuel = FUEL;
                            vm.step_instruction()
                                .expect("cleanup shields the pending cancellation");
                        }
                        assert!(vm.frames[0].cleanup.is_none());
                    }
                    vm.fuel = 0;
                    let failure = vm
                        .step_instruction()
                        .expect_err("termination is observed around cleanup");
                    unwind(vm, root_site, failure)
                },
            );
            assert_eq!(failure.cause, FailureCause::Cancellation);
            assert_eq!(
                output,
                if dispatch { after } else { before },
                "dispatch={dispatch}, pending={pending}"
            );
        }
    }
}

#[test]
fn binding_a_call_result_keeps_restored_inout_owners_before_store() {
    let source = r#"
resource Ledger { name: String }
fn close(value: Ledger) uses io { match value { Ledger(name: name) => print("closed {name}") } }
fn give(value: inout Ledger) -> Ledger uses io {
 print("entered")
 Ledger(name: "pending")
}
fn main() uses io {
 let outer = Ledger(name: "outer")
 var first = Ledger(name: "first")
 let _ = give(&first)
}
"#;
    let (_, checked, program) = compile(source);
    let root = program.fns[named(&checked, "main").0 as usize];
    let call = call(&program, &checked, root, "give");
    let (output, failure) = exercise(
        &program,
        &checked,
        32,
        false,
        staged(root, call.pc),
        |vm, root_site| {
            for _ in 0..1000 {
                if vm.frames.len() == 1 && vm.frames[0].pc == call.pc + 1 {
                    break;
                }
                vm.step_instruction()
                    .expect("the call restores its inout value");
            }
            assert_eq!(vm.frames.len(), 1);
            assert_eq!(vm.frames[0].pc, call.pc + 1);
            vm.cancel_task(TaskKey::ROOT);
            vm.fuel = 0;
            let failure = vm
                .step_instruction()
                .expect_err("the binder preoperation checkpoint cancels");
            unwind(vm, root_site, failure)
        },
    );
    assert_eq!(failure.cause, FailureCause::Cancellation);
    assert_eq!(
        output,
        "entered\nclosed pending\nclosed first\nclosed outer\n"
    );
}

#[test]
fn parameter_binding_prefix_cancellation_preserves_order_and_single_owners() {
    let source = r#"
resource Token { n: Int }
fn close(token: Token) uses io { match token { Token(n: n) => print("closed {n}") } }
fn consume((left, right): (Token, Token)) uses io {
 print("entered")
 close(left)
 close(right)
}
fn main() uses io {
 let outer = Token(n: 3)
 consume((Token(n: 1), Token(n: 2)))
}
"#;
    let (_, checked, program) = compile(source);
    let root = program.fns[named(&checked, "main").0 as usize];
    let call = call(&program, &checked, root, "consume");
    for (pc, expected) in [
        (0, "closed 2\nclosed 1\nclosed 3\n"),
        (1, "closed 1\nclosed 2\nclosed 3\n"),
        (2, "closed 1\nclosed 2\nclosed 3\n"),
        (3, "closed 2\nclosed 1\nclosed 3\n"),
        (4, "closed 2\nclosed 1\nclosed 3\n"),
    ] {
        let (output, failure) = exercise(
            &program,
            &checked,
            64,
            false,
            staged(root, call.pc),
            |vm, root_site| {
                vm.step_instruction().expect("enter the parameter window");
                for _ in 0..100 {
                    if vm.frames.last().unwrap().pc == pc {
                        break;
                    }
                    vm.step_instruction()
                        .expect("the parameter prefix transfers an owner");
                }
                assert_eq!(vm.frames.last().unwrap().body, call.target);
                assert_eq!(vm.frames.last().unwrap().pc, pc);
                vm.cancel_task(TaskKey::ROOT);
                vm.fuel = 0;
                let failure = vm
                    .step_instruction()
                    .expect_err("the parameter prefix checkpoint cancels");
                unwind(vm, root_site, failure)
            },
        );
        assert_eq!(failure.cause, FailureCause::Cancellation);
        assert_eq!(output, expected, "parameter prefix pc{pc}");
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn cancellation_before_native_reentry_keeps_the_physical_owner() {
    let (_, checked, program) = compile(NATIVE_TRAP[0]);
    let root = program.fns[named(&checked, "reentered").0 as usize];
    let [first] = call_sites(&program, &checked, root, "divide")[..] else {
        panic!("the region follows one call")
    };
    let (output, failure) = reenter(&program, &checked, root, first, 1, |vm, site| {
        vm.cancel_task(TaskKey::ROOT);
        vm.fuel = 0;
        let failure = vm
            .step_instruction()
            .expect_err("cancel before native admission");
        unwind(vm, site, failure)
    });
    assert_eq!(failure.cause, FailureCause::Cancellation);
    assert!(failure.suppressed.is_empty());
    assert_eq!(output, "closed held\n");
}

#[test]
fn exhaustive_match_fallback_is_terminal_and_cleans_the_unselected_owner() {
    let source = r#"
resource Token { n: Int }
fn close(t: Token) uses io { match t { Token(n: n) => print("closed {n}") } }
fn main() uses io {
 let outer = Token(n: 2)
 let item = Some(Token(n: 1))
 match item { Some(token) => close(token), None => () }
}
"#;
    let (_, checked, mut program) = compile(source);
    for &native in backends() {
        let (output, result) = run(source, 64, "main", native);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "closed 1\nclosed 2\n");
    }
    let root = program.fns[named(&checked, "main").0 as usize];
    let mut changed = 0;
    for op in &mut program.bodies[root.0 as usize].code {
        if let Op::IsVariant(dst, ..) = *op {
            *op = Op::Bool(dst, false);
            changed += 1;
        }
    }
    assert_eq!(changed, 2);
    crate::vm::verify::verify(&program)
        .expect("the fallback has a valid physical ownership boundary");
    let (output, result) = exercise(
        &program,
        &checked,
        64,
        false,
        staged(root, 0),
        |vm, site| vm.run_scheduled(site),
    );
    let failure = result.expect_err("a malformed variant cannot fabricate a result");
    assert_eq!(
        failure.message,
        "no matching arm survived exhaustive checking"
    );
    assert!(failure.suppressed.is_empty());
    assert_eq!(output, "closed 1\nclosed 2\n");
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn try_transfers_the_actual_success_payload_and_propagates_linear_errors() {
    let source = r#"
resource Token { n: Int }
fn close(t: Token) uses io { match t { Token(n: n) => print("closed {n}") } }
fn make(ok: Bool) -> Result<Token, Token> {
 if ok { Ok(Token(n: 1)) } else { Err(Token(n: 2)) }
}
fn select(ok: Bool) -> Result<Int, Token> uses io {
 let token = try make(ok)
 close(token)
 Ok(7)
}
fn scalar(ok: Bool) -> Result<Int, Token> {
 let n = try if ok { Ok(9) } else { Err(Token(n: 3)) }
 Ok(n)
}
fn main() uses io {
 match select(true) { Ok(n) => print("{n}"), Err(t) => close(t) }
 match select(false) { Ok(n) => print("{n}"), Err(t) => close(t) }
 match scalar(true) { Ok(n) => print("{n}"), Err(t) => close(t) }
 match scalar(false) { Ok(n) => print("{n}"), Err(t) => close(t) }
}
"#;
    let (_, checked, program) = compile(source);
    for (name, mode, class) in [
        ("select", OperandMode::Move, OwnershipClass::Linear),
        ("scalar", OperandMode::Copy, OwnershipClass::None),
    ] {
        let body = program.body(program.fns[named(&checked, name).0 as usize]);
        assert!(body.code.iter().enumerate().any(|(pc, op)| matches!(op,
            Op::Load(_, Operand { place, mode: actual }) if *actual == mode
                && program.paths[place.path as usize] == [Proj::Field(0)]
                && body.result_ownership[pc] == class)));
    }
    for &native in backends() {
        let (output, result) = run(source, 64, "main", native);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "closed 1\n7\nclosed 2\n9\nclosed 3\n");
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn inserted_release_keeps_restored_destinations_and_a_published_result() {
    for (partial, restores) in [(false, false), (false, true), (true, true)] {
        for close_fails in [false, true] {
            let declaration = if partial {
                "var old = old_holder()"
            } else {
                "var old = Token(n: 1)"
            };
            let destination = if partial { "old.item" } else { "old" };
            let invocation = if restores {
                format!("let result = produce(label)\n update(&{destination}, label)")
            } else {
                "let render = produce\n let result = render(label)".into()
            };
            let trace = if restores {
                "closed 2\nclosed 11\nclosed 3\n"
            } else {
                "closed 2\nclosed 1\nclosed 3\n"
            };
            let source = format!(
                r#"
resource Token {{ n: Int }}
struct Holder {{ item: Token }}
fn old_holder() -> Holder {{ Holder(item: Token(n: 1)) }}
fn close(token: Token) uses io {{
 match token {{ Token(n: n) => {{
  print("closed {{n}}")
  if {close_fails} && n == 2 {{ let _ = 1 / 0 }}
 }} }}
}}
fn produce(label: String) -> Token {{
 let _ = label
 Token(n: 2)
}}
fn update(old: inout Token, label: String) uses io {{
 let _ = label
 old.n += 10
}}
fn main() uses io {{
 let outer = Token(n: 3)
 {declaration}
 let label = "text"
 {invocation}
 print("after")
}}
"#
            );
            let (_, checked, program) = compile(&source);
            let root = program.fns[named(&checked, "main").0 as usize];
            let body = program.body(root);
            let call = body
                .code
                .iter()
                .position(|op| match (op, restores) {
                    (Op::Call(_, Callee::Fn(function), _, _, _), true) => {
                        *function == named(&checked, "update")
                    }
                    (Op::Call(_, Callee::Value(_), _, _, _), false) => true,
                    _ => false,
                })
                .expect("the resource-producing function is called");
            let release = call + 1;
            assert!(
                matches!(body.code[release], Op::Release(_)),
                "partial={partial}, restores={restores}, close_fails={close_fails}: {:#?}",
                body.code
            );
            let next = (release..body.code.len())
                .find(|&pc| !matches!(body.code[pc], Op::Release(_)))
                .unwrap();
            let expected = body.unwind[next];
            assert_eq!(body.unwind[release], expected);
            assert_eq!(slots(&program, expected).len(), 3);
            assert_ne!(expected, resume_plan(&program.cleanups, body.unwind[call]));
            for &native in backends() {
                let (output, result) = run(&source, 6, "main", native);
                assert_eq!(result.is_err(), close_fails, "{result:?}");
                assert_eq!(output, format!("after\n{trace}"));
                for cancel in [false, true] {
                    let (output, result) = exercise(
                        &program,
                        &checked,
                        6,
                        native,
                        staged(root, 0),
                        |vm, root_site| {
                            let mut steps = 0;
                            while !(vm.frames.len() == 1 && vm.frames[0].pc == release) {
                                steps += 1;
                                assert!(steps < 1000, "the call must return at its continuation");
                                vm.fuel = 1;
                                vm.step_instruction()
                                    .expect("the call returns successfully");
                            }
                            vm.fuel = 0;
                            assert!(
                                vm.step_instruction()
                                    .expect("fuel exhaustion yields")
                                    .is_none()
                            );
                            assert_eq!(vm.frames[0].pc, release);
                            assert_eq!(vm.frames[0].plan, expected);
                            if !cancel {
                                return vm.run_scheduled(root_site);
                            }
                            vm.cancel_task(TaskKey::ROOT);
                            vm.fuel = 0;
                            let failure = vm.step_instruction().expect_err("cancel at the release");
                            assert_eq!(failure.cause, FailureCause::Cancellation);
                            assert_eq!(vm.frames[0].pc, release);
                            assert_eq!(vm.frames[0].plan, expected);
                            Err(unwind(vm, root_site, failure))
                        },
                    );
                    assert_eq!(result.is_err(), cancel || close_fails);
                    assert_eq!(
                        output,
                        if cancel {
                            trace.into()
                        } else {
                            format!("after\n{trace}")
                        }
                    );
                    if cancel {
                        let failure = result.expect_err("cancellation remains primary");
                        assert_eq!(failure.suppressed.len(), usize::from(close_fails));
                        if close_fails {
                            assert!(failure.suppressed[0].message.contains("division by zero"));
                        }
                    } else if close_fails {
                        let failure =
                            result.expect_err("ordinary close failure escapes after resume");
                        assert!(failure.message.contains("division by zero"));
                        assert!(failure.suppressed.is_empty());
                    }
                }
            }
        }
    }
}

#[test]
#[cfg(not(target_family = "wasm"))]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_native_return_publishes_the_inserted_release_continuation() {
    let source = r#"
resource Token { n: Int }
fn close(token: Token) uses io {
 match token { Token(n: n) => print("closed {n}") }
}
fn scalar(value: Int) -> Int { value + 1 }
fn main() uses io {
 let outer = Token(n: 3)
 let old = Token(n: 1)
 let result = Token(n: 2)
 let render = scalar
 let answer = render(7)
 print("{answer}")
}
"#;
    let (_, checked, program) = compile(source);
    let root = program.fns[named(&checked, "main").0 as usize];
    let info = program.body(root);
    let call = info
        .code
        .iter()
        .position(|op| matches!(op, Op::Call(_, Callee::Value(_), _, _, _)))
        .unwrap();
    let release = call + 1;
    assert!(matches!(info.code[release], Op::Release(_)));
    let next = (release..info.code.len())
        .find(|&pc| !matches!(info.code[pc], Op::Release(_)))
        .unwrap();
    let expected = info.unwind[next];
    assert_eq!(info.unwind[release], expected);
    assert_eq!(slots(&program, expected).len(), 3);
    for cancel in [false, true] {
        let (output, ()) = exercise(
            &program,
            &checked,
            6,
            true,
            Staged {
                root,
                args: vec![],
                pc: 0,
            },
            |vm, site| {
                let native = vm.native.take();
                for _ in 0..1000 {
                    if vm.frames.len() == 1 && vm.frames[0].pc == call {
                        break;
                    }
                    vm.fuel = 1;
                    assert!(vm.step_instruction().unwrap().is_none());
                }
                assert_eq!(vm.frames.len(), 1);
                assert_eq!(vm.frames[0].pc, call);
                vm.fuel = 1000;
                assert!(vm.step_instruction().unwrap().is_none());
                assert_eq!(vm.frames.len(), 2);
                vm.native = native;
                crate::native::reset_transitions();
                vm.fuel = 1000;
                assert!(matches!(vm.step_instruction().unwrap(), Some(Value::Unit)));
                let transitions = crate::native::transitions();
                assert!(transitions.region_starts > 0);
                assert_eq!(transitions.vm_fallbacks, 0);
                assert_eq!(transitions.exports, 0);
                assert_eq!(vm.frames.len(), 1);
                assert_eq!(vm.frames[0].body, root);
                assert_eq!(vm.frames[0].pc, release);
                vm.fuel = 0;
                if cancel {
                    vm.cancel_task(TaskKey::ROOT);
                }
                if cancel {
                    let failure = vm.step_instruction().unwrap_err();
                    assert_eq!(failure.cause, FailureCause::Cancellation);
                    assert_eq!(vm.frames[0].plan, expected);
                    assert!(unwind(vm, site, failure).suppressed.is_empty());
                } else {
                    assert!(vm.step_instruction().unwrap().is_none());
                    assert_eq!(vm.frames[0].pc, release);
                    assert_eq!(vm.frames[0].plan, expected);
                    vm.run_scheduled(site).unwrap();
                }
            },
        );
        assert_eq!(
            output,
            if cancel {
                "closed 2\nclosed 1\nclosed 3\n"
            } else {
                "8\nclosed 2\nclosed 1\nclosed 3\n"
            }
        );
    }
}

#[test]
#[cfg(not(target_family = "wasm"))]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_recursive_direct_frame_exports_its_terminal_panic_tail() {
    use crate::vm::code::{FailureOrigin, FailureProbePhase, FailureSiteKind};
    let source = r#"
resource Token { n: Int }
fn close(token: Token) uses io { match token { Token(n: n) => print("closed {n}") } }
fn dive(n: Int) -> Int {
 if n < 0 { n } else if n == 0 { panic("terminal tail") } else { dive(n - 1) }
}
fn main() uses io {
 let held = Token(n: 3)
 let answer = dive(3)
 print("{answer}")
}
"#;
    for &native in backends() {
        let (output, result) = run(&source.replace("dive(3)", "dive(-1)"), 6, "main", native);
        assert!(result.is_ok());
        assert_eq!(output, "-1\nclosed 3\n");
    }
    let (_, checked, mut program) = compile(source);
    let root = program.fns[named(&checked, "main").0 as usize];
    let sum = named(&checked, "dive");
    let sum_body = program.fns[sum.0 as usize];
    let body = &mut program.bodies[sum_body.0 as usize];
    let panic = body
        .code
        .iter()
        .position(|op| matches!(op, Op::Call(_, Callee::Builtin(_), _, _, _)))
        .expect("the literal panic call");
    let Op::Call(_, Callee::Builtin(builtin), message, 1, _) = body.code[panic] else {
        unreachable!()
    };
    assert_eq!(
        program.builtins[builtin.0 as usize].kind,
        crate::check::world::Builtin::Panic
    );
    let original = body
        .failure_metadata
        .as_ref()
        .expect("compiled origins")
        .clone();
    assert!(original.instructions[panic].iter().all(|probe| {
        original.sites[probe.site.0 as usize].kind != FailureSiteKind::ResourceLimit
    }));
    let probes: Vec<_> = original.instructions[panic]
        .iter()
        .enumerate()
        .filter(|(_, probe)| original.sites[probe.site.0 as usize].kind == FailureSiteKind::Panic)
        .collect();
    assert_eq!(probes.len(), 1);
    let (index, probe) = probes[0];
    assert_eq!(probe.phase, FailureProbePhase::Boundary);
    assert_eq!(
        original.sites[probe.site.0 as usize].origin,
        FailureOrigin::Source {
            module: body.module,
            span: body.spans[panic],
        }
    );
    body.code[panic] = Op::Panic(message);
    body.result_ownership[panic] = crate::vm::code::OwnershipClass::None;
    body.failure_metadata.as_mut().unwrap().instructions[panic][index].phase =
        FailureProbePhase::Signal;
    let mut expected = original;
    expected.instructions[panic][index].phase = FailureProbePhase::Signal;
    assert_eq!(body.failure_metadata.as_ref().unwrap(), &expected);
    crate::vm::verify::verify(&program)
        .expect("the equivalent terminal panic remains valid bytecode");
    let call = call(&program, &checked, root, "dive");
    let (output, failure) = exercise(&program, &checked, 12, true, staged(root, 0), |vm, site| {
        let native = vm.native.take();
        vm.fuel = 100_000;
        for _ in 0..10_000 {
            if vm.frames.len() == 1 && vm.frames[0].pc == call.pc {
                break;
            }
            vm.step_instruction().unwrap();
        }
        assert_eq!(vm.frames.len(), 1);
        assert_eq!(vm.frames[0].pc, call.pc);
        assert!(vm.step_instruction().unwrap().is_none());
        assert_eq!(vm.frames.len(), 2);
        let native = native.expect("a native program");
        assert!(native.supports_region(vm.frames[1].body, vm.frames[1].pc));
        vm.native = Some(native);
        crate::native::reset_transitions();
        vm.fuel = 100_000;
        assert!(vm.step_instruction().unwrap().is_none());
        let transitions = crate::native::transitions();
        assert!(transitions.region_starts > 0);
        assert_eq!(transitions.vm_fallbacks, 1);
        assert_eq!(transitions.exports, 1);
        assert_eq!(transitions.call_exits, 0);
        assert_eq!(transitions.yields, 0);
        assert_eq!(vm.frames.len(), 5);
        let active = vm.frames.last().unwrap();
        assert_eq!(active.body, sum_body);
        assert!(matches!(
            program.body(active.body).code[active.pc],
            Op::Str(..)
        ));
        vm.run_scheduled(site)
            .expect_err("the exported fallback panics")
    });
    assert!(failure.message == "terminal tail", "{}", failure.message);
    assert!(failure.suppressed.is_empty());
    assert_eq!(
        stack(&failure)
            .iter()
            .filter(|&&name| name == "dive")
            .count(),
        4
    );
    assert_eq!(output, "closed 3\n");
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn dictionary_dispatch_keeps_normal_and_abnormal_caller_ownership() {
    use crate::vm::code::DictionaryCallDecl;
    let (_, checked, mut program) = compile(CALLEE_FAILURE[0]);
    let failed = named(&checked, "fail");
    let succeeded = named(&checked, "succeed");
    let mut sites = Vec::new();
    for (body, code) in program.bodies.iter().enumerate() {
        for (pc, op) in code.code.iter().copied().enumerate() {
            if let Op::Call(dst, Callee::Fn(function), start, count, table) = op
                && (function == failed || function == succeeded)
            {
                sites.push((body, pc, dst, function, start, count, table));
            }
        }
    }
    assert_eq!(sites.len(), 2);
    let failing = program.fns[named(&checked, "failing").0 as usize];
    let main = program.fns[named(&checked, "main").0 as usize];
    let failed_pc = sites
        .iter()
        .find(|site| site.3 == failed)
        .expect("failure site")
        .1;
    for (body, pc, dst, function, start, count, table) in sites {
        let params = program
            .body(program.fns[function.0 as usize])
            .params
            .clone();
        let index = program.dictionary_calls.len() as u32;
        program
            .dictionary_calls
            .push(DictionaryCallDecl { function, params });
        program.bodies[body].code[pc] =
            Op::Call(dst, Callee::Dictionary(index), start, count, table);
    }
    assert_eq!(crate::vm::verify::verify(&program), Ok(()));
    for &native in backends() {
        let (output, result) = exercise(
            &program,
            &checked,
            64,
            native,
            staged(main, 0),
            |vm, site| vm.run_scheduled(site),
        );
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "entered\nclosed value\nafter\nclosed outer\n");
        let (output, result) = exercise(
            &program,
            &checked,
            64,
            native,
            staged(failing, 0),
            |vm, site| vm.run_scheduled(site),
        );
        let failure = result.expect_err("the dictionary callee panics");
        assert_eq!(failure.cause, FailureCause::Panic);
        assert_eq!(failure.message, "callee failed");
        assert!(failure.suppressed.is_empty());
        assert_eq!(output, "entered\nclosed value\nclosed outer\n");
        for transferred in [false, true] {
            let (output, failure) = exercise(
                &program,
                &checked,
                64,
                native,
                staged(failing, failed_pc),
                |vm, site| {
                    if transferred {
                        vm.step_instruction().expect("dictionary dispatch");
                        assert_eq!(vm.frames.len(), 2);
                        assert!(matches!(kind(&program, vm.frames[0].plan), PlanKind::Scope));
                    }
                    vm.cancel_task(TaskKey::ROOT);
                    vm.fuel = 0;
                    let failure = vm
                        .step_instruction()
                        .expect_err("the boundary checkpoint cancels");
                    unwind(vm, site, failure)
                },
            );
            assert_eq!(failure.cause, FailureCause::Cancellation);
            assert!(failure.suppressed.is_empty());
            assert_eq!(output, "closed value\nclosed outer\n");
        }
        let (output, result) = exercise(
            &program,
            &checked,
            1,
            native,
            staged(failing, failed_pc),
            |vm, site| vm.run_scheduled(site),
        );
        let failure = result.expect_err("dictionary guest entry exceeds the depth bound");
        limit(&failure, 1, 2);
        assert_eq!(output, "closed value\nclosed outer\n");
    }
}

#[test]
#[cfg(not(target_family = "wasm"))]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_scalar_dictionary_target_keeps_native_return_and_trap_handback() {
    use crate::vm::code::DictionaryCallDecl;
    let (_, checked, mut program) = compile(NATIVE_TRAP[0]);
    let divide = named(&checked, "divide");
    let mut sites = Vec::new();
    for (body, code) in program.bodies.iter().enumerate() {
        for (pc, op) in code.code.iter().copied().enumerate() {
            if let Op::Call(dst, Callee::Fn(function), start, count, table) = op
                && function == divide
            {
                sites.push((body, pc, dst, start, count, table));
            }
        }
    }
    assert_eq!(sites.len(), 3);
    let index = program.dictionary_calls.len() as u32;
    program.dictionary_calls.push(DictionaryCallDecl {
        function: divide,
        params: program.body(program.fns[divide.0 as usize]).params.clone(),
    });
    for (body, pc, dst, start, count, table) in sites {
        program.bodies[body].code[pc] =
            Op::Call(dst, Callee::Dictionary(index), start, count, table);
    }
    assert_eq!(crate::vm::verify::verify(&program), Ok(()));
    let native = crate::native::NativeProgram::compile(&program).expect("native compilation");
    let target = program.fns[divide.0 as usize];
    assert!(native.supports(target));
    for (name, expected, success) in [
        ("main", "7\nclosed held\n", true),
        ("trapping", "closed held\n", false),
    ] {
        let root = program.fns[named(&checked, name).0 as usize];
        native
            .require_native_hot_paths(&program, root)
            .expect("the original scalar call path remains native");
        crate::native::reset_transitions();
        let (output, result) =
            exercise(&program, &checked, 3, true, staged(root, 0), |vm, site| {
                vm.run_scheduled(site)
            });
        assert!(crate::native::transitions().region_starts > 0);
        assert_eq!(output, expected);
        assert_eq!(result.is_ok(), success, "{result:?}");
        if let Err(failure) = result {
            assert_eq!(failure.cause, FailureCause::Panic);
            assert_eq!(failure.message, "division by zero");
            assert!(failure.suppressed.is_empty());
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn nominal_resource_dictionary_inout_preserves_success_and_abnormal_ownership() {
    let source = include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/nominal_resource_dictionary_inout_preserves_success_and_abnormal_ownership-01.wzi"
    );
    let (_, checked, program) = compile(source);
    let main = program.fns[named(&checked, "main").0 as usize];
    let failing = program.fns[named(&checked, "failing").0 as usize];
    let invoke = program.fns[named(&checked, "invoke").0 as usize];
    for &native in backends() {
        let (output, result) = exercise(
            &program,
            &checked,
            64,
            native,
            staged(main, 0),
            |vm, site| vm.run_scheduled(site),
        );
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "scalar 2 2\ncounted 2 x!\nlinear 2 2\nclosed 2\n");
        for (name, suppressed) in [("failing", false), ("failing_close", true)] {
            let root = program.fns[named(&checked, name).0 as usize];
            let (output, result) = exercise(
                &program,
                &checked,
                64,
                native,
                staged(root, 0),
                |vm, site| vm.run_scheduled(site),
            );
            let failure = result.expect_err("the concrete implementation panics");
            assert_eq!(failure.cause, FailureCause::Panic);
            assert_eq!(failure.message, "advance failed");
            assert_eq!(failure.suppressed.len(), usize::from(suppressed));
            if suppressed {
                assert_eq!(failure.suppressed[0].message, "close failed");
            }
            assert_eq!(output, "closed 2\nclosed 9\n");
        }
        let (output, result) = exercise(
            &program,
            &checked,
            2,
            native,
            staged(failing, 0),
            |vm, site| vm.run_scheduled(site),
        );
        let failure = result.expect_err("concrete dictionary entry exceeds depth two");
        limit(&failure, 2, 3);
        assert_eq!(output, "closed 1\nclosed 9\n");
        for transferred in [false, true] {
            let (output, failure) = exercise(
                &program,
                &checked,
                64,
                native,
                staged(failing, 0),
                |vm, site| {
                    let mut reached = false;
                    for _ in 0..1000 {
                        let frame = vm.frames.last().expect("the live call chain");
                        if frame.body == invoke
                            && matches!(
                                program.body(invoke).code[frame.pc],
                                Op::Call(_, Callee::Dictionary(_), ..)
                            )
                        {
                            reached = true;
                            break;
                        }
                        vm.step_instruction()
                            .expect("reach actual generic dispatch");
                    }
                    assert!(reached, "actual Dictionary instruction reached");
                    if transferred {
                        vm.step_instruction().expect("actual dictionary dispatch");
                        assert_eq!(vm.frames.len(), 3);
                        assert_eq!(vm.frames.last().unwrap().pc, 0);
                    }
                    vm.cancel_task(TaskKey::ROOT);
                    vm.fuel = 0;
                    let failure = vm
                        .step_instruction()
                        .expect_err("cancel at dictionary boundary");
                    unwind(vm, site, failure)
                },
            );
            assert_eq!(failure.cause, FailureCause::Cancellation);
            assert!(failure.suppressed.is_empty());
            assert_eq!(output, "closed 1\nclosed 9\n");
        }
    }
}
