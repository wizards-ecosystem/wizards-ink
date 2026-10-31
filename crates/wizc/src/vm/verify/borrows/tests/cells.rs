use super::*;

#[test]
fn releasing_a_cell_preserves_its_borrows_but_cleanup_consumes_its_payload() {
    let mut program = program(vec![body(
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
            Op::Release(0),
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
    )]);
    program.bodies[0].cells = vec![0];
    program.cleanups.push(scope(vec![drop_slot(0)]));
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[1] = Op::Cleanup(3, 1);
    program.bodies[0].result_ownership[1] = if program.bodies[0].code[1].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[1], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 0, 2, STALE);
}

#[test]
fn a_destination_cell_materializes_before_replacing_its_own_payload() {
    for transfer in [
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
        Op::Store(
            Place {
                root: Root::Local(0),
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
        let mut program = program(vec![body(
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
                transfer,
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
        program.bodies[0].cells = vec![0];
        assert_eq!(check(&program), Ok(()));
    }
}

#[test]
fn a_possible_cell_does_not_hide_a_cycle_on_the_plain_slot_path() {
    let mut program = program(vec![body(
        5,
        1,
        vec![
            Op::Int(1, 9),
            Op::JumpIfFalse(0, 4),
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
            Op::Jump(5),
            Op::Int(2, 9),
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
            Op::Assign(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(3),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Assign(
                4,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(4),
        ],
    )]);
    program.bodies[0].cells = vec![2];
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[6] = Op::Assign(
        2,
        Operand {
            place: Place {
                root: Root::Local(3),
                path: 0,
            },
            mode: OperandMode::Move,
        },
    );
    refuses(&program, 0, 7, STALE);
}

#[test]
fn cell_parameters_materialize_admitted_borrows() {
    let mut program = program(vec![
        returning_caller(1),
        body(2, 1, vec![Op::Cleanup(1, 1), Op::Unit(1), Op::Return(1)]),
    ]);
    program.cleanups.push(scope(vec![drop_slot(0)]));
    program.bodies[1].cells = vec![0];
    program.bodies[0].code[3] = Op::Int(0, 2);
    program.bodies[0].result_ownership[3] = if program.bodies[0].code[3].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[3], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    assert_eq!(check(&program), Ok(()));
}

#[test]
fn a_callee_cell_snapshots_a_caller_cell_before_callbacks_can_mutate_it() {
    let mut program = program(vec![returning_caller(1), body(1, 1, vec![Op::Return(0)])]);
    program.bodies[0].params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    program.bodies[0].cells = vec![0];
    program.bodies[1].cells = vec![0];
    program.bodies[0].code[3] = Op::Int(0, 2);
    program.bodies[0].result_ownership[3] = if program.bodies[0].code[3].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[3], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    assert_eq!(check(&program), Ok(()));
}

#[test]
fn a_call_invalidates_cell_borrows_retained_by_the_caller() {
    let mut program = program(vec![
        body(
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
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Call(2, Callee::Fn(FnId(1)), 0, 0, 0),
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
        ),
        body(1, 0, vec![Op::Unit(0), Op::Return(0)]),
    ]);
    program.bodies[0].cells = vec![0];
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[0] = Op::Load(
        1,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Borrow,
        },
    );
    refuses(&program, 0, 2, STALE);
}

#[test]
fn named_calls_do_not_admit_borrows_of_callback_mutable_cells() {
    let mut program = program(vec![returning_caller(1), body(1, 1, vec![Op::Return(0)])]);
    program.bodies[0].params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    program.bodies[0].cells = vec![0];
    program.bodies[0].code[1] = Op::Load(
        1,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Copy,
        },
    );
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[1] = Op::Load(
        1,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Borrow,
        },
    );
    refuses(&program, 0, 2, STALE);
}

#[test]
fn map_displacement_cleanup_invalidates_callback_mutable_borrows() {
    let mut program = program(vec![body(
        8,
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
            Op::Int(2, 3),
            Op::Int(3, 5),
            Op::Int(4, 3),
            Op::Int(5, 6),
            Op::MapLit(6, 2, 2, false),
            Op::Assign(
                7,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(7),
        ],
    )]);
    program.bodies[0].cells = vec![0];
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[5] = Op::MapLit(6, 2, 2, true);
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
fn scope_completion_invalidates_cell_borrows() {
    let mut program = program(vec![body(
        3,
        1,
        vec![
            Op::ScopeEnter,
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::ScopeExit,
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
    )]);
    program.bodies[0].cells = vec![0];
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[1] = Op::Load(
        1,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Borrow,
        },
    );
    refuses(&program, 0, 3, STALE);
}

#[test]
fn a_possibly_blocking_call_cannot_retry_with_a_borrow_of_a_mutable_cell() {
    let mut program = program(vec![
        body(
            4,
            1,
            vec![
                Op::FnRef(2, FnId(1)),
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Call(3, Callee::Value(2), 1, 1, 0),
                Op::Return(3),
            ],
        ),
        body(1, 1, vec![Op::Return(0)]),
    ]);
    program.bodies[0].cells = vec![0];
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[1] = Op::Load(
        1,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Borrow,
        },
    );
    refuses(&program, 0, 2, STALE);
}
