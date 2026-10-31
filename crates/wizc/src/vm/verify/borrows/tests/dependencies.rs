use super::*;

#[test]
fn a_join_keeps_borrowed_alternatives_beside_owned_values() {
    let mut program = program(vec![body(
        4,
        1,
        vec![
            Op::Int(1, 7),
            Op::JumpIfFalse(0, 4),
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
            Op::Jump(5),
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
            Op::Unit(0),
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
    )]);
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[5] = Op::Int(1, 8);
    program.bodies[0].result_ownership[5] = if program.bodies[0].code[5].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[5], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 0, 6, STALE);
}

#[test]
fn a_join_keeps_every_possible_borrowed_owner() {
    for owner in [1, 2] {
        let mut program = program(vec![body(
            5,
            1,
            vec![
                Op::Int(1, 7),
                Op::Int(2, 8),
                Op::JumpIfFalse(0, 5),
                Op::Load(
                    3,
                    Operand {
                        place: Place {
                            root: Root::Local(1),
                            path: 0,
                        },
                        mode: OperandMode::Borrow,
                    },
                ),
                Op::Jump(6),
                Op::Load(
                    3,
                    Operand {
                        place: Place {
                            root: Root::Local(2),
                            path: 0,
                        },
                        mode: OperandMode::Borrow,
                    },
                ),
                Op::Unit(0),
                Op::Assign(
                    4,
                    Operand {
                        place: Place {
                            root: Root::Local(3),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Return(4),
            ],
        )]);
        assert_eq!(check(&program), Ok(()));
        program.bodies[0].code[6] = Op::Int(owner, 9);
        program.bodies[0].result_ownership[6] =
            if program.bodies[0].code[6].assigned_reg().is_some()
                && !matches!(program.bodies[0].code[6], Op::Store(..))
            {
                crate::vm::code::OwnershipClass::Counted
            } else {
                crate::vm::code::OwnershipClass::None
            };
        refuses(&program, 0, 7, STALE);
    }
}

#[test]
fn borrow_chains_depend_on_intermediate_slots_and_the_final_owner() {
    for owner in [0, 1] {
        let mut program = program(vec![body(
            5,
            0,
            vec![
                Op::Int(0, 1),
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
                Op::Unit(4),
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
        )]);
        assert_eq!(check(&program), Ok(()));
        program.bodies[0].code[3] = Op::Release(owner);
        program.bodies[0].result_ownership[3] =
            if program.bodies[0].code[3].assigned_reg().is_some()
                && !matches!(program.bodies[0].code[3], Op::Store(..))
            {
                crate::vm::code::OwnershipClass::Counted
            } else {
                crate::vm::code::OwnershipClass::None
            };
        refuses(&program, 0, 4, STALE);
    }
}

#[test]
fn self_borrows_and_transfer_cycles_fail_before_resolution() {
    let self_borrow = program(vec![body(
        2,
        0,
        vec![
            Op::Int(0, 1),
            Op::Load(
                0,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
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
            Op::Return(1),
        ],
    )]);
    refuses(&self_borrow, 0, 2, STALE);
    let transfer_cycle = program(vec![body(
        3,
        0,
        vec![
            Op::Int(0, 1),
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
                0,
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
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(2),
        ],
    )]);
    refuses(&transfer_cycle, 0, 3, STALE);
}

#[test]
fn materializing_copies_detach_while_raw_transfers_preserve_dependencies() {
    for (copy, transfer) in [
        (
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
        ),
        (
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
        ),
        (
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
        ),
    ] {
        let mut program = program(vec![body(
            4,
            0,
            vec![
                Op::Int(0, 1),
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
                Op::Int(0, 2),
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
        )]);
        assert_eq!(check(&program), Ok(()));
        program.bodies[0].code[2] = transfer;
        program.bodies[0].result_ownership[2] =
            if program.bodies[0].code[2].assigned_reg().is_some()
                && !matches!(program.bodies[0].code[2], Op::Store(..))
            {
                crate::vm::code::OwnershipClass::Counted
            } else {
                crate::vm::code::OwnershipClass::None
            };
        refuses(&program, 0, 4, STALE);
    }
}

#[test]
fn aggregate_materialization_respects_argument_consumption_order() {
    let valid = program(vec![body(
        4,
        0,
        vec![
            Op::Int(2, 1),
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
            Op::Tuple(3, 1, 2),
            Op::Return(3),
        ],
    )]);
    assert_eq!(check(&valid), Ok(()));
    let invalid = program(vec![body(
        4,
        0,
        vec![
            Op::Int(1, 1),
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
            Op::Tuple(3, 1, 2),
            Op::Return(3),
        ],
    )]);
    refuses(&invalid, 0, 2, STALE);
}
