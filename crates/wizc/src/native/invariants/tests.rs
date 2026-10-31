use crate::native::tests::program;
use crate::vm::code::ScalarType;

use super::*;

#[test]
fn preparation_can_drop_a_kind_without_inventing_or_changing_it() {
    let mut program = program(vec![Op::Int(0, 1), Op::Return(0)], 1);
    let body = &mut program.bodies[0];
    body.scalar_types[0] = Some(ScalarType::Int);
    assert!(preparation(body, &[Some(ScalarKind::Int)]));
    assert!(preparation(body, &[None]));
    assert!(!preparation(body, &[Some(ScalarKind::Float)]));
    assert!(!preparation(body, &[]));
    body.scalar_types[0] = None;
    assert!(!preparation(body, &[Some(ScalarKind::Int)]));
}

#[test]
fn dataflow_entries_cover_exactly_reachable_block_leaders() {
    let program = program(
        vec![
            Op::Bool(0, true),
            Op::JumpIfTrue(0, 4),
            Op::Int(1, 1),
            Op::Jump(5),
            Op::Int(1, 2),
            Op::Return(1),
            Op::Int(1, 3),
        ],
        2,
    );
    let body = &program.bodies[0];
    let leaders = [true, false, true, false, true, true, true];
    let entries = [Some(()), None, Some(()), None, Some(()), Some(()), None];
    assert!(dataflow(body, &leaders, &entries));
    for mutation in 0..4 {
        let mut wrong = entries;
        match mutation {
            0 => wrong[0] = None,
            1 => wrong[1] = Some(()),
            2 => wrong[4] = None,
            _ => wrong[6] = Some(()),
        }
        assert!(!dataflow(body, &leaders, &wrong), "mutation {mutation}");
    }
    let mut wrong = leaders;
    wrong[4] = false;
    assert!(!dataflow(body, &wrong, &entries));
}

#[test]
fn a_lying_join_is_refused_at_the_actual_solver_boundary() {
    let program = program(
        vec![
            Op::Bool(0, true),
            Op::JumpIfTrue(0, 4),
            Op::Int(1, 1),
            Op::Jump(5),
            Op::Int(1, 2),
            Op::Return(1),
        ],
        2,
    );
    let body = &program.bodies[0];
    let transfer = |pc, _, input: &u32| *input | (1_u32 << pc);
    let correct = crate::native::dataflow::forward(body, 0, transfer, |_, _, current, incoming| {
        let before = *current;
        *current |= *incoming;
        *current != before
    });
    assert!(dataflow(body, &correct.leader, &correct.entries));
    let panic = std::panic::catch_unwind(|| {
        crate::native::dataflow::forward(body, 0, transfer, |_, _, current, incoming| {
            *current |= *incoming;
            false
        })
    });
    assert!(panic.is_err());
}
