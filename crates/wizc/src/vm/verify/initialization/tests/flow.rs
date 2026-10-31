use super::*;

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
