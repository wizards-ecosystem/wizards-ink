use super::*;

#[test]
fn independently_rejects_copy_of_a_linear_parameter() {
    let mut program = fixture(
        vec![
            Op::Assign(1, Operand::local(0, OperandMode::Copy)),
            Op::Return(1),
        ],
        vec![Class::Linear, Class::None],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Linear,
        }],
        2,
    );
    program.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: vec![CleanupDrop {
            slot: 0,
            moved: Vec::new(),
        }],
        kind: PlanKind::Scope,
    });
    program.bodies[0].unwind = vec![1, 1];
    let error = ownership::verify(&program).unwrap_err();
    assert!(matches!(
        error,
        ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(0),
            invariant: "a linear payload is never copied"
        }
    ));
}

#[test]
fn whole_transfer_changes_the_independent_unwind_owner() {
    let mut program = fixture(
        vec![
            Op::Assign(1, Operand::local(0, OperandMode::Move)),
            Op::Return(1),
        ],
        vec![Class::Linear, Class::None],
        linear_parameter(),
        2,
    );
    let before = owner_plan(&mut program, &[(0, vec![])]);
    let after = owner_plan(&mut program, &[(1, vec![])]);
    program.bodies[0].unwind = vec![before, after];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].unwind[1] = before;
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
    program.bodies[0].unwind[1] = 0;
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn a_retiring_argument_is_claimed_only_as_retiring() {
    let mut program = fixture(
        vec![
            Op::Assign(1, Operand::local(0, OperandMode::Move)),
            Op::Return(1),
        ],
        vec![Class::Linear, Class::None],
        linear_parameter(),
        2,
    );
    program.bodies[0].retires_argument = true;
    let mut retiring = |reg| {
        program.cleanups.push(CleanupPlan {
            retiring: Some(reg),
            ..CleanupPlan::EMPTY_SCOPE
        });
        program.cleanups.len() as u32 - 1
    };
    let (before, after) = (retiring(0), retiring(1));
    program.bodies[0].unwind = vec![before, after];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].unwind[1] = owner_plan(&mut program, &[(1, vec![])]);
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
    program.bodies[0].unwind[1] = 0;
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
    program.bodies[0].unwind[1] = before;
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn constant_partial_move_keeps_an_exact_linear_root_obligation() {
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
            Op::Cleanup(2, 0),
            Op::Return(1),
        ],
        vec![Class::Linear, Class::None, Class::None],
        linear_parameter(),
        3,
    );
    program.paths.push(vec![Proj::Field(0)]);
    let before = owner_plan(&mut program, &[(0, vec![])]);
    let after = owner_plan(&mut program, &[(0, vec![vec![0]]), (1, vec![])]);
    let residue = owner_plan(&mut program, &[(0, vec![vec![0]])]);
    let selected = owner_plan(&mut program, &[(1, vec![])]);
    program.bodies[0].code[1] = Op::Cleanup(2, residue);
    program.bodies[0].unwind = vec![before, after, selected];
    program.bodies[0].unwind[1] = pending_plan(&mut program, after, selected);
    assert_eq!(ownership::verify(&program), Ok(()));
    let valid = program.bodies[0].code[0];
    if let Op::Load(_, source) = &mut program.bodies[0].code[0] {
        source.mode = OperandMode::Copy;
    }
    refusal(&program, 0, "a linear payload is never copied");
    program.bodies[0].code[0] = valid;
    let active = program.bodies[0].unwind[1] as usize;
    program.cleanups[active].entries[0].moved.clear();
    refusal(
        &program,
        1,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn moved_scalar_is_distinct_from_an_initialized_none_payload() {
    let mut program = fixture(
        vec![
            Op::Unit(0),
            Op::Assign(1, Operand::local(0, OperandMode::Move)),
            Op::Assign(2, Operand::local(0, OperandMode::Copy)),
            Op::Return(1),
        ],
        vec![Class::None; 4],
        vec![],
        3,
    );
    refusal(&program, 2, "ownership reads an available place");
    program.bodies[0].code[2] = Op::Unit(0);
    assert_eq!(ownership::verify(&program), Ok(()));
}

#[test]
fn branch_cannot_hide_a_linear_transfer() {
    let mut program = fixture(
        vec![
            Op::Bool(1, true),
            Op::JumpIfFalse(1, 4),
            Op::Assign(2, Operand::local(0, OperandMode::Move)),
            Op::Jump(4),
            Op::Unit(3),
            Op::Return(3),
        ],
        vec![
            Class::None,
            Class::None,
            Class::Linear,
            Class::None,
            Class::None,
            Class::None,
        ],
        linear_parameter(),
        4,
    );
    let before = owner_plan(&mut program, &[(0, vec![])]);
    let after = owner_plan(&mut program, &[(2, vec![])]);
    program.bodies[0].unwind = vec![before, before, before, after, before, before];
    refusal(
        &program,
        4,
        "linear ownership agrees at every control-flow join",
    );
}

#[test]
fn generic_formal_class_is_a_conservative_boundary_not_a_whole_move_fact() {
    use crate::check::types::FnId;
    let mut program = fixture(
        vec![Op::Call(1, Callee::Fn(FnId(1)), 0, 1, 0), Op::Return(1)],
        vec![Class::None; 2],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::None,
        }],
        2,
    );
    let formal = owner_plan(&mut program, &[(0, vec![])]);
    let handoff = pending_plan(&mut program, formal, 0);
    let mut callee = fixture(
        vec![Op::Cleanup(1, formal), Op::Unit(1), Op::Return(1)],
        vec![Class::None; 3],
        linear_parameter(),
        2,
    )
    .bodies
    .remove(0);
    callee.unwind = vec![handoff, 0, 0];
    program.bodies.push(callee);
    program.fns.push(BodyId(1));
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].params[0].ownership = Class::Linear;
    program.bodies[0].unwind[0] = handoff;
    program.bodies[1].params[0].ownership = Class::Counted;
    refusal(
        &program,
        0,
        "ownership declarations agree with transferred payloads",
    );
}

#[test]
fn retained_block_state_slots_do_not_scale_with_straight_line_instruction_count() {
    for instructions in [10, 10_000] {
        let mut code = vec![Op::Unit(0); instructions];
        code.push(Op::Return(0));
        let program = fixture(code, vec![Class::None; instructions + 1], vec![], 2);
        assert_eq!(ownership::block_state_slot_cells(&program), Ok(4));
    }
}

#[test]
fn nominal_decomposition_consumes_a_linear_owner_and_uses_declared_product_class() {
    let mut program = fixture(
        vec![
            Op::Decompose(1, Operand::local(0, OperandMode::Move), 0),
            Op::Return(1),
        ],
        vec![Class::Counted, Class::None],
        linear_parameter(),
        2,
    );
    program.decompositions.push(crate::vm::code::Decomposition {
        nominal: crate::check::types::StructId(0),
        fields: vec![Class::None, Class::Counted],
    });
    let owner = owner_plan(&mut program, &[(0, vec![])]);
    program.bodies[0].unwind[0] = owner;
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].params[0].ownership = Class::Counted;
    program.bodies[0].unwind[0] = 0;
    refusal(
        &program,
        0,
        "ownership declarations agree with transferred payloads",
    );
    program.bodies[0].params[0].ownership = Class::Linear;
    program.bodies[0].unwind[0] = owner;
    program.bodies[0].result_ownership[0] = Class::None;
    refusal(
        &program,
        0,
        "ownership declarations agree with transferred payloads",
    );
}

#[test]
fn constructor_windows_transfer_each_owner_and_cannot_erase_a_linear_child() {
    let mut program = fixture(
        vec![Op::Tuple(2, 0, 2), Op::Return(2)],
        vec![Class::Linear, Class::None],
        vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Linear,
            },
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::None,
            },
        ],
        3,
    );
    let input = owner_plan(&mut program, &[(0, vec![])]);
    let output = owner_plan(&mut program, &[(2, vec![])]);
    program.bodies[0].unwind = vec![input, output];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].result_ownership[0] = Class::Counted;
    refusal(
        &program,
        0,
        "ownership declarations agree with transferred payloads",
    );
    program.bodies[0].result_ownership[0] = Class::Linear;
    program.bodies[0].code[1] = Op::Return(0);
    refusal(&program, 1, "ownership reads an available place");
}

#[test]
fn moving_every_constant_sibling_still_leaves_a_structural_cleanup_obligation() {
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
            Op::Cleanup(3, 0),
            Op::Tuple(4, 1, 2),
            Op::Return(4),
        ],
        vec![
            Class::Linear,
            Class::Linear,
            Class::None,
            Class::Linear,
            Class::None,
        ],
        linear_parameter(),
        5,
    );
    program
        .paths
        .extend([vec![Proj::Field(0)], vec![Proj::Field(1)]]);
    let initial = owner_plan(&mut program, &[(0, vec![])]);
    let first = owner_plan(&mut program, &[(0, vec![vec![0]]), (1, vec![])]);
    let all = owner_plan(
        &mut program,
        &[(0, vec![vec![0], vec![1]]), (1, vec![]), (2, vec![])],
    );
    let residue = owner_plan(&mut program, &[(0, vec![vec![0], vec![1]])]);
    let children = owner_plan(&mut program, &[(1, vec![]), (2, vec![])]);
    let handoff = pending_plan(&mut program, all, children);
    let output = owner_plan(&mut program, &[(4, vec![])]);
    program.bodies[0].code[2] = Op::Cleanup(3, residue);
    program.bodies[0].unwind = vec![initial, first, handoff, children, output];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[2] = Op::Release(0);
    refusal(
        &program,
        2,
        "linear ownership is explicitly disposed exactly once",
    );
}

#[test]
fn a_linear_field_write_requires_prior_transfer_of_its_old_owner() {
    let field = Place {
        root: Root::Local(0),
        path: 1,
    };
    let mut program = fixture(
        vec![
            Op::Load(
                2,
                Operand {
                    place: field,
                    mode: OperandMode::Move,
                },
            ),
            Op::Cleanup(3, 0),
            Op::WritePath(field, Operand::local(1, OperandMode::Move)),
            Op::Return(0),
        ],
        vec![Class::Linear, Class::None, Class::None, Class::None],
        vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Linear
            };
            2
        ],
        4,
    );
    program.paths.push(vec![Proj::Field(0)]);
    let initial = owner_plan(&mut program, &[(0, vec![]), (1, vec![])]);
    let split = owner_plan(
        &mut program,
        &[(0, vec![vec![0]]), (1, vec![]), (2, vec![])],
    );
    let old = owner_plan(&mut program, &[(2, vec![])]);
    let remaining = owner_plan(&mut program, &[(0, vec![vec![0]]), (1, vec![])]);
    let handoff = pending_plan(&mut program, split, remaining);
    let restored = owner_plan(&mut program, &[(0, vec![])]);
    program.bodies[0].code[1] = Op::Cleanup(3, old);
    program.bodies[0].unwind = vec![initial, handoff, remaining, restored];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code = vec![
        Op::WritePath(field, Operand::local(1, OperandMode::Move)),
        Op::Return(0),
    ];
    program.bodies[0].result_ownership = vec![Class::None; 2];
    program.bodies[0].unwind = vec![initial, restored];
    refusal(
        &program,
        0,
        "linear ownership is explicitly disposed exactly once",
    );
}

#[test]
fn a_join_cannot_weaken_a_borrowed_linear_payload_to_counted() {
    let mut program = fixture(
        vec![
            Op::Bool(1, true),
            Op::JumpIfFalse(1, 4),
            Op::Load(2, Operand::local(0, OperandMode::Borrow)),
            Op::Jump(5),
            Op::Str(2, 0),
            Op::Assign(3, Operand::local(2, OperandMode::Copy)),
            Op::Cleanup(4, 0),
            Op::Return(3),
        ],
        vec![
            Class::None,
            Class::None,
            Class::Linear,
            Class::None,
            Class::Counted,
            Class::Counted,
            Class::None,
            Class::None,
        ],
        linear_parameter(),
        5,
    );
    program.strings.push("counted".into());
    let owner = owner_plan(&mut program, &[(0, vec![])]);
    let handoff = pending_plan(&mut program, owner, 0);
    program.bodies[0].code[6] = Op::Cleanup(4, owner);
    program.bodies[0].unwind = vec![owner; 8];
    program.bodies[0].unwind[6] = handoff;
    program.bodies[0].unwind[7] = 0;
    refusal(&program, 5, "a linear payload is never copied");
    program.bodies[0].code[5] = Op::Unit(3);
    program.bodies[0].result_ownership[5] = Class::None;
    assert_eq!(ownership::verify(&program), Ok(()));
}

#[test]
fn a_whole_capture_load_uses_its_declared_class() {
    let mut program = fixture(
        vec![
            Op::Load(
                0,
                Operand {
                    place: Place {
                        root: Root::Capture(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(0),
        ],
        vec![Class::Counted, Class::None],
        Vec::new(),
        1,
    );
    program.bodies[0]
        .captures
        .push(crate::vm::code::CaptureDecl {
            storage: crate::vm::code::CaptureStorage::Cell,
            ownership: Class::Counted,
        });
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].result_ownership[0] = Class::None;
    refusal(
        &program,
        0,
        "ownership declarations agree with transferred payloads",
    );
}

#[test]
fn empty_generic_variant_branches_keep_the_same_conservative_owner() {
    let mut program = fixture(
        vec![
            Op::Bool(0, true),
            Op::JumpIfFalse(0, 4),
            Op::VariantRef(1, crate::check::types::EnumId(0), 0),
            Op::Jump(5),
            Op::VariantRef(1, crate::check::types::EnumId(0), 1),
            Op::Return(1),
        ],
        vec![
            Class::None,
            Class::None,
            Class::Linear,
            Class::None,
            Class::Linear,
            Class::None,
        ],
        Vec::new(),
        2,
    );
    let owner = owner_plan(&mut program, &[(1, Vec::new())]);
    program.bodies[0].unwind[3] = owner;
    program.bodies[0].unwind[5] = owner;
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].result_ownership[4] = Class::Counted;
    refusal(
        &program,
        5,
        "linear ownership agrees at every control-flow join",
    );
}
