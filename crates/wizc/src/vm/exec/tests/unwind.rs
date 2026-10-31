use super::*;

fn cleanup_transfer_boundary(abnormal: Option<bool>, cell_owner: bool) {
    let modules = project::with_prelude(vec![project::analyze_source(
                "main",
                "main.wzi",
                include_str!("../../../../tests/fixtures/embedded/programs/memory/an_abandoned_owner_moves_into_its_cleanup-01.wzi").to_string(),
            ).unwrap()]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let run = program
        .bodies
        .iter()
        .position(|body| body.name == "run")
        .unwrap();
    let ledger = checked
        .world
        .structs
        .iter()
        .position(|info| info.name == "Ledger")
        .unwrap() as u32;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();

    crate::memory::reset_runtime_counters();
    if abnormal.is_none() {
        for cell in [false, true] {
            let value = Value::Tuple(Heap::new(vec![Value::Int(7)]));
            let Value::Tuple(fields) = &value else {
                unreachable!()
            };
            let identity = &**fields as *const Vec<Value>;
            let at = vm.regs.len();
            vm.regs.push(if cell {
                Slot::Cell(Heap::new(RefCell::new(value)))
            } else {
                Slot::Direct(value)
            });
            let before = crate::memory::runtime_counters().retains;
            let copied = vm.read_reg(0, at as Reg);
            assert_eq!(crate::memory::runtime_counters().retains - before, 1);
            match &vm.regs[at] {
                Slot::Cell(cell) => assert!(
                    matches!(&*cell.borrow(), Value::Tuple(fields) if std::ptr::eq(&**fields, identity))
                ),
                Slot::Direct(Value::Tuple(fields)) => {
                    assert_eq!(&**fields as *const Vec<Value>, identity)
                }
                _ => panic!("read emptied its source"),
            }
            drop(copied);
            let before = crate::memory::runtime_counters().retains;
            let taken = vm.take_cleanup_reg(0, at as Reg);
            assert_eq!(crate::memory::runtime_counters().retains - before, 0);
            let Value::Tuple(fields) = taken else {
                unreachable!()
            };
            assert_eq!(&*fields as *const Vec<Value>, identity);
            match &vm.regs[at] {
                Slot::Cell(cell) => assert!(matches!(*cell.borrow(), Value::Unit)),
                slot => assert!(matches!(slot, Slot::Uninit)),
            }
            vm.regs.pop();
        }
        return;
    }
    let abnormal = abnormal.unwrap();

    let body = BodyId(run as u32);
    let info = program.body(body);
    let site = Site {
        module: info.module,
        span: info.span,
    };
    vm.push_frame(
        body,
        Vec::new(),
        Vec::new(),
        Ret {
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: false,
            cache_const: None,
        },
        site,
        CallAdmission::Guest,
    )
    .unwrap();
    let mut steps = 0;
    let slot = loop {
        steps += 1;
        assert!(steps < 10_000, "canonical cleanup must be reached");
        let frame = vm.frames.last().unwrap();
        if frame.body == body
                && let Op::Cleanup(_, plan) = info.code[frame.pc]
                && let Some(drop) = program.cleanups[plan as usize].entries.iter().find(|drop| matches!(&vm.regs[frame.base + drop.slot as usize], Slot::Direct(Value::Struct { id, .. }) if id.0 == ledger))
            {
                break drop.slot;
            }
        vm.step_instruction().unwrap();
    };
    let owner = vm.frames.len() - 1;
    let at = vm.frames[owner].base + slot as usize;
    let Slot::Direct(Value::Struct { fields, .. }) = &vm.regs[at] else {
        unreachable!()
    };
    let identity = &**fields as *const Vec<Value>;
    if cell_owner {
        let Slot::Direct(value) = std::mem::replace(&mut vm.regs[at], Slot::Uninit) else {
            unreachable!()
        };
        vm.regs[at] = Slot::Cell(Heap::new(RefCell::new(value)));
    }
    let before = crate::memory::runtime_counters().retains;
    if abnormal {
        vm.frames[owner].plan = info.unwind[vm.frames[owner].pc];
        let failure = vm.raise(
            site.module,
            site.span,
            "cleanup boundary failure".to_string(),
        );
        vm.begin_unwind(failure);
        vm.drive_unwind().unwrap();
    } else {
        vm.step_instruction().unwrap();
    }
    assert_eq!(crate::memory::runtime_counters().retains - before, 0);
    match &vm.regs[at] {
        Slot::Cell(cell) if cell_owner => assert!(matches!(*cell.borrow(), Value::Unit)),
        slot => assert!(matches!(slot, Slot::Uninit)),
    }
    assert_eq!(vm.frames.len(), owner + 2);
    let close = vm.frames.last().unwrap();
    assert_eq!(program.body(close.body).name, "close");
    assert_eq!(close.pc, 0);
    let Slot::Direct(Value::Struct { fields, .. }) = &vm.regs[close.base] else {
        unreachable!()
    };
    assert_eq!(&**fields as *const Vec<Value>, identity);
    let result = vm.run_scheduled(site);
    if abnormal {
        assert_eq!(result.unwrap_err().message, "cleanup boundary failure");
    } else {
        result.unwrap();
    }
    drop(vm);
    drop(driver);
    assert_eq!(String::from_utf8(stderr).unwrap(), "ledger/4");
}

#[test]
fn cleanup_helper_moves_direct_and_cell_payloads_while_reads_copy() {
    cleanup_transfer_boundary(None, false);
}

#[test]
fn normal_cleanup_takes_the_original_owner_before_close() {
    for cell_owner in [false, true] {
        cleanup_transfer_boundary(Some(false), cell_owner);
    }
}

#[test]
fn abnormal_cleanup_takes_the_original_owner_before_close() {
    for cell_owner in [false, true] {
        cleanup_transfer_boundary(Some(true), cell_owner);
    }
}

#[test]
fn entry_cleanup_tracks_ownership_in_reverse_parameter_order() {
    for owned in 0..256u32 {
        let args: Vec<_> = (0..8)
            .map(|slot| {
                if owned & (1 << slot) == 0 {
                    Slot::Borrowed(slot)
                } else if slot % 2 == 0 {
                    Slot::Direct(Value::List(WzList::from_values(
                        [Value::Int(slot as i64)].into_iter(),
                    )))
                } else {
                    Slot::Cell(Heap::new(RefCell::new(Value::Int(slot as i64))))
                }
            })
            .collect();
        let drops = parameter_drops(&args);
        let expected: Vec<_> = (0..8)
            .rev()
            .filter(|slot| owned & (1 << slot) != 0)
            .collect();
        assert_eq!(
            drops.iter().map(|drop| drop.slot).collect::<Vec<_>>(),
            expected
        );
        assert!(drops.iter().all(|drop| drop.moved.is_empty()));
    }
}

#[test]
fn slot_reads_and_entry_cleanup_preserve_the_owning_storage() {
    std::thread::spawn(|| {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", "fn main() {}\n".to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).expect("valid program");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let mut vm = Vm::new(&program, &checked, &mut driver).expect("matching program");
        vm.regs.push(Slot::Int(42));
        for previous in 0..20_000 {
            vm.regs.push(Slot::Borrowed(previous));
        }
        let last = vm.regs.len() - 1;
        assert_eq!(vm.read_absolute_int(last), 42);
        assert!(matches!(vm.read_absolute(last), Value::Int(42)));
        assert!(matches!(vm.clone_absolute_slot(last), Slot::Int(42)));
        vm.regs[0] = Slot::Float(1.5);
        assert_eq!(vm.read_absolute_float(last), 1.5);
        vm.regs[0] = Slot::Bool(true);
        assert!(vm.read_absolute_bool(last));

        vm.regs.truncate(1);
        let cell = Heap::new(RefCell::new(Value::Int(7)));
        vm.regs.push(Slot::Borrowed(0));
        vm.regs.push(Slot::Cell(cell.clone()));
        let drops = parameter_drops(&vm.regs[1..]);
        assert_eq!(drops.len(), 1);
        let value = vm.take_cleanup_reg(1, drops[0].slot);
        assert!(matches!(value, Value::Int(7)));
        assert!(matches!(*cell.borrow(), Value::Unit));
        assert!(vm.read_absolute_bool(0));
        assert!(vm.read_absolute_bool(1));

        *cell.borrow_mut() = Value::Int(9);
        assert!(matches!(vm.read_reg(0, 2), Value::Int(9)));
        assert!(matches!(*cell.borrow(), Value::Int(9)));
        let moved = vm.move_reg(0, 2);
        assert!(matches!(moved, Slot::Int(9)));
        assert!(matches!(*cell.borrow(), Value::Unit));
        assert!(matches!(vm.regs[2], Slot::Cell(_)));
        vm.write_slot_slot(0, 2, Slot::Int(11));
        assert!(matches!(vm.read_reg(0, 2), Value::Int(11)));
    })
    .join()
    .expect("slot traversal fits the ordinary thread stack");
}

#[test]
fn cleanup_helper_panics_keep_their_cause_under_abnormal_primary_failures() {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!(
                "../../../../tests/fixtures/embedded/programs/coverage/cleanup_failure.wzi"
            )
            .to_string(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let close = checked
        .world
        .structs
        .iter()
        .find(|info| info.module == checked.entry && info.name == "Fragile")
        .unwrap()
        .close
        .unwrap();
    let helper = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.module == checked.entry && info.name == "fail_cleanup")
            .unwrap() as u32,
    );
    let close_body = program.fns[close.0 as usize];
    let call_pc = program
        .body(close_body)
        .code
        .iter()
        .position(|op| matches!(op, Op::Call(_, Callee::Fn(id), ..) if *id == helper))
        .unwrap() as u32;
    for cancellation in [false, true] {
        let mut executions = Vec::new();
        for observed in [false, true] {
            let profile = crate::execution::ExecutionOptions { max_call_depth: 3 }
                .validate()
                .unwrap();
            let mut driver = crate::runtime::SimulationDriver::with_profile(41, profile);
            let failure = {
                let mut vm =
                    Vm::new_with_profile(&program, &checked, &mut driver, profile).unwrap();
                if observed {
                    vm.enable_coverage().unwrap();
                }
                let failure = if cancellation {
                    let root = program.tests[0];
                    let body = program.body(root);
                    let loop_pc = body
                        .code
                        .iter()
                        .enumerate()
                        .find_map(|(pc, op)| match op {
                            Op::Jump(target) if *target as usize <= pc => Some(pc),
                            _ => None,
                        })
                        .unwrap();
                    let site = Site {
                        module: body.module,
                        span: body.span,
                    };
                    vm.push_frame(
                        root,
                        Vec::new(),
                        Vec::new(),
                        Ret {
                            dst: 0,
                            caller_base: usize::MAX,
                            writebacks: 0,
                            named: false,
                            cache_const: None,
                        },
                        site,
                        CallAdmission::Guest,
                    )
                    .unwrap();
                    for _ in 0..100 {
                        if vm
                            .frames
                            .last()
                            .is_some_and(|frame| frame.body == root && frame.pc == loop_pc)
                        {
                            break;
                        }
                        vm.step().unwrap();
                    }
                    assert_eq!(vm.frames.last().unwrap().pc, loop_pc);
                    vm.cancel_task(TaskKey::ROOT);
                    vm.fuel = 0;
                    vm.run_scheduled(site).unwrap_err()
                } else {
                    vm.call_test(3).unwrap_err()
                };
                if cancellation {
                    assert_eq!(failure.cause, FailureCause::Cancellation);
                } else {
                    assert!(matches!(failure.cause, FailureCause::ResourceLimit(_)));
                }
                assert_eq!(failure.suppressed.len(), 1);
                assert_eq!(failure.suppressed[0].cause, FailureCause::Panic);
                assert_eq!(failure.suppressed[0].message, "cleanup failed");
                if observed {
                    let report = vm.take_coverage(&units).unwrap().unwrap();
                    assert!(report.cleanup_complete && report.origin_errors.is_empty());
                    let helper_call = report
                        .failures
                        .iter()
                        .find(|site| {
                            site.body == close_body.0
                                && site.kind == "panic"
                                && site.bindings.contains(&Some(call_pc))
                        })
                        .unwrap();
                    assert_eq!(helper_call.counts.consultations, 1);
                    assert_eq!(helper_call.counts.failed_boundaries, 1);
                    assert!(report.observations.iter().any(|event| event.anchor.body
                        == close_body.0
                        && event.site == helper_call.site
                        && event.outcome == "failed"
                        && event.failure_kind == Some("panic")));
                    assert!(report.cleanups.iter().any(|cleanup| cleanup.entered
                        && !cleanup.completed
                        && cleanup.failed.as_deref() == Some("cleanup failed")));
                    if !cancellation {
                        assert!(
                            report
                                .observations
                                .iter()
                                .any(|event| event.outcome == "aborted"
                                    && event.failure_kind == Some("resource-limit"))
                        );
                    }
                }
                failure.to_json()
            };
            crate::runtime::RuntimeDriver::finish(&mut driver);
            assert_eq!(
                driver.stdout,
                if cancellation {
                    "closed loop\n"
                } else {
                    "closed depth\n"
                }
            );
            executions.push((failure, driver.stdout.clone(), driver.recording()));
        }
        assert_eq!(executions[0], executions[1]);
    }
}

#[test]
fn raw_linear_host_entry_reports_real_cleanup_without_a_source_pc() {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!("../../../../tests/fixtures/embedded/programs/coverage/cleanup_paths.wzi")
                .to_string(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let marker = crate::check::types::StructId(
        checked
            .world
            .structs
            .iter()
            .position(|info| info.module == checked.entry && info.name == "Tracked")
            .unwrap() as u32,
    );
    let close = checked.world.structs[marker.0 as usize].close.unwrap();
    let body = program.fns[close.0 as usize];
    for limit in [0, 1] {
        let mut executions = Vec::new();
        for observed in [false, true] {
            let profile = crate::execution::ExecutionOptions {
                max_call_depth: limit,
            }
            .validate()
            .unwrap();
            let mut driver = crate::runtime::SimulationDriver::with_profile(41, profile);
            let failure = {
                let mut vm =
                    Vm::new_with_profile(&program, &checked, &mut driver, profile).unwrap();
                if observed {
                    vm.enable_coverage().unwrap();
                }
                let result = vm.call_named_fn_with(
                    close,
                    vec![Value::Struct {
                        id: marker,
                        fields: Heap::new(vec![Value::str("entry")]),
                    }],
                );
                if limit == 0 {
                    assert!(matches!(
                        result.as_ref().unwrap_err().cause,
                        FailureCause::ResourceLimit(_)
                    ));
                } else {
                    assert!(result.is_ok());
                }
                assert_eq!(vm.task(0).depth.active(), 0);
                let report = vm.take_coverage(&units).unwrap();
                if observed {
                    let report = report.unwrap();
                    assert!(
                        report.origin_errors.is_empty(),
                        "{:?}",
                        report.origin_errors
                    );
                    assert!(report.cleanup_complete);
                    let entry = report
                        .failures
                        .iter()
                        .find(|site| {
                            site.body == body.0 && site.kind == "cleanup" && site.bindings == [None]
                        })
                        .unwrap();
                    assert_eq!(entry.module, None);
                    assert_eq!(entry.span, None);
                    assert_eq!(entry.counts.consultations, u64::from(limit == 0));
                    let cleanups: Vec<_> = report
                        .cleanups
                        .iter()
                        .filter(|cleanup| {
                            cleanup.anchor.body == body.0 && cleanup.anchor.pc.is_none()
                        })
                        .collect();
                    assert_eq!(cleanups.len(), usize::from(limit == 0));
                    for cleanup in cleanups {
                        assert_eq!(
                            cleanup.mode,
                            super::super::super::coverage::CleanupMode::Unwind
                        );
                        assert!(cleanup.entered && cleanup.completed && cleanup.failed.is_none());
                    }
                    assert!(report.observations.iter().any(|event| {
                        event.anchor.body == body.0
                            && event.anchor.pc.is_none()
                            && event.outcome == if limit == 0 { "failed" } else { "clear" }
                    }));
                } else {
                    assert!(report.is_none());
                }
                result.err().map(|failure| failure.to_json())
            };
            crate::runtime::RuntimeDriver::finish(&mut driver);
            assert_eq!(driver.stdout, "closed entry\n");
            executions.push((failure, driver.stdout.clone(), driver.recording()));
        }
        assert_eq!(executions[0], executions[1]);
    }
}
