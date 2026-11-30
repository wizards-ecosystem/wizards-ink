use crate::span::Span;
use crate::vm::code::{
    Body, CaptureSrc, FailureProbe, Mode as OperandMode, Op, OwnershipClass, Place, Reg, Root,
    local_operand, resume_plan,
};
#[cfg(debug_assertions)]
use crate::vm::memory::invariants;

use super::liveness::{Flow, body_flows, solve_liveness};
use super::{OwnershipFlow, Tables, block_heads, block_range, forward_blocks};

struct ReleasePlan {
    after: Vec<Vec<Reg>>,
    target_edges: Vec<Vec<Reg>>,
}

struct Layout {
    mapping: Vec<u32>,
    edge_at: Vec<Option<u32>>,
    end: u32,
}

impl Layout {
    fn of(plan: &ReleasePlan) -> Self {
        let mut next = 0_u32;
        let mapping = plan
            .after
            .iter()
            .map(|releases| {
                let placed = next;
                next += 1 + releases.len() as u32;
                placed
            })
            .collect();
        let edge_at = plan
            .target_edges
            .iter()
            .map(|edges| {
                (!edges.is_empty()).then(|| {
                    let placed = next;
                    next += edges.len() as u32 + 1;
                    placed
                })
            })
            .collect();
        Self {
            mapping,
            edge_at,
            end: next,
        }
    }
}

pub(super) fn insert_releases(body: &mut Body, tables: Tables<'_>, unwound: &[Reg]) {
    if body.code.is_empty() {
        return;
    }
    let mut flows = body_flows(body, tables);
    use_borrowed_roots(body, &mut flows);
    let temporaries = use_planned_temporaries(body, tables, &mut flows);
    let (live_in, live_out) = solve_liveness(&body.code, &flows, body.registers as usize);
    let mut pinned = pinned_registers(body, unwound);
    for (pinned, temporary) in pinned.iter_mut().zip(&temporaries) {
        *pinned &= !temporary;
    }
    let plan = plan_releases(
        body,
        tables.captures,
        &flows,
        (&live_in, &live_out),
        &pinned,
    );
    let layout = Layout::of(&plan);
    splice_releases(body, &plan, &layout);
}

pub(super) fn consumes(op: Op, reg: Reg, captures: &[Vec<CaptureSrc>]) -> bool {
    match op {
        Op::Assign(_, local_operand!(src, OperandMode::Move))
        | Op::Store(Place { root: _, path: 0 }, local_operand!(src, OperandMode::Move))
        | Op::ReadPath(_, local_operand!(src, OperandMode::Move))
        | Op::WritePath(Place { root: _, path: _ }, local_operand!(src, OperandMode::Move))
        | Op::Some(_, local_operand!(src, OperandMode::Move))
        | Op::Load(_, local_operand!(src, OperandMode::Move))
        | Op::Decompose(_, local_operand!(src, OperandMode::Move), _)
        | Op::Spawn(_, src) => src == reg,
        Op::Supervise(_, src, policy) => src == reg || policy == Some(reg),
        Op::List(_, start, count) | Op::Tuple(_, start, count) | Op::Call(_, _, start, count, _) => in_range(reg, start, count),
        Op::MapLit(_, start, count, _) => in_range(reg, start, count * 2),
        Op::Closure(_, _, capture) => captures[capture as usize]
            .iter()
            .any(|source| matches!(source, CaptureSrc::Snapshot(local_operand!(source, OperandMode::Move)) if *source == reg)),
        _ => false,
    }
}

pub(super) fn clears(op: Op, reg: Reg) -> bool {
    match op {
        Op::Load(dst, local_operand!(src, OperandMode::Move)) => src == reg && dst != reg,
        Op::Release(cleared) => cleared == reg,
        _ => false,
    }
}

pub(super) fn in_range(reg: Reg, start: Reg, count: u32) -> bool {
    reg >= start && reg < start + count
}

fn pinned_registers(body: &Body, unwound: &[Reg]) -> Vec<bool> {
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
    for &reg in unwound {
        pinned[reg as usize] = true;
    }
    pinned
}

/// A copyable temporary an unwind plan names is read by that plan's instruction, so it lives
/// exactly as long as a plan may release it, and is not pinned as a linear owner is ([ADR-0209]).
fn use_planned_temporaries(body: &Body, tables: Tables<'_>, flows: &mut [Flow]) -> Vec<bool> {
    let mut temporaries = vec![false; body.registers as usize];
    let mut linear = vec![false; body.registers as usize];
    let mut named = vec![Vec::new(); body.code.len()];
    OwnershipFlow::of_tables(tables, body).walk_in(tables, body, |pc, classes| {
        let plan = body.unwind[pc];
        for plan in [plan, resume_plan(tables.cleanups, plan)] {
            for drop in &tables.cleanups[plan as usize].entries {
                if drop.slot < body.shadow_end {
                    continue;
                }
                if classes[drop.slot as usize] == OwnershipClass::Linear {
                    linear[drop.slot as usize] = true;
                } else {
                    temporaries[drop.slot as usize] = true;
                    named[pc].push(drop.slot);
                }
            }
        }
    });
    for (flow, named) in flows.iter_mut().zip(named) {
        for reg in named {
            if !linear[reg as usize] && !flow.uses.contains(&reg) {
                flow.uses.push(reg);
            }
        }
    }
    for (temporary, linear) in temporaries.iter_mut().zip(linear) {
        *temporary &= !linear;
    }
    temporaries
}

/// A register that holds a borrow reads its root wherever it is read, so the root lives exactly as
/// long as something borrows it, and a temporary register is not kept for the rest of its body
/// because it was borrowed once ([ADR-0209]).
fn use_borrowed_roots(body: &Body, flows: &mut [Flow]) {
    let registers = body.registers as usize;
    let step = |pc: usize, flow: &Flow, roots: &mut Vec<Vec<Reg>>| {
        let moved = match body.code[pc] {
            Op::Assign(dst, local_operand!(src, OperandMode::Move))
            | Op::Load(dst, local_operand!(src, OperandMode::Move))
            | Op::Store(
                Place {
                    root: Root::Local(dst),
                    path: 0,
                },
                local_operand!(src, OperandMode::Move),
            ) => Some((dst, std::mem::take(&mut roots[src as usize]))),
            Op::Load(dst, local_operand!(root, _, OperandMode::Borrow)) => {
                let mut borrowed = roots[root as usize].clone();
                if !borrowed.contains(&root) {
                    borrowed.push(root);
                }
                Some((dst, borrowed))
            }
            _ => None,
        };
        for &reg in &flow.defs {
            roots[reg as usize].clear();
        }
        if let Some((dst, borrowed)) = moved {
            roots[dst as usize] = borrowed;
        }
    };
    let starts = block_heads(body);
    let entries = forward_blocks(
        &body.code,
        &starts,
        vec![Vec::new(); registers],
        |_, pcs, roots: &mut Vec<Vec<Reg>>| {
            for pc in pcs {
                step(pc, &flows[pc], roots);
            }
        },
        |previous, incoming| {
            let mut changed = false;
            for (mine, theirs) in previous.iter_mut().zip(incoming) {
                for &root in theirs {
                    if !mine.contains(&root) {
                        mine.push(root);
                        changed = true;
                    }
                }
            }
            changed
        },
    );
    for (block, entry) in entries.into_iter().enumerate() {
        let Some(mut roots) = entry else {
            continue;
        };
        for pc in block_range(&starts, block, body.code.len()) {
            let read: Vec<Reg> = flows[pc]
                .uses
                .iter()
                .flat_map(|&reg| roots[reg as usize].iter().copied())
                .collect();
            step(pc, &flows[pc], &mut roots);
            for root in read {
                if !flows[pc].uses.contains(&root) {
                    flows[pc].uses.push(root);
                }
            }
        }
    }
}

fn plan_releases(
    body: &Body,
    captures: &[Vec<CaptureSrc>],
    flows: &[Flow],
    (live_in, live_out): (&[Vec<bool>], &[Vec<bool>]),
    pinned: &[bool],
) -> ReleasePlan {
    let mut after = vec![Vec::new(); body.code.len()];
    let mut target_edges = vec![Vec::new(); body.code.len()];
    for pc in 0..body.code.len() {
        let mut split_edges = |conditions: &[Reg], target: u32| {
            after[pc] = edge_releases(
                conditions,
                &live_out[pc],
                live_in.get(pc + 1).map(Vec::as_slice),
                pinned,
            );
            target_edges[pc] = edge_releases(
                conditions,
                &live_out[pc],
                live_in.get(target as usize).map(Vec::as_slice),
                pinned,
            );
        };
        match body.code[pc] {
            Op::JumpIfFalse(condition, target) | Op::JumpIfTrue(condition, target) => {
                split_edges(&[condition], target);
            }
            Op::JumpIfIntGe(left, right, target) => split_edges(&[left, right], target),
            Op::Jump(_)
            | Op::BackEdge(_)
            | Op::IncrementInt(_, _)
            | Op::Return(_)
            | Op::Panic(_)
            | Op::Unreachable
            | Op::Release(_)
            | Op::Cleanup(..) => {}
            op => {
                after[pc] = residue_releases(op, &flows[pc], &live_out[pc], pinned, captures);
            }
        }
    }
    if let Some(tail) = after.last_mut() {
        tail.clear();
    }
    ReleasePlan {
        after,
        target_edges,
    }
}

fn splice_releases(body: &mut Body, plan: &ReleasePlan, layout: &Layout) {
    let Layout {
        mapping,
        edge_at,
        end,
    } = layout;
    let end = *end;
    let old_failures = body
        .failure_metadata
        .as_mut()
        .map(|metadata| std::mem::take(&mut metadata.instructions));
    let old_code = std::mem::take(&mut body.code);
    let old_spans = std::mem::take(&mut body.spans);
    let old_scalar_results = std::mem::take(&mut body.scalar_results);
    let old_block_fields = std::mem::take(&mut body.block_fields);
    let old_result_ownership = std::mem::take(&mut body.result_ownership);
    let old_unwind = std::mem::take(&mut body.unwind);
    debug_assert_eq!(old_code.len(), old_spans.len());
    debug_assert_eq!(old_code.len(), old_scalar_results.len());
    debug_assert_eq!(old_code.len(), old_result_ownership.len());
    debug_assert_eq!(old_code.len(), old_unwind.len());
    let continuation = |pc: usize| old_failures.as_ref().map(|original| &original[pc][..]);
    body.code.reserve(end as usize);
    body.spans.reserve(end as usize);
    body.scalar_results.reserve(end as usize);
    body.result_ownership.reserve(end as usize);
    body.unwind.reserve(end as usize);
    for (pc, (op, span)) in old_code
        .iter()
        .copied()
        .zip(old_spans.iter().copied())
        .enumerate()
    {
        body.code.push(remap_op(op, mapping, edge_at[pc], end));
        if let (Some(metadata), Some(original)) = (&mut body.failure_metadata, &old_failures) {
            metadata.instructions.push(original[pc].clone());
        }
        body.spans.push(span);
        body.scalar_results.push(old_scalar_results[pc]);
        body.block_fields.push(old_block_fields[pc]);
        body.result_ownership.push(old_result_ownership[pc]);
        body.unwind.push(old_unwind[pc]);
        for &reg in &plan.after[pc] {
            let inserted = Op::Release(reg);
            push_inserted(
                body,
                inserted,
                span,
                old_unwind[pc + 1],
                continuation(pc + 1),
            );
        }
    }
    for pc in 0..old_code.len() {
        if plan.target_edges[pc].is_empty() {
            continue;
        }
        let span = old_spans[pc];
        let (Op::JumpIfFalse(_, target)
        | Op::JumpIfTrue(_, target)
        | Op::JumpIfIntGe(_, _, target)) = old_code[pc]
        else {
            unreachable!("only a conditional has a split target edge")
        };
        let unwind = old_unwind[target as usize];
        for &reg in &plan.target_edges[pc] {
            let inserted = Op::Release(reg);
            push_inserted(body, inserted, span, unwind, continuation(target as usize));
        }
        let jump = Op::Jump(remap_target(target, mapping, end));
        push_inserted(body, jump, span, unwind, continuation(target as usize));
    }
    debug_assert_eq!(body.code.len(), body.spans.len());
    debug_assert_eq!(body.code.len(), body.scalar_results.len());
    debug_assert_eq!(body.code.len(), body.result_ownership.len());
    debug_assert_eq!(body.code.len(), body.unwind.len());
    debug_assert_eq!(body.code.len(), end as usize);
    #[cfg(debug_assertions)]
    assert!(
        invariants::is_safe_insertion(
            body,
            &invariants::BeforeInsertion {
                code: &old_code,
                spans: &old_spans,
                scalars: &old_scalar_results,
                ownership: &old_result_ownership,
                unwind: &old_unwind,
                probes: old_failures.as_deref()
            },
            mapping
        ),
        "release insertion relation"
    );
}

fn edge_releases(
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

fn residue_releases(
    op: Op,
    flow: &Flow,
    live_out: &[bool],
    pinned: &[bool],
    captures: &[Vec<CaptureSrc>],
) -> Vec<Reg> {
    let mut releases = Vec::new();
    for &reg in &flow.uses {
        if !live_out[reg as usize]
            && !pinned[reg as usize]
            && !flow.defs.contains(&reg)
            && !consumes(op, reg, captures)
            && !releases.contains(&reg)
        {
            releases.push(reg);
        }
    }
    for &reg in &flow.defs {
        if !live_out[reg as usize]
            && !pinned[reg as usize]
            && !clears(op, reg)
            && !releases.contains(&reg)
        {
            releases.push(reg);
        }
    }
    releases
}

fn remap_op(op: Op, mapping: &[u32], edge: Option<u32>, end: u32) -> Op {
    match op {
        Op::Jump(target) => Op::Jump(remap_target(target, mapping, end)),
        Op::BackEdge(target) => Op::BackEdge(remap_target(target, mapping, end)),
        Op::JumpIfFalse(reg, target) => Op::JumpIfFalse(
            reg,
            edge.unwrap_or_else(|| remap_target(target, mapping, end)),
        ),
        Op::JumpIfTrue(reg, target) => Op::JumpIfTrue(
            reg,
            edge.unwrap_or_else(|| remap_target(target, mapping, end)),
        ),
        Op::JumpIfIntGe(left, right, target) => Op::JumpIfIntGe(
            left,
            right,
            edge.unwrap_or_else(|| remap_target(target, mapping, end)),
        ),
        Op::IncrementInt(reg, target) => Op::IncrementInt(reg, remap_target(target, mapping, end)),
        other => {
            debug_assert!(edge.is_none(), "only a conditional has a split target edge");
            other
        }
    }
}

fn push_inserted(
    body: &mut Body,
    op: Op,
    span: Span,
    unwind: u32,
    continuation: Option<&[FailureProbe]>,
) {
    body.code.push(op);
    if let (Some(metadata), Some(probes)) = (&mut body.failure_metadata, continuation) {
        let probes = metadata.continuation(probes);
        metadata.instructions.push(probes);
    }
    body.spans.push(span);
    body.scalar_results.push(None);
    body.block_fields.push(false);
    body.result_ownership.push(OwnershipClass::None);
    body.unwind.push(unwind);
}

fn remap_target(target: u32, mapping: &[u32], end: u32) -> u32 {
    if target as usize == mapping.len() {
        end
    } else {
        mapping[target as usize]
    }
}
