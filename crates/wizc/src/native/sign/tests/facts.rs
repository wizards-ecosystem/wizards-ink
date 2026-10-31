use super::*;

/// Four arms set `r3` and meet at pc 10, arriving in reverse postorder with
/// 1, 2, 3 and 4.
fn four_arm_merge() -> Program {
    integer_program(
        vec![
            Op::JumpIfTrue(0, 3),
            Op::Int(3, 4),
            Op::Jump(10),
            Op::JumpIfTrue(1, 6),
            Op::Int(3, 3),
            Op::Jump(10),
            Op::JumpIfTrue(2, 9),
            Op::Int(3, 2),
            Op::Jump(10),
            Op::Int(3, 1),
            Op::Return(3),
        ],
        4,
        3,
        &[0, 1, 2],
    )
}

#[test]
fn the_loop_review_example_proves_the_remainder_source() {
    let program = loop_review();
    let facts = facts(&program);
    assert!(facts.nonnegative_at(9, 1));
    assert!(facts.nonnegative_at(9, 2));
    assert_eq!(facts.upper_bound_at(10, 3), Some(7));
    assert!(!facts.nonnegative_at(9, 0));
    assert!(facts.sweeps <= 8, "{} sweeps", facts.sweeps);
}

#[test]
fn a_negative_literal_on_the_other_branch_is_refused() {
    let mut program = loop_review();
    program.bodies[0].code[8] = Op::Int(2, -1);
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(9, 1));
    assert!(!facts.nonnegative_at(9, 2));
    assert!(facts.nonnegative_at(9, 4));
}

#[test]
fn an_uninitialized_incoming_parameter_is_refused() {
    let mut program = loop_review();
    program.bodies[0].params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        3
    ];
    program.bodies[0].code[1] = Op::Int(3, 0);
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(9, 1));
    assert!(!facts.nonnegative_at(6, 2));
}

#[test]
fn growing_loops_widen_to_the_sign_alone() {
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 100),
            Op::JumpIfIntGe(0, 1, 5),
            Op::AddIntImm(0, 0, 1),
            Op::Jump(2),
            Op::Return(0),
        ],
        2,
        0,
        &[],
    );
    let facts = facts(&program);
    assert!(facts.nonnegative_at(3, 0));
    assert_eq!(facts.upper_bound_at(3, 0), None);
    assert!(facts.nonnegative_at(5, 0));
    assert!(facts.sweeps <= 6, "{} sweeps", facts.sweeps);
}

#[test]
fn remainder_loops_keep_a_finite_bound() {
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(2, 0),
            Op::Int(3, 3),
            Op::JumpIfIntGe(2, 3, 7),
            Op::RemIntImm(0, 0, 8),
            Op::AddIntImm(0, 0, 1),
            Op::IncrementInt(2, 3),
            Op::Return(0),
        ],
        4,
        0,
        &[],
    );
    let facts = facts(&program);
    assert_eq!(facts.upper_bound_at(5, 0), Some(7));
    assert_eq!(facts.upper_bound_at(4, 0), Some(8));
    assert_eq!(facts.upper_bound_at(7, 0), Some(8));
    assert!(facts.nonnegative_at(4, 2));
    assert_eq!(facts.upper_bound_at(4, 2), None);
}

#[test]
fn every_copy_form_carries_the_bound_and_a_parameter_carries_none() {
    const DEPTH: u32 = 2_048;
    let mut code = vec![Op::Int(0, 5)];
    for reg in 1..=DEPTH {
        code.push(match reg % 7 {
            0 => Op::Assign(
                reg,
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            1 => Op::Assign(
                reg,
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            2 => Op::Load(
                reg,
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            3 => Op::Load(
                reg,
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            4 => Op::Load(
                reg,
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            5 => Op::Store(
                Place {
                    root: Root::Local(reg),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            _ => Op::Store(
                Place {
                    root: Root::Local(reg),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
        });
    }
    let before = code.len();
    code.push(Op::Return(DEPTH));
    let program = integer_program(code, DEPTH + 1, 0, &[]);
    let chain = facts(&program);
    assert!(chain.nonnegative_at(before, DEPTH));
    assert_eq!(chain.upper_bound_at(before, DEPTH), Some(5));
    assert_eq!(chain.sweeps, 1);

    let mut code = vec![Op::Load(
        1,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Borrow,
        },
    )];
    for reg in 2..=DEPTH {
        code.push(if reg % 2 == 0 {
            Op::Assign(
                reg,
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            )
        } else {
            Op::Assign(
                reg,
                Operand {
                    place: Place {
                        root: Root::Local(reg - 1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            )
        });
    }
    let before = code.len();
    code.push(Op::Return(DEPTH));
    let program = integer_program(code, DEPTH + 1, 1, &[]);
    let borrowed = facts(&program);
    assert!(!borrowed.nonnegative_at(before, DEPTH));
    assert_eq!(borrowed.upper_bound_at(before, DEPTH), None);
}

#[test]
fn a_join_takes_the_larger_bound_and_loses_it_to_any_unknown_predecessor() {
    let mut program = integer_program(
        vec![
            Op::Int(0, 2),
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
            Op::Bool(3, true),
            Op::JumpIfTrue(3, 6),
            Op::AddIntImm(2, 1, 1),
            Op::Jump(7),
            Op::MulIntImm(2, 1, 2),
            Op::Return(2),
        ],
        4,
        0,
        &[3],
    );
    let before = facts(&program);
    assert!(before.nonnegative_at(7, 2));
    assert_eq!(before.upper_bound_at(7, 2), Some(4));
    program.bodies[0].code[6] = Op::Float(2, 4.0);
    let after = facts(&program);
    assert!(!after.nonnegative_at(7, 2));
    assert_eq!(after.upper_bound_at(7, 2), None);
}

#[test]
fn a_loop_free_merge_keeps_its_largest_bound() {
    let facts = facts(&four_arm_merge());
    assert_eq!(facts.upper_bound_at(10, 3), Some(4));
    assert_eq!(facts.sweeps, 1);
}

#[test]
fn call_writebacks_kill_the_written_local() {
    let call = |writebacks| {
        let mut program = integer_program(
            vec![
                Op::Int(0, 5),
                Op::Int(1, 5),
                Op::Call(2, Callee::Fn(FnId(0)), 3, 0, writebacks),
                Op::RemIntImm(3, 0, 8),
                Op::Return(3),
            ],
            4,
            0,
            &[],
        );
        program.paths.push(vec![Proj::Field(0)]);
        program.writebacks.push(writeback(0, 0));
        program.writebacks.push(writeback(0, 1));
        facts(&program)
    };
    let untouched = call(0);
    assert_eq!(untouched.upper_bound_at(3, 0), Some(5));
    assert!(!untouched.nonnegative_at(3, 2));
    let whole = call(1);
    assert!(!whole.nonnegative_at(3, 0));
    assert_eq!(whole.upper_bound_at(3, 1), Some(5));
    let through_a_path = call(2);
    assert!(!through_a_path.nonnegative_at(3, 0));
}

#[test]
fn call_arguments_are_consumed() {
    let program = integer_program(
        vec![
            Op::Int(0, 5),
            Op::Int(1, 5),
            Op::Call(2, Callee::Fn(FnId(0)), 0, 1, 0),
            Op::Return(1),
        ],
        3,
        0,
        &[],
    );
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(3, 0));
    assert_eq!(facts.upper_bound_at(3, 1), Some(5));
}

#[test]
fn tuple_writes_kill_places_and_whole_moves_preserve_scalar_facts() {
    let mut program = integer_program(
        vec![
            Op::Int(0, 5),
            Op::Int(1, 5),
            Op::TupleWrite(
                Root::Local(0),
                0,
                1,
                0,
                crate::vm::code::OwnershipClass::Counted,
            ),
            Op::Int(2, 5),
            Op::Load(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Int(4, 5),
            Op::WritePath(
                Place {
                    root: Root::Local(4),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(3),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(3),
        ],
        5,
        0,
        &[],
    );
    program.paths.push(vec![Proj::Field(0)]);
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(3, 0));
    assert!(!facts.nonnegative_at(3, 1));
    assert!(!facts.nonnegative_at(5, 2));
    assert_eq!(facts.upper_bound_at(5, 3), Some(5));
    assert!(!facts.nonnegative_at(7, 4));
}

#[test]
fn cleanup_and_release_kill_their_slots() {
    let mut program = integer_program(
        vec![
            Op::Int(0, 5),
            Op::Int(1, 5),
            Op::Int(2, 5),
            Op::Cleanup(1, 1),
            Op::Release(2),
            Op::Return(0),
        ],
        3,
        0,
        &[],
    );
    program.cleanups = vec![
        CleanupPlan::EMPTY_SCOPE,
        CleanupPlan {
            retiring: None,
            vacancies: Vec::new(),
            entries: vec![CleanupDrop {
                slot: 0,
                moved: Vec::new(),
            }],
            kind: PlanKind::Scope,
        },
    ];
    let facts = facts(&program);
    assert_eq!(facts.upper_bound_at(3, 0), Some(5));
    assert!(!facts.nonnegative_at(4, 0));
    assert!(!facts.nonnegative_at(4, 1));
    assert_eq!(facts.upper_bound_at(4, 2), Some(5));
    assert!(!facts.nonnegative_at(5, 2));
}

#[test]
fn facts_belong_to_the_instruction_not_the_register() {
    let program = integer_program(
        vec![
            Op::Int(0, -1),
            Op::RemIntImm(1, 0, 8),
            Op::Int(0, 3),
            Op::RemIntImm(2, 0, 8),
            Op::Bool(4, true),
            Op::JumpIfTrue(4, 7),
            Op::Int(0, -1),
            Op::RemIntImm(3, 0, 8),
            Op::Return(3),
        ],
        5,
        0,
        &[4],
    );
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(1, 0));
    assert_eq!(facts.upper_bound_at(3, 0), Some(3));
    assert!(!facts.nonnegative_at(7, 0));
}

#[test]
fn a_negation_on_one_branch_poisons_the_alternation() {
    let mut program = loop_review();
    program.bodies[0].code[8] = Op::NegInt(2, 1);
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(9, 1));
    assert!(!facts.nonnegative_at(9, 2));
}

#[test]
fn cells_are_never_proven() {
    let mut program = integer_program(
        vec![
            Op::Int(0, 5),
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
            Op::RemIntImm(2, 0, 8),
            Op::Return(2),
        ],
        3,
        0,
        &[],
    );
    program.bodies[0].cells = vec![0];
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(2, 0));
    assert!(!facts.nonnegative_at(2, 1));
}

#[test]
fn taken_sources_lose_their_facts() {
    let program = integer_program(
        vec![
            Op::Int(0, 5),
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
                    root: Root::Local(3),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Return(3),
        ],
        4,
        0,
        &[],
    );
    let facts = facts(&program);
    assert!(!facts.nonnegative_at(2, 0));
    assert_eq!(facts.upper_bound_at(2, 1), Some(5));
    assert!(!facts.nonnegative_at(3, 1));
    assert_eq!(facts.upper_bound_at(3, 2), Some(5));
    assert!(!facts.nonnegative_at(4, 2));
    assert_eq!(facts.upper_bound_at(4, 3), Some(5));
}

#[test]
fn nested_loops_converge_with_bounded_sweeps() {
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 0),
            Op::Int(2, 4),
            Op::JumpIfIntGe(1, 2, 12),
            Op::Int(3, 0),
            Op::Int(4, 4),
            Op::JumpIfIntGe(3, 4, 11),
            Op::AddInt(0, 0, 3),
            Op::RemIntImm(5, 0, 8),
            Op::MulIntImm(0, 5, 3),
            Op::IncrementInt(3, 6),
            Op::IncrementInt(1, 3),
            Op::Return(0),
        ],
        6,
        0,
        &[],
    );
    let facts = facts(&program);
    assert!(facts.nonnegative_at(7, 0));
    assert_eq!(facts.upper_bound_at(8, 0), None);
    assert_eq!(facts.upper_bound_at(9, 5), Some(7));
    assert!(facts.nonnegative_at(7, 3) && facts.nonnegative_at(7, 1));
    assert_eq!(facts.upper_bound_at(7, 3), None);
    assert_eq!(facts.upper_bound_at(7, 1), None);
    assert!(facts.sweeps <= 10, "{} sweeps", facts.sweeps);
}

#[test]
fn unreachable_instructions_have_no_facts() {
    let program = integer_program(
        vec![Op::Int(0, 5), Op::Return(0), Op::RemIntImm(1, 0, 8)],
        2,
        0,
        &[],
    );
    let facts = facts(&program);
    assert_eq!(facts.bound(1, 0), Some(5));
    assert_eq!(facts.bound(2, 0), None);
    assert!(!facts.nonnegative_at(2, 0));
    assert!(!facts.nonnegative_at(99, 0));
}

#[test]
fn a_straight_body_keeps_one_entry_state_and_each_instructions_changes() {
    const LITERALS: u32 = 2_000;
    let mut code: Vec<_> = (0..LITERALS)
        .map(|reg| Op::Int(reg, i64::from(reg)))
        .collect();
    code.push(Op::Return(LITERALS - 1));
    let program = integer_program(code, LITERALS, 0, &[]);
    let facts = facts(&program);
    assert_eq!(facts.entries.iter().flatten().count(), 1);
    assert_eq!(
        facts.changes.iter().map(Vec::len).sum::<usize>(),
        LITERALS as usize
    );
    assert_eq!(facts.upper_bound_at(1_000, 999), Some(999));
    assert!(!facts.nonnegative_at(1_000, 1_000));
    assert_eq!(
        facts.upper_bound_at(LITERALS as usize, LITERALS - 1),
        Some(u64::from(LITERALS - 1))
    );
}

#[test]
fn the_sign_fixpoint_matches_a_round_robin_solver() {
    for program in [
        loop_review(),
        {
            let mut program = loop_review();
            program.bodies[0].code[8] = Op::Int(2, -1);
            program
        },
        four_arm_merge(),
    ] {
        let body = &program.bodies[0];
        let entry = vec![UNKNOWN; body.registers as usize];
        let mut rises = HashMap::new();
        let naive = round_robin(
            body,
            entry,
            |pc, _, input| transfer(body, &program, pc, input),
            |pc, retreating, current, incoming| join(&mut rises, pc, retreating, current, incoming),
        );
        let facts = facts(&program);
        let states: Vec<Option<Vec<u64>>> = (0..body.code.len())
            .map(|pc| {
                (0..body.registers)
                    .map(|reg| facts.bound(pc, reg))
                    .collect()
            })
            .collect();
        assert_eq!(states, naive);
    }
}
