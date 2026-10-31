use super::*;

use crate::check::types::ModuleId;
use crate::span::Span;
use crate::vm::code::Body;
use crate::vm::code::{Callee, CleanupPlan, PlanKind, Writeback};

fn body(registers: u32, code: Vec<Op>) -> Body {
    Body {
        failure_metadata: None,
        name: "f".into(),
        module: ModuleId(0),
        span: Span::new(0, 0),
        site: None,
        params: vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            0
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
        reuse_capacity: code.len() as u32,
        copy_calls: Vec::new(),
        retires_argument: false,
        cells: Vec::new(),
        spans: vec![Span::new(0, 0); code.len()],
        code,
    }
}

fn argument_program(between: Vec<Op>) -> Program {
    let mut code = vec![Op::Load(
        1,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Copy,
        },
    )];
    code.extend(between);
    code.extend([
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
        Op::Call(3, Callee::Fn(crate::check::types::FnId(0)), 2, 1, 0),
        Op::Return(3),
    ]);
    let mut caller = body(5, code);
    caller.params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    let mut callee = body(3, vec![Op::Format(2, 0, 0), Op::Return(2)]);
    callee.params = caller.params.clone();
    Program {
        bodies: vec![caller, callee],
        fns: vec![crate::vm::code::BodyId(1)],
        ..Program::default()
    }
}

#[test]
fn copy_inout_strengthening_uses_unobserved_non_linear_roots() {
    use crate::vm::code::{ParamDecl, ParamMode};
    for (path, class, cell, expected) in [
        (0, OwnershipClass::Counted, false, OperandMode::Move),
        (1, OwnershipClass::Counted, false, OperandMode::Move),
        (2, OwnershipClass::Counted, false, OperandMode::Move),
        (3, OwnershipClass::Counted, false, OperandMode::Move),
        (4, OwnershipClass::Counted, false, OperandMode::Copy),
        (1, OwnershipClass::Linear, false, OperandMode::Copy),
        (1, OwnershipClass::Counted, true, OperandMode::Copy),
    ] {
        let mut b = body(
            3,
            vec![Op::Call(2, Callee::Value(1), 2, 0, 0), Op::Return(2)],
        );
        b.params.push(ParamDecl {
            mode: ParamMode::ByValue,
            ownership: class,
        });
        if cell {
            b.cells.push(0);
        }
        let mut program = Program {
            bodies: vec![b],
            paths: vec![
                vec![],
                vec![Proj::Field(0)],
                vec![Proj::Index(1)],
                vec![Proj::Key(1)],
                vec![Proj::Slice(1)],
            ],
            ..Program::default()
        };
        program.writebacks[0] = vec![Writeback {
            param: 0,
            source: Operand {
                place: Place {
                    root: Root::Local(0),
                    path,
                },
                mode: OperandMode::Copy,
            },
            ownership: OwnershipClass::Counted,
            span: Span::new(0, 0),
            return_plan: 0,
        }];
        strengthen_inout_seating(&mut program);
        let Op::Call(_, _, _, _, table) = program.bodies[0].code[0] else {
            unreachable!()
        };
        assert_eq!(program.writebacks[table as usize][0].source.mode, expected);
    }
}

#[test]
fn vacancy_claims_follow_cleanup_transfer_and_call_delivery_prefixes() {
    use crate::vm::code::{BodyId, CleanupDrop, ParamDecl, ParamMode};
    let selected = Place {
        root: Root::Local(0),
        path: 1,
    };
    for call in [false, true] {
        let code = if call {
            vec![Op::Call(2, Callee::Value(3), 4, 0, 1), Op::Return(2)]
        } else {
            vec![
                Op::Load(
                    2,
                    Operand {
                        place: selected,
                        mode: OperandMode::Move,
                    },
                ),
                Op::Unit(3),
                Op::Cleanup(3, 1),
                Op::Return(3),
            ]
        };
        let mut b = body(5, code);
        b.params = vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: OwnershipClass::Linear,
            },
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: OwnershipClass::None,
            },
        ];
        b.result_ownership.fill(OwnershipClass::None);
        if !call {
            b.result_ownership[0] = OwnershipClass::Linear;
        }
        let mut program = Program {
            bodies: vec![b],
            paths: vec![Vec::new(), vec![Proj::Index(1)]],
            ..Program::default()
        };
        program.cleanups.push(CleanupPlan {
            retiring: None,
            entries: vec![CleanupDrop {
                slot: 0,
                moved: Vec::new(),
            }],
            kind: PlanKind::Scope,
            vacancies: Vec::new(),
        });
        if call {
            program.writebacks.push(vec![Writeback {
                param: 0,
                source: Operand {
                    place: selected,
                    mode: OperandMode::Move,
                },
                ownership: OwnershipClass::Linear,
                span: Span::new(0, 0),
                return_plan: 1,
            }]);
        }
        let mut plans = std::collections::HashMap::new();
        annotate_disposition(&mut program, BodyId(0), &[], &mut plans);
        annotate_vacancies(&mut program, &mut plans);
        let pc = if call { 0 } else { 2 };
        let active = &program.cleanups[program.bodies[0].unwind[pc] as usize];
        let PlanKind::PendingCall { resume } = active.kind else {
            panic!("ownership handoff")
        };
        let resume = &program.cleanups[resume as usize];
        if call {
            assert!(active.vacancies.is_empty());
            assert_eq!(resume.vacancies, [selected]);
            let Op::Call(_, _, _, _, table) = program.bodies[0].code[0] else {
                unreachable!()
            };
            assert_eq!(
                program.cleanups[program.writebacks[table as usize][0].return_plan as usize]
                    .vacancies,
                [selected]
            );
            assert!(
                program.cleanups[program.bodies[0].unwind[1] as usize]
                    .vacancies
                    .is_empty()
            );
        } else {
            assert_eq!(active.vacancies, [selected]);
            assert!(resume.vacancies.is_empty());
        }
    }
}

#[test]
fn cleanup_callback_scratch_is_not_live_on_an_alternative_edge() {
    let mut b = body(
        4,
        vec![
            Op::Bool(0, true),
            Op::JumpIfFalse(0, 4),
            Op::Cleanup(1, 1),
            Op::Jump(6),
            Op::Str(1, 0),
            Op::Panic(1),
            Op::Unit(2),
            Op::Return(2),
        ],
    );
    b.scalar[0] = true;
    let mut program = Program {
        bodies: vec![b],
        strings: vec!["unreachable".into()],
        cleanups: vec![CleanupPlan::EMPTY_SCOPE, CleanupPlan::EMPTY_SCOPE],
        ..Program::default()
    };
    optimize(&mut program);
    assert!(!program.bodies[0].code.contains(&Op::Release(1)));
}

#[test]
fn a_tail_without_an_original_continuation_has_no_inserted_release() {
    let code = vec![Op::Str(0, 0), Op::Format(1, 0, 0)];
    let mut program = Program {
        bodies: vec![body(2, code.clone())],
        ..Program::default()
    };
    optimize(&mut program);
    assert_eq!(program.bodies[0].code, code);
}

#[test]
fn cleanup_callback_scratch_is_not_an_owner_to_release() {
    let mut b = body(3, vec![Op::Cleanup(1, 1), Op::Unit(2), Op::Return(2)]);
    b.params.push(crate::vm::code::ParamDecl {
        mode: crate::vm::code::ParamMode::ByValue,
        ownership: OwnershipClass::Linear,
    });
    b.result_ownership.fill(OwnershipClass::None);
    let mut program = Program {
        bodies: vec![b],
        ..Program::default()
    };
    program.cleanups.push(CleanupPlan {
        retiring: None,
        entries: vec![super::super::code::CleanupDrop {
            slot: 0,
            moved: Vec::new(),
        }],
        vacancies: Vec::new(),
        kind: PlanKind::Scope,
    });
    optimize(&mut program);
    assert!(!program.bodies[0].code.contains(&Op::Release(1)));
}

#[test]
fn ownership_flow_keeps_only_block_entries_and_replays_moves_and_cleanup() {
    let mut b = body(
        3,
        vec![
            Op::Assign(1, Operand::local(0, OperandMode::Move)),
            Op::Unit(2),
            Op::Cleanup(2, 1),
            Op::Return(2),
        ],
    );
    b.params.push(crate::vm::code::ParamDecl {
        mode: crate::vm::code::ParamMode::ByValue,
        ownership: OwnershipClass::Linear,
    });
    b.result_ownership = vec![
        OwnershipClass::Linear,
        OwnershipClass::None,
        OwnershipClass::None,
        OwnershipClass::None,
    ];
    let mut program = Program {
        bodies: vec![b],
        ..Program::default()
    };
    program.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: vec![super::super::code::CleanupDrop {
            slot: 1,
            moved: Vec::new(),
        }],
        kind: PlanKind::Scope,
    });
    let body = &program.bodies[0];
    let flow = OwnershipFlow::new(&program, body);
    assert_eq!(flow.entries.len(), 1);
    assert_eq!(
        flow.state_before(&program, body, 0),
        [
            OwnershipClass::Linear,
            OwnershipClass::None,
            OwnershipClass::None
        ]
    );
    assert_eq!(
        flow.state_before(&program, body, 1),
        [
            OwnershipClass::None,
            OwnershipClass::Linear,
            OwnershipClass::None
        ]
    );
    assert_eq!(
        flow.state_before(&program, body, 3),
        [OwnershipClass::None; 3]
    );
}

#[test]
fn ownership_flow_joins_linear_classes_and_reaches_loop_fixed_point() {
    let mut b = body(
        3,
        vec![
            Op::JumpIfFalse(0, 3),
            Op::Assign(2, Operand::local(1, OperandMode::Copy)),
            Op::Jump(4),
            Op::Unit(2),
            Op::JumpIfFalse(0, 1),
            Op::Return(0),
        ],
    );
    b.params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: OwnershipClass::None,
        },
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: OwnershipClass::Linear,
        },
    ];
    b.result_ownership = vec![
        OwnershipClass::None,
        OwnershipClass::Linear,
        OwnershipClass::None,
        OwnershipClass::None,
        OwnershipClass::None,
        OwnershipClass::None,
    ];
    let program = Program {
        bodies: vec![b],
        ..Program::default()
    };
    let body = &program.bodies[0];
    let flow = OwnershipFlow::new(&program, body);
    assert_eq!(
        flow.state_before(&program, body, 4)[2],
        OwnershipClass::Linear
    );
    let mut visited = Vec::new();
    flow.walk(&program, body, |pc, classes| {
        visited.push((pc, classes.to_vec()))
    });
    assert_eq!(visited.len(), body.code.len());
    for (pc, classes) in visited {
        assert_eq!(classes, flow.state_before(&program, body, pc));
    }
}

#[test]
fn only_the_last_use_moves() {
    let mut program = Program {
        bodies: vec![body(
            3,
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
        )],
        ..Program::default()
    };
    optimize(&mut program);

    assert!(matches!(
        program.bodies[0].code[0],
        Op::Load(
            1,
            Operand {
                place: Place { root: _, path: 0 },
                mode: OperandMode::Move
            }
        )
    ));
    assert!(matches!(
        program.bodies[0].code[1],
        Op::Assign(
            2,
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0
                },
                mode: OperandMode::Move
            }
        )
    ));
}

#[test]
fn an_existing_release_remains_the_only_disposal() {
    let mut program = Program {
        bodies: vec![body(
            3,
            vec![
                Op::Str(0, 0),
                Op::Format(1, 0, 0),
                Op::Release(0),
                Op::Return(1),
            ],
        )],
        ..Program::default()
    };
    optimize(&mut program);
    assert_eq!(
        program.bodies[0]
            .code
            .iter()
            .filter(|op| matches!(op, Op::Release(0)))
            .count(),
        1
    );
}

#[test]
fn a_dead_non_consuming_use_is_released_immediately() {
    let mut program = Program {
        bodies: vec![body(
            2,
            vec![Op::Str(0, 0), Op::Format(1, 0, 0), Op::Return(1)],
        )],
        ..Program::default()
    };

    optimize(&mut program);

    assert_eq!(
        program.bodies[0].code,
        vec![
            Op::Str(0, 0),
            Op::Format(1, 0, 0),
            Op::Release(0),
            Op::Return(1),
        ]
    );
}

#[test]
fn a_projection_borrows_a_stable_local_base() {
    let mut program = Program {
        bodies: vec![body(
            4,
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
                Op::Int(2, 0),
                Op::ReadPath(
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
        )],
        paths: vec![vec![Proj::Index(2)]],
        ..Program::default()
    };
    program.bodies[0].params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];

    optimize(&mut program);

    assert!(matches!(
        program.bodies[0].code[0],
        Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0
                },
                mode: OperandMode::Borrow
            }
        )
    ));
}

#[test]
fn projection_borrowing_refuses_consumed_and_mutated_owners() {
    for change in [
        Op::Call(4, Callee::Fn(crate::check::types::FnId(0)), 0, 1, 0),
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
    ] {
        let mut caller = body(
            5,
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
                Op::Int(2, 0),
                change,
                Op::ReadPath(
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
        caller.params = vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            1
        ];
        let mut program = Program {
            bodies: vec![caller],
            paths: vec![vec![Proj::Index(2)]],
            ..Program::default()
        };
        optimize(&mut program);
        assert!(matches!(
            program.bodies[0].code[0],
            Op::Load(
                _,
                Operand {
                    mode: OperandMode::Copy,
                    ..
                }
            )
        ));
    }
}

#[test]
fn a_call_argument_borrows_its_stable_owner_through_seating() {
    let mut program = argument_program(vec![Op::Int(4, 7)]);
    optimize(&mut program);
    assert_eq!(
        program.bodies[0].code[0],
        Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0
                },
                mode: OperandMode::Borrow
            }
        )
    );
    assert!(program.bodies[0].code.contains(&Op::Assign(
        2,
        Operand {
            place: Place {
                root: Root::Local(1),
                path: 0
            },
            mode: OperandMode::Move
        }
    )));
    assert!(!program.bodies[0].code.contains(&Op::Release(0)));
}

#[test]
fn call_argument_borrowing_refuses_owner_changes_and_unknown_intervals() {
    for between in [
        vec![Op::Int(0, 2)],
        vec![Op::Store(
            Place {
                root: Root::Local(0),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(4),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        )],
        vec![Op::Release(0)],
        vec![Op::Assign(
            4,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        )],
        vec![Op::Load(
            4,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        )],
        vec![Op::Call(
            4,
            Callee::Fn(crate::check::types::FnId(0)),
            4,
            0,
            0,
        )],
        vec![Op::CallDefault(4, super::super::code::BodyId(0))],
        vec![Op::JumpIfFalse(0, 2)],
    ] {
        let mut program = argument_program(between);
        optimize(&mut program);
        assert!(!matches!(
            program.bodies[0].code[0],
            Op::Load(
                _,
                Operand {
                    mode: OperandMode::Borrow,
                    ..
                }
            )
        ));
    }
}

#[test]
fn call_argument_borrowing_refuses_cells_and_resource_owners() {
    let mut cell = argument_program(Vec::new());
    cell.bodies[0].cells.push(0);
    optimize(&mut cell);
    assert!(matches!(
        cell.bodies[0].code[0],
        Op::Load(
            _,
            Operand {
                mode: OperandMode::Copy,
                ..
            }
        )
    ));

    let mut resource = argument_program(Vec::new());
    resource.bodies[0].params[0].ownership = OwnershipClass::Linear;
    optimize(&mut resource);
    assert!(matches!(
        resource.bodies[0].code[0],
        Op::Load(
            _,
            Operand {
                mode: OperandMode::Copy,
                ..
            }
        )
    ));
}

#[test]
fn call_argument_borrowing_checks_the_complete_call_boundary() {
    let call = Callee::Fn(crate::check::types::FnId(0));
    for code in [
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
            Op::Call(3, call, 0, 2, 0),
        ],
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
            Op::Call(0, call, 1, 1, 0),
        ],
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
            Op::Call(3, call, 1, 1, 1),
        ],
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
            Op::Call(3, call, 1, 1, 0),
            Op::Assign(
                4,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
        ],
    ] {
        let mut program = argument_program(Vec::new());
        let count = code
            .iter()
            .find_map(|op| match op {
                Op::Call(_, _, _, count, _) => Some(*count),
                _ => None,
            })
            .unwrap();
        let declaration = program.bodies[1].params[0];
        program.bodies[1].params.resize(count as usize, declaration);
        program.bodies[0] = body(5, code);
        program.bodies[0].params = vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            1
        ];
        program.paths.push(Vec::new());
        program.writebacks.push(vec![super::super::code::Writeback {
            param: 0,
            ownership: crate::vm::code::OwnershipClass::Counted,
            source: crate::vm::code::Operand {
                place: crate::vm::code::Place {
                    root: Root::Local(4),
                    path: 0,
                },
                mode: crate::vm::code::Mode::Move,
            },
            span: Span::new(0, 0),
            return_plan: 0,
        }]);
        optimize(&mut program);
        assert!(!matches!(
            program.bodies[0].code[0],
            Op::Load(
                _,
                Operand {
                    mode: OperandMode::Borrow,
                    ..
                }
            )
        ));
    }
}

#[test]
fn call_argument_borrowing_stays_inside_one_control_flow_block() {
    let mut program = argument_program(Vec::new());
    program.bodies[0].code.push(Op::Jump(1));
    program.bodies[0].spans.push(Span::new(0, 0));
    program.bodies[0].scalar_results.push(None);
    program.bodies[0]
        .result_ownership
        .push(OwnershipClass::None);
    program.bodies[0].unwind.push(0);
    optimize(&mut program);
    assert!(matches!(
        program.bodies[0].code[0],
        Op::Load(
            _,
            Operand {
                mode: OperandMode::Copy,
                ..
            }
        )
    ));
}

#[test]
fn immediate_scalar_registers_need_no_release() {
    let mut program = Program {
        bodies: vec![body(
            2,
            vec![Op::Int(0, 7), Op::Format(1, 0, 0), Op::Return(1)],
        )],
        ..Program::default()
    };
    program.bodies[0].scalar[0] = true;

    optimize(&mut program);

    assert!(
        !program.bodies[0]
            .code
            .iter()
            .any(|op| matches!(op, Op::Release(0)))
    );
}

#[test]
fn conditional_edges_release_only_the_values_dead_on_that_edge() {
    let mut program = Program {
        bodies: vec![body(
            4,
            vec![
                Op::Bool(0, true),
                Op::Str(1, 0),
                Op::JumpIfFalse(0, 5),
                Op::Format(2, 1, 0),
                Op::Return(2),
                Op::Unit(3),
                Op::Return(3),
            ],
        )],
        ..Program::default()
    };

    optimize(&mut program);

    let code = &program.bodies[0].code;
    let Op::JumpIfFalse(_, target) = code[2] else {
        panic!("the conditional remains a conditional")
    };
    assert!(matches!(code[3], Op::Release(0)));
    assert!(matches!(code[target as usize], Op::Release(0)));
    assert!(matches!(code[target as usize + 1], Op::Release(1)));
    let Op::Jump(target) = code[target as usize + 2] else {
        panic!("the split edge rejoins the original target")
    };
    assert!(matches!(code[target as usize], Op::Unit(3)));
}
