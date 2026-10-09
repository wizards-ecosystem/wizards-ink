use super::*;
use crate::check::types::ModuleId;
use crate::span::Span;
use crate::vm::code::{OwnershipClass, ScalarType};

fn program(code: Vec<Op>, registers: usize) -> Program {
    Program {
        bodies: vec![Body {
            failure_metadata: None,
            name: "representation".into(),
            module: ModuleId(0),
            span: Span::new(0, 0),
            site: None,
            params: Vec::new(),
            captures: Vec::new(),
            registers: registers as u32,
            scalar: vec![false; registers],
            scalar_types: vec![None; registers],
            scalar_results: vec![None; code.len()],
            result_scalar: None,
            result_ownership: vec![OwnershipClass::None; code.len()],
            unwind: vec![0; code.len()],
            reuse_capacity: 0,
            cells: Vec::new(),
            spans: vec![Span::new(0, 0); code.len()],
            code,
        }],
        ..Program::default()
    }
}

fn copy(dst: Reg, src: Reg) -> Op {
    Op::Assign(
        dst,
        Operand {
            place: Place {
                root: Root::Local(src),
                path: 0,
            },
            mode: OperandMode::Copy,
        },
    )
}

#[test]
fn pointwise_types_allow_reused_temporaries_and_refuse_wrong_typed_operands() {
    let valid = program(
        vec![
            Op::Int(0, 1),
            Op::NegInt(1, 0),
            Op::Float(0, 1.0),
            Op::NegFloat(1, 0),
            Op::Return(1),
        ],
        2,
    );
    assert_eq!(verify(&valid), Ok(()));
    for wrong in [Op::NegInt(1, 0), Op::Not(1, 0), Op::JumpIfTrue(0, 4)] {
        let invalid = program(
            vec![Op::Float(0, 1.0), Op::Float(1, 2.0), wrong, Op::Return(1)],
            2,
        );
        assert!(matches!(
            verify(&invalid),
            Err(ExecutionError::InvalidBytecode {
                body: Some(0),
                pc: Some(2),
                invariant: "a typed operation reads its pointwise representation"
            })
        ));
    }
}

#[test]
fn joins_retain_each_reaching_representation_and_dead_code_is_not_a_value_fact() {
    let valid = program(
        vec![
            Op::Bool(0, true),
            Op::JumpIfFalse(0, 4),
            Op::Int(1, 1),
            Op::Jump(5),
            Op::Int(1, 2),
            Op::NegInt(2, 1),
            Op::Return(2),
        ],
        3,
    );
    assert_eq!(verify(&valid), Ok(()));
    let mut invalid = valid;
    invalid.bodies[0].code[4] = Op::Float(1, 2.0);
    assert!(matches!(
        verify(&invalid),
        Err(ExecutionError::InvalidBytecode {
            pc: Some(5),
            invariant: "a typed operation reads its pointwise representation",
            ..
        })
    ));
    let unreachable = program(
        vec![
            Op::Int(0, 1),
            Op::Jump(3),
            Op::Float(0, 1.0),
            Op::NegInt(1, 0),
            Op::Return(1),
        ],
        2,
    );
    assert_eq!(verify(&unreachable), Ok(()));
}

#[test]
fn opcode_result_lifetime_and_return_annotations_are_checked_independently() {
    for mutation in 0..4 {
        let mut valid = program(vec![Op::Int(0, 1), copy(1, 0), Op::Return(1)], 2);
        valid.bodies[0].scalar_types = vec![Some(ScalarType::Int); 2];
        valid.bodies[0].scalar = vec![true; 2];
        valid.bodies[0].scalar_results = vec![Some(ScalarType::Int), Some(ScalarType::Int), None];
        valid.bodies[0].result_scalar = Some(ScalarType::Int);
        assert_eq!(verify(&valid), Ok(()));
        match mutation {
            0 => valid.bodies[0].code[0] = Op::Float(0, 1.0),
            1 => valid.bodies[0].scalar_results[1] = Some(ScalarType::Bool),
            2 => valid.bodies[0].scalar_types[1] = Some(ScalarType::Float),
            _ => valid.bodies[0].result_scalar = Some(ScalarType::Float),
        }
        assert!(
            matches!(verify(&valid), Err(ExecutionError::InvalidBytecode { .. })),
            "mutation {mutation}"
        );
    }
}

#[test]
fn scalar_fast_path_refuses_a_known_nonscalar_writer() {
    let mut valid = program(vec![Op::List(0, 1, 0), Op::Return(0)], 1);
    valid.bodies[0].result_ownership[0] = OwnershipClass::Counted;
    assert_eq!(verify(&valid), Ok(()));
    valid.bodies[0].scalar[0] = true;
    assert!(matches!(
        verify(&valid),
        Err(ExecutionError::InvalidBytecode {
            pc: Some(0),
            invariant: "a scalar register never receives a nonscalar result",
            ..
        })
    ));
}

#[test]
fn inout_types_follow_taken_places_instead_of_stale_argument_window_values() {
    use crate::check::types::FnId;
    use crate::vm::code::{BodyId, CleanupPlan, ParamDecl, ParamMode, PlanKind, Writeback};
    for stale in [false, true] {
        let mut code = vec![Op::Int(0, 90)];
        if stale {
            code.push(Op::Str(1, 0));
        }
        let call_pc = code.len() as u32;
        code.extend([Op::Call(2, Callee::Fn(FnId(0)), 1, 1, 1), Op::Return(2)]);
        let mut valid = program(code, 3);
        if stale {
            valid.bodies[0].result_ownership[1] = OwnershipClass::Counted;
        }
        valid.strings.push("stale window".into());
        let mut target = program(vec![Op::Unit(1), Op::Return(1)], 2)
            .bodies
            .remove(0);
        target.params.push(ParamDecl {
            mode: ParamMode::Inout,
            ownership: OwnershipClass::None,
        });
        target.scalar_types[0] = Some(ScalarType::Int);
        target.result_scalar = Some(ScalarType::Unit);
        valid.bodies.push(target);
        valid.fns.push(BodyId(1));
        valid.writebacks.push(vec![Writeback {
            param: 0,
            source: Operand::local(0, OperandMode::Copy),
            ownership: OwnershipClass::None,
            span: Span::new(0, 0),
            return_plan: 0,
        }]);
        valid.cleanups.push(CleanupPlan {
            kind: PlanKind::PendingCall { resume: 0 },
            ..CleanupPlan::EMPTY_SCOPE
        });
        valid.bodies[0].unwind[call_pc as usize] = 1;
        assert_eq!(verify(&valid), Ok(()));
        valid.bodies[0].code[0] = Op::Float(0, 90.0);
        assert!(
            matches!(verify(&valid), Err(ExecutionError::InvalidBytecode {
            body: Some(0), pc: Some(pc), invariant: "a typed operation reads its pointwise representation",
        }) if pc == call_pc)
        );
    }
}

#[test]
fn sequential_inout_seating_checks_later_sources_and_ordinary_arguments() {
    use crate::check::types::FnId;
    use crate::vm::code::{BodyId, CleanupPlan, ParamDecl, ParamMode, PlanKind, Writeback};
    for typed_first in [false, true] {
        for inout_second in [false, true] {
            for (start, second, admitted) in [
                (2, ScalarType::Float, true),
                (1, ScalarType::Float, false),
                (1, ScalarType::Int, true),
            ] {
                let mut valid = program(
                    vec![
                        Op::Int(0, 7),
                        Op::Float(1, 2.5),
                        if inout_second {
                            Op::Unit(4)
                        } else {
                            copy(start + 1, 1)
                        },
                        Op::Call(4, Callee::Fn(FnId(0)), start, 2, 1),
                        Op::Return(4),
                    ],
                    5,
                );
                let mut target = program(vec![Op::Unit(2), Op::Return(2)], 3)
                    .bodies
                    .remove(0);
                target.params = vec![
                    ParamDecl {
                        mode: ParamMode::Inout,
                        ownership: OwnershipClass::None,
                    },
                    ParamDecl {
                        mode: if inout_second {
                            ParamMode::Inout
                        } else {
                            ParamMode::ByValue
                        },
                        ownership: OwnershipClass::None,
                    },
                ];
                target.scalar_types =
                    vec![typed_first.then_some(ScalarType::Int), Some(second), None];
                target.result_scalar = Some(ScalarType::Unit);
                valid.bodies.push(target);
                valid.fns.push(BodyId(1));
                let writeback = |param, reg| Writeback {
                    param,
                    source: Operand::local(reg, OperandMode::Copy),
                    ownership: OwnershipClass::None,
                    span: Span::new(0, 0),
                    return_plan: 0,
                };
                let mut writebacks = vec![writeback(0, 0)];
                if inout_second {
                    writebacks.push(writeback(1, 1));
                }
                valid.writebacks.push(writebacks);
                valid.cleanups.push(CleanupPlan {
                    kind: PlanKind::PendingCall { resume: 0 },
                    ..CleanupPlan::EMPTY_SCOPE
                });
                valid.bodies[0].unwind[3] = 1;
                valid.bodies[0].cells.push(1);
                let expected = if inout_second {
                    admitted
                } else {
                    second == ScalarType::Float
                };
                assert_eq!(
                    verify(&valid).is_ok(),
                    expected,
                    "start={start}, second={second:?}, inout={inout_second}"
                );
                if !expected {
                    let refusal = verify(&valid);
                    assert!(
                        matches!(
                            refusal,
                            Err(ExecutionError::InvalidBytecode {
                                body: Some(0),
                                pc: Some(3),
                                invariant: "a typed operation reads its pointwise representation",
                            })
                        ),
                        "typed_first={typed_first}, start={start}, second={second:?}, inout={inout_second}: {refusal:?}"
                    );
                }
            }
        }
    }
}
