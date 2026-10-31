use super::*;

#[test]
fn failed_writeback_ordinal_keeps_the_restored_prefix_only() {
    use crate::check::types::FnId;
    use crate::vm::code::Writeback;
    let parameters = vec![
        ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Linear
        };
        2
    ];
    let mut program = fixture(
        vec![
            Op::Call(4, Callee::Fn(FnId(1)), 2, 2, 1),
            Op::Cleanup(5, 0),
            Op::Unit(4),
            Op::Return(4),
        ],
        vec![Class::None; 4],
        parameters,
        6,
    );
    let both = owner_plan(&mut program, &[(0, vec![]), (1, vec![])]);
    let prefix = owner_plan(&mut program, &[(0, vec![])]);
    program.writebacks.push(vec![
        Writeback {
            param: 0,
            ownership: Class::Linear,
            source: Operand::local(0, OperandMode::Move),
            span: Span::new(0, 0),
            return_plan: 0,
        },
        Writeback {
            param: 1,
            ownership: Class::Linear,
            source: Operand::local(1, OperandMode::Move),
            span: Span::new(0, 0),
            return_plan: prefix,
        },
    ]);
    program.bodies[0].code[1] = Op::Cleanup(5, both);
    program.bodies[0].unwind = vec![both, both, 0, 0];
    program.bodies[0].unwind[0] = pending_plan(&mut program, both, 0);
    program.bodies[0].unwind[1] = pending_plan(&mut program, both, 0);
    let mut callee = fixture(
        vec![Op::Cleanup(2, both), Op::Unit(2), Op::Return(2)],
        vec![Class::None; 3],
        vec![
            ParamDecl {
                mode: ParamMode::Inout,
                ownership: Class::Linear
            };
            2
        ],
        3,
    )
    .bodies
    .remove(0);
    // Successful inout return preserves final parameters; caller owns their disposal.
    callee.code = vec![Op::Unit(2), Op::Return(2)];
    callee.result_ownership = vec![Class::None; 2];
    callee.unwind = vec![both; 2];
    program.bodies.push(callee);
    program.fns.push(BodyId(1));
    assert_eq!(ownership::verify(&program), Ok(()));
    program.writebacks[1][1].return_plan = 0;
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn copy_field_seating_preserves_the_nominal_caller_owner_on_failure() {
    use crate::check::types::FnId;
    use crate::vm::code::Writeback;
    let mut program = fixture(
        vec![
            Op::Call(2, Callee::Fn(FnId(1)), 1, 1, 1),
            Op::Cleanup(3, 0),
            Op::Unit(2),
            Op::Return(2),
        ],
        vec![Class::None; 4],
        linear_parameter(),
        4,
    );
    program.paths.push(vec![Proj::Field(0)]);
    let retained = owner_plan(&mut program, &[(0, vec![])]);
    program.writebacks.push(vec![Writeback {
        param: 0,
        ownership: Class::None,
        source: Operand {
            place: Place {
                root: Root::Local(0),
                path: 1,
            },
            mode: OperandMode::Copy,
        },
        span: Span::new(0, 0),
        return_plan: retained,
    }]);
    program.bodies[0].unwind = vec![retained, retained, 0, 0];
    program.bodies[0].code[1] = Op::Cleanup(3, retained);
    program.bodies[0].unwind[1] = pending_plan(&mut program, retained, 0);
    let callee = fixture(
        vec![Op::Unit(1), Op::Return(1)],
        vec![Class::None; 2],
        vec![ParamDecl {
            mode: ParamMode::Inout,
            ownership: Class::None,
        }],
        2,
    )
    .bodies
    .remove(0);
    program.bodies.push(callee);
    program.fns.push(BodyId(1));
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[1].params[0].ownership = Class::Linear;
    program.bodies[1].unwind[1] = retained;
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[1].params[0].ownership = Class::None;
    program.bodies[1].unwind[1] = 0;
    program.writebacks[1][0].return_plan = 0;
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn tuple_delivery_uses_selected_classes_and_retains_the_rhs_residue() {
    let mut program = fixture(
        vec![
            Op::TupleWrite(Root::Local(1), 0, 0, 1, Class::None),
            Op::TupleWrite(Root::Local(2), 0, 0, 2, Class::Counted),
            Op::TupleWrite(Root::Local(3), 0, 0, 3, Class::Linear),
            Op::Cleanup(5, 0),
            Op::Tuple(4, 1, 3),
            Op::Return(4),
        ],
        vec![
            Class::None,
            Class::None,
            Class::None,
            Class::None,
            Class::Linear,
            Class::None,
        ],
        linear_parameter(),
        6,
    );
    program.paths.extend([
        vec![Proj::Field(0)],
        vec![Proj::Field(1)],
        vec![Proj::Field(2)],
    ]);
    let initial = owner_plan(&mut program, &[(0, vec![])]);
    let first = owner_plan(&mut program, &[(0, vec![vec![0]])]);
    let second = owner_plan(&mut program, &[(0, vec![vec![0], vec![1]])]);
    let residue = owner_plan(&mut program, &[(0, vec![vec![0], vec![1], vec![2]])]);
    let all = owner_plan(
        &mut program,
        &[(0, vec![vec![0], vec![1], vec![2]]), (3, vec![])],
    );
    let selected = owner_plan(&mut program, &[(3, vec![])]);
    let handoff = pending_plan(&mut program, all, selected);
    let output = owner_plan(&mut program, &[(4, vec![])]);
    program.bodies[0].code[3] = Op::Cleanup(5, residue);
    program.bodies[0].unwind = vec![initial, first, second, handoff, selected, output];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.cleanups[handoff as usize]
        .entries
        .push(CleanupDrop {
            slot: 5,
            moved: vec![],
        });
    refusal(
        &program,
        3,
        "cleanup claims equal independently derived linear ownership",
    );
    program.cleanups[handoff as usize].entries.pop();
    program.bodies[0].code[0] = Op::TupleWrite(Root::Local(1), 0, 0, 0, Class::Counted);
    refusal(
        &program,
        0,
        "ownership declarations agree with transferred payloads",
    );
}

#[test]
fn scalar_writeback_ordinals_do_not_shift_the_restored_linear_prefix() {
    use crate::check::types::FnId;
    use crate::vm::code::Writeback;
    let parameters = vec![
        ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::None,
        },
        ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Linear,
        },
        ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Linear,
        },
    ];
    let mut program = fixture(
        vec![
            Op::Call(3, Callee::Fn(FnId(1)), 0, 3, 1),
            Op::Cleanup(4, 0),
            Op::Return(3),
        ],
        vec![Class::None; 3],
        parameters,
        5,
    );
    let all = owner_plan(&mut program, &[(1, vec![]), (2, vec![])]);
    let prefix = owner_plan(&mut program, &[(1, vec![])]);
    let handoff = pending_plan(&mut program, all, 0);
    program.writebacks.push(vec![
        Writeback {
            param: 0,
            source: Operand::local(0, OperandMode::Copy),
            ownership: Class::None,
            span: Span::new(0, 0),
            return_plan: 0,
        },
        Writeback {
            param: 1,
            source: Operand::local(1, OperandMode::Move),
            ownership: Class::Linear,
            span: Span::new(0, 0),
            return_plan: 0,
        },
        Writeback {
            param: 2,
            source: Operand::local(2, OperandMode::Move),
            ownership: Class::Linear,
            span: Span::new(0, 0),
            return_plan: prefix,
        },
    ]);
    program.bodies[0].code[1] = Op::Cleanup(4, all);
    program.bodies[0].unwind = vec![handoff, handoff, 0];
    let mut callee = fixture(
        vec![Op::Unit(3), Op::Return(3)],
        vec![Class::None; 2],
        vec![
            ParamDecl {
                mode: ParamMode::Inout,
                ownership: Class::None,
            },
            ParamDecl {
                mode: ParamMode::Inout,
                ownership: Class::Linear,
            },
            ParamDecl {
                mode: ParamMode::Inout,
                ownership: Class::Linear,
            },
        ],
        4,
    )
    .bodies
    .remove(0);
    callee.unwind = vec![all; 2];
    program.bodies.push(callee);
    program.fns.push(BodyId(1));
    assert_eq!(ownership::verify(&program), Ok(()));
    program.writebacks[1][2].return_plan = 0;
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn map_delivery_handoff_checks_transferred_window_and_retained_owners() {
    let mut program = fixture(
        vec![Op::MapLit(3, 0, 1, false), Op::Cleanup(4, 0), Op::Return(3)],
        vec![Class::Linear, Class::None, Class::None],
        vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::None,
            },
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Linear,
            },
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::Linear,
            },
        ],
        5,
    );
    let input = owner_plan(&mut program, &[(1, vec![]), (2, vec![])]);
    let retained = owner_plan(&mut program, &[(2, vec![])]);
    let after = owner_plan(&mut program, &[(2, vec![]), (3, vec![])]);
    let result = owner_plan(&mut program, &[(3, vec![])]);
    let delivery = pending_plan(&mut program, input, retained);
    let cleanup = pending_plan(&mut program, after, result);
    program.bodies[0].code[1] = Op::Cleanup(4, retained);
    program.bodies[0].unwind = vec![delivery, cleanup, result];
    assert_eq!(ownership::verify(&program), Ok(()));
    program.cleanups[delivery as usize].kind = PlanKind::PendingCall { resume: input };
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
    program.cleanups[delivery as usize].kind = PlanKind::PendingCall { resume: 0 };
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn default_delivery_preserves_exact_caller_owners_before_result_publication() {
    let mut program = fixture(
        vec![
            Op::CallDefault(1, BodyId(1)),
            Op::Cleanup(2, 0),
            Op::Return(1),
        ],
        vec![Class::None; 3],
        linear_parameter(),
        3,
    );
    let default = fixture(
        vec![Op::Unit(0), Op::Return(0)],
        vec![Class::None; 2],
        Vec::new(),
        1,
    )
    .bodies
    .remove(0);
    program.bodies.push(default);
    let owner = owner_plan(&mut program, &[(0, vec![])]);
    let delivery = pending_plan(&mut program, owner, owner);
    let cleanup = pending_plan(&mut program, owner, 0);
    program.bodies[0].code[1] = Op::Cleanup(2, owner);
    program.bodies[0].unwind = vec![delivery, cleanup, 0];
    assert_eq!(ownership::verify(&program), Ok(()));
    assert_eq!(super::super::super::verify(&program), Ok(()));
    program.cleanups[delivery as usize].kind = PlanKind::PendingCall { resume: 0 };
    assert_eq!(ownership::verify(&program), Ok(()));
    assert_eq!(super::super::super::verify(&program), Ok(()));
    program.cleanups[delivery as usize].entries.clear();
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
    program.cleanups[delivery as usize].entries = vec![
        CleanupDrop {
            slot: 0,
            moved: Vec::new(),
        },
        CleanupDrop {
            slot: 1,
            moved: Vec::new(),
        },
    ];
    refusal(
        &program,
        0,
        "cleanup claims equal independently derived linear ownership",
    );
}

#[test]
fn a_counted_argument_call_can_publish_a_linear_result() {
    let program = source_program(
        r#"resource Token { n: Int }
fn close(t: Token) {
    match t { Token(n: _) => {} }
}
fn make(s: String) -> Token {
    let _ = s
    Token(n: 1)
}
fn main() {
    let token = make("text")
    close(token)
}
"#,
    );
    assert_eq!(ownership::verify(&program), Ok(()));
}

#[test]
fn ordinary_call_materializes_only_non_linear_borrowed_window_values() {
    for class in [Class::Counted, Class::Linear] {
        let mut program = fixture(
            vec![
                Op::Load(1, Operand::local(0, OperandMode::Borrow)),
                Op::Call(2, Callee::Fn(crate::check::types::FnId(0)), 1, 1, 0),
                Op::Return(2),
            ],
            vec![class, Class::None, Class::None],
            vec![ParamDecl {
                mode: ParamMode::ByValue,
                ownership: class,
            }],
            3,
        );
        program.writebacks.push(Vec::new());
        if class == Class::Linear {
            let owner = owner_plan(&mut program, &[(0, vec![])]);
            program.bodies[0].unwind = vec![owner; 3];
            refusal(&program, 1, "a linear payload is never copied");
        } else {
            assert_eq!(ownership::verify(&program), Ok(()));
        }
    }
}

#[test]
fn moving_a_borrowed_argument_alias_does_not_transfer_its_source_owner() {
    for class in [Class::Counted, Class::Linear] {
        let mut program = fixture(
            vec![
                Op::Load(1, Operand::local(0, OperandMode::Borrow)),
                Op::Assign(2, Operand::local(1, OperandMode::Move)),
                Op::Call(3, Callee::Fn(crate::check::types::FnId(0)), 2, 1, 0),
                Op::Return(3),
            ],
            vec![class, class, Class::None, Class::None],
            vec![ParamDecl {
                mode: ParamMode::ByValue,
                ownership: class,
            }],
            4,
        );
        program.writebacks.push(Vec::new());
        if class == Class::Linear {
            let owner = owner_plan(&mut program, &[(0, vec![])]);
            program.bodies[0].unwind = vec![owner; 4];
            refusal(&program, 1, "a linear payload is never copied");
        } else {
            assert_eq!(ownership::verify(&program), Ok(()));
        }
    }
}

#[test]
fn copying_a_non_linear_alias_produces_a_fresh_movable_payload() {
    for class in [Class::Counted, Class::Linear] {
        let mut program = fixture(
            vec![
                Op::Load(1, Operand::local(0, OperandMode::Borrow)),
                Op::Assign(2, Operand::local(1, OperandMode::Copy)),
                Op::Assign(3, Operand::local(2, OperandMode::Move)),
                Op::Return(3),
            ],
            vec![class, class, class, Class::None],
            vec![ParamDecl {
                mode: ParamMode::ByValue,
                ownership: class,
            }],
            4,
        );
        if class == Class::Linear {
            let owner = owner_plan(&mut program, &[(0, vec![])]);
            program.bodies[0].unwind = vec![owner; 4];
            refusal(&program, 1, "a linear payload is never copied");
        } else {
            assert_eq!(ownership::verify(&program), Ok(()));
        }
    }
}

#[test]
fn borrowed_partial_move_materializes_residue_without_moving_the_external_owner() {
    let mut program = fixture(
        vec![
            Op::Load(1, Operand::local(0, OperandMode::Borrow)),
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Load(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 2,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Cleanup(4, 0),
            Op::Assign(4, Operand::local(0, OperandMode::Copy)),
            Op::Return(4),
        ],
        vec![
            Class::Counted,
            Class::Counted,
            Class::Counted,
            Class::None,
            Class::Counted,
            Class::None,
        ],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Counted,
        }],
        5,
    );
    program
        .paths
        .extend([vec![Proj::Field(0)], vec![Proj::Field(1)]]);
    let residue = owner_plan(&mut program, &[(1, vec![vec![0]])]);
    let pending = pending_plan(&mut program, residue, 0);
    program.bodies[0].code[3] = Op::Cleanup(4, residue);
    program.bodies[0].unwind[3] = pending;
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[2] = Op::Load(
        3,
        Operand {
            place: Place {
                root: Root::Local(1),
                path: 1,
            },
            mode: OperandMode::Copy,
        },
    );
    refusal(&program, 2, "ownership reads an available place");
}

#[test]
fn borrowed_whole_readpath_materializes_the_result_and_moves_out_the_alias_payload() {
    let mut program = fixture(
        vec![
            Op::Load(1, Operand::local(0, OperandMode::Borrow)),
            Op::ReadPath(2, Operand::local(1, OperandMode::Move)),
            Op::Cleanup(3, 0),
            Op::Assign(3, Operand::local(0, OperandMode::Copy)),
            Op::Return(3),
        ],
        vec![
            Class::Counted,
            Class::Counted,
            Class::None,
            Class::Counted,
            Class::None,
        ],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::Counted,
        }],
        4,
    );
    let materialized = owner_plan(&mut program, &[(2, vec![])]);
    let pending = pending_plan(&mut program, materialized, 0);
    program.bodies[0].code[2] = Op::Cleanup(3, materialized);
    program.bodies[0].unwind[2] = pending;
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[3] = Op::Assign(3, Operand::local(1, OperandMode::Copy));
    refusal(&program, 3, "ownership reads an available place");
}

#[test]
fn a_never_call_has_no_normal_result_but_returning_calls_stay_strict() {
    let mut program = fixture(
        vec![
            Op::Int(2, 0),
            Op::Call(
                1,
                Callee::Builtin(crate::check::types::BuiltinId(0)),
                2,
                1,
                0,
            ),
            Op::Unreachable,
            Op::Call(0, Callee::Fn(crate::check::types::FnId(0)), 1, 1, 0),
            Op::Return(0),
        ],
        vec![
            Class::None,
            Class::Counted,
            Class::None,
            Class::None,
            Class::None,
        ],
        Vec::new(),
        3,
    );
    program.builtins.push(crate::vm::code::BuiltinDeclaration {
        kind: crate::check::world::Builtin::Exit,
        first_inout: false,
        first_read: false,
    });
    let pending = pending_plan(&mut program, 0, 0);
    program.bodies[0].unwind[1] = pending;
    program.bodies[0].unwind[3] = pending;
    let mut called = fixture(
        vec![Op::Return(0)],
        vec![Class::None],
        vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: Class::None,
        }],
        1,
    )
    .bodies
    .remove(0);
    called.name = "scalar".into();
    program.bodies.push(called);
    program.fns[0] = BodyId(1);
    assert_eq!(ownership::verify(&program), Ok(()));
    program.bodies[0].code[2] = Op::Jump(3);
    refusal(
        &program,
        3,
        "ownership declarations agree with transferred payloads",
    );
}

#[test]
fn a_never_call_stops_normal_flow_without_losing_active_linear_owners() {
    for kind in [
        crate::check::world::Builtin::Exit,
        crate::check::world::Builtin::Panic,
    ] {
        let (argument, argument_class) = if kind == crate::check::world::Builtin::Exit {
            (Op::Int(2, 0), Class::None)
        } else {
            (Op::Str(2, 0), Class::Counted)
        };
        let mut program = fixture(
            vec![
                argument,
                Op::Call(
                    1,
                    Callee::Builtin(crate::check::types::BuiltinId(0)),
                    2,
                    1,
                    0,
                ),
                Op::Unreachable,
                Op::Call(3, Callee::Fn(crate::check::types::FnId(0)), 1, 1, 0),
                Op::Return(3),
            ],
            vec![
                argument_class,
                Class::Counted,
                Class::None,
                Class::None,
                Class::None,
            ],
            linear_parameter(),
            4,
        );
        program.builtins.push(crate::vm::code::BuiltinDeclaration {
            kind,
            first_inout: false,
            first_read: false,
        });
        let owner = owner_plan(&mut program, &[(0, Vec::new())]);
        let pending = pending_plan(&mut program, owner, owner);
        program.bodies[0].unwind = vec![owner, pending, owner, pending, owner];
        let called = fixture(
            vec![Op::Return(0)],
            vec![Class::None],
            vec![ParamDecl {
                mode: ParamMode::ByValue,
                ownership: Class::None,
            }],
            1,
        )
        .bodies
        .remove(0);
        program.bodies.push(called);
        program.fns[0] = BodyId(1);
        assert_eq!(ownership::verify(&program), Ok(()), "{kind:?}");
        program.bodies[0].unwind[1] = pending_plan(&mut program, 0, owner);
        refusal(
            &program,
            1,
            "cleanup claims equal independently derived linear ownership",
        );
        program.bodies[0].unwind[1] = pending;
        program.bodies[0].code[2] = Op::Jump(3);
        refusal(
            &program,
            3,
            "ownership declarations agree with transferred payloads",
        );
    }
}
