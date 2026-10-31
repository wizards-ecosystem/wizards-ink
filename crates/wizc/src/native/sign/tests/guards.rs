use super::*;

/// `for r0 in 0..5 { body }` with `r2` free for the body; writeback table 1
/// writes the index back and table 2 the limit.
fn counting_loop(body: Vec<Op>) -> Program {
    let mut code = vec![Op::Int(0, 0), Op::Int(1, 5), Op::JumpIfIntGe(0, 1, 0)];
    code.extend(body);
    code.push(Op::IncrementInt(0, 2));
    code[2] = Op::JumpIfIntGe(0, 1, code.len() as u32);
    code.push(Op::Return(0));
    let mut program = integer_program(code, 4, 0, &[3]);
    program.writebacks.push(writeback(0, 0));
    program.writebacks.push(writeback(1, 0));
    program
}

fn step_of(program: &Program) -> usize {
    program.bodies[0].code.len() - 2
}

#[test]
fn a_range_guard_licenses_the_step_of_an_untouched_loop() {
    let program = counting_loop(vec![Op::AddIntImm(2, 0, 1), Op::Int(1, 5)]);
    assert!(!guards(&program).step_fits(step_of(&program), 0));
    let program = counting_loop(vec![
        Op::AddIntImm(2, 0, 1),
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
    ]);
    let guards = guards(&program);
    assert!(guards.step_fits(step_of(&program), 0));
    assert!(!guards.step_fits(step_of(&program), 1));
    assert!(!guards.step_fits(2, 0));
    assert!(!guards.step_fits(0, 0));
    assert!(guards.sweeps <= 3, "{} sweeps", guards.sweeps);
}

#[test]
fn range_guards_die_when_the_index_or_limit_is_written_in_the_body() {
    for body in [
        vec![Op::AddIntImm(0, 0, 1)],
        vec![Op::Int(1, 7)],
        vec![Op::Assign(
            2,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        )],
        vec![Op::Load(
            2,
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        )],
        vec![Op::Release(1)],
        vec![Op::Call(2, Callee::Fn(FnId(0)), 3, 0, 1)],
        vec![Op::Call(2, Callee::Fn(FnId(0)), 3, 0, 2)],
        vec![Op::Call(2, Callee::Fn(FnId(0)), 0, 1, 0)],
        vec![Op::Bool(3, true), Op::JumpIfTrue(3, 5), Op::Int(0, 0)],
    ] {
        let program = counting_loop(body);
        assert!(
            !guards(&program).step_fits(step_of(&program), 0),
            "{:?}",
            program.bodies[0].code
        );
    }
    let program = counting_loop(vec![Op::Call(2, Callee::Fn(FnId(0)), 3, 0, 0)]);
    assert!(guards(&program).step_fits(step_of(&program), 0));
}

#[test]
fn range_guards_do_not_survive_the_exit_edge() {
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 5),
            Op::JumpIfIntGe(0, 1, 5),
            Op::Int(2, 1),
            Op::IncrementInt(0, 2),
            Op::IncrementInt(0, 6),
            Op::Return(0),
        ],
        3,
        0,
        &[],
    );
    let guards = guards(&program);
    assert!(guards.step_fits(4, 0));
    assert!(!guards.step_fits(5, 0));
}

#[test]
fn range_guards_survive_continue_and_a_tombstoned_header() {
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 5),
            Op::JumpIfIntGe(0, 1, 7),
            Op::Bool(3, true),
            Op::JumpIfTrue(3, 6),
            Op::Int(2, 1),
            Op::IncrementInt(0, 2),
            Op::Return(0),
        ],
        4,
        0,
        &[3],
    );
    assert!(guards(&program).step_fits(6, 0));

    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 3),
            Op::IterAdvance(0, 2),
            Op::JumpIfIntGe(0, 1, 6),
            Op::Int(3, 1),
            Op::IncrementInt(0, 2),
            Op::Return(0),
        ],
        4,
        0,
        &[],
    );
    assert!(guards(&program).step_fits(5, 0));
}

#[test]
fn a_guard_on_a_cell_or_on_its_own_fallthrough_never_holds() {
    for cell in [0, 1] {
        let mut program = counting_loop(vec![Op::Int(2, 1)]);
        program.bodies[0].cells = vec![cell];
        assert!(!guards(&program).step_fits(step_of(&program), 0));
    }
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 5),
            Op::JumpIfIntGe(0, 1, 3),
            Op::IncrementInt(0, 2),
            Op::Return(0),
        ],
        2,
        0,
        &[],
    );
    assert!(!guards(&program).step_fits(3, 0));
}
