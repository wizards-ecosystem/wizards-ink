use super::*;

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
