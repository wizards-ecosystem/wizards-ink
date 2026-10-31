use super::super::*;
use crate::vm::code::{Mode as OperandMode, Operand, Place};

use crate::ast::{ClosureId, ItemId};
use crate::check::types::{FnId, ModuleId};
use crate::span::Span;

use super::super::super::code::{CleanupDrop, CleanupPlan, PlanKind, Writeback};

fn body(registers: u32, params: u32, code: Vec<Op>) -> Body {
    Body {
        failure_metadata: None,
        name: "fixture".into(),
        module: ModuleId(0),
        span: Span::new(0, 0),
        site: None,
        params: vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            params as usize
        ],
        captures: Vec::new(),
        registers,
        scalar: vec![false; registers as usize],
        scalar_types: vec![None; registers as usize],
        scalar_results: vec![None; code.len()],
        result_ownership: code
            .iter()
            .map(|op| {
                if op.assigned_reg().is_some() && !matches!(op, Op::Store(..)) {
                    crate::vm::code::OwnershipClass::Counted
                } else {
                    crate::vm::code::OwnershipClass::None
                }
            })
            .collect(),
        result_scalar: None,

        unwind: vec![0; code.len()],
        reuse_capacity: 0,
        copy_calls: Vec::new(),
        retires_argument: false,
        cells: Vec::new(),
        spans: vec![Span::new(0, 0); code.len()],
        code,
    }
}

fn program(registers: u32, params: u32, code: Vec<Op>) -> Program {
    Program {
        bodies: vec![body(registers, params, code)],
        fns: vec![BodyId(0)],
        ..Program::default()
    }
}

fn check(program: &Program) -> Result<(), ExecutionError> {
    verify(program)
}

fn refuses(program: &Program, pc: u32) {
    assert_eq!(
        check(program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(pc),
            invariant: "a register read is definitely initialized",
        })
    );
}

fn initialized_storage_has_no_payload(program: &Program, pc: u32) {
    assert_eq!(initialization::verify(program), Ok(()));
    assert_eq!(
        check(program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(pc),
            invariant: "ownership reads an available place",
        })
    );
}

#[test]
fn branch_join_requires_initialization_on_every_incoming_path() {
    let mut program = program(
        2,
        1,
        vec![
            Op::JumpIfFalse(0, 3),
            Op::Unit(1),
            Op::Jump(4),
            Op::Unit(1),
            Op::Return(1),
        ],
    );
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[3] = Op::Jump(4);
    program.bodies[0].result_ownership[3] = if program.bodies[0].code[3].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[3], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 4);
}

#[test]
fn backward_edge_can_remove_an_entry_initialization_fact() {
    let mut program = program(
        2,
        1,
        vec![
            Op::Assign(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Bool(0, true),
            Op::JumpIfTrue(1, 0),
            Op::Return(1),
        ],
    );
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[1] = Op::Release(0);
    program.bodies[0].result_ownership[1] = if program.bodies[0].code[1].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[1], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 0);
}

#[test]
fn unreachable_reads_still_require_structurally_valid_operands() {
    let mut program = program(
        2,
        0,
        vec![
            Op::Unit(0),
            Op::Return(0),
            Op::Assign(
                0,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
        ],
    );
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[2] = Op::Assign(
        0,
        Operand {
            place: Place {
                root: Root::Local(2),
                path: 0,
            },
            mode: OperandMode::Copy,
        },
    );
    assert_eq!(
        check(&program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(2),
            invariant: "a register lies within its frame",
        })
    );
}

#[test]
fn moves_consume_plain_sources_and_allow_self_moves_and_reinitialization() {
    assert_eq!(
        check(&program(
            2,
            1,
            vec![
                Op::Assign(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0
                        },
                        mode: OperandMode::Move
                    }
                ),
                Op::Return(1)
            ]
        )),
        Ok(())
    );
    refuses(
        &program(
            2,
            1,
            vec![
                Op::Assign(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                Op::Return(0),
            ],
        ),
        1,
    );
    assert_eq!(
        check(&program(
            1,
            1,
            vec![
                Op::Assign(
                    0,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0
                        },
                        mode: OperandMode::Move
                    }
                ),
                Op::Return(0)
            ]
        )),
        Ok(())
    );
    assert_eq!(
        check(&program(
            2,
            1,
            vec![
                Op::Assign(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0
                        },
                        mode: OperandMode::Move
                    }
                ),
                Op::Unit(0),
                Op::Return(0)
            ]
        )),
        Ok(())
    );
}

#[test]
fn release_accepts_empty_slots_but_never_initializes_them() {
    refuses(&program(1, 1, vec![Op::Release(0), Op::Return(0)]), 1);
    assert_eq!(
        check(&program(
            1,
            0,
            vec![Op::Release(0), Op::Release(0), Op::Unit(0), Op::Return(0)]
        )),
        Ok(())
    );
}

#[test]
fn entry_initializes_parameters_without_initializing_other_cell_slots() {
    let mut program = program(2, 1, vec![Op::Return(0)]);
    program.bodies[0].cells = vec![0, 1];
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[0] = Op::Return(1);
    program.bodies[0].result_ownership[0] = if program.bodies[0].code[0].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[0], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 0);
}

#[test]
fn root_stores_create_cells_but_register_assignments_do_not() {
    let mut initialized = program(
        3,
        1,
        vec![
            Op::Store(
                Place {
                    root: Root::Local(1),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Assign(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Release(1),
            Op::Return(1),
        ],
    );
    initialized.bodies[0].cells = vec![1];
    initialized_storage_has_no_payload(&initialized, 3);

    let mut plain = program(
        2,
        0,
        vec![
            Op::Unit(0),
            Op::Assign(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Return(0),
        ],
    );
    plain.bodies[0].cells = vec![0];
    refuses(&plain, 2);
}

#[test]
fn a_join_preserves_a_cell_only_when_every_incoming_path_created_it() {
    let mut program = program(
        3,
        1,
        vec![
            Op::JumpIfFalse(0, 3),
            Op::Store(
                Place {
                    root: Root::Local(1),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Jump(4),
            Op::Store(
                Place {
                    root: Root::Local(1),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Assign(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Return(1),
        ],
    );
    program.bodies[0].cells = vec![1];
    initialized_storage_has_no_payload(&program, 5);
    program.bodies[0].code[3] = Op::Unit(1);
    program.bodies[0].result_ownership[3] = if program.bodies[0].code[3].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[3], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 5);
}

#[test]
fn initialization_bits_distinguish_registers_across_machine_words() {
    let mut program = program(
        130,
        0,
        vec![
            Op::Unit(64),
            Op::Unit(129),
            Op::Assign(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(64),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Assign(
                0,
                Operand {
                    place: Place {
                        root: Root::Local(129),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(1),
        ],
    );
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[4] = Op::Return(64);
    program.bodies[0].result_ownership[4] = if program.bodies[0].code[4].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[4], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 4);
}

#[test]
fn aggregate_windows_are_consumed_but_concat_windows_are_read() {
    for op in [
        Op::List(2, 0, 2),
        Op::Tuple(2, 0, 2),
        Op::MapLit(2, 0, 1, false),
    ] {
        assert_eq!(check(&program(3, 2, vec![op, Op::Return(2)])), Ok(()));
        refuses(&program(3, 2, vec![op, Op::Return(0)]), 1);
        refuses(&program(3, 1, vec![op, Op::Return(2)]), 0);
    }
    assert_eq!(
        check(&program(3, 2, vec![Op::Concat(2, 0, 2), Op::Return(0)])),
        Ok(())
    );
}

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

fn cleanup_program(params: u32, code: Vec<Op>) -> Program {
    let mut program = program(2, params, code);
    program.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: vec![CleanupDrop {
            slot: 0,
            moved: Vec::new(),
        }],
        kind: PlanKind::Scope,
    });
    program
}

#[test]
fn cleanup_reads_owners_without_reading_or_guaranteeing_its_scratch() {
    assert_eq!(
        check(&cleanup_program(
            1,
            vec![Op::Cleanup(1, 1), Op::Unit(1), Op::Return(1)]
        )),
        Ok(())
    );
    refuses(
        &cleanup_program(1, vec![Op::Cleanup(1, 1), Op::Return(1)]),
        1,
    );
    refuses(
        &cleanup_program(0, vec![Op::Cleanup(1, 1), Op::Unit(1), Op::Return(1)]),
        0,
    );
}

#[test]
fn cleanup_consumes_plain_owners_and_retains_created_cells() {
    let mut program = cleanup_program(1, vec![Op::Cleanup(1, 1), Op::Return(0)]);
    refuses(&program, 1);
    program.bodies[0].cells = vec![0];
    initialized_storage_has_no_payload(&program, 1);
}

#[test]
fn empty_cleanup_preserves_the_scratch_initialization_state() {
    let mut initialized = program(1, 1, vec![Op::Cleanup(0, 0), Op::Return(0)]);
    assert_eq!(check(&initialized), Ok(()));
    initialized.bodies[0].params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        0
    ];
    refuses(&initialized, 1);
}

#[test]
fn advancing_an_iterator_reads_its_cursor_before_writing_it() {
    let mut program = program(2, 2, vec![Op::IterAdvance(1, 0), Op::Return(1)]);
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    refuses(&program, 0);
}

#[test]
fn consuming_an_iterator_element_keeps_the_collection_slot_initialized() {
    assert_eq!(
        check(&program(
            3,
            2,
            vec![
                Op::IterElem(
                    2,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0
                        },
                        mode: OperandMode::Move
                    },
                    1
                ),
                Op::IterLen(2, 0),
                Op::Return(2)
            ]
        )),
        Ok(())
    );
    refuses(
        &program(
            3,
            1,
            vec![
                Op::IterElem(
                    2,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                    1,
                ),
                Op::Return(2),
            ],
        ),
        0,
    );
}

#[test]
fn projected_reads_require_every_dynamic_path_operand() {
    for projection in [Proj::Index(1), Proj::Key(1), Proj::Slice(1)] {
        let mut program = program(
            3,
            2,
            vec![
                Op::ReadPath(
                    2,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 1,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Return(2),
            ],
        );
        program.paths.push(vec![projection]);
        assert_eq!(check(&program), Ok(()));
        program.bodies[0].params = vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            1
        ];
        refuses(&program, 0);
    }
}

#[test]
fn empty_place_checks_do_not_read_the_root_but_place_writes_do() {
    let mut program = program(2, 0, vec![Op::CheckPlace(Root::Local(0), 0), Op::Unit(1)]);
    program.paths.push(Vec::new());
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[0] = Op::WritePath(
        Place {
            root: Root::Local(0),
            path: 0,
        },
        Operand {
            place: Place {
                root: Root::Local(1),
                path: 0,
            },
            mode: OperandMode::Copy,
        },
    );
    program.bodies[0].params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        2
    ];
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

#[test]
fn taking_a_place_retains_the_initialized_whole_slot() {
    let mut program = program(
        2,
        1,
        vec![
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 2,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(1),
        ],
    );
    program.paths.push(vec![Proj::Field(0)]);
    program.paths.push(vec![Proj::Field(1)]);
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

#[test]
fn consuming_projection_operands_cannot_be_read_later_in_the_instruction() {
    let mut read = program(
        2,
        1,
        vec![
            Op::ReadPath(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Return(1),
        ],
    );
    read.paths.push(vec![Proj::Index(0)]);
    refuses(&read, 0);

    let mut write = program(
        2,
        2,
        vec![
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 1,
                },
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Return(0),
        ],
    );
    write.paths.push(vec![Proj::Index(1)]);
    refuses(&write, 0);
    write.paths[1].clear();
    assert_eq!(check(&write), Ok(()));
    write.bodies[0].code[0] = Op::WritePath(
        Place {
            root: Root::Local(1),
            path: 0,
        },
        Operand {
            place: Place {
                root: Root::Local(1),
                path: 0,
            },
            mode: OperandMode::Move,
        },
    );
    refuses(&write, 0);
}

#[test]
fn place_writes_take_the_root_before_reading_dynamic_path_operands() {
    let mut program = program(
        2,
        2,
        vec![
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 1,
                },
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(0),
        ],
    );
    program.paths.push(vec![Proj::Index(0)]);
    refuses(&program, 0);
    program.paths.push(Vec::new());
    program.bodies[0].code[0] = Op::TupleWrite(
        Root::Local(0),
        1,
        1,
        2,
        crate::vm::code::OwnershipClass::Counted,
    );
    program.bodies[0].result_ownership[0] = if program.bodies[0].code[0].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[0], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 0);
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

fn with_empty_path(registers: u32, params: u32, code: Vec<Op>) -> Program {
    program(registers, params, code)
}

#[test]
fn taking_a_projection_from_a_borrow_preserves_its_source_slot() {
    let program = with_empty_path(
        4,
        1,
        vec![
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::ReadPath(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Assign(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(3),
        ],
    );
    initialized_storage_has_no_payload(&program, 2);
}

#[test]
fn slot_transfers_preserve_borrow_tags_and_consume_the_source() {
    for transfer in [
        Op::Assign(
            2,
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::Load(
            2,
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::Store(
            Place {
                root: Root::Local(2),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
    ] {
        let mut program = with_empty_path(
            4,
            1,
            vec![
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Borrow,
                    },
                ),
                transfer,
                Op::ReadPath(
                    3,
                    Operand {
                        place: Place {
                            root: Root::Local(2),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                Op::Assign(
                    3,
                    Operand {
                        place: Place {
                            root: Root::Local(2),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Return(3),
            ],
        );
        initialized_storage_has_no_payload(&program, 3);
        program.bodies[0].code[3] = Op::Assign(
            3,
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        );
        refuses(&program, 3);
    }
}

#[test]
fn copied_borrows_materialize_while_the_original_borrow_stays_initialized() {
    for copy in [
        Op::Assign(
            2,
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
        Op::Load(
            2,
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
        Op::Store(
            Place {
                root: Root::Local(2),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
    ] {
        let mut program = with_empty_path(
            4,
            1,
            vec![
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Borrow,
                    },
                ),
                copy,
                Op::ReadPath(
                    3,
                    Operand {
                        place: Place {
                            root: Root::Local(2),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                Op::Assign(
                    3,
                    Operand {
                        place: Place {
                            root: Root::Local(1),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Return(3),
            ],
        );
        assert_eq!(check(&program), Ok(()));
        program.bodies[0].code[3] = Op::Assign(
            3,
            Operand {
                place: Place {
                    root: Root::Local(2),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        );
        refuses(&program, 3);
    }
}

#[test]
fn a_join_preserves_a_borrow_only_when_every_incoming_path_has_one() {
    let mut program = with_empty_path(
        3,
        1,
        vec![
            Op::JumpIfFalse(0, 3),
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::Jump(4),
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::ReadPath(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Assign(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(2),
        ],
    );
    initialized_storage_has_no_payload(&program, 5);
    program.bodies[0].code[3] = Op::Unit(1);
    program.bodies[0].result_ownership[3] = if program.bodies[0].code[3].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[3], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 5);
}

#[test]
fn a_possible_cell_materializes_a_borrow_before_a_slot_transfer() {
    let mut program = with_empty_path(
        4,
        1,
        vec![
            Op::JumpIfFalse(0, 3),
            Op::Unit(1),
            Op::Jump(4),
            Op::Unit(1),
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::Assign(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::ReadPath(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Assign(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(3),
        ],
    );
    program.bodies[0].cells = vec![1];
    initialized_storage_has_no_payload(&program, 7);
    program.bodies[0].code[1] = Op::Store(
        Place {
            root: Root::Local(1),
            path: 0,
        },
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Copy,
        },
    );
    program.bodies[0].result_ownership[1] = crate::vm::code::OwnershipClass::None;
    refuses(&program, 7);
}

#[test]
fn overwriting_a_borrow_clears_its_old_slot_tag() {
    for overwrite in [Op::Unit(1), Op::IncrementInt(1, 2), Op::IterAdvance(1, 0)] {
        let program = with_empty_path(
            3,
            1,
            vec![
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Borrow,
                    },
                ),
                overwrite,
                Op::ReadPath(
                    2,
                    Operand {
                        place: Place {
                            root: Root::Local(1),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                Op::Return(1),
            ],
        );
        refuses(&program, 3);
    }
}

#[test]
fn tuple_write_materializes_its_borrowed_source() {
    let mut program = with_empty_path(
        4,
        2,
        vec![
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::TupleWrite(
                Root::Local(0),
                0,
                2,
                1,
                crate::vm::code::OwnershipClass::Counted,
            ),
            Op::ReadPath(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Return(2),
        ],
    );
    program.paths.push(vec![Proj::Field(0)]);
    refuses(&program, 3);
}

#[test]
fn possible_cleanup_calls_clear_a_borrowed_scratch_tag() {
    let mut program = with_empty_path(
        4,
        3,
        vec![
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::Cleanup(1, 1),
            Op::ReadPath(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Assign(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(3),
        ],
    );
    program.cleanups.push(CleanupPlan::EMPTY_SCOPE);
    initialized_storage_has_no_payload(&program, 3);
    program.cleanups[1].entries.push(CleanupDrop {
        slot: 0,
        moved: Vec::new(),
    });
    refuses(&program, 3);
}

#[test]
fn repeated_local_arguments_survive_ownership_optimization() {
    use crate::project;

    let source = include_str!(
        "../../../../tests/fixtures/embedded/programs/concurrency/one_local_passed_twice_keeps_its_borrowed_argument_alive-01.wzi"
    );
    let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
    assert!(module.syntax_diagnostics().is_empty());
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    super::super::super::compile(&checked, &units)
        .expect("repeated channel arguments keep their owner initialized through optimization");
}
