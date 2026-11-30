use crate::span::Span;
use crate::vm::code::{
    Body, FailureProbe, FailureProbePhase, Mode as OperandMode, Op, Operand, OwnershipClass,
    ScalarType, Writeback,
};

pub(super) struct BeforeInsertion<'code> {
    pub(super) code: &'code [Op],
    pub(super) spans: &'code [Span],
    pub(super) scalars: &'code [Option<ScalarType>],
    pub(super) ownership: &'code [OwnershipClass],
    pub(super) unwind: &'code [u32],
    pub(super) probes: Option<&'code [Vec<FailureProbe>]>,
}

pub(super) fn is_safe_rewrite(before: Op, after: Op) -> bool {
    if same(before, after) {
        return true;
    }
    match (before, after) {
        (Op::Assign(left, old), Op::Assign(right, new))
        | (Op::ReadPath(left, old), Op::ReadPath(right, new))
        | (Op::Some(left, old), Op::Some(right, new)) => {
            left == right && is_safe_mode(old, new, false)
        }
        (Op::Load(left, old), Op::Load(right, new)) => {
            left == right && is_safe_mode(old, new, true)
        }
        (Op::Store(left, old), Op::Store(right, new))
        | (Op::WritePath(left, old), Op::WritePath(right, new)) => {
            left == right && is_safe_mode(old, new, false)
        }
        _ => false,
    }
}

pub(super) fn is_safe_seating(before: &[Writeback], after: &[Writeback]) -> bool {
    before.len() == after.len()
        && before.iter().zip(after).all(|(old, new)| {
            old.param == new.param
                && old.ownership == new.ownership
                && old.span == new.span
                && old.return_plan == new.return_plan
                && is_safe_mode(old.source, new.source, false)
        })
}

pub(super) fn is_safe_insertion(
    body: &Body,
    before: &BeforeInsertion<'_>,
    mapping: &[u32],
) -> bool {
    let length = before.code.len();
    if length != mapping.len()
        || before.spans.len() != length
        || before.scalars.len() != length
        || before.ownership.len() != length
        || before.unwind.len() != length
        || mapping.windows(2).any(|pair| pair[0] >= pair[1])
        || mapping.first() != Some(&0)
        || body.code.len() != body.spans.len()
        || body.code.len() != body.scalar_results.len()
        || body.code.len() != body.result_ownership.len()
        || body.code.len() != body.unwind.len()
    {
        return false;
    }
    if let Some(probes) = before.probes
        && (probes.len() != length
            || body
                .failure_metadata
                .as_ref()
                .is_none_or(|metadata| metadata.instructions.len() != body.code.len()))
    {
        return false;
    }
    let Some(original) = continuations(body, mapping) else {
        return false;
    };
    for (pc, &new_pc) in mapping.iter().enumerate() {
        let new_pc = new_pc as usize;
        let Some(&op) = body.code.get(new_pc) else {
            return false;
        };
        if control(&original, op).is_none_or(|after| !same(before.code[pc], after))
            || body.spans[new_pc] != before.spans[pc]
            || body.scalar_results[new_pc] != before.scalars[pc]
            || body.result_ownership[new_pc] != before.ownership[pc]
            || body.unwind[new_pc] != before.unwind[pc]
        {
            return false;
        }
        if let Some(probes) = before.probes
            && body
                .failure_metadata
                .as_ref()
                .expect("failure metadata on a probed body")
                .instructions[new_pc]
                != probes[pc]
        {
            return false;
        }
        if !matches!(
            op,
            Op::Jump(_)
                | Op::BackEdge(_)
                | Op::IncrementInt(..)
                | Op::Return(_)
                | Op::Panic(_)
                | Op::Unreachable
        ) && original[new_pc + 1] != pc + 1
        {
            return false;
        }
    }
    for (new_pc, &continuation) in original.iter().enumerate().take(body.code.len()) {
        if mapping.binary_search(&(new_pc as u32)).is_ok() {
            continue;
        }
        if continuation >= length {
            return false;
        }
        if body.unwind[new_pc] != before.unwind[continuation]
            || body.scalar_results[new_pc].is_some()
            || body.result_ownership[new_pc] != OwnershipClass::None
        {
            return false;
        }
        if let Some(probes) = before.probes {
            let metadata = body
                .failure_metadata
                .as_ref()
                .expect("failure metadata on a probed body");
            if metadata.instructions[new_pc].iter().any(|probe| {
                probe.phase != FailureProbePhase::Boundary || !probes[continuation].contains(probe)
            }) {
                return false;
            }
        }
    }
    true
}

fn same(before: Op, after: Op) -> bool {
    match (before, after) {
        (Op::Float(left, old), Op::Float(right, new)) => {
            left == right && old.to_bits() == new.to_bits()
        }
        _ => before == after,
    }
}

fn is_safe_mode(before: Operand, after: Operand, borrow: bool) -> bool {
    before.place == after.place
        && (before.mode == after.mode
            || before.mode == OperandMode::Copy
                && (after.mode == OperandMode::Move || borrow && after.mode == OperandMode::Borrow))
}

fn continuations(body: &Body, mapping: &[u32]) -> Option<Vec<usize>> {
    let mut original = vec![usize::MAX; body.code.len() + 1];
    original[body.code.len()] = mapping.len();
    for (pc, &new_pc) in mapping.iter().enumerate() {
        if new_pc as usize >= body.code.len() {
            return None;
        }
        original[new_pc as usize] = pc;
    }
    for new_pc in (0..body.code.len()).rev() {
        if original[new_pc] != usize::MAX {
            continue;
        }
        original[new_pc] = match body.code[new_pc] {
            Op::Release(_) => original[new_pc + 1],
            Op::Jump(target) if target as usize == body.code.len() => mapping.len(),
            Op::Jump(target) => mapping.binary_search(&target).ok()?,
            _ => return None,
        };
    }
    Some(original)
}

fn control(original: &[usize], op: Op) -> Option<Op> {
    Some(match op {
        Op::Jump(target) => Op::Jump(*original.get(target as usize)? as u32),
        Op::BackEdge(target) => Op::BackEdge(*original.get(target as usize)? as u32),
        Op::IncrementInt(reg, target) => {
            Op::IncrementInt(reg, *original.get(target as usize)? as u32)
        }
        Op::JumpIfFalse(reg, target) => {
            Op::JumpIfFalse(reg, *original.get(target as usize)? as u32)
        }
        Op::JumpIfTrue(reg, target) => Op::JumpIfTrue(reg, *original.get(target as usize)? as u32),
        Op::JumpIfIntGe(left, right, target) => {
            Op::JumpIfIntGe(left, right, *original.get(target as usize)? as u32)
        }
        other => other,
    })
}
