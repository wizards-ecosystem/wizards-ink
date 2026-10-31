use super::*;

#[test]
fn named_calls_keep_argument_owners_alive_until_the_whole_window_is_seated() {
    for owner in [1, 2] {
        let borrower = if owner == 1 { 2 } else { 1 };
        let mut invalid = program(vec![
            body(
                5,
                0,
                vec![
                    Op::Int(owner, 1),
                    Op::Load(
                        borrower,
                        Operand {
                            place: Place {
                                root: Root::Local(owner),
                                path: 0,
                            },
                            mode: OperandMode::Borrow,
                        },
                    ),
                    Op::Call(0, Callee::Fn(FnId(1)), 1, 2, 0),
                    Op::Unit(4),
                    Op::Return(4),
                ],
            ),
            body(2, 2, vec![Op::Return(0)]),
        ]);
        refuses(&invalid, 0, 2, STALE);
        invalid.bodies[1].cells = vec![borrower - 1];
        refuses(&invalid, 0, 2, STALE);
    }
    let valid = program(vec![
        body(
            5,
            0,
            vec![
                Op::Int(3, 1),
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(3),
                            path: 0,
                        },
                        mode: OperandMode::Borrow,
                    },
                ),
                Op::Load(
                    2,
                    Operand {
                        place: Place {
                            root: Root::Local(3),
                            path: 0,
                        },
                        mode: OperandMode::Borrow,
                    },
                ),
                Op::Call(0, Callee::Fn(FnId(1)), 1, 2, 0),
                Op::Assign(
                    4,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Return(4),
            ],
        ),
        body(2, 2, vec![Op::Return(0)]),
    ]);
    assert_eq!(check(&valid), Ok(()));
}

#[test]
fn named_return_summaries_preserve_external_borrows_across_multiple_calls() {
    let mut program = program(vec![
        returning_caller(2),
        body(1, 1, vec![Op::Return(0)]),
        body(
            3,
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
                Op::Call(2, Callee::Fn(FnId(1)), 1, 1, 0),
                Op::Return(2),
            ],
        ),
    ]);
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[3] = Op::Int(0, 2);
    program.bodies[0].result_ownership[3] = if program.bodies[0].code[3].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[3], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 0, 4, STALE);
}

#[test]
fn recursive_return_summaries_reach_the_caller() {
    let mut program = program(vec![
        body(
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
                Op::Bool(2, true),
                Op::Call(3, Callee::Fn(FnId(1)), 1, 2, 0),
                Op::Unit(4),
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
        ),
        body(
            5,
            2,
            vec![
                Op::JumpIfFalse(1, 5),
                Op::Assign(
                    2,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                Op::Bool(3, false),
                Op::Call(4, Callee::Fn(FnId(1)), 2, 2, 0),
                Op::Return(4),
                Op::Return(0),
            ],
        ),
    ]);
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[4] = Op::Int(0, 2);
    program.bodies[0].result_ownership[4] = if program.bodies[0].code[4].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[4], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 0, 5, STALE);
}

#[test]
fn a_named_return_cannot_be_delivered_over_its_borrowed_owner() {
    let mut program = program(vec![returning_caller(1), body(1, 1, vec![Op::Return(0)])]);
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[2] = Op::Call(0, Callee::Fn(FnId(1)), 1, 1, 0);
    program.bodies[0].result_ownership[2] = if program.bodies[0].code[2].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[2], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    program.bodies[0].code[4] = Op::Assign(
        3,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Copy,
        },
    );
    refuses(&program, 0, 4, STALE);
}

#[test]
fn callee_owned_demands_propagate_through_forwarding_functions() {
    let mut program = program(vec![
        returning_caller(2),
        body(2, 1, vec![Op::Cleanup(1, 1), Op::Unit(1), Op::Return(1)]),
        body(
            3,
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
                Op::Call(2, Callee::Fn(FnId(1)), 1, 1, 0),
                Op::Return(2),
            ],
        ),
    ]);
    program.cleanups.push(scope(vec![drop_slot(0)]));
    program.bodies[0].code[1] = Op::Assign(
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
    refuses(&program, 0, 2, OWNED);
}

#[test]
fn normal_writeback_extraction_requires_an_owned_parameter() {
    let mut program = program(vec![
        body(
            3,
            0,
            vec![
                Op::Int(0, 1),
                Op::Unit(1),
                Op::Call(2, Callee::Fn(FnId(1)), 1, 1, 1),
                Op::Return(2),
            ],
        ),
        body(
            3,
            1,
            vec![
                Op::Int(1, 2),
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
                Op::Unit(2),
                Op::Return(2),
            ],
        ),
    ]);
    program.bodies[1].params[0].mode = crate::vm::code::ParamMode::Inout;
    program.paths = vec![Vec::new()];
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
    program.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: Vec::new(),
        kind: PlanKind::PendingCall { resume: 0 },
    });
    program.bodies[0].unwind[2] = 1;
    assert_eq!(check(&program), Ok(()));
    program.bodies[1].code[1] = Op::Load(
        0,
        Operand {
            place: Place {
                root: Root::Local(1),
                path: 0,
            },
            mode: OperandMode::Borrow,
        },
    );
    refuses(&program, 1, 3, OWNED);
}
