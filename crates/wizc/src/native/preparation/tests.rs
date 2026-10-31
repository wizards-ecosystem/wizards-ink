use super::*;

use crate::native::tests::program;
use crate::vm::code::{Mode as OperandMode, Operand, Place, Proj, ScalarType};

fn without_scalar_annotations(code: Vec<Op>, registers: u32) -> Program {
    let mut program = program(code, registers);
    let body = &mut program.bodies[0];
    body.scalar_types.fill(None);
    body.scalar_results.fill(None);
    program
}

#[test]
fn dependency_chains_use_the_default_stack_for_every_preparation_proof() {
    std::thread::spawn(|| {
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
        let program = without_scalar_annotations(code, DEPTH + 1);
        let body = &program.bodies[0];
        let kinds = register_kinds(body, &program);
        assert!(scalar_kind_at(body, &program, &kinds, before, DEPTH) == Some(ScalarKind::Int));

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
        let mut program = without_scalar_annotations(code, DEPTH + 1);
        program.bodies[0].params = vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            1
        ];
        let body = &program.bodies[0];
        assert_eq!(
            borrowed_list_origin(body, &program, before, DEPTH),
            Some((0, 0))
        );
        assert!(
            scalar_kind_at(
                body,
                &program,
                &register_kinds(body, &program),
                before,
                DEPTH
            )
            .is_none()
        );
    })
    .join()
    .expect("native preparation uses the ordinary thread stack");
}

#[test]
fn shared_dependencies_are_revisited_after_each_predecessor() {
    let mut program = without_scalar_annotations(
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
    );
    let body = &program.bodies[0];
    let kinds = register_kinds(body, &program);
    assert!(scalar_kind_at(body, &program, &kinds, 7, 2) == Some(ScalarKind::Int));
    program.bodies[0].code[6] = Op::Float(2, 4.0);
    let body = &program.bodies[0];
    let kinds = register_kinds(body, &program);
    assert!(scalar_kind_at(body, &program, &kinds, 7, 2).is_none());
}

/// A register an instruction consumed holds nothing, so the kind it carried
/// before proves nothing about it; the register it moved to keeps the kind.
#[test]
fn a_kind_proof_stops_at_a_consumed_register() {
    let mut program = without_scalar_annotations(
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
            Op::Int(2, 1),
            Op::Load(
                0,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 1,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Return(0),
        ],
        3,
    );
    program.paths.push(vec![Proj::Field(0)]);
    let body = &program.bodies[0];
    let kinds = register_kinds(body, &program);
    assert!(scalar_kind_at(body, &program, &kinds, 3, 1) == Some(ScalarKind::Int));
    assert!(scalar_kind_at(body, &program, &kinds, 3, 0).is_none());
}

/// The compiler types a copy by the latest write to its source in program
/// order. A `match` ends with an unreachable `Unit` write to its result after
/// the last arm's jump, so the copy that passes the result to a call is typed
/// `Unit` though every arm writes an `Int`. That type is not the register's:
/// the arms reach the copy, and the copy's source has no one kind there. A
/// straight-line copy of a reused register keeps the type of the write that
/// reaches it.
#[test]
fn a_copy_keeps_its_register_wide_kind_only_where_its_source_proves_it() {
    let mut joined = program(
        vec![
            Op::Bool(0, true),
            Op::JumpIfFalse(0, 4),
            Op::Int(1, 3),
            Op::Jump(7),
            Op::Int(1, 0),
            Op::Jump(7),
            Op::Unit(1),
            Op::Assign(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Return(2),
        ],
        3,
    );
    let body = &mut joined.bodies[0];
    body.scalar_types = vec![Some(ScalarType::Bool), None, Some(ScalarType::Unit)];
    body.scalar_results = vec![
        Some(ScalarType::Bool),
        None,
        Some(ScalarType::Int),
        None,
        Some(ScalarType::Int),
        None,
        Some(ScalarType::Unit),
        None,
        None,
    ];
    let body = &joined.bodies[0];
    let kinds = register_kinds(body, &joined);
    assert!(kinds == [Some(ScalarKind::Bool), None, None]);
    assert!(scalar_kind_at(body, &joined, &kinds, 8, 2).is_none());

    let mut straight = program(
        vec![
            Op::Int(1, 5),
            Op::Assign(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Bool(1, true),
            Op::Assign(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Return(2),
        ],
        4,
    );
    let body = &mut straight.bodies[0];
    body.scalar_types = vec![None, None, Some(ScalarType::Int), Some(ScalarType::Bool)];
    body.scalar_results = vec![
        Some(ScalarType::Int),
        None,
        Some(ScalarType::Bool),
        None,
        None,
    ];
    let kinds = register_kinds(&straight.bodies[0], &straight);
    assert!(kinds == [None, None, Some(ScalarKind::Int), Some(ScalarKind::Bool)]);
}
