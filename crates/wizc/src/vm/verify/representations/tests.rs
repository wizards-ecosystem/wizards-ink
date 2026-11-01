use crate::check::types::ModuleId;
use crate::span::Span;
use crate::vm::code::{Operand, OwnershipClass, ScalarType};
use crate::vm::verify::*;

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
            copy_calls: Vec::new(),
            retires_argument: false,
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
            mode: Mode::Copy,
        },
    )
}

#[cfg(not(target_family = "wasm"))]
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn admitted_overlapping_producers_seat_their_native_owner_after_consuming_inputs() {
    use crate::ast::ClosureId;
    use crate::vm::code::{CaptureDecl, CaptureStorage};
    let mut cases = Vec::new();
    for producer in [
        Op::List(0, 0, 2),
        Op::Tuple(0, 0, 2),
        Op::MapLit(0, 0, 1, true),
        Op::Some(0, Operand::local(0, Mode::Move)),
    ] {
        let mut case = program(
            vec![Op::Int(0, 1), Op::Int(1, 2), producer, Op::Return(0)],
            2,
        );
        case.bodies[0].result_ownership[2] = OwnershipClass::Counted;
        cases.push(case);
    }
    let mut closure = program(
        vec![Op::Int(0, 1), Op::Closure(0, BodyId(1), 0), Op::Return(0)],
        1,
    );
    closure.bodies[0].result_ownership[1] = OwnershipClass::Counted;
    let mut target = program(vec![Op::Int(0, 7), Op::Return(0)], 1)
        .bodies
        .remove(0);
    target.site = Some((ModuleId(0), ClosureId::new(crate::ast::ItemId::Main, 0)));
    target.captures = vec![CaptureDecl {
        storage: CaptureStorage::Snapshot,
        ownership: OwnershipClass::None,
    }];
    closure.bodies.push(target);
    closure
        .captures
        .push(vec![CaptureSrc::Snapshot(Operand::local(0, Mode::Move))]);
    closure
        .closure_bodies
        .insert((0, ClosureId::new(crate::ast::ItemId::Main, 0)), BodyId(1));
    cases.push(closure);

    let mut spawned = program(
        vec![Op::Closure(0, BodyId(1), 0), Op::Spawn(0, 0), Op::Return(0)],
        1,
    );
    spawned.bodies[0].result_ownership[0] = OwnershipClass::Counted;
    spawned.bodies[0].result_ownership[1] = OwnershipClass::Counted;
    let mut target = program(vec![Op::Int(0, 7), Op::Return(0)], 1)
        .bodies
        .remove(0);
    target.site = Some((ModuleId(0), ClosureId::new(crate::ast::ItemId::Main, 0)));
    spawned.bodies.push(target);
    spawned.captures.push(Vec::new());
    spawned
        .closure_bodies
        .insert((0, ClosureId::new(crate::ast::ItemId::Main, 0)), BodyId(1));
    cases.push(spawned);

    let mut called = program(
        vec![
            Op::Int(0, 1),
            Op::Call(0, Callee::Fn(crate::check::types::FnId(0)), 0, 1, 0),
            Op::Return(0),
        ],
        1,
    );
    called.bodies[0].result_ownership[1] = OwnershipClass::Counted;
    let mut target = program(vec![Op::List(0, 0, 1), Op::Return(0)], 1)
        .bodies
        .remove(0);
    target.params = vec![crate::vm::code::ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::None,
    }];
    target.result_ownership[0] = OwnershipClass::Counted;
    called.bodies.push(target);
    called.fns.push(BodyId(1));
    cases.push(called);
    assert_eq!(cases.len(), 7);
    for mut case in cases {
        let body = &mut case.bodies[0];
        body.code.pop();
        body.spans.pop();
        body.unwind.pop();
        body.scalar_results.pop();
        body.result_ownership.pop();
        body.registers = 3;
        body.scalar.resize(3, false);
        body.scalar_types.resize(3, None);
        body.scalar[1] = true;
        body.scalar_types[1] = Some(ScalarType::Int);
        body.scalar[2] = true;
        body.scalar_types[2] = Some(ScalarType::Int);
        body.result_scalar = Some(ScalarType::Int);
        let loop_pc = body.code.len() as u32 + 2;
        body.code.extend([
            Op::Int(1, 0),
            Op::Int(2, 2),
            Op::JumpIfIntGe(1, 2, loop_pc + 2),
            Op::IncrementInt(1, loop_pc),
            Op::Return(1),
        ]);
        body.spans.extend([Span::new(0, 0); 5]);
        body.unwind.extend([0; 5]);
        body.scalar_results.extend([
            Some(ScalarType::Int),
            Some(ScalarType::Int),
            None,
            Some(ScalarType::Int),
            None,
        ]);
        body.result_ownership.extend([OwnershipClass::None; 5]);
        let body = &case.bodies[0];
        assert_eq!(verify(&case), Ok(()), "{:?}", body.code);
        let native = crate::native::NativeProgram::compile(&case)
            .expect("admitted overlapping producers lower");
        let continuation = body.code.len() - 3;
        assert!(
            native.supports_region(BodyId(0), continuation),
            "{:?}",
            body.code
        );
    }
}

#[test]
fn legacy_empty_tuples_do_not_claim_the_unit_representation() {
    let mut tuple = program(vec![Op::Tuple(0, 1, 0), Op::Return(0)], 1);
    tuple.bodies[0].result_ownership[0] = OwnershipClass::Counted;
    assert_eq!(verify(&tuple), Ok(()));
    tuple.bodies[0].result_scalar = Some(ScalarType::Unit);
    assert!(matches!(
        verify(&tuple),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(1),
            invariant: "a typed operation reads its pointwise representation"
        })
    ));
    let mut unit = program(vec![Op::Unit(0), Op::Return(0)], 1);
    unit.bodies[0].result_scalar = Some(ScalarType::Unit);
    assert_eq!(verify(&unit), Ok(()));

    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source(
            "main",
            "main.wzi",
            include_str!("../../../../tests/fixtures/g023/native-translation.wzi").into(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut legacy = crate::vm::compile(&checked, &units).unwrap();
    let id = legacy
        .fns
        .iter()
        .position(|id| legacy.body(*id).name == "unit_value")
        .unwrap();
    let target = legacy.fns[id];
    let body = &mut legacy.bodies[target.0 as usize];
    assert!(matches!(body.code.as_slice(), [Op::Unit(0), Op::Return(0)]));
    body.code[0] = Op::Tuple(0, 1, 0);
    body.result_scalar = None;
    body.scalar.fill(false);
    body.scalar_types.fill(None);
    body.scalar_results.fill(None);
    body.result_ownership[0] = OwnershipClass::Counted;
    assert_eq!(verify(&legacy), Ok(()));
    let mut driver = crate::runtime::SimulationDriver::new(0);
    let mut vm = crate::vm::Vm::new(&legacy, &checked, &mut driver).unwrap();
    let outcome = vm
        .call_named_fn(crate::check::types::FnId(id as u32))
        .unwrap();
    assert!(matches!(outcome, crate::interp::value::Value::Tuple(ref values) if values.is_empty()));
}

#[test]
fn scalar_borrow_candidates_still_require_the_actual_known_producer() {
    let mut valid = program(
        vec![
            Op::Int(0, 1),
            Op::Load(1, Operand::local(0, Mode::Borrow)),
            Op::NegInt(2, 1),
            Op::Int(0, 2),
            Op::Return(2),
        ],
        3,
    );
    valid.bodies[0].scalar.fill(true);
    valid.bodies[0].scalar_types = vec![None, Some(ScalarType::Int), Some(ScalarType::Int)];
    valid.bodies[0].scalar_results = vec![
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        None,
    ];
    valid.bodies[0].result_scalar = Some(ScalarType::Int);
    assert_eq!(verify(&valid), Ok(()));
    valid.bodies[0].code[0] = Op::Float(0, 1.0);
    valid.bodies[0].scalar_results[0] = Some(ScalarType::Float);
    assert!(matches!(
        verify(&valid),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(1),
            invariant: "a result annotation agrees with its pointwise representation"
        })
    ));
}

#[test]
fn assignments_do_not_admit_borrow_operands_as_owner_copies() {
    let borrowed = program(
        vec![
            Op::Int(0, 1),
            Op::Assign(1, Operand::local(0, Mode::Borrow)),
            Op::Return(1),
        ],
        2,
    );
    assert!(matches!(
        verify(&borrowed),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(1),
            ..
        })
    ));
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
fn a_whole_local_write_replaces_what_the_verifier_knew_of_the_local() {
    let case = |source: Op, write: Op| {
        let mut case = program(
            vec![
                Op::Int(0, 1),
                source,
                write,
                Op::AddFloat(2, 0, 0),
                Op::Return(2),
            ],
            3,
        );
        case.paths.push(vec![Proj::Field(0)]);
        super::verify(&case)
    };
    let write_path = Op::WritePath(
        Place {
            root: Root::Local(0),
            path: 0,
        },
        Operand::local(1, Mode::Copy),
    );
    let tuple_write = Op::TupleWrite(Root::Local(0), 0, 1, 1, OwnershipClass::None);
    assert_eq!(case(Op::Tuple(1, 2, 0), tuple_write), Ok(()));
    assert_eq!(case(Op::Float(1, 1.0), write_path), Ok(()));
    assert_eq!(
        case(Op::Tuple(1, 2, 0), write_path),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(3),
            invariant: "a typed operation reads its pointwise representation",
        })
    );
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
            source: Operand::local(0, Mode::Copy),
            ownership: OwnershipClass::None,
            span: Span::new(0, 0),
            return_plan: 0,
        }]);
        valid.cleanups.push(CleanupPlan {
            retiring: None,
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
                    source: Operand::local(reg, Mode::Copy),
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
                    retiring: None,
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
