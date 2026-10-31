use super::*;

fn program_with_iteration_and_later_snapshot() -> Program {
    program(vec![body(
        6,
        0,
        vec![
            Op::Unit(1),
            Op::List(0, 1, 1),
            Op::Int(2, 0),
            Op::Assign(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::IterElem(
                4,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
                2,
            ),
            Op::Assign(
                5,
                Operand {
                    place: Place {
                        root: Root::Local(3),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(5),
        ],
    )])
}

#[test]
fn a_resolved_dynamic_place_borrow_keeps_its_original_owner() {
    let mut candidate = program(vec![body(
        4,
        1,
        vec![
            Op::Int(1, 0),
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::Assign(3, Operand::local(0, OperandMode::Copy)),
            Op::IterLen(3, 2),
            Op::Return(3),
        ],
    )]);
    candidate.paths.push(vec![Proj::Index(1)]);
    candidate.bodies[0].scalar_results[0] = Some(super::super::super::super::code::ScalarType::Int);
    candidate.bodies[0].result_ownership[0] =
        super::super::super::super::code::OwnershipClass::None;
    candidate.bodies[0].scalar_results[3] = Some(super::super::super::super::code::ScalarType::Int);
    candidate.bodies[0].result_ownership[3] =
        super::super::super::super::code::OwnershipClass::None;
    assert_eq!(check(&candidate), Ok(()));
    candidate.bodies[0].code[2] = Op::Assign(3, Operand::local(0, OperandMode::Move));
    refuses(&candidate, 0, 3, STALE);
}

#[test]
fn moving_one_field_keeps_borrows_of_disjoint_fields() {
    let mut candidate = program(vec![body(
        4,
        1,
        vec![
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 2,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Assign(3, Operand::local(1, OperandMode::Copy)),
            Op::Return(3),
        ],
    )]);
    candidate.paths.push(vec![Proj::Field(0), Proj::Field(1)]);
    candidate.paths.push(vec![Proj::Field(1)]);
    assert_eq!(check(&candidate), Ok(()));
    candidate.paths[2] = vec![Proj::Field(0), Proj::Field(1)];
    refuses(&candidate, 0, 2, STALE);
    candidate.paths[2] = vec![Proj::Field(0)];
    refuses(&candidate, 0, 2, STALE);
    candidate.paths[1] = vec![Proj::Index(3), Proj::Field(0)];
    candidate.paths[2] = vec![Proj::Field(1)];
    candidate.bodies[0].code.insert(0, Op::Int(3, 0));
    candidate.bodies[0]
        .scalar_results
        .insert(0, Some(super::super::super::super::code::ScalarType::Int));
    candidate.bodies[0]
        .result_ownership
        .insert(0, super::super::super::super::code::OwnershipClass::None);
    candidate.bodies[0].unwind.push(0);
    candidate.bodies[0].spans.push(Span::new(0, 0));
    refuses(&candidate, 0, 3, STALE);
}

#[test]
fn replacing_an_owner_invalidates_a_borrow_even_after_reinitialization() {
    for replacement in [Op::Int(0, 2), Op::Release(0)] {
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
                Op::Unit(3),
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
        assert_eq!(check(&program), Ok(()));
        program.bodies[0].code[2] = replacement;
        program.bodies[0].result_ownership[2] =
            if program.bodies[0].code[2].assigned_reg().is_some()
                && !matches!(program.bodies[0].code[2], Op::Store(..))
            {
                crate::vm::code::OwnershipClass::Counted
            } else {
                crate::vm::code::OwnershipClass::None
            };
        refuses(&program, 0, 3, STALE);
    }
}

#[test]
fn dead_stale_borrows_can_be_released_or_overwritten() {
    for retire in [Op::Release(1), Op::Unit(1)] {
        assert_eq!(
            check(&program(vec![body(
                3,
                0,
                vec![
                    Op::Int(0, 1),
                    Op::Load(
                        1,
                        Operand {
                            place: Place {
                                root: Root::Local(0),
                                path: 0
                            },
                            mode: OperandMode::Borrow
                        }
                    ),
                    Op::Assign(
                        2,
                        Operand {
                            place: Place {
                                root: Root::Local(1),
                                path: 0
                            },
                            mode: OperandMode::Copy
                        }
                    ),
                    Op::Int(0, 2),
                    retire,
                    Op::Return(2),
                ],
            )])),
            Ok(())
        );
    }
}

#[test]
fn repeating_the_same_writer_does_not_restore_an_earlier_borrow() {
    let mut program = program(vec![body(
        4,
        0,
        vec![
            Op::Bool(2, true),
            Op::Unit(1),
            Op::Bool(0, true),
            Op::JumpIfFalse(2, 6),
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
            Op::Bool(2, false),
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
            Op::Jump(2),
        ],
    )]);
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[4] = Op::Load(
        1,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Borrow,
        },
    );
    refuses(&program, 0, 6, STALE);
}

#[test]
fn local_borrows_cannot_escape_the_retiring_frame() {
    let mut program = program(vec![body(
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
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[3] = Op::Return(1);
    program.bodies[0].result_ownership[3] = if program.bodies[0].code[3].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[3], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 0, 3, ESCAPE);
}

#[test]
fn cleanup_and_pending_cleanup_require_owned_slots() {
    for pending in [false, true] {
        let mut program = program(vec![body(
            4,
            0,
            vec![
                Op::Int(0, 1),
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
                if pending {
                    Op::Unit(3)
                } else {
                    Op::Cleanup(2, 1)
                },
                Op::Unit(3),
                Op::Return(3),
            ],
        )]);
        program.cleanups.push(CleanupPlan {
            retiring: None,
            vacancies: Vec::new(),
            entries: vec![drop_slot(1)],
            kind: if pending {
                PlanKind::PendingCall { resume: 0 }
            } else {
                PlanKind::Scope
            },
        });
        if pending {
            program.bodies[0].unwind[2] = 1;
        }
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
}

#[test]
fn consuming_iteration_requires_an_owner_and_invalidates_existing_borrows() {
    let mut program = program(vec![body(
        5,
        0,
        vec![
            Op::Unit(1),
            Op::List(0, 1, 1),
            Op::Int(2, 0),
            Op::Assign(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::IterElem(
                4,
                Operand {
                    place: Place {
                        root: Root::Local(3),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
                2,
            ),
            Op::Return(4),
        ],
    )]);
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[3] = Op::Load(
        3,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Borrow,
        },
    );
    refuses(&program, 0, 4, OWNED);

    let mut program = program_with_iteration_and_later_snapshot();
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[3] = Op::Load(
        3,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Borrow,
        },
    );
    refuses(&program, 0, 5, STALE);
}
