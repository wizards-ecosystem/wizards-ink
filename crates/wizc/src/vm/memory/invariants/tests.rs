use super::*;

use crate::check::types::ModuleId;
use crate::vm::code::{Reg, Root};

fn body(code: Vec<Op>) -> Body {
    Body {
        failure_metadata: None,
        name: "insertion".into(),
        module: ModuleId(0),
        span: Span::new(0, 0),
        site: None,
        params: Vec::new(),
        captures: Vec::new(),
        registers: 2,
        scalar: vec![false; 2],
        scalar_types: vec![None; 2],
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
    }
}

fn operand(mode: OperandMode) -> Operand {
    Operand::local(0, mode)
}

#[test]
fn ownership_modes_can_strengthen_without_changing_source_places_or_values() {
    for constructor in [
        Op::Assign as fn(Reg, Operand) -> Op,
        Op::Load,
        Op::ReadPath,
        Op::Some,
    ] {
        let before = constructor(1, operand(OperandMode::Copy));
        assert!(is_safe_rewrite(
            before,
            constructor(1, operand(OperandMode::Move))
        ));
        assert!(!is_safe_rewrite(
            constructor(1, operand(OperandMode::Move)),
            before
        ));
        assert!(!is_safe_rewrite(
            before,
            constructor(0, operand(OperandMode::Move))
        ));
        assert!(!is_safe_rewrite(
            before,
            constructor(1, Operand::local(1, OperandMode::Move))
        ));
    }
    assert!(is_safe_rewrite(
        Op::Load(1, operand(OperandMode::Copy)),
        Op::Load(1, operand(OperandMode::Borrow))
    ));
    assert!(!is_safe_rewrite(Op::Int(0, 1), Op::Int(0, 2)));
    assert!(!is_safe_rewrite(Op::Float(0, 0.0), Op::Float(0, -0.0)));
    let nan = f64::from_bits(0x7ff8_0000_0000_0011);
    assert!(is_safe_rewrite(Op::Float(0, nan), Op::Float(0, nan)));
    assert!(!is_safe_rewrite(
        Op::JumpIfFalse(0, 2),
        Op::JumpIfTrue(0, 2)
    ));
}

#[test]
fn seating_retains_parameter_place_and_failure_delivery_facts() {
    let before = Writeback {
        param: 0,
        source: operand(OperandMode::Copy),
        ownership: OwnershipClass::Counted,
        span: Span::new(1, 3),
        return_plan: 2,
    };
    let mut after = before;
    after.source.mode = OperandMode::Move;
    assert!(is_safe_seating(&[before], &[after]));
    for mutation in 0..5 {
        let mut wrong = after;
        match mutation {
            0 => wrong.param = 1,
            1 => wrong.source.place.root = Root::Local(1),
            2 => wrong.ownership = OwnershipClass::Linear,
            3 => wrong.span.end = 4,
            _ => wrong.return_plan = 3,
        }
        assert!(!is_safe_seating(&[before], &[wrong]), "mutation {mutation}");
    }
    assert!(!is_safe_seating(&[after], &[before]));
}

#[test]
fn insertion_retains_original_instructions_and_uses_actual_continuation_plans() {
    let before = body(vec![Op::Str(0, 0), Op::Unit(1), Op::Return(1)]);
    let snapshot = || BeforeInsertion {
        code: &before.code,
        spans: &before.spans,
        scalars: &before.scalar_results,
        ownership: &before.result_ownership,
        unwind: &[1, 2, 3],
        probes: None,
    };
    let mut after = body(vec![
        Op::Str(0, 0),
        Op::Release(0),
        Op::Unit(1),
        Op::Return(1),
    ]);
    after.unwind = vec![1, 2, 2, 3];
    assert!(is_safe_insertion(&after, &snapshot(), &[0, 2, 3]));
    for mutation in 0..5 {
        let mut wrong = body(after.code.clone());
        wrong.unwind.clone_from(&after.unwind);
        match mutation {
            0 => wrong.unwind[1] = 1,
            1 => wrong.code[0] = Op::Str(0, 1),
            2 => wrong.code[1] = Op::Unit(0),
            3 => wrong.scalar_results[1] = Some(ScalarType::Int),
            _ => wrong.spans[2].end = 1,
        }
        assert!(
            !is_safe_insertion(&wrong, &snapshot(), &[0, 2, 3]),
            "mutation {mutation}"
        );
    }
    assert!(!is_safe_insertion(&after, &snapshot(), &[0, 3, 2]));
}

#[test]
fn relocated_edges_preserve_logical_branch_destinations() {
    let before = body(vec![
        Op::Bool(0, true),
        Op::JumpIfTrue(0, 3),
        Op::Str(1, 0),
        Op::Return(0),
    ]);
    let snapshot = || BeforeInsertion {
        code: &before.code,
        spans: &before.spans,
        scalars: &before.scalar_results,
        ownership: &before.result_ownership,
        unwind: &before.unwind,
        probes: None,
    };
    let mut after = body(vec![
        Op::Bool(0, true),
        Op::JumpIfTrue(0, 5),
        Op::Str(1, 0),
        Op::Release(1),
        Op::Return(0),
        Op::Release(1),
        Op::Jump(4),
    ]);
    assert!(is_safe_insertion(&after, &snapshot(), &[0, 1, 2, 4]));
    after.code[6] = Op::Jump(2);
    assert!(!is_safe_insertion(&after, &snapshot(), &[0, 1, 2, 4]));
}
