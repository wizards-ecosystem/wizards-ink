use super::*;

#[test]
fn selected_dynamic_transfer_requires_an_exact_stable_vacancy() {
    let mut program = fixture(
        vec![
            Op::Int(1, 0),
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Cleanup(3, 0),
            Op::Return(2),
        ],
        vec![Class::None, Class::Linear, Class::None, Class::None],
        linear_parameter(),
        4,
    );
    program.paths.push(vec![Proj::Index(1)]);
    let before = owner_plan(&mut program, &[(0, vec![])]);
    let after = owner_plan(&mut program, &[(0, vec![]), (2, vec![])]);
    let residue = owner_plan(&mut program, &[(0, vec![])]);
    let selected = owner_plan(&mut program, &[(2, vec![])]);
    let vacancy = Place {
        root: Root::Local(0),
        path: 1,
    };
    program.cleanups[after as usize].vacancies.push(vacancy);
    program.cleanups[residue as usize].vacancies.push(vacancy);
    program.bodies[0].code[2] = Op::Cleanup(3, residue);
    program.bodies[0].unwind = vec![before, before, after, selected];
    program.bodies[0].unwind[2] = pending_plan(&mut program, after, selected);
    assert_eq!(ownership::verify(&program), Ok(()));
    let active = program.bodies[0].unwind[2] as usize;
    program.cleanups[active].vacancies.clear();
    refusal(
        &program,
        2,
        "vacancy claims equal stable selected transfers",
    );
    program.cleanups[active].vacancies.push(vacancy);
    program.cleanups[active].vacancies[0].root = Root::Local(2);
    refusal(
        &program,
        2,
        "vacancy claims equal stable selected transfers",
    );
    program.cleanups[active].vacancies[0] = vacancy;
    program.cleanups[active].vacancies.push(vacancy);
    refusal(
        &program,
        2,
        "vacancy claims equal stable selected transfers",
    );
    program.cleanups[active].vacancies.pop();
    program.bodies[0].code[2] = Op::Int(1, 1);
    refusal(
        &program,
        2,
        "vacancy claims equal stable selected transfers",
    );
}

#[test]
fn consuming_cursor_retains_its_linear_residue_until_cleanup() {
    let mut program = fixture(
        vec![
            Op::Int(1, 0),
            Op::IterElem(2, Operand::local(0, OperandMode::Move), 1),
            Op::Cleanup(3, 0),
            Op::Return(2),
        ],
        vec![Class::None, Class::Linear, Class::None, Class::None],
        linear_parameter(),
        4,
    );
    let before = owner_plan(&mut program, &[(0, vec![])]);
    let after = owner_plan(&mut program, &[(0, vec![]), (2, vec![])]);
    let residue = owner_plan(&mut program, &[(0, vec![])]);
    let selected = owner_plan(&mut program, &[(2, vec![])]);
    program.bodies[0].code[2] = Op::Cleanup(3, residue);
    program.bodies[0].unwind = vec![before, before, after, selected];
    program.bodies[0].unwind[2] = pending_plan(&mut program, after, selected);
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[2] = Op::Release(0);
    refusal(
        &program,
        2,
        "linear ownership is explicitly disposed exactly once",
    );
}

#[test]
fn capture_payload_moves_do_not_confuse_refillable_storage_with_ownership() {
    use crate::vm::code::{CaptureDecl, CaptureStorage};
    for storage in [CaptureStorage::Cell, CaptureStorage::Snapshot] {
        let mut program = fixture(
            vec![
                Op::Load(0, Operand::new(Root::Capture(0), OperandMode::Move)),
                Op::Load(1, Operand::new(Root::Capture(0), OperandMode::Copy)),
                Op::Return(0),
            ],
            vec![Class::Counted, Class::Counted, Class::None],
            vec![],
            2,
        );
        program.bodies[0].captures.push(CaptureDecl {
            storage,
            ownership: Class::Counted,
        });
        refusal(&program, 1, "ownership reads an available place");
        program.bodies[0].code[1] = Op::Store(
            Place {
                root: Root::Capture(0),
                path: 0,
            },
            Operand::local(0, OperandMode::Copy),
        );
        assert_eq!(ownership::verify(&program), Ok(()));
        program.bodies[0].captures[0].ownership = Class::Linear;
        program.bodies[0].code[0] = Op::Load(0, Operand::new(Root::Capture(0), OperandMode::Copy));
        assert!(matches!(
            ownership::verify(&program),
            Err(ExecutionError::InvalidBytecode {
                pc: None,
                invariant: "a linear capture moves into a register before the body runs",
                ..
            })
        ));
    }
}

#[test]
fn refilling_a_constant_hole_restores_only_that_component() {
    let mut program = fixture(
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
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 1,
                },
                Operand::local(1, OperandMode::Move),
            ),
            Op::Cleanup(2, 0),
            Op::Unit(2),
            Op::Return(2),
        ],
        vec![
            Class::Linear,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
        ],
        linear_parameter(),
        3,
    );
    program.paths.push(vec![Proj::Field(0)]);
    let complete = owner_plan(&mut program, &[(0, vec![])]);
    let hole = owner_plan(&mut program, &[(0, vec![vec![0]]), (1, vec![])]);
    program.bodies[0].unwind = vec![complete, hole, complete, 0, 0];
    program.bodies[0].code[2] = Op::Cleanup(2, complete);
    program.bodies[0].unwind[2] = pending_plan(&mut program, complete, 0);
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[1] = Op::Load(
        2,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 1,
            },
            mode: OperandMode::Borrow,
        },
    );
    program.bodies[0].result_ownership[1] = Class::Linear;
    refusal(&program, 1, "ownership reads an available place");
}

#[test]
fn consuming_iteration_backedge_preserves_the_collection_obligation() {
    let mut program = fixture(
        vec![
            Op::Int(1, 0),
            Op::Int(2, 2),
            Op::JumpIfIntGe(1, 2, 7),
            Op::IterElem(3, Operand::local(0, OperandMode::Move), 1),
            Op::Cleanup(4, 0),
            Op::IncrementInt(1, 2),
            Op::Jump(2),
            Op::Cleanup(4, 0),
            Op::Unit(4),
            Op::Return(4),
        ],
        vec![
            Class::None,
            Class::None,
            Class::None,
            Class::Linear,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
        ],
        linear_parameter(),
        5,
    );
    let collection = owner_plan(&mut program, &[(0, vec![])]);
    let binder = owner_plan(&mut program, &[(3, vec![])]);
    let both = owner_plan(&mut program, &[(0, vec![]), (3, vec![])]);
    let binder_handoff = pending_plan(&mut program, both, collection);
    let collection_handoff = pending_plan(&mut program, collection, 0);
    program.bodies[0].code[4] = Op::Cleanup(4, binder);
    program.bodies[0].code[7] = Op::Cleanup(4, collection);
    program.bodies[0].unwind = vec![
        collection,
        collection,
        collection,
        collection,
        binder_handoff,
        collection,
        collection,
        collection_handoff,
        0,
        0,
    ];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[7] = Op::Release(0);
    refusal(
        &program,
        7,
        "linear ownership is explicitly disposed exactly once",
    );
}

#[test]
fn overwritten_consuming_cursor_cannot_authorize_another_take() {
    let mut program = fixture(
        vec![
            Op::Int(1, 0),
            Op::IterElem(2, Operand::local(0, OperandMode::Move), 1),
            Op::Release(2),
            Op::Int(1, 0),
            Op::IterElem(2, Operand::local(0, OperandMode::Move), 1),
            Op::Return(2),
        ],
        vec![
            Class::None,
            Class::Counted,
            Class::None,
            Class::None,
            Class::Counted,
            Class::None,
        ],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Counted,
        }],
        3,
    );
    refusal(&program, 4, "ownership reads an available place");
    program.bodies[0].code[3] = Op::IncrementInt(1, 4);
    assert_eq!(ownership::verify(&program), Ok(()));
}

#[test]
fn exact_dynamic_refill_removes_the_vacancy_and_consumes_the_selected_owner() {
    let selected = Place {
        root: Root::Local(0),
        path: 1,
    };
    let mut program = fixture(
        vec![
            Op::Int(1, 0),
            Op::Load(
                2,
                Operand {
                    place: selected,
                    mode: OperandMode::Move,
                },
            ),
            Op::WritePath(selected, Operand::local(2, OperandMode::Move)),
            Op::Cleanup(3, 0),
            Op::Unit(3),
            Op::Return(3),
        ],
        vec![
            Class::None,
            Class::Linear,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
        ],
        linear_parameter(),
        4,
    );
    program.paths.push(vec![Proj::Index(1)]);
    let whole = owner_plan(&mut program, &[(0, vec![])]);
    let split = owner_plan(&mut program, &[(0, vec![]), (2, vec![])]);
    program.cleanups[split as usize].vacancies.push(selected);
    let handoff = pending_plan(&mut program, whole, 0);
    program.bodies[0].code[3] = Op::Cleanup(3, whole);
    program.bodies[0].unwind = vec![whole, whole, split, handoff, 0, 0];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.cleanups[handoff as usize].vacancies.push(selected);
    refusal(
        &program,
        3,
        "vacancy claims equal stable selected transfers",
    );
    program.cleanups[handoff as usize].vacancies.clear();
    program.bodies[0].code[5] = Op::Return(2);
    refusal(&program, 5, "ownership reads an available place");
}

fn sliced_owner_fixture() -> Program {
    let mut program = fixture(
        vec![
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Release(1),
            Op::Cleanup(3, 0),
            Op::Return(2),
        ],
        vec![Class::Linear, Class::None, Class::None, Class::None],
        vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Linear,
            },
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Counted,
            },
        ],
        4,
    );
    program.paths.push(vec![Proj::Slice(1)]);
    let root = owner_plan(&mut program, &[(0, vec![])]);
    let both = owner_plan(&mut program, &[(0, vec![]), (2, vec![])]);
    let result = owner_plan(&mut program, &[(2, vec![])]);
    let handoff = pending_plan(&mut program, both, result);
    program.bodies[0].code[2] = Op::Cleanup(3, root);
    program.bodies[0].unwind = vec![root, both, handoff, result];
    program
}

#[test]
fn a_slice_selector_can_expire_before_its_linear_residue_is_cleaned() {
    let mut program = sliced_owner_fixture();
    assert_eq!(ownership::verify(&program), Ok(()));
    assert_eq!(super::super::super::verify(&program), Ok(()));
    crate::vm::memory::optimize(&mut program);
    assert_eq!(ownership::verify(&program), Ok(()));
    assert_eq!(super::super::super::verify(&program), Ok(()));
}

#[test]
fn an_invalidated_slice_selector_cannot_reidentify_or_read_a_hole() {
    for refill in [false, true] {
        let mut program = sliced_owner_fixture();
        program.bodies[0].code[1] = Op::Int(1, 0);
        program.bodies[0].code[2] = if refill {
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 1,
                },
                Operand::local(2, OperandMode::Move),
            )
        } else {
            Op::Load(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Copy,
                },
            )
        };
        program.bodies[0].unwind[2] = program.bodies[0].unwind[1];
        refusal(
            &program,
            2,
            if refill {
                "linear ownership is explicitly disposed exactly once"
            } else {
                "ownership reads an available place"
            },
        );
    }
}

#[test]
fn an_abstract_slice_hole_preserves_disjoint_constant_prefixes() {
    let mut program = sliced_owner_fixture();
    program.paths[1] = vec![Proj::Field(0), Proj::Slice(1)];
    program.paths.push(vec![Proj::Field(1)]);
    program.bodies[0].code.insert(
        2,
        Op::Load(
            3,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 2,
                },
                mode: OperandMode::Copy,
            },
        ),
    );
    program.bodies[0].result_ownership.insert(2, Class::None);
    let active = program.bodies[0].unwind[1];
    program.bodies[0].unwind.insert(2, active);
    program.bodies[0].spans.push(Span::new(0, 0));
    program.bodies[0].scalar_results.push(None);
    assert_eq!(ownership::verify(&program), Ok(()));
    assert_eq!(super::super::super::verify(&program), Ok(()));
    crate::vm::memory::optimize(&mut program);
    assert_eq!(ownership::verify(&program), Ok(()));
    assert_eq!(super::super::super::verify(&program), Ok(()));
}

#[test]
fn joining_dynamic_holes_intersects_selector_stability() {
    let mut program = fixture(
        vec![
            Op::Load(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::JumpIfFalse(2, 4),
            Op::Release(1),
            Op::Jump(5),
            Op::Unit(4),
            Op::Cleanup(4, 0),
            Op::Return(3),
        ],
        vec![
            Class::Linear,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
            Class::None,
        ],
        vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Linear,
            },
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Counted,
            },
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::None,
            },
        ],
        5,
    );
    program.paths.push(vec![Proj::Slice(1)]);
    let root = owner_plan(&mut program, &[(0, vec![])]);
    let both = owner_plan(&mut program, &[(0, vec![]), (3, vec![])]);
    let result = owner_plan(&mut program, &[(3, vec![])]);
    let handoff = pending_plan(&mut program, both, result);
    program.bodies[0].code[5] = Op::Cleanup(4, root);
    program.bodies[0].unwind = vec![root, both, both, both, both, handoff, result];
    assert_eq!(ownership::verify(&program), Ok(()));
    assert_eq!(super::super::super::verify(&program), Ok(()));
}

#[test]
fn stale_slice_identity_is_refused_after_the_ownership_pass() {
    for refill in [false, true] {
        let mut program = sliced_owner_fixture();
        crate::vm::memory::optimize(&mut program);
        assert_eq!(ownership::verify(&program), Ok(()));
        let cleanup = program.bodies[0]
            .code
            .iter()
            .position(|op| matches!(op, Op::Cleanup(..)))
            .unwrap();
        let active = program.bodies[0].unwind[cleanup];
        program.bodies[0].code[cleanup] = Op::Int(1, 0);
        let pc = cleanup + 1;
        let op = if refill {
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 1,
                },
                Operand::local(2, OperandMode::Move),
            )
        } else {
            Op::Load(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 1,
                    },
                    mode: OperandMode::Copy,
                },
            )
        };
        let body = &mut program.bodies[0];
        body.code.insert(pc, op);
        body.result_ownership.insert(pc, Class::None);
        body.scalar_results.insert(pc, None);
        body.spans.insert(pc, Span::new(0, 0));
        body.unwind.insert(pc, active);
        refusal(
            &program,
            pc as u32,
            if refill {
                "linear ownership is explicitly disposed exactly once"
            } else {
                "ownership reads an available place"
            },
        );
    }
}
