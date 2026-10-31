mod ordering;

use super::*;

const SCALAR: &str = include_str!(
    "../../../../tests/fixtures/embedded/programs/guest_depth_portable/positive-01.wzi"
);

#[derive(Clone, Copy)]
enum Boundary {
    BeforeTransfer,
    Refused,
    Admitted,
}

impl Boundary {
    fn limit(self) -> u32 {
        match self {
            Self::BeforeTransfer | Self::Refused => 1,
            Self::Admitted => 2,
        }
    }

    fn fuel(self) -> u32 {
        match self {
            Self::BeforeTransfer => 0,
            Self::Refused | Self::Admitted => 1,
        }
    }
}

pub(super) struct Call {
    pub(super) pc: usize,
    pub(super) target: BodyId,
    pub(super) start: Reg,
    count: u32,
    pub(super) writebacks: u32,
    site: Site,
}

pub(super) fn call(program: &Program, checked: &Checked, root: BodyId, callee: &str) -> Call {
    let id = named(checked, callee);
    let body = program.body(root);
    let found = body
        .code
        .iter()
        .enumerate()
        .filter_map(|(pc, op)| match *op {
            Op::Call(_, Callee::Fn(target), start, count, writebacks) if target == id => {
                Some(Call {
                    pc,
                    target: program.fns[id.0 as usize],
                    start,
                    count,
                    writebacks,
                    site: Site {
                        module: body.module,
                        span: body.spans[pc],
                    },
                })
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(found.len(), 1);
    found.into_iter().next().expect("one checked call")
}

/// Pushes the root frame and steps it straight to `pc`.
pub(super) fn stage_at(vm: &mut Vm<'_>, root: BodyId, args: Vec<Value>, pc: usize) -> Site {
    let body = vm.program.body(root);
    let root_site = Site {
        module: body.module,
        span: body.span,
    };
    vm.push_frame(
        root,
        args,
        Vec::new(),
        Ret {
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: false,
            cache_const: None,
        },
        root_site,
        CallAdmission::Guest,
    )
    .expect("root fits");
    for _ in 0..body.code.len() {
        assert_eq!(vm.frames.len(), 1);
        let frame = &vm.frames[0];
        assert_eq!(frame.body, root);
        if frame.pc == pc {
            return root_site;
        }
        assert!(
            vm.step_instruction()
                .expect("ordinary argument setup")
                .is_none()
        );
    }
    panic!("the fixed fixture reaches its one call without a loop")
}

fn stage(vm: &mut Vm<'_>, root: BodyId, args: Vec<Value>, call: &Call) -> Site {
    stage_at(vm, root, args, call.pc)
}

fn arguments(vm: &Vm<'_>, base: usize, start: Reg, resources: bool) {
    if resources {
        for (offset, name) in ["value", "borrowed"].into_iter().enumerate() {
            let Slot::Direct(Value::Struct { fields, .. }) =
                vm.resolved_slot(base + start as usize + offset)
            else {
                panic!("the call window owns its checked resource")
            };
            let Value::Str(actual) = &fields[0] else {
                panic!("the resource name is a string")
            };
            assert_eq!(actual.as_str(), name);
        }
    } else {
        assert!(matches!(
            vm.resolved_slot(base + start as usize),
            Slot::Int(0)
        ));
    }
}

fn staged_arguments(vm: &Vm<'_>, base: usize, call: &Call, resources: bool) {
    if !resources {
        arguments(vm, base, call.start, false);
        return;
    }
    let Slot::Direct(Value::Struct { fields, .. }) = vm.resolved_slot(base + call.start as usize)
    else {
        panic!("the caller owns its evaluated value argument")
    };
    assert!(matches!(&fields[0], Value::Str(name) if name.as_str() == "value"));
    assert!(matches!(
        vm.regs[base + call.start as usize + 1],
        Slot::Uninit
    ));
    let [writeback] = vm.program.writebacks[call.writebacks as usize].as_slice() else {
        panic!("one inout argument")
    };
    assert_eq!(writeback.param, 1);
    assert!(vm.program.paths[writeback.source.place.path as usize].is_empty());
    let Root::Local(slot) = writeback.source.place.root else {
        panic!("the caller's local owns the inout value")
    };
    let Slot::Direct(Value::Struct { fields, .. }) = vm.resolved_slot(base + slot as usize) else {
        panic!("inout transfer has not begun")
    };
    assert!(matches!(&fields[0], Value::Str(name) if name.as_str() == "borrowed"));
}

fn exercise(source: &str, root_name: &str, callee: &str, resources: bool, use_native: bool) {
    let (modules, checked) = load(source);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let program = crate::vm::compile(&checked, &units).expect("checked fixture");
    let root = program.fns[named(&checked, root_name).0 as usize];
    let call = call(&program, &checked, root, callee);
    assert_eq!(call.count, if resources { 2 } else { 1 });
    #[cfg(not(target_family = "wasm"))]
    let native = use_native
        .then(|| crate::native::NativeProgram::compile(&program).expect("native fixture"));
    #[cfg(target_family = "wasm")]
    assert!(!use_native);
    for boundary in [
        Boundary::BeforeTransfer,
        Boundary::Refused,
        Boundary::Admitted,
    ] {
        let mut output = Vec::new();
        let mut stderr = Vec::new();
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), 41, &mut output, &mut stderr);
        {
            let mut vm =
                Vm::new_with_profile(&program, &checked, &mut driver, profile(boundary.limit()))
                    .expect("valid profile");
            let args = if resources {
                Vec::new()
            } else {
                vec![Value::Int(1)]
            };
            let root_site = stage(&mut vm, root, args, &call);
            let caller_base = vm.frames[0].base;
            staged_arguments(&vm, caller_base, &call, resources);
            assert_eq!(vm.task(0).depth.active(), 1);
            assert!(matches!(vm.frames[0].ownership, CallOwnership::Guest(_)));
            assert!(vm.stack.is_empty());
            #[cfg(not(target_family = "wasm"))]
            if let Some(native) = &native {
                assert!(!resources);
                assert!(native.supports(root));
                assert!(native.supports_region(root, call.pc));
                native
                    .require_native_hot_paths(&program, root)
                    .expect("complete scalar path");
                // Stage real bytecode, then enter its compiled call region.
                vm.native = Some(native);
                vm.import_native(0);
                assert!(vm.frames[0].native_resident);
            }
            vm.cancel_task(TaskKey::ROOT);
            vm.fuel = boundary.fuel();
            let first = vm.step_instruction();
            let failure = match boundary {
                Boundary::BeforeTransfer => {
                    let failure = first.expect_err("the pre-transfer checkpoint cancels");
                    assert_eq!(failure.cause, FailureCause::Cancellation);
                    assert_eq!(
                        (failure.module, failure.span),
                        (call.site.module, call.site.span)
                    );
                    assert_eq!(vm.frames.len(), 1);
                    assert_eq!(vm.frames[0].pc, call.pc);
                    assert_eq!(vm.task(0).depth.active(), 1);
                    assert!(vm.stack.is_empty());
                    staged_arguments(&vm, caller_base, &call, resources);
                    failure
                }
                Boundary::Refused | Boundary::Admitted => {
                    assert_eq!(vm.frames.len(), 2);
                    assert_eq!(vm.frames[0].pc, call.pc + 1);
                    assert!(matches!(vm.frames[0].ownership, CallOwnership::Guest(_)));
                    for offset in 0..call.count {
                        assert!(matches!(
                            vm.regs[caller_base + (call.start + offset) as usize],
                            Slot::Uninit
                        ));
                    }
                    let child = &vm.frames[1];
                    assert_eq!(child.body, call.target);
                    assert_eq!(child.pc, 0);
                    assert_eq!(
                        (child.call_site.module, child.call_site.span),
                        (call.site.module, call.site.span)
                    );
                    arguments(&vm, child.base, 0, resources);
                    assert_eq!(vm.stack.len(), 1);
                    match boundary {
                        Boundary::Refused => {
                            let failure = first.expect_err("admission refusal wins after transfer");
                            let cause = limit(&failure, 1, 2);
                            assert_eq!(cause.task, TaskKey::ROOT);
                            assert_eq!(cause.site, FailureSite::from(call.site));
                            assert_eq!(cause.callee.name, callee);
                            assert_eq!(
                                (cause.callee.module, cause.callee.span),
                                (
                                    program.body(call.target).module,
                                    program.body(call.target).span
                                )
                            );
                            assert!(matches!(child.ownership, CallOwnership::Refused));
                            assert_eq!(child.entry_params, Some(call.count as usize));
                            assert_eq!(vm.task(0).depth.active(), 1);
                            assert_eq!(vm.fuel, 1, "refusal spends no entry fuel");
                            failure
                        }
                        Boundary::Admitted => {
                            assert!(first.expect("admitted call yields").is_none());
                            assert!(matches!(child.ownership, CallOwnership::Guest(_)));
                            assert_eq!(child.entry_params, Some(call.count as usize));
                            assert_eq!(vm.task(0).depth.active(), 2);
                            assert_eq!(vm.fuel, 0);
                            let failure = vm
                                .step_instruction()
                                .expect_err("the admitted body's entry checkpoint cancels");
                            assert_eq!(failure.cause, FailureCause::Cancellation);
                            assert_eq!(
                                (failure.module, failure.span),
                                (
                                    program.body(call.target).module,
                                    program.body(call.target).spans[0]
                                )
                            );
                            assert_eq!(vm.frames[1].pc, 0, "no callee instruction ran");
                            assert_eq!(vm.task(0).depth.active(), 2);
                            failure
                        }
                        Boundary::BeforeTransfer => unreachable!(),
                    }
                }
            };
            let cause = failure.cause.clone();
            vm.begin_unwind(failure);
            let result = vm
                .run_scheduled(root_site)
                .expect_err("the primary unwinds");
            assert_eq!(result.cause, cause);
            assert!(result.suppressed.is_empty());
            assert_eq!(vm.task(0).depth.active(), 0);
            assert!(vm.frames.is_empty() && vm.regs.is_empty() && vm.ready.is_empty());
            assert!(vm.tasks.iter().skip(1).all(Option::is_none));
        }
        crate::runtime::RuntimeDriver::finish(&mut driver);
        drop(driver);
        assert!(stderr.is_empty());
        assert_eq!(
            output,
            if resources {
                match boundary {
                    Boundary::BeforeTransfer => {
                        b"closed value\nclosed borrowed\nclosed outer\n".as_slice()
                    }
                    Boundary::Refused | Boundary::Admitted => {
                        b"closed borrowed\nclosed value\nclosed outer\n".as_slice()
                    }
                }
            } else {
                b""
            }
        );
    }
}

#[test]
fn resource_ownership_crosses_the_call_boundary_before_admission_and_entry_fuel() {
    exercise(TRANSFERRED, "main", "take", true, false);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_and_vm_calls_preserve_the_cancellation_admission_boundary() {
    for &native in backends() {
        exercise(SCALAR, "countdown", "countdown", false, native);
    }
}
