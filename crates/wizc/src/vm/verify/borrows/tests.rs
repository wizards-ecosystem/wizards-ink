use super::super::*;
use crate::vm::code::{Mode as OperandMode, Operand, Place};

use crate::check::types::{FnId, ModuleId};
use crate::span::Span;

use super::super::super::code::{CleanupDrop, CleanupPlan, PlanKind, Writeback};

const STALE: &str = "a borrowed slot retains its original live owner";
const OWNED: &str = "an owning operation has an owned slot";
const ESCAPE: &str = "a returned borrow outlives its frame";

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
    candidate.bodies[0].scalar_results[0] = Some(super::super::super::code::ScalarType::Int);
    candidate.bodies[0].result_ownership[0] = super::super::super::code::OwnershipClass::None;
    candidate.bodies[0].scalar_results[3] = Some(super::super::super::code::ScalarType::Int);
    candidate.bodies[0].result_ownership[3] = super::super::super::code::OwnershipClass::None;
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
        .insert(0, Some(super::super::super::code::ScalarType::Int));
    candidate.bodies[0]
        .result_ownership
        .insert(0, super::super::super::code::OwnershipClass::None);
    candidate.bodies[0].unwind.push(0);
    candidate.bodies[0].spans.push(Span::new(0, 0));
    refuses(&candidate, 0, 3, STALE);
}

fn body(registers: u32, params: u32, code: Vec<Op>) -> Body {
    Body {
        failure_metadata: None,
        name: "borrow fixture".into(),
        module: ModuleId(0),
        span: Span::new(0, 0),
        site: None,
        params: vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            params as usize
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
        reuse_capacity: 0,
        copy_calls: Vec::new(),
        retires_argument: false,
        cells: Vec::new(),
        spans: vec![Span::new(0, 0); code.len()],
        code,
    }
}

fn program(bodies: Vec<Body>) -> Program {
    Program {
        fns: (0..bodies.len() as u32).map(BodyId).collect(),
        bodies,
        ..Program::default()
    }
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

fn drop_slot(slot: Reg) -> CleanupDrop {
    CleanupDrop {
        slot,
        moved: Vec::new(),
    }
}

fn scope(entries: Vec<CleanupDrop>) -> CleanupPlan {
    CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries,
        kind: PlanKind::Scope,
    }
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
fn a_join_keeps_borrowed_alternatives_beside_owned_values() {
    let mut program = program(vec![body(
        4,
        1,
        vec![
            Op::Int(1, 7),
            Op::JumpIfFalse(0, 4),
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::Jump(5),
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
            Op::Unit(0),
            Op::Assign(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(3),
        ],
    )]);
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[5] = Op::Int(1, 8);
    program.bodies[0].result_ownership[5] = if program.bodies[0].code[5].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[5], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 0, 6, STALE);
}

#[test]
fn a_join_keeps_every_possible_borrowed_owner() {
    for owner in [1, 2] {
        let mut program = program(vec![body(
            5,
            1,
            vec![
                Op::Int(1, 7),
                Op::Int(2, 8),
                Op::JumpIfFalse(0, 5),
                Op::Load(
                    3,
                    Operand {
                        place: Place {
                            root: Root::Local(1),
                            path: 0,
                        },
                        mode: OperandMode::Borrow,
                    },
                ),
                Op::Jump(6),
                Op::Load(
                    3,
                    Operand {
                        place: Place {
                            root: Root::Local(2),
                            path: 0,
                        },
                        mode: OperandMode::Borrow,
                    },
                ),
                Op::Unit(0),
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
        )]);
        assert_eq!(check(&program), Ok(()));
        program.bodies[0].code[6] = Op::Int(owner, 9);
        program.bodies[0].result_ownership[6] =
            if program.bodies[0].code[6].assigned_reg().is_some()
                && !matches!(program.bodies[0].code[6], Op::Store(..))
            {
                crate::vm::code::OwnershipClass::Counted
            } else {
                crate::vm::code::OwnershipClass::None
            };
        refuses(&program, 0, 7, STALE);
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
fn borrow_chains_depend_on_intermediate_slots_and_the_final_owner() {
    for owner in [0, 1] {
        let mut program = program(vec![body(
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
                Op::Load(
                    2,
                    Operand {
                        place: Place {
                            root: Root::Local(1),
                            path: 0,
                        },
                        mode: OperandMode::Borrow,
                    },
                ),
                Op::Unit(4),
                Op::Assign(
                    3,
                    Operand {
                        place: Place {
                            root: Root::Local(2),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Return(3),
            ],
        )]);
        assert_eq!(check(&program), Ok(()));
        program.bodies[0].code[3] = Op::Release(owner);
        program.bodies[0].result_ownership[3] =
            if program.bodies[0].code[3].assigned_reg().is_some()
                && !matches!(program.bodies[0].code[3], Op::Store(..))
            {
                crate::vm::code::OwnershipClass::Counted
            } else {
                crate::vm::code::OwnershipClass::None
            };
        refuses(&program, 0, 4, STALE);
    }
}

#[test]
fn self_borrows_and_transfer_cycles_fail_before_resolution() {
    let self_borrow = program(vec![body(
        2,
        0,
        vec![
            Op::Int(0, 1),
            Op::Load(
                0,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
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
            Op::Return(1),
        ],
    )]);
    refuses(&self_borrow, 0, 2, STALE);
    let transfer_cycle = program(vec![body(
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
                0,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Assign(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(2),
        ],
    )]);
    refuses(&transfer_cycle, 0, 3, STALE);
}

#[test]
fn materializing_copies_detach_while_raw_transfers_preserve_dependencies() {
    for (copy, transfer) in [
        (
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
        ),
        (
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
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
        ),
        (
            Op::Store(
                Place {
                    root: Root::Local(2),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Store(
                Place {
                    root: Root::Local(2),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
        ),
    ] {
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
                copy,
                Op::Int(0, 2),
                Op::Assign(
                    3,
                    Operand {
                        place: Place {
                            root: Root::Local(2),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Return(3),
            ],
        )]);
        assert_eq!(check(&program), Ok(()));
        program.bodies[0].code[2] = transfer;
        program.bodies[0].result_ownership[2] =
            if program.bodies[0].code[2].assigned_reg().is_some()
                && !matches!(program.bodies[0].code[2], Op::Store(..))
            {
                crate::vm::code::OwnershipClass::Counted
            } else {
                crate::vm::code::OwnershipClass::None
            };
        refuses(&program, 0, 4, STALE);
    }
}

#[test]
fn aggregate_materialization_respects_argument_consumption_order() {
    let valid = program(vec![body(
        4,
        0,
        vec![
            Op::Int(2, 1),
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::Tuple(3, 1, 2),
            Op::Return(3),
        ],
    )]);
    assert_eq!(check(&valid), Ok(()));
    let invalid = program(vec![body(
        4,
        0,
        vec![
            Op::Int(1, 1),
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::Tuple(3, 1, 2),
            Op::Return(3),
        ],
    )]);
    refuses(&invalid, 0, 2, STALE);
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
fn releasing_a_cell_preserves_its_borrows_but_cleanup_consumes_its_payload() {
    let mut program = program(vec![body(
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
            Op::Release(0),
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
    program.bodies[0].cells = vec![0];
    program.cleanups.push(scope(vec![drop_slot(0)]));
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[1] = Op::Cleanup(3, 1);
    program.bodies[0].result_ownership[1] = if program.bodies[0].code[1].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[1], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 0, 2, STALE);
}

#[test]
fn a_destination_cell_materializes_before_replacing_its_own_payload() {
    for transfer in [
        Op::Assign(
            0,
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
                root: Root::Local(0),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
    ] {
        let mut program = program(vec![body(
            3,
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
                transfer,
                Op::Assign(
                    2,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Return(2),
            ],
        )]);
        program.bodies[0].cells = vec![0];
        assert_eq!(check(&program), Ok(()));
    }
}

#[test]
fn a_possible_cell_does_not_hide_a_cycle_on_the_plain_slot_path() {
    let mut program = program(vec![body(
        5,
        1,
        vec![
            Op::Int(1, 9),
            Op::JumpIfFalse(0, 4),
            Op::Store(
                Place {
                    root: Root::Local(2),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Jump(5),
            Op::Int(2, 9),
            Op::Load(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::Assign(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(3),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Assign(
                4,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(4),
        ],
    )]);
    program.bodies[0].cells = vec![2];
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[6] = Op::Assign(
        2,
        Operand {
            place: Place {
                root: Root::Local(3),
                path: 0,
            },
            mode: OperandMode::Move,
        },
    );
    refuses(&program, 0, 7, STALE);
}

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

fn returning_caller(target: u32) -> Body {
    body(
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
            Op::Call(2, Callee::Fn(FnId(target)), 1, 1, 0),
            Op::Unit(3),
            Op::Assign(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(3),
        ],
    )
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
fn cell_parameters_materialize_admitted_borrows() {
    let mut program = program(vec![
        returning_caller(1),
        body(2, 1, vec![Op::Cleanup(1, 1), Op::Unit(1), Op::Return(1)]),
    ]);
    program.cleanups.push(scope(vec![drop_slot(0)]));
    program.bodies[1].cells = vec![0];
    program.bodies[0].code[3] = Op::Int(0, 2);
    program.bodies[0].result_ownership[3] = if program.bodies[0].code[3].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[3], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    assert_eq!(check(&program), Ok(()));
}

#[test]
fn a_callee_cell_snapshots_a_caller_cell_before_callbacks_can_mutate_it() {
    let mut program = program(vec![returning_caller(1), body(1, 1, vec![Op::Return(0)])]);
    program.bodies[0].params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    program.bodies[0].cells = vec![0];
    program.bodies[1].cells = vec![0];
    program.bodies[0].code[3] = Op::Int(0, 2);
    program.bodies[0].result_ownership[3] = if program.bodies[0].code[3].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[3], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    assert_eq!(check(&program), Ok(()));
}

#[test]
fn a_call_invalidates_cell_borrows_retained_by_the_caller() {
    let mut program = program(vec![
        body(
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
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Call(2, Callee::Fn(FnId(1)), 0, 0, 0),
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
        ),
        body(1, 0, vec![Op::Unit(0), Op::Return(0)]),
    ]);
    program.bodies[0].cells = vec![0];
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[0] = Op::Load(
        1,
        Operand {
            place: Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: OperandMode::Borrow,
        },
    );
    refuses(&program, 0, 2, STALE);
}

#[test]
fn named_calls_do_not_admit_borrows_of_callback_mutable_cells() {
    let mut program = program(vec![returning_caller(1), body(1, 1, vec![Op::Return(0)])]);
    program.bodies[0].params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    program.bodies[0].cells = vec![0];
    program.bodies[0].code[1] = Op::Load(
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
    refuses(&program, 0, 2, STALE);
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

#[test]
fn map_displacement_cleanup_invalidates_callback_mutable_borrows() {
    let mut program = program(vec![body(
        8,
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
            Op::Int(2, 3),
            Op::Int(3, 5),
            Op::Int(4, 3),
            Op::Int(5, 6),
            Op::MapLit(6, 2, 2, false),
            Op::Assign(
                7,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(7),
        ],
    )]);
    program.bodies[0].cells = vec![0];
    assert_eq!(check(&program), Ok(()));
    program.bodies[0].code[5] = Op::MapLit(6, 2, 2, true);
    program.bodies[0].result_ownership[5] = if program.bodies[0].code[5].assigned_reg().is_some()
        && !matches!(program.bodies[0].code[5], Op::Store(..))
    {
        crate::vm::code::OwnershipClass::Counted
    } else {
        crate::vm::code::OwnershipClass::None
    };
    refuses(&program, 0, 6, STALE);
}

#[test]
fn scope_completion_invalidates_cell_borrows() {
    let mut program = program(vec![body(
        3,
        1,
        vec![
            Op::ScopeEnter,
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
            Op::ScopeExit,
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
    program.bodies[0].cells = vec![0];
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
    refuses(&program, 0, 3, STALE);
}

#[test]
fn a_possibly_blocking_call_cannot_retry_with_a_borrow_of_a_mutable_cell() {
    let mut program = program(vec![
        body(
            4,
            1,
            vec![
                Op::FnRef(2, FnId(1)),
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
                Op::Call(3, Callee::Value(2), 1, 1, 0),
                Op::Return(3),
            ],
        ),
        body(1, 1, vec![Op::Return(0)]),
    ]);
    program.bodies[0].cells = vec![0];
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
    refuses(&program, 0, 2, STALE);
}
