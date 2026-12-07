use wizir::code::{Body, Op};

use super::ScalarType;

pub(super) fn is_preparation_sound(body: &Body, kinds: &[Option<ScalarType>]) -> bool {
    kinds.len() == body.registers as usize
        && kinds
            .iter()
            .zip(&body.scalar_types)
            .all(|(kind, declared)| kind.is_none() || kind == declared)
}

pub(super) fn is_dataflow_sound<D>(body: &Body, leaders: &[bool], entries: &[Option<D>]) -> bool {
    let length = body.code.len();
    if leaders.len() != length || entries.len() != length {
        return false;
    }
    if length == 0 {
        return true;
    }
    let mut expected = vec![false; length];
    expected[0] = true;
    for (pc, &op) in body.code.iter().enumerate() {
        let outgoing = edges(op, pc);
        if outgoing != [pc + 1] {
            for next in outgoing.into_iter().chain([pc + 1]) {
                if next > length {
                    return false;
                }
                if next < length {
                    expected[next] = true;
                }
            }
        }
    }
    if leaders != expected {
        return false;
    }
    let mut reachable = vec![false; length];
    let mut pending = vec![0];
    while let Some(pc) = pending.pop() {
        if pc == length {
            continue;
        }
        if pc > length {
            return false;
        }
        if std::mem::replace(&mut reachable[pc], true) {
            continue;
        }
        pending.extend(edges(body.code[pc], pc));
    }
    (0..length).all(|pc| entries[pc].is_some() == (reachable[pc] && expected[pc]))
}

fn edges(op: Op, pc: usize) -> Vec<usize> {
    match op {
        Op::Jump(target) | Op::BackEdge(target) | Op::IncrementInt(_, target) => {
            vec![target as usize]
        }
        Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target) | Op::JumpIfIntGe(_, _, target) => {
            vec![pc + 1, target as usize]
        }
        Op::Return(_) | Op::Panic(_) | Op::Unreachable => Vec::new(),
        _ => vec![pc + 1],
    }
}
