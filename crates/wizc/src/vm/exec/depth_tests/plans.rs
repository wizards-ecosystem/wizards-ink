//! Every plan transition of ADR-0147 on its abnormal exit, beside the same
//! program exiting normally.

use crate::vm::code::{Mode as OperandMode, Operand};

use super::cancellation::{call, stage_at};
use super::*;

const TAKEN_OWNER_TRAP: [&str; 2] = [
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/taken-owner-trap-01.wzi"
    ),
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/taken-owner-trap-02.wzi"
    ),
];
const CALLEE_FAILURE: [&str; 2] = [
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/callee-failure-after-dispatch-01.wzi"
    ),
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/callee-failure-after-dispatch-02.wzi"
    ),
];
const RELEASE_CANCELLATION: [&str; 2] = [
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/release-cancellation-01.wzi"
    ),
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/release-cancellation-02.wzi"
    ),
];
const NATIVE_TRAP: [&str; 2] = [
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/native-trap-handback-01.wzi"
    ),
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/native-trap-handback-02.wzi"
    ),
];
const NATIVE_LIMIT: [&str; 2] = [
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/native-limit-handback-01.wzi"
    ),
    include_str!(
        "../../../../tests/fixtures/embedded/programs/guest_depth_vm/native-limit-handback-02.wzi"
    ),
];
const DEFAULT_FAILURE: &str = include_str!(
    "../../../../tests/fixtures/embedded/programs/guest_depth_calls/default-panic-01.wzi"
);
const DEFAULT_SUCCESS: &str = include_str!(
    "../../../../tests/fixtures/embedded/programs/guest_depth_calls/default-explicit-success-01.wzi"
);

fn compile(source: &str) -> (Vec<ModuleData>, Checked, Program) {
    let (modules, checked) = load(source);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let program = crate::vm::compile(&checked, &units).expect("executable fixture");
    (modules, checked, program)
}

/// A root frame pushed with `args` and stepped on the VM alone to `pc`.
struct Staged {
    root: BodyId,
    args: Vec<Value>,
    pc: usize,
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
fn a_trap_at_a_pending_call_closes_its_taken_owners_before_its_plan() {
    for (source, callee, taken, returns, trace, normal) in [
        (
            TAKEN_OWNER_TRAP[0],
            "pair",
            0,
            &[2, 1, 0][..],
            "closed first\nclosed outer\n",
            "entered\nafter\nclosed second\nclosed first\nclosed outer\n",
        ),
        (
            TAKEN_OWNER_TRAP[1],
            "triple",
            1,
            &[8, 2, 1, 0][..],
            "closed first\nclosed value\nclosed outer\n",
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
        let writebacks = &program.writebacks[call.writebacks as usize];
        assert_eq!(writebacks.len(), 2);
        // Step 1 keeps the checker's plan at each place span byte for byte;
        // `triple`'s names the seated `value` temporary as well.
        let tables = checked.tables(program.body(root).module);
        for writeback in writebacks {
            let place = tables.unwind_drops[&writeback.span]
                .iter()
                .map(|drop| CleanupDrop {
                    slot: drop.slot,
                    moved: drop.moved.clone(),
                })
                .collect();
            assert_eq!(
                program.cleanups[writeback.return_plan as usize],
                CleanupPlan {
                    vacancies: Vec::new(),
                    entries: place,
                    kind: PlanKind::Scope,
                }
            );
            assert_eq!(slots(&program, writeback.return_plan), returns);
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
                let failure = vm
                    .step_instruction()
                    .expect_err("taking the second place traps after the first was taken");
                assert!(failure.message.contains("out of bounds"), "{failure:?}");
                assert_eq!(vm.frames.len(), 1);
                let frame = &vm.frames[0];
                assert_eq!(frame.plan, program.body(root).unwind[call.pc]);
                assert!(matches!(
                    kind(&program, frame.plan),
                    PlanKind::PendingCall { .. }
                ));
                assert_eq!(frame.taken, vec![call.start + taken]);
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
    // This fixture's place plan is the call's resume plan, so the second run
    // names entry zero as the return plan to observe the switch itself.
    for replaced in [false, true] {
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
            assert_eq!(crate::vm::verify::verify(&program), Ok(()));
            assert_ne!(resume, 0);
            0
        } else {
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
        assert_eq!(failure.suppressed.len(), 2);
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
/// native code at the instruction after it: a `let` store, which names no
/// plan while `held` is live in register 1, after the parameter.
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
    assert!(slots(program, entry).is_empty());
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
                // The native region runs the rest of the chain in one step.
                let mut steps = 0;
                let failure = loop {
                    steps += 1;
                    match vm.step_instruction() {
                        Ok(_) => assert!(steps < chain.len(), "the trap reaches the VM"),
                        Err(failure) => break failure,
                    }
                };
                assert_eq!(steps, chain.len());
                assert_eq!(failure.message, "division by zero");
                assert_eq!(vm.frames.len(), chain.len() + 1);
                assert!(vm.frames.iter().all(|frame| !frame.native_resident));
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
                assert_eq!(active.plan, program.body(active.body).unwind[active.pc]);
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

    // Entered after a call the VM ran, the root runs native code on the empty
    // plan of a `let` store; only the handback gives the trapping root the
    // plan of its division, which names `held`.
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
    for replaced in [false, true] {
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
        } else {
            entry.return_plan
        };
        assert_eq!(crate::vm::verify::verify(&program), Ok(()));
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
