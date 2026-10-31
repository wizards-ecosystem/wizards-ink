use super::*;

/// Body 0 writes parameter zero of body 1 back to local zero; each such call
/// runs under the empty pending-call plan at index 1.
fn inout_program(code: Vec<Op>) -> Program {
    let mut program = program(4, 1, code);
    let caller = &mut program.bodies[0];
    for (pc, op) in caller.code.iter().enumerate() {
        if matches!(op, Op::Call(.., 1)) {
            caller.unwind[pc] = 1;
        }
    }
    program.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: Vec::new(),
        kind: PlanKind::PendingCall { resume: 0 },
    });
    program.bodies.push(body(2, 2, vec![Op::Return(0)]));
    program.bodies[1].params[0].mode = crate::vm::code::ParamMode::Inout;
    program.fns.push(BodyId(1));
    program.paths.push(Vec::new());
    program.writebacks.push(vec![Writeback {
        param: 0,
        ownership: crate::vm::code::OwnershipClass::Counted,
        source: crate::vm::code::Operand {
            place: crate::vm::code::Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: crate::vm::code::Mode::Move,
        },
        span: Span::new(0, 0),
        return_plan: 0,
    }]);
    program
}

#[test]
fn calls_initialize_only_writeback_arguments_before_consuming_the_window() {
    let call = Op::Call(3, Callee::Fn(FnId(1)), 1, 2, 1);
    assert_eq!(
        check(&inout_program(vec![Op::Unit(2), call, Op::Return(3)])),
        Ok(())
    );
    assert_eq!(
        check(&inout_program(vec![Op::Unit(2), call, Op::Return(0)])),
        Ok(())
    );
    refuses(&inout_program(vec![call, Op::Return(3)]), 0);
    refuses(&inout_program(vec![Op::Unit(2), call, Op::Return(1)]), 2);
    refuses(&inout_program(vec![Op::Unit(2), call, Op::Return(2)]), 2);
}

#[test]
fn direct_call_writeback_parameters_remain_initialized_at_body_exit() {
    for explicit_return in [true, false] {
        let mut program = inout_program(vec![
            Op::Unit(2),
            Op::Call(3, Callee::Fn(FnId(1)), 1, 2, 1),
            Op::Return(3),
        ]);
        let mut code = vec![Op::Assign(
            2,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        )];
        if explicit_return {
            code.push(Op::Return(2));
        }
        program.bodies[1] = body(3, 2, code);
        program.bodies[1].params[0].mode = crate::vm::code::ParamMode::Inout;
        assert_eq!(check(&program), Ok(()));
        program.bodies[1].code[0] = Op::Assign(
            2,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        );
        assert!(matches!(
            check(&program),
            Err(ExecutionError::InvalidBytecode {
                body: Some(1),
                invariant: "a register read is definitely initialized",
                ..
            })
        ));
    }
}

#[test]
fn a_writeback_parameter_cannot_name_multiple_destinations() {
    let mut program = inout_program(vec![
        Op::Unit(3),
        Op::Call(3, Callee::Fn(FnId(1)), 1, 2, 1),
        Op::Return(3),
    ]);
    program.bodies[1].params[1].mode = crate::vm::code::ParamMode::Inout;
    program.writebacks[1].push(Writeback {
        param: 1,
        ownership: crate::vm::code::OwnershipClass::Counted,
        source: crate::vm::code::Operand {
            place: crate::vm::code::Place {
                root: Root::Local(3),
                path: 0,
            },
            mode: crate::vm::code::Mode::Move,
        },
        span: Span::new(0, 0),
        return_plan: 0,
    });
    assert_eq!(check(&program), Ok(()));
    program.writebacks[1][1].param = 0;
    assert_eq!(
        check(&program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(1),
            invariant: "a writeback parameter has one destination",
        })
    );
}

fn closure_program(captures: Vec<CaptureSrc>, result: Reg) -> Program {
    let mut program = program(2, 1, vec![Op::Closure(1, BodyId(1), 0), Op::Return(result)]);
    let site = ClosureId::new(ItemId::Main, 0);
    let mut closure = body(1, 0, vec![Op::Unit(0), Op::Return(0)]);
    closure.site = Some((ModuleId(0), site));
    closure.captures = captures
        .iter()
        .map(|source| crate::vm::code::CaptureDecl {
            storage: match source {
                CaptureSrc::Shared(Root::Local(_))
                | CaptureSrc::Boxed(Root::Local(_))
                | CaptureSrc::Shared(Root::Capture(_))
                | CaptureSrc::Boxed(Root::Capture(_)) => crate::vm::code::CaptureStorage::Cell,
                _ => crate::vm::code::CaptureStorage::Snapshot,
            },
            ownership: crate::vm::code::OwnershipClass::Counted,
        })
        .collect();
    program.bodies.push(closure);
    program.closure_bodies.insert((0, site), BodyId(1));
    program.captures.push(captures);
    program
}

#[test]
fn closure_capture_sources_are_read_and_moves_are_consumed_in_order() {
    for capture in [
        CaptureSrc::Snapshot(Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Copy,
        }),
        CaptureSrc::Boxed(Root::Local(0)),
    ] {
        let mut program = closure_program(vec![capture], 0);
        assert_eq!(check(&program), Ok(()));
        program.bodies[0].params = vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            0
        ];
        refuses(&program, 0);
    }
    assert_eq!(
        check(&closure_program(
            vec![CaptureSrc::Snapshot(Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0
                },
                mode: OperandMode::Move
            })],
            1
        )),
        Ok(())
    );
    refuses(
        &closure_program(
            vec![CaptureSrc::Snapshot(Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Move,
            })],
            0,
        ),
        1,
    );
    refuses(
        &closure_program(
            vec![
                CaptureSrc::Snapshot(Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                }),
                CaptureSrc::Snapshot(Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                }),
            ],
            1,
        ),
        0,
    );
}

#[test]
fn repeated_local_arguments_survive_ownership_optimization() {
    use crate::project;

    let source = include_str!(
        "../../../../../tests/fixtures/embedded/programs/concurrency/one_local_passed_twice_keeps_its_borrowed_argument_alive-01.wzi"
    );
    let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
    assert!(module.syntax_diagnostics().is_empty());
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    super::super::super::super::compile(&checked, &units)
        .expect("repeated channel arguments keep their owner initialized through optimization");
}
