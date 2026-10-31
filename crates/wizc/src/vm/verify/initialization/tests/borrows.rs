use super::*;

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
