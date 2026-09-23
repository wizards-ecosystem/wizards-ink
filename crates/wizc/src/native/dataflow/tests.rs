use super::*;
use crate::native::tests::program;

fn body(code: Vec<Op>, registers: u32) -> Body {
    program(code, registers).bodies.pop().expect("body")
}

fn initialized_transfer(body: &Body) -> impl FnMut(usize, usize, &Vec<bool>) -> Vec<bool> {
    move |pc, _, input| {
        let mut state = input.clone();
        if let Some(dst) = body.code[pc].assigned_reg() {
            state[dst as usize] = true;
        }
        state
    }
}

fn all_paths_join(_: usize, current: &mut [bool], incoming: &[bool]) -> bool {
    let mut changed = false;
    for (current, incoming) in current.iter_mut().zip(incoming) {
        if *current && !*incoming {
            *current = false;
            changed = true;
        }
    }
    changed
}

fn any_path_join(_: usize, current: &mut [bool], incoming: &[bool]) -> bool {
    let mut changed = false;
    for (current, incoming) in current.iter_mut().zip(incoming) {
        if !*current && *incoming {
            *current = true;
            changed = true;
        }
    }
    changed
}

fn initialized(body: &Body) -> Fixpoint<Vec<bool>> {
    forward(
        body,
        vec![false; body.registers as usize],
        initialized_transfer(body),
        |pc, current, incoming| all_paths_join(pc, current, incoming),
    )
}

fn written(body: &Body) -> Fixpoint<Vec<bool>> {
    forward(
        body,
        vec![false; body.registers as usize],
        initialized_transfer(body),
        |pc, current, incoming| any_path_join(pc, current, incoming),
    )
}

fn round_robin<D: Clone>(
    body: &Body,
    entry: D,
    mut transfer: impl FnMut(usize, usize, &D) -> D,
    mut join: impl FnMut(usize, &mut D, &D) -> bool,
) -> Vec<Option<D>> {
    let len = body.code.len();
    let mut before = vec![None; len];
    before[0] = Some(entry);
    loop {
        let mut changed = false;
        for pc in 0..len {
            let Some(input) = before[pc].clone() else {
                continue;
            };
            for successor in op_successors(body, pc) {
                if successor >= len {
                    continue;
                }
                let state = transfer(pc, successor, &input);
                changed |= match &mut before[successor] {
                    Some(current) => join(successor, current, &state),
                    slot @ None => {
                        *slot = Some(state);
                        true
                    }
                };
            }
        }
        if !changed {
            return before;
        }
    }
}

fn branch_in_a_loop() -> Body {
    body(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 3),
            Op::Bool(3, true),
            Op::JumpIfIntGe(0, 1, 9),
            Op::JumpIfTrue(3, 7),
            Op::Int(2, 1),
            Op::Jump(8),
            Op::Bool(3, false),
            Op::IncrementInt(0, 3),
            Op::Return(0),
            Op::Int(2, 5),
        ],
        4,
    )
}

fn nested_loops() -> Body {
    body(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 2),
            Op::JumpIfIntGe(0, 1, 9),
            Op::Int(2, 0),
            Op::Int(3, 2),
            Op::JumpIfIntGe(2, 3, 8),
            Op::Int(4, 1),
            Op::IncrementInt(2, 5),
            Op::IncrementInt(0, 2),
            Op::Return(0),
        ],
        5,
    )
}

#[test]
fn reverse_postorder_visits_every_reachable_instruction_once_with_headers_first() {
    let body = branch_in_a_loop();
    let order = reverse_postorder(&body);
    let mut sorted = order.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, (0..10).collect::<Vec<_>>());
    let position = |pc: usize| order.iter().position(|at| *at == pc).expect("reachable");
    assert_eq!(order[0], 0);
    assert!(position(3) < position(4));
    assert!(position(4) < position(8));
    assert!(position(5) < position(8) && position(7) < position(8));
    assert!(reverse_postorder(&self::body(Vec::new(), 0)).is_empty());
}

#[test]
fn unreachable_code_has_no_state() {
    let body = branch_in_a_loop();
    let fixpoint = initialized(&body);
    assert!(fixpoint.before[10].is_none());
    assert!(fixpoint.before[..10].iter().all(Option::is_some));
    let at = |pc: usize| fixpoint.before[pc].clone().expect("reachable");
    assert_eq!(at(9), vec![true, true, false, true]);
    assert_eq!(at(8), vec![true, true, false, true]);
    assert_eq!(at(6), vec![true, true, true, true]);
}

#[test]
fn the_fixpoint_does_not_depend_on_the_sweep_order() {
    for body in [
        branch_in_a_loop(),
        nested_loops(),
        body(
            vec![Op::Int(0, 0), Op::IncrementInt(0, 1), Op::Return(0)],
            1,
        ),
    ] {
        let entry = vec![false; body.registers as usize];
        for join in [all_paths_join, any_path_join] {
            let join = |pc: usize, current: &mut Vec<bool>, incoming: &Vec<bool>| {
                join(pc, current, incoming)
            };
            let sweeps = forward(&body, entry.clone(), initialized_transfer(&body), join).before;
            let naive = round_robin(&body, entry.clone(), initialized_transfer(&body), join);
            assert_eq!(sweeps, naive);
        }
    }
}

#[test]
fn sweeps_count_passes_over_the_body() {
    assert_eq!(
        written(&body(vec![Op::Int(0, 1), Op::Return(0)], 1)).sweeps,
        1
    );
    assert_eq!(initialized(&branch_in_a_loop()).sweeps, 1);
    assert_eq!(written(&branch_in_a_loop()).sweeps, 2);
    assert_eq!(written(&nested_loops()).sweeps, 3);
    assert!(written(&body(Vec::new(), 0)).before.is_empty());
    let header = written(&branch_in_a_loop()).before[3]
        .clone()
        .expect("reachable");
    assert_eq!(header, vec![true, true, true, true]);
}

#[test]
fn an_instruction_that_loops_to_itself_reads_its_old_state() {
    let body = body(
        vec![Op::Int(0, 0), Op::IncrementInt(0, 1), Op::Return(0)],
        1,
    );
    let mut visits = 0;
    let fixpoint = forward(
        &body,
        0_u32,
        |_, _, input| {
            visits += 1;
            input + 1
        },
        |_, current, incoming| {
            let next = (*incoming).min(3);
            let changed = next > *current;
            *current = (*current).max(next);
            changed
        },
    );
    assert_eq!(fixpoint.before, vec![Some(0), Some(3), None]);
    assert!(visits <= 6, "{visits} transfers");
}
