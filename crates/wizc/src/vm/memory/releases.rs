use super::Flow;
use super::liveness::{flow, solve_liveness};
use crate::vm::code::{
    Body, CaptureSrc, CleanupPlan, Mode as OperandMode, Op, Operand, Place, Proj, Reg, Root,
    Writeback,
};
#[cfg(debug_assertions)]
use crate::vm::memory::invariants;

pub(super) fn insert_releases(
    body: &mut Body,
    paths: &[Vec<Proj>],
    captures: &[Vec<CaptureSrc>],
    cleanups: &[CleanupPlan],
    writebacks: &[Vec<Writeback>],
    unwound: &[Reg],
) {
    if body.code.is_empty() {
        return;
    }
    let flows: Vec<Flow> = body
        .code
        .iter()
        .map(|op| flow(op, paths, captures, cleanups, writebacks))
        .collect();
    let (live_in, live_out) = solve_liveness(&body.code, &flows, body.registers as usize);
    let mut pinned = vec![false; body.registers as usize];
    for reg in 0..body.param_count() {
        pinned[reg as usize] = true;
    }
    for &reg in &body.cells {
        pinned[reg as usize] = true;
    }
    for (reg, &scalar) in body.scalar.iter().enumerate() {
        if scalar {
            pinned[reg] = true;
        }
    }
    for op in &body.code {
        if let Op::Load(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Local(reg),
                        path: _,
                    },
                mode: OperandMode::Borrow,
            },
        ) = *op
        {
            pinned[reg as usize] = true;
        }
    }
    for &reg in unwound {
        pinned[reg as usize] = true;
    }

    let mut after = vec![Vec::new(); body.code.len()];
    let mut target_edges = vec![Vec::new(); body.code.len()];
    for pc in 0..body.code.len() {
        match body.code[pc] {
            Op::JumpIfFalse(condition, target) | Op::JumpIfTrue(condition, target) => {
                after[pc] = edge_releases(
                    &[condition],
                    &live_out[pc],
                    live_in.get(pc + 1).map(Vec::as_slice),
                    &pinned,
                );
                target_edges[pc] = edge_releases(
                    &[condition],
                    &live_out[pc],
                    live_in.get(target as usize).map(Vec::as_slice),
                    &pinned,
                );
            }
            Op::JumpIfIntGe(a, b, target) => {
                after[pc] = edge_releases(
                    &[a, b],
                    &live_out[pc],
                    live_in.get(pc + 1).map(Vec::as_slice),
                    &pinned,
                );
                target_edges[pc] = edge_releases(
                    &[a, b],
                    &live_out[pc],
                    live_in.get(target as usize).map(Vec::as_slice),
                    &pinned,
                );
            }
            Op::Jump(_)
            | Op::IncrementInt(_, _)
            | Op::Return(_)
            | Op::Panic(_)
            | Op::Unreachable
            | Op::Release(_)
            | Op::Cleanup(..) => {}
            _ => {
                for &reg in &flows[pc].uses {
                    if !live_out[pc][reg as usize]
                        && !pinned[reg as usize]
                        && !flows[pc].defs.contains(&reg)
                        && !consumes(body.code[pc], reg, captures)
                        && !after[pc].contains(&reg)
                    {
                        after[pc].push(reg);
                    }
                }
                for &reg in &flows[pc].defs {
                    if !live_out[pc][reg as usize]
                        && !pinned[reg as usize]
                        && !clears(body.code[pc], reg)
                        && !after[pc].contains(&reg)
                    {
                        after[pc].push(reg);
                    }
                }
            }
        }
    }

    if let Some(tail) = after.last_mut() {
        tail.clear();
    }

    let mut mapping = vec![0_u32; body.code.len()];
    let mut next = 0_u32;
    for pc in 0..body.code.len() {
        mapping[pc] = next;
        next += 1 + after[pc].len() as u32;
    }
    let mut edge_at = vec![None; body.code.len()];
    for pc in 0..body.code.len() {
        if !target_edges[pc].is_empty() {
            edge_at[pc] = Some(next);
            next += target_edges[pc].len() as u32 + 1;
        }
    }
    let end = next;

    let old_failures = body
        .failure_metadata
        .as_mut()
        .map(|metadata| std::mem::take(&mut metadata.instructions));
    let old_code = std::mem::take(&mut body.code);
    let old_spans = std::mem::take(&mut body.spans);
    let old_scalar_results = std::mem::take(&mut body.scalar_results);
    let old_result_ownership = std::mem::take(&mut body.result_ownership);
    let old_unwind = std::mem::take(&mut body.unwind);
    debug_assert_eq!(old_code.len(), old_spans.len());
    debug_assert_eq!(old_code.len(), old_scalar_results.len());
    debug_assert_eq!(old_code.len(), old_unwind.len());
    let inserted_plan = |before: usize| old_unwind[before];
    body.code.reserve(end as usize);
    body.spans.reserve(end as usize);
    body.scalar_results.reserve(end as usize);
    body.unwind.reserve(end as usize);
    for (pc, (op, span)) in old_code
        .iter()
        .copied()
        .zip(old_spans.iter().copied())
        .enumerate()
    {
        body.code.push(remap_op(op, &mapping, edge_at[pc], end));
        if let (Some(metadata), Some(original)) = (&mut body.failure_metadata, &old_failures) {
            metadata.instructions.push(original[pc].clone());
        }
        body.spans.push(span);
        body.scalar_results.push(old_scalar_results[pc]);
        body.result_ownership.push(old_result_ownership[pc]);
        body.unwind.push(old_unwind[pc]);
        for &reg in &after[pc] {
            let plan = inserted_plan(pc + 1);
            body.code.push(Op::Release(reg));
            if let (Some(metadata), Some(original)) = (&mut body.failure_metadata, &old_failures) {
                let probes = metadata.continuation(&original[pc + 1]);
                metadata.instructions.push(probes);
            }

            body.spans.push(span);
            body.scalar_results.push(None);
            body.result_ownership
                .push(crate::vm::code::OwnershipClass::None);
            body.unwind.push(plan);
        }
    }
    for pc in 0..old_code.len() {
        if target_edges[pc].is_empty() {
            continue;
        }
        let span = old_spans[pc];
        let target = match old_code[pc] {
            Op::JumpIfFalse(_, target)
            | Op::JumpIfTrue(_, target)
            | Op::JumpIfIntGe(_, _, target) => target,
            _ => unreachable!("only a conditional has a split target edge"),
        };
        let plan = inserted_plan(target as usize);
        for &reg in &target_edges[pc] {
            body.code.push(Op::Release(reg));
            if let (Some(metadata), Some(original)) = (&mut body.failure_metadata, &old_failures) {
                let probes = metadata.continuation(&original[target as usize]);
                metadata.instructions.push(probes);
            }

            body.spans.push(span);
            body.scalar_results.push(None);
            body.result_ownership
                .push(crate::vm::code::OwnershipClass::None);
            body.unwind.push(plan);
        }
        body.code
            .push(Op::Jump(remap_target(target, &mapping, end)));
        if let (Some(metadata), Some(original)) = (&mut body.failure_metadata, &old_failures) {
            let probes = metadata.continuation(&original[target as usize]);
            metadata.instructions.push(probes);
        }

        body.spans.push(span);
        body.scalar_results.push(None);
        body.result_ownership
            .push(crate::vm::code::OwnershipClass::None);
        body.unwind.push(plan);
    }
    for pc in &mut body.copy_calls {
        *pc = mapping[*pc as usize];
    }
    debug_assert_eq!(body.code.len(), body.spans.len());
    debug_assert_eq!(body.code.len(), body.scalar_results.len());
    debug_assert_eq!(body.code.len(), body.unwind.len());
    debug_assert_eq!(body.code.len(), end as usize);
    #[cfg(debug_assertions)]
    assert!(
        invariants::insertion(
            body,
            invariants::BeforeInsertion {
                code: &old_code,
                spans: &old_spans,
                scalars: &old_scalar_results,
                ownership: &old_result_ownership,
                unwind: &old_unwind,
                probes: old_failures.as_deref()
            },
            &mapping
        ),
        "release insertion relation"
    );
}

pub(super) fn edge_releases(
    conditions: &[Reg],
    live_out: &[bool],
    successor: Option<&[bool]>,
    pinned: &[bool],
) -> Vec<Reg> {
    let mut releases = Vec::new();
    for reg in 0..live_out.len() {
        let needed = successor.is_some_and(|live| live[reg]);
        if (live_out[reg] || conditions.contains(&(reg as Reg))) && !needed && !pinned[reg] {
            releases.push(reg as Reg);
        }
    }
    releases
}

pub(super) fn consumes(op: Op, reg: Reg, captures: &[Vec<CaptureSrc>]) -> bool {
    match op {
        Op::Assign(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move })
        | Op::Store(Place { root: _, path: 0 }, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move })
        | Op::ReadPath(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move })
        | Op::WritePath(Place { root: _, path: _ }, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move })

        | Op::Some(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move }) => src == reg,
        Op::Load(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move })
        | Op::Decompose(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move }, _) => src == reg,
        Op::List(_, start, count) | Op::Tuple(_, start, count) => in_range(reg, start, count),
        Op::MapLit(_, start, count, _) => in_range(reg, start, count * 2),
        Op::Closure(_, _, capture) => captures[capture as usize]
            .iter()
            .any(|source| matches!(source, CaptureSrc::Snapshot(Operand { place: Place { root: Root::Local(source), path: 0 }, mode: OperandMode::Move }) if *source == reg)),
        Op::Call(_, _, start, count, _) => in_range(reg, start, count),
        Op::Spawn(_, src) => src == reg,
        _ => false,
    }
}

pub(super) fn clears(op: Op, reg: Reg) -> bool {
    match op {
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => src == reg && dst != reg,
        Op::Release(cleared) => cleared == reg,
        _ => false,
    }
}

pub(super) fn in_range(reg: Reg, start: Reg, count: u32) -> bool {
    reg >= start && reg < start + count
}

fn remap_op(op: Op, mapping: &[u32], edge: Option<u32>, end: u32) -> Op {
    match op {
        Op::Jump(target) => Op::Jump(remap_target(target, mapping, end)),
        Op::JumpIfFalse(reg, target) => Op::JumpIfFalse(
            reg,
            edge.unwrap_or_else(|| remap_target(target, mapping, end)),
        ),
        Op::JumpIfTrue(reg, target) => Op::JumpIfTrue(
            reg,
            edge.unwrap_or_else(|| remap_target(target, mapping, end)),
        ),
        Op::JumpIfIntGe(a, b, target) => Op::JumpIfIntGe(
            a,
            b,
            edge.unwrap_or_else(|| remap_target(target, mapping, end)),
        ),
        Op::IncrementInt(reg, target) => Op::IncrementInt(reg, remap_target(target, mapping, end)),
        other => {
            debug_assert!(edge.is_none(), "only a conditional has a split target edge");
            other
        }
    }
}

fn remap_target(target: u32, mapping: &[u32], end: u32) -> u32 {
    if target as usize == mapping.len() {
        end
    } else {
        mapping[target as usize]
    }
}
