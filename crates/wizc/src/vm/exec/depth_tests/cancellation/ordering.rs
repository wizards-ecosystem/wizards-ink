use super::*;

const NAMED: &str = include_str!(
    "../../../../../tests/fixtures/embedded/programs/guest_depth_calls/cancellation_distinguishes_context_order_from_transferred_parameter_order-01.wzi"
);
const PARTIAL: &str = include_str!(
    "../../../../../tests/fixtures/embedded/programs/guest_depth_calls/cancellation_distinguishes_context_order_from_transferred_parameter_order-02.wzi"
);

fn ledger(value: &Value, expected: &str) {
    let Value::Struct { fields, .. } = value else {
        panic!("the resource remains owned")
    };
    assert!(matches!(&fields[0], Value::Str(name) if name.as_str() == expected));
}

#[test]
fn cancellation_distinguishes_context_order_from_transferred_parameter_order() {
    for (source, partial, before, after) in [
        (
            NAMED,
            false,
            "closed first\nclosed last\nclosed borrowed\nclosed outer\n",
            "closed last\nclosed borrowed\nclosed first\nclosed outer\n",
        ),
        (
            PARTIAL,
            true,
            "closed first\nclosed last\nclosed sibling\nclosed borrowed\nclosed outer\n",
            "closed last\nclosed borrowed\nclosed first\nclosed sibling\nclosed outer\n",
        ),
    ] {
        let (modules, checked) = load(source);
        let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
        let program = crate::vm::compile(&checked, &units).expect("checked fixture");
        let root = program.fns[named(&checked, "main").0 as usize];
        let call = call(&program, &checked, root, "take");
        assert_eq!(call.count, 3);
        let [writeback] = program.writebacks[call.writebacks as usize].as_slice() else {
            panic!("one inout argument")
        };
        assert_eq!(writeback.param, 1);
        let Root::Local(owner) = writeback.source.place.root else {
            panic!("the caller owns the inout source")
        };
        assert_eq!(
            program.paths[writeback.source.place.path as usize].len(),
            usize::from(partial)
        );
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
                let mut vm = Vm::new_with_profile(
                    &program,
                    &checked,
                    &mut driver,
                    profile(boundary.limit()),
                )
                .expect("valid profile");
                let site = stage(&mut vm, root, Vec::new(), &call);
                let base = vm.frames[0].base;
                for (offset, name) in [(0, "first"), (2, "last")] {
                    let Slot::Direct(value) = vm.resolved_slot(base + call.start as usize + offset)
                    else {
                        panic!("the caller owns both evaluated value arguments")
                    };
                    ledger(value, name);
                }
                assert!(matches!(
                    vm.regs[base + call.start as usize + 1],
                    Slot::Uninit
                ));
                let Slot::Direct(value) = vm.resolved_slot(base + owner as usize) else {
                    panic!("the inout root has not transferred")
                };
                if partial {
                    let Value::Struct { fields, .. } = value else {
                        panic!("pair root")
                    };
                    ledger(&fields[0], "borrowed");
                    ledger(&fields[1], "sibling");
                } else {
                    ledger(value, "borrowed");
                }
                vm.cancel_task(TaskKey::ROOT);
                vm.fuel = boundary.fuel();
                let first = vm.step_instruction();
                let failure = match boundary {
                    Boundary::BeforeTransfer => {
                        assert_eq!(vm.frames.len(), 1);
                        assert_eq!(vm.frames[0].pc, call.pc);
                        assert_eq!(vm.task(0).depth.active(), 1);
                        let failure = first.expect_err("cancellation before transfer");
                        assert_eq!(failure.cause, FailureCause::Cancellation);
                        assert_eq!(
                            (failure.module, failure.span),
                            (call.site.module, call.site.span)
                        );
                        failure
                    }
                    Boundary::Refused | Boundary::Admitted => {
                        assert_eq!(vm.frames.len(), 2);
                        let child = &vm.frames[1];
                        assert_eq!(child.body, call.target);
                        assert_eq!(child.pc, 0);
                        assert_eq!(child.entry_params, Some(3));
                        for (offset, name) in ["first", "borrowed", "last"].into_iter().enumerate()
                        {
                            let Slot::Direct(value) = vm.resolved_slot(child.base + offset) else {
                                panic!("the callee owns its parameter")
                            };
                            ledger(value, name);
                            assert!(matches!(
                                vm.regs[base + call.start as usize + offset],
                                Slot::Uninit
                            ));
                        }
                        match boundary {
                            Boundary::Refused => {
                                let failure = first.expect_err("depth refusal after transfer");
                                let cause = limit(&failure, 1, 2);
                                assert_eq!(cause.task, TaskKey::ROOT);
                                assert_eq!(cause.site, FailureSite::from(call.site));
                                assert_eq!(cause.callee.name, "take");
                                assert_eq!(vm.task(0).depth.active(), 1);
                                failure
                            }
                            Boundary::Admitted => {
                                assert!(first.expect("entry fuel yields").is_none());
                                assert_eq!(vm.task(0).depth.active(), 2);
                                let failure = vm
                                    .step_instruction()
                                    .expect_err("cancel before parameter binding");
                                assert_eq!(failure.cause, FailureCause::Cancellation);
                                failure
                            }
                            Boundary::BeforeTransfer => unreachable!(),
                        }
                    }
                };
                let cause = failure.cause.clone();
                vm.begin_unwind(failure);
                let result = vm.run_scheduled(site).expect_err("the primary unwinds");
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
                match boundary {
                    Boundary::BeforeTransfer => before.as_bytes(),
                    Boundary::Refused | Boundary::Admitted => after.as_bytes(),
                }
            );
        }
    }
}
