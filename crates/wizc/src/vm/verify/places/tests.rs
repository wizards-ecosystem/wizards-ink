use crate::ast::{ClosureId, ItemId};
use crate::check::types::{FnId, ModuleId};
use crate::project;
use crate::span::Span;
use crate::vm::code::{CleanupDrop, CleanupPlan, Mode, Operand, Place, PlanKind, Writeback};
use crate::vm::verify::tests::fixture_body;
use crate::vm::verify::*;

use super::{CURSOR, HOLE, SHARED};

const WINDOW: &str = "a closure capture window covers every capture its body uses";

fn body(registers: u32, params: u32, code: Vec<Op>) -> Body {
    fixture_body("place fixture", registers, params, code)
}

fn program(registers: u32, params: u32, code: Vec<Op>, paths: Vec<Vec<Proj>>) -> Program {
    let mut program = Program {
        bodies: vec![body(registers, params, code)],
        fns: vec![BodyId(0)],
        paths,
        ..Program::default()
    };
    let loads: Vec<_> = program.bodies[0]
        .code
        .iter()
        .enumerate()
        .filter_map(|(pc, op)| matches!(op, Op::Load(..)).then_some((pc, *op)))
        .collect();
    program.finish_places();
    for (pc, op) in loads {
        program.bodies[0].code[pc] = op;
    }
    program
}

fn check(program: &Program) -> Result<(), ExecutionError> {
    verify(program)
}

fn refuses(program: &Program, body: u32, pc: u32, invariant: &'static str) {
    assert_eq!(
        check(program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(body),
            pc: Some(pc),
            invariant,
        })
    );
}

fn field(index: u32) -> Vec<Proj> {
    vec![Proj::Field(index)]
}

fn consuming_loop(exit: Op) -> Program {
    program(
        5,
        1,
        vec![
            Op::Int(1, 0),
            Op::IterLen(2, 0),
            Op::JumpIfIntGe(1, 2, 5),
            Op::IterElem(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: Mode::Move,
                },
                1,
            ),
            Op::IncrementInt(1, 2),
            exit,
            Op::Unit(4),
            Op::Return(4),
        ],
        Vec::new(),
    )
}

fn closure_program(window: Vec<CaptureSrc>, closure: Vec<Op>) -> Program {
    let mut program = program(
        2,
        1,
        vec![Op::Closure(1, BodyId(1), 0), Op::Return(1)],
        vec![field(0)],
    );
    let site = ClosureId::new(ItemId::Main, 0);
    let mut body = body(3, 0, closure);
    body.site = Some((ModuleId(0), site));
    let required = body
        .code
        .iter()
        .filter_map(|op| match op {
            Op::Load(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Capture(index),
                            path: 0,
                        },
                    mode: Mode::Copy,
                },
            )
            | Op::WritePath(
                Place {
                    root: Root::Capture(index),
                    path: _,
                },
                Operand {
                    place:
                        Place {
                            root: Root::Local(_),
                            path: 0,
                        },
                    mode: Mode::Copy,
                },
            ) => Some(*index as usize + 1),
            _ => None,
        })
        .max()
        .unwrap_or(0)
        .max(window.len());
    body.captures = (0..required)
        .map(|index| crate::vm::code::CaptureDecl {
            storage: match window.get(index) {
                Some(
                    CaptureSrc::Shared(Root::Local(_) | Root::Capture(_))
                    | CaptureSrc::Boxed(Root::Local(_) | Root::Capture(_)),
                ) => crate::vm::code::CaptureStorage::Cell,
                _ => crate::vm::code::CaptureStorage::Snapshot,
            },
            ownership: crate::vm::code::OwnershipClass::Counted,
        })
        .collect();
    program.bodies.push(body);
    program.closure_bodies.insert((0, site), BodyId(1));
    program.captures.push(window);
    program
}

fn compile_source(source: &str) -> Result<Program, ExecutionError> {
    let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
    assert!(module.syntax_diagnostics().is_empty());
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    crate::vm::compile(&checked, &units)
}

#[test]
fn a_taken_field_is_readable_only_through_disjoint_fields_until_refilled() {
    let valid = || {
        program(
            4,
            2,
            vec![
                Op::Load(
                    2,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 1,
                        },
                        mode: Mode::Move,
                    },
                ),
                Op::ReadPath(
                    3,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 1,
                        },
                        mode: Mode::Copy,
                    },
                ),
                Op::WritePath(
                    Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    Operand {
                        place: Place {
                            root: Root::Local(1),
                            path: 0,
                        },
                        mode: Mode::Copy,
                    },
                ),
                Op::Return(0),
            ],
            vec![field(0), field(1), vec![Proj::Field(0), Proj::Field(1)]],
        )
    };
    assert_eq!(check(&valid()), Ok(()));

    let mut same_field = valid();
    same_field.bodies[0].code[1] = Op::ReadPath(
        3,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 1,
            },
            mode: Mode::Copy,
        },
    );
    refuses(&same_field, 0, 1, HOLE);

    let mut unfilled = valid();
    unfilled.bodies[0].code[2] = Op::Unit(3);
    unfilled.bodies[0].result_ownership[2] = if unfilled.bodies[0].code[2].assigned_reg().is_some()
        && !matches!(unfilled.bodies[0].code[2], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&unfilled, 0, 3, HOLE);

    let mut through_hole = valid();
    through_hole.bodies[0].code[2] = Op::WritePath(
        Place {
            root: Root::Local(0),
            path: 3,
        },
        Operand {
            place: Place {
                root: Root::Local(1),
                path: 0,
            },
            mode: Mode::Copy,
        },
    );
    refuses(&through_hole, 0, 2, HOLE);
}

#[test]
fn a_join_refills_a_hole_only_when_every_incoming_path_refilled_it() {
    let mut program = program(
        4,
        3,
        vec![
            Op::Load(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: Mode::Move,
                },
            ),
            Op::JumpIfFalse(1, 4),
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: Mode::Copy,
                },
            ),
            Op::Jump(5),
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: Mode::Copy,
                },
            ),
            Op::Return(0),
        ],
        vec![field(0)],
    );
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[4] = Op::Unit(3);
    program.bodies[0].result_ownership[4] = if program.bodies[0].code[4].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[4], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 0, 5, HOLE);
}

#[test]
fn a_backward_edge_carries_an_unfilled_hole_to_the_next_take() {
    let mut program = program(
        4,
        2,
        vec![
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: Mode::Move,
                },
            ),
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: Mode::Copy,
                },
            ),
            Op::JumpIfTrue(1, 0),
            Op::Unit(3),
            Op::Return(3),
        ],
        vec![field(0)],
    );
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[1] = Op::Unit(3);
    program.bodies[0].result_ownership[1] = if program.bodies[0].code[1].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[1], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 0, 0, HOLE);
}

#[test]
fn dynamic_indices_refill_only_through_the_same_unchanged_register() {
    let valid = || {
        program(
            5,
            3,
            vec![
                Op::Load(
                    3,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 1,
                        },
                        mode: Mode::Move,
                    },
                ),
                Op::WritePath(
                    Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    Operand {
                        place: Place {
                            root: Root::Local(3),
                            path: 0,
                        },
                        mode: Mode::Copy,
                    },
                ),
                Op::Return(0),
            ],
            vec![vec![Proj::Index(1)], vec![Proj::Index(2)]],
        )
    };
    assert_eq!(check(&valid()), Ok(()));

    let mut other_register = valid();
    other_register.bodies[0].code[1] = Op::WritePath(
        Place {
            root: Root::Local(0),
            path: 2,
        },
        Operand {
            place: Place {
                root: Root::Local(3),
                path: 0,
            },
            mode: Mode::Copy,
        },
    );
    refuses(&other_register, 0, 2, HOLE);

    let mut changed_index = valid();
    changed_index.bodies[0].code.insert(1, Op::Int(1, 0));
    changed_index.bodies[0] = body(5, 3, changed_index.bodies[0].code.clone());
    refuses(&changed_index, 0, 3, HOLE);

    let mut possibly_same_element = valid();
    possibly_same_element.bodies[0].code[1] = Op::ReadPath(
        4,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 2,
            },
            mode: Mode::Copy,
        },
    );
    refuses(&possibly_same_element, 0, 1, HOLE);
}

#[test]
fn a_slice_window_refills_only_through_the_same_unchanged_register() {
    let valid = || {
        program(
            6,
            4,
            vec![
                Op::Load(4, Operand::at(Root::Local(0), 1, Mode::Move)),
                Op::WritePath(
                    Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    Operand::local(4, Mode::Copy),
                ),
                Op::ReadPath(5, Operand::at(Root::Local(0), 0, Mode::Copy)),
                Op::Return(5),
            ],
            vec![
                vec![Proj::Slice(1), Proj::Index(2)],
                vec![Proj::Slice(3), Proj::Index(2)],
            ],
        )
    };
    assert_eq!(check(&valid()), Ok(()));

    let mut other_window = valid();
    other_window.bodies[0].code[1] = Op::WritePath(
        Place {
            root: Root::Local(0),
            path: 2,
        },
        Operand::local(4, Mode::Copy),
    );
    refuses(&other_window, 0, 2, HOLE);

    let mut changed_range = valid();
    changed_range.bodies[0].code.insert(1, Op::Unit(1));
    changed_range.bodies[0] = body(6, 4, changed_range.bodies[0].code.clone());
    refuses(&changed_range, 0, 3, HOLE);

    let mut possibly_same_window = valid();
    possibly_same_window.bodies[0].code[1] =
        Op::ReadPath(5, Operand::at(Root::Local(0), 2, Mode::Copy));
    refuses(&possibly_same_window, 0, 1, HOLE);
}

#[test]
fn consuming_iteration_takes_only_elements_past_its_cursor() {
    assert_eq!(check(&consuming_loop(Op::Release(0))), Ok(()));

    let mut unadvanced = consuming_loop(Op::Release(0));
    unadvanced.bodies[0].code[4] = Op::Jump(2);
    unadvanced.bodies[0].result_ownership[4] =
        if unadvanced.bodies[0].code[4].assigned_reg().is_some()
            && !matches!(unadvanced.bodies[0].code[4], Op::Store(..))
        {
            crate::vm::code::OwnershipClass::Counted
        } else {
            crate::vm::code::OwnershipClass::None
        };
    refuses(&unadvanced, 0, 3, CURSOR);

    let mut rewound = consuming_loop(Op::Release(0));
    rewound.bodies[0].code[4] = Op::Jump(0);
    rewound.bodies[0].result_ownership[4] = if rewound.bodies[0].code[4].assigned_reg().is_some()
        && !matches!(rewound.bodies[0].code[4], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&rewound, 0, 3, CURSOR);

    refuses(&consuming_loop(Op::Return(0)), 0, 5, HOLE);
}

#[test]
fn an_inout_writeback_cannot_hand_a_hole_to_its_callee() {
    let mut program = program(
        4,
        1,
        vec![
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: Mode::Move,
                },
            ),
            Op::Call(3, Callee::Fn(FnId(1)), 1, 1, 1),
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: Mode::Copy,
                },
            ),
            Op::Return(0),
        ],
        vec![field(0), field(1)],
    );
    program
        .bodies
        .push(body(2, 1, vec![Op::Unit(1), Op::Return(1)]));
    program.fns.push(BodyId(1));
    program.writebacks.push(vec![Writeback {
        param: 0,
        ownership: crate::vm::code::OwnershipClass::Counted,
        source: crate::vm::code::Operand {
            place: crate::vm::code::Place {
                root: Root::Local(0),
                path: 2,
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
    program.bodies[1].params[0].mode = crate::vm::code::ParamMode::Inout;
    program.bodies[0].unwind[1] = 1;
    assert_eq!(check(&program), Ok(()));
    program.writebacks[1][0].source.place.path = 1;
    refuses(&program, 0, 1, HOLE);
}

#[test]
fn a_tuple_assignment_source_leaf_is_taken_once() {
    let mut program = program(
        6,
        4,
        vec![
            Op::Tuple(4, 2, 2),
            Op::TupleWrite(
                Root::Local(0),
                0,
                4,
                1,
                crate::vm::code::OwnershipClass::Counted,
            ),
            Op::TupleWrite(
                Root::Local(1),
                0,
                4,
                2,
                crate::vm::code::OwnershipClass::Counted,
            ),
            Op::Release(4),
            Op::Tuple(5, 0, 2),
            Op::Return(5),
        ],
        vec![Vec::new(), field(0), field(1)],
    );
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[2] = Op::TupleWrite(
        Root::Local(1),
        0,
        4,
        1,
        crate::vm::code::OwnershipClass::Counted,
    );
    program.bodies[0].result_ownership[2] = if program.bodies[0].code[2].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[2], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 0, 2, HOLE);
}

#[test]
fn a_capture_hole_must_be_refilled_before_other_code_can_run() {
    let valid = vec![
        Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Capture(0),
                    path: 1,
                },
                mode: Mode::Move,
            },
        ),
        Op::WritePath(
            Place {
                root: Root::Capture(0),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: Mode::Copy,
            },
        ),
        Op::ScopeExit,
        Op::Unit(2),
        Op::Return(2),
    ];
    let window = vec![CaptureSrc::Snapshot(Operand {
        place: Place {
            root: Root::Local(0),
            path: 0,
        },
        mode: Mode::Copy,
    })];
    assert_eq!(
        check(&closure_program(window.clone(), valid.clone())),
        Ok(())
    );
    let mut shared = valid;
    shared.swap(1, 2);
    refuses(&closure_program(window, shared), 1, 1, SHARED);
}

#[test]
fn a_first_path_move_or_capture_decomposition_opens_a_hole() {
    let moved = program(
        3,
        1,
        vec![
            Op::ReadPath(1, Operand::at(Root::Local(0), 0, Mode::Move)),
            Op::ReadPath(2, Operand::at(Root::Local(0), 0, Mode::Copy)),
            Op::Return(0),
        ],
        vec![field(0)],
    );
    refuses(&moved, 0, 1, HOLE);
    let window = vec![CaptureSrc::Snapshot(Operand::local(0, Mode::Copy))];
    let mut decomposed = closure_program(
        window,
        vec![
            Op::Decompose(1, Operand::at(Root::Capture(0), 0, Mode::Move), 0),
            Op::Load(2, Operand::at(Root::Capture(0), 1, Mode::Copy)),
            Op::Return(2),
        ],
    );
    decomposed
        .decompositions
        .push(crate::vm::code::Decomposition {
            nominal: crate::check::types::StructId(0),
            fields: vec![crate::vm::code::OwnershipClass::Counted],
        });
    refuses(&decomposed, 1, 1, HOLE);
}

#[test]
fn a_closure_window_covers_every_capture_its_body_uses() {
    let code = vec![
        Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Capture(1),
                    path: 0,
                },
                mode: Mode::Copy,
            },
        ),
        Op::Return(1),
    ];
    let covered = vec![
        CaptureSrc::Snapshot(Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: Mode::Copy,
        }),
        CaptureSrc::Snapshot(Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: Mode::Copy,
        }),
    ];
    assert_eq!(
        check(&closure_program(covered.clone(), code.clone())),
        Ok(())
    );
    refuses(
        &closure_program(
            vec![CaptureSrc::Snapshot(Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: Mode::Copy,
            })],
            code,
        ),
        0,
        0,
        WINDOW,
    );

    let nested = vec![Op::Closure(1, BodyId(1), 1), Op::Return(1)];
    let mut inherited = closure_program(covered, nested);
    inherited.captures.push(vec![
        CaptureSrc::Snapshot(Operand {
            place: Place {
                root: Root::Capture(1),
                path: 0,
            },
            mode: Mode::Copy,
        }),
        CaptureSrc::Snapshot(Operand {
            place: Place {
                root: Root::Capture(0),
                path: 0,
            },
            mode: Mode::Copy,
        }),
    ]);
    assert_eq!(check(&inherited), Ok(()));
    inherited.captures[1] = vec![CaptureSrc::Snapshot(Operand {
        place: Place {
            root: Root::Capture(1),
            path: 0,
        },
        mode: Mode::Copy,
    })];
    refuses(&inherited, 1, 0, WINDOW);
}

#[test]
fn a_cell_hole_must_be_refilled_before_other_code_can_run() {
    let mut program = program(
        3,
        2,
        vec![
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: Mode::Move,
                },
            ),
            Op::ScopeExit,
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: Mode::Copy,
                },
            ),
            Op::Return(0),
        ],
        vec![field(0)],
    );
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].cells = vec![0];
    refuses(&program, 0, 1, SHARED);
}

#[test]
fn cleanup_disposes_a_holed_owner_but_its_closes_cannot_observe_a_cell_hole() {
    let mut disposed = program(
        4,
        1,
        vec![
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: Mode::Move,
                },
            ),
            Op::Cleanup(3, 1),
            Op::Unit(3),
            Op::Return(3),
        ],
        vec![field(0)],
    );
    disposed.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: vec![CleanupDrop {
            slot: 0,
            moved: vec![vec![0]],
        }],
        kind: PlanKind::Scope,
    });
    assert_eq!(check(&disposed), Ok(()));

    let mut closes = program(
        4,
        2,
        vec![
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: Mode::Move,
                },
            ),
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: Mode::Copy,
                },
            ),
            Op::Cleanup(3, 1),
            Op::Unit(3),
            Op::Return(3),
        ],
        vec![field(0)],
    );
    closes.bodies[0].cells = vec![0];
    closes.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: vec![CleanupDrop {
            slot: 1,
            moved: Vec::new(),
        }],
        kind: PlanKind::Scope,
    });
    assert_eq!(check(&closes), Ok(()));
    closes.bodies[0].code.swap(1, 2);
    refuses(&closes, 0, 1, SHARED);
}

#[test]
fn production_place_holes_are_refilled_before_they_are_read() {
    let sources = [
        include_str!(
            "../../../../tests/fixtures/embedded/programs/vm/production_place_holes_are_refilled_before_they_are_read-01.wzi"
        ),
        include_str!(
            "../../../../tests/fixtures/embedded/programs/vm/tuple_assignment_swaps_agree-01.wzi"
        ),
    ];
    let mut takes = 0;
    let mut tuple_writes = 0;
    let mut consuming = 0;
    for source in sources {
        let program = compile_source(source).expect("production place holes are refilled");
        let user = program
            .bodies
            .iter()
            .find(|body| body.name == "main")
            .expect("a user main")
            .module;
        for op in program
            .bodies
            .iter()
            .filter(|body| body.module == user)
            .flat_map(|body| &body.code)
        {
            if let Op::Call(_, _, _, _, writebacks) = op {
                takes += program.writebacks[*writebacks as usize]
                    .iter()
                    .filter(|writeback| {
                        writeback.source.mode == Mode::Move
                            && matches!(
                                program.paths[writeback.source.place.path as usize].last(),
                                Some(Proj::Index(_))
                            )
                    })
                    .count();
            }
            tuple_writes += usize::from(matches!(op, Op::TupleWrite(..)));
            consuming += usize::from(matches!(
                op,
                Op::IterElem(
                    _,
                    Operand {
                        mode: Mode::Move,
                        ..
                    },
                    _
                )
            ));
        }
    }
    assert!(takes > 0 && tuple_writes > 0 && consuming > 0);
}
