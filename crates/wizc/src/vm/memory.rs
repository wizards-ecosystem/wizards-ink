//! WIR-M ownership insertion.
//!
//! Bytecode is first emitted with explicit copy operands. This pass solves
//! register liveness over the finished control-flow graph and turns the last
//! use of an owned value into a transfer. The runtime therefore sees the
//! precise dup/drop boundary instead of guessing from an `Rc` count.

use crate::vm::code::{Mode as OperandMode, Operand, Place};

use super::code::{
    Body, Callee, CaptureSrc, CleanupPlan, Op, PlanKind, Program, Proj, Reg, Root, Writeback,
    resume_plan,
};

#[cfg(test)]
mod oracle;

#[derive(Default)]
struct Flow {
    uses: Vec<Reg>,
    defs: Vec<Reg>,
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn live_in(program: &Program, body: &Body) -> Vec<Vec<bool>> {
    let flows: Vec<_> = body
        .code
        .iter()
        .map(|op| {
            flow(
                op,
                &program.paths,
                &program.captures,
                &program.cleanups,
                &program.writebacks,
            )
        })
        .collect();
    solve_liveness(&body.code, &flows, body.registers as usize).0
}

pub(crate) fn optimize(program: &mut Program) {
    let paths = &program.paths;
    let captures = &program.captures;
    let cleanups = &program.cleanups;
    let writebacks = &program.writebacks;

    for body in program.bodies.iter_mut() {
        let unwound = plan_owned_registers(cleanups, writebacks, body);
        let flows: Vec<Flow> = body
            .code
            .iter()
            .map(|op| flow(op, paths, captures, cleanups, writebacks))
            .collect();
        let (_, live_out) = solve_liveness(&body.code, &flows, body.registers as usize);
        borrow_call_arguments(body, &flows, &live_out, writebacks);
        let cells = &body.cells;
        let cleanup_slots: Vec<Reg> = body
            .code
            .iter()
            .filter_map(|op| match op {
                Op::Cleanup(_, cleanup) => Some(&cleanups[*cleanup as usize].entries),
                _ => None,
            })
            .flatten()
            .map(|drop| drop.slot)
            .collect();
        // A borrowed root must keep its value while the borrow is live (a
        // callee's borrowed parameter reads it) so it never transfers.
        let borrowed_roots: Vec<Reg> = body
            .code
            .iter()
            .filter_map(|op| match op {
                Op::Load(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(slot),
                                path: 0,
                            },
                        mode: OperandMode::Borrow,
                    },
                ) => Some(*slot),
                _ => None,
            })
            .collect();

        let params = body.param_count();
        for (pc, op) in body.code.iter_mut().enumerate() {
            let live = &live_out[pc];
            *op = match *op {
                Op::Assign(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                ) if !live[src as usize] => Op::Assign(
                    dst,
                    Operand {
                        place: Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(slot),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                ) if !live[slot as usize]
                    && slot >= params
                    && !cells.contains(&slot)
                    && !cleanup_slots.contains(&slot)
                    && !unwound.contains(&slot)
                    && !borrowed_roots.contains(&slot) =>
                {
                    Op::Load(
                        dst,
                        Operand {
                            place: Place {
                                root: Root::Local(slot),
                                path: 0,
                            },
                            mode: OperandMode::Move,
                        },
                    )
                }
                Op::Store(
                    Place { root, path: 0 },
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                ) if !live[src as usize] && root_local(root) != Some(src) => Op::Store(
                    Place { root, path: 0 },
                    Operand {
                        place: Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                Op::ReadPath(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                    path,
                ) if !live[src as usize] => Op::ReadPath(
                    dst,
                    Operand {
                        place: Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                    path,
                ),
                Op::WritePath(
                    Place { root, path },
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                ) if !live[src as usize] => Op::WritePath(
                    Place { root, path },
                    Operand {
                        place: Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                Op::Project(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                    field,
                ) if !live[src as usize] => Op::Project(
                    dst,
                    Operand {
                        place: Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                    field,
                ),
                Op::Some(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                ) if !live[src as usize] => Op::Some(
                    dst,
                    Operand {
                        place: Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                other => other,
            };
        }

        // The rewrites preserve liveness: a moving load's added definition is also a use.
        borrow_projection_bases(body, paths, captures, cleanups, writebacks, &live_out);
        insert_releases(body, paths, captures, cleanups, writebacks, &unwound);
    }
}

/// The registers a body's plans own: the entries of every instruction's plan,
/// of each pending-call plan's resume plan, and of each writeback's return
/// plan. A trapping instruction hands them to its plan, so they stay in use
/// however dead normal flow makes them look.
fn plan_owned_registers(
    cleanups: &[CleanupPlan],
    writebacks: &[Vec<Writeback>],
    body: &Body,
) -> Vec<Reg> {
    let resumes = body.unwind.iter().map(|&plan| resume_plan(cleanups, plan));
    let returns = body
        .code
        .iter()
        .filter_map(|op| match *op {
            Op::Call(_, _, _, _, table) => Some(table),
            _ => None,
        })
        .flat_map(|table| {
            writebacks[table as usize]
                .iter()
                .map(|entry| entry.return_plan)
        });
    let mut owned: Vec<Reg> = body
        .unwind
        .iter()
        .copied()
        .chain(resumes)
        .chain(returns)
        .flat_map(|plan| cleanups[plan as usize].entries.iter().map(|drop| drop.slot))
        .collect();
    owned.sort_unstable();
    owned.dedup();
    owned
}

fn borrow_call_arguments(
    body: &mut Body,
    flows: &[Flow],
    live_out: &[Vec<bool>],
    writebacks: &[Vec<Writeback>],
) {
    let entries = branch_entries(&body.code);
    for load in 0..body.code.len() {
        let Op::Load(
            mut value,
            Operand {
                place:
                    Place {
                        root: Root::Local(owner),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) = body.code[load]
        else {
            continue;
        };
        if value == owner || body.cells.contains(&owner) || body.holds_resource(load, owner) {
            continue;
        }
        for pc in load + 1..body.code.len() {
            let op = body.code[pc];
            let flow = &flows[pc];
            if entries[pc]
                || flow.defs.contains(&owner)
                || (flow.uses.contains(&owner)
                    && !matches!(
                        op,
                        Op::Load(
                            _,
                            Operand {
                                place: Place {
                                    root: Root::Local(_),
                                    path: 0
                                },
                                mode: OperandMode::Copy | OperandMode::Borrow
                            }
                        )
                    ))
            {
                break;
            }
            if let Op::Call(_, Callee::Fn(_), start, count, plan) = op {
                if in_range(value, start, count)
                    && !in_range(owner, start, count)
                    && !live_out[pc][value as usize]
                    && !writebacks[plan as usize]
                        .iter()
                        .any(|writeback| start + writeback.param == value)
                {
                    let Op::Load(
                        dst,
                        Operand {
                            place: Place { root, path: 0 },
                            mode: OperandMode::Copy,
                        },
                    ) = body.code[load]
                    else {
                        unreachable!()
                    };
                    body.code[load] = Op::Load(
                        dst,
                        Operand {
                            place: Place { root, path: 0 },
                            mode: OperandMode::Borrow,
                        },
                    );
                }
                break;
            }
            if matches!(
                op,
                Op::Jump(_)
                    | Op::JumpIfFalse(..)
                    | Op::JumpIfTrue(..)
                    | Op::JumpIfIntGe(..)
                    | Op::IncrementInt(..)
                    | Op::Return(_)
                    | Op::Panic(_)
                    | Op::Call(..)
                    | Op::CallDefault(..)
                    | Op::ConstRef(..)
                    | Op::Spawn(..)
                    | Op::ScopeEnter
                    | Op::ScopeExit
                    | Op::Cleanup(..)
            ) {
                break;
            }
            if flow.uses.contains(&value) {
                match op {
                    Op::Assign(
                        dst,
                        Operand {
                            place:
                                Place {
                                    root: Root::Local(src),
                                    path: 0,
                                },
                            mode: OperandMode::Copy | OperandMode::Move,
                        },
                    ) if src == value
                        && !live_out[pc][value as usize]
                        && !body.cells.contains(&dst) =>
                    {
                        value = dst;
                    }
                    _ => break,
                }
            } else if flow.defs.contains(&value) {
                break;
            }
        }
    }
}

fn branch_entries(code: &[Op]) -> Vec<bool> {
    let mut entries = vec![false; code.len() + 1];
    for &op in code {
        match op {
            Op::Jump(target)
            | Op::JumpIfFalse(_, target)
            | Op::JumpIfTrue(_, target)
            | Op::JumpIfIntGe(_, _, target)
            | Op::IncrementInt(_, target) => entries[target as usize] = true,
            _ => {}
        }
    }
    entries
}

fn borrow_projection_bases(
    body: &mut Body,
    paths: &[Vec<Proj>],
    captures: &[Vec<CaptureSrc>],
    cleanups: &[CleanupPlan],
    writebacks: &[Vec<Writeback>],
    live_out: &[Vec<bool>],
) {
    let flows: Vec<Flow> = body
        .code
        .iter()
        .map(|op| flow(op, paths, captures, cleanups, writebacks))
        .collect();
    let entries = branch_entries(&body.code);
    for load in 0..body.code.len() {
        let Op::Load(
            value,
            Operand {
                place:
                    Place {
                        root: Root::Local(owner),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) = body.code[load]
        else {
            continue;
        };
        if value == owner || body.cells.contains(&owner) {
            continue;
        }
        for (consumer, flow) in flows.iter().enumerate().skip(load + 1) {
            if matches!(
                body.code[consumer],
                Op::Jump(_)
                    | Op::JumpIfFalse(_, _)
                    | Op::JumpIfTrue(_, _)
                    | Op::JumpIfIntGe(_, _, _)
                    | Op::IncrementInt(_, _)
                    | Op::Return(_)
            ) || entries[consumer]
                || flow.defs.contains(&owner)
                || flow.defs.contains(&value)
                || consumes(body.code[consumer], owner, captures)
                || matches!(body.code[consumer], Op::IterElem(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move }, _) if src == owner)
                || matches!(body.code[consumer], Op::Cleanup(_, plan)
                    if cleanups[plan as usize].entries.iter().any(|drop| drop.slot == owner))
            {
                break;
            }
            if !flow.uses.contains(&value) {
                continue;
            }
            if !live_out[consumer][value as usize]
                && matches!(
                    body.code[consumer],
                    Op::ReadPath(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Copy | OperandMode::Move }, _)
                        | Op::ReadPlace(_, src, _)
                        if src == value
                )
            {
                body.code[load] = Op::Load(
                    value,
                    Operand {
                        place: Place {
                            root: Root::Local(owner),
                            path: 0,
                        },
                        mode: OperandMode::Borrow,
                    },
                );
            }
            break;
        }
    }
}

fn insert_releases(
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
                        path: 0,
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
            | Op::Release(_) => {}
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

    let old_code = std::mem::take(&mut body.code);
    let old_spans = std::mem::take(&mut body.spans);
    let old_resource_states = std::mem::take(&mut body.resource_states);
    let old_scalar_results = std::mem::take(&mut body.scalar_results);
    let old_unwind = std::mem::take(&mut body.unwind);
    debug_assert_eq!(old_code.len(), old_spans.len());
    debug_assert_eq!(old_code.len(), old_resource_states.len());
    debug_assert_eq!(old_code.len(), old_scalar_results.len());
    debug_assert_eq!(old_code.len(), old_unwind.len());
    // An inserted instruction runs with the argument owners of a pending
    // instruction it precedes, and otherwise with the resume plan of the
    // instruction it follows.
    let inserted_plan = |from: usize, before: usize| {
        old_unwind
            .get(before)
            .copied()
            .filter(|&plan| matches!(cleanups[plan as usize].kind, PlanKind::PendingCall { .. }))
            .unwrap_or_else(|| resume_plan(cleanups, old_unwind[from]))
    };
    body.code.reserve(end as usize);
    body.spans.reserve(end as usize);
    body.resource_states.reserve(end as usize);
    body.scalar_results.reserve(end as usize);
    body.unwind.reserve(end as usize);
    for (pc, (op, span)) in old_code
        .iter()
        .copied()
        .zip(old_spans.iter().copied())
        .enumerate()
    {
        body.code.push(remap_op(op, &mapping, edge_at[pc], end));
        body.spans.push(span);
        body.resource_states.push(old_resource_states[pc]);
        body.scalar_results.push(old_scalar_results[pc]);
        body.unwind.push(old_unwind[pc]);
        let plan = inserted_plan(pc, pc + 1);
        for &reg in &after[pc] {
            body.code.push(Op::Release(reg));
            body.spans.push(span);
            body.resource_states.push(old_resource_states[pc]);
            body.scalar_results.push(None);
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
        let plan = inserted_plan(pc, target as usize);
        for &reg in &target_edges[pc] {
            body.code.push(Op::Release(reg));
            body.spans.push(span);
            body.resource_states.push(old_resource_states[pc]);
            body.scalar_results.push(None);
            body.unwind.push(plan);
        }
        body.code
            .push(Op::Jump(remap_target(target, &mapping, end)));
        body.spans.push(span);
        body.resource_states.push(old_resource_states[pc]);
        body.scalar_results.push(None);
        body.unwind.push(plan);
    }
    debug_assert_eq!(body.code.len(), body.spans.len());
    debug_assert_eq!(body.code.len(), body.resource_states.len());
    debug_assert_eq!(body.code.len(), body.scalar_results.len());
    debug_assert_eq!(body.code.len(), body.unwind.len());
    debug_assert_eq!(body.code.len(), end as usize);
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

fn consumes(op: Op, reg: Reg, captures: &[Vec<CaptureSrc>]) -> bool {
    match op {
        Op::Assign(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move })
        | Op::Store(Place { root: _, path: 0 }, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move })
        | Op::ReadPath(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move }, _)
        | Op::WritePath(Place { root: _, path: _ }, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move })
        | Op::Project(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move }, _)
        | Op::Some(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move }) => src == reg,
        Op::Load(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move }) => src == reg,
        Op::List(_, start, count) | Op::Tuple(_, start, count) => in_range(reg, start, count),
        Op::MapLit(_, start, count, _) => in_range(reg, start, count * 2),
        Op::Closure(_, _, capture) => captures[capture as usize]
            .iter()
            .any(|source| matches!(source, CaptureSrc::Snapshot(Operand { place: Place { root: Root::Local(source), path: 0 }, mode: OperandMode::Move }) if *source == reg)),
        Op::Call(_, _, start, count, _) => in_range(reg, start, count),
        _ => false,
    }
}

fn clears(op: Op, reg: Reg) -> bool {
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

fn in_range(reg: Reg, start: Reg, count: u32) -> bool {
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

fn solve_liveness(
    code: &[Op],
    flows: &[Flow],
    registers: usize,
) -> (Vec<Vec<bool>>, Vec<Vec<bool>>) {
    let mut live_in = vec![vec![false; registers]; code.len()];
    let mut live_out = live_in.clone();

    loop {
        let mut changed = false;
        for pc in (0..code.len()).rev() {
            let mut out = vec![false; registers];
            for successor in successors(code, pc) {
                if successor < code.len() {
                    union(&mut out, &live_in[successor]);
                }
            }

            let mut input = out.clone();
            for &reg in &flows[pc].defs {
                input[reg as usize] = false;
            }
            for &reg in &flows[pc].uses {
                input[reg as usize] = true;
            }

            if live_out[pc] != out {
                live_out[pc] = out;
                changed = true;
            }
            if live_in[pc] != input {
                live_in[pc] = input;
                changed = true;
            }
        }
        if !changed {
            return (live_in, live_out);
        }
    }
}

fn union(into: &mut [bool], from: &[bool]) {
    for (into, from) in into.iter_mut().zip(from) {
        *into |= *from;
    }
}

fn successors(code: &[Op], pc: usize) -> Vec<usize> {
    match code[pc] {
        Op::Jump(target) | Op::IncrementInt(_, target) => vec![target as usize],
        Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target) | Op::JumpIfIntGe(_, _, target) => {
            vec![pc + 1, target as usize]
        }
        Op::Return(_) | Op::Panic(_) => Vec::new(),
        _ => vec![pc + 1],
    }
}

fn flow(
    op: &Op,
    paths: &[Vec<Proj>],
    captures: &[Vec<CaptureSrc>],
    cleanups: &[CleanupPlan],
    writebacks: &[Vec<Writeback>],
) -> Flow {
    let mut flow = Flow::default();
    let mut use_reg = |reg| push_once(&mut flow.uses, reg);
    let mut def_reg = |reg| push_once(&mut flow.defs, reg);

    match *op {
        Op::Int(dst, _)
        | Op::Float(dst, _)
        | Op::Bool(dst, _)
        | Op::Str(dst, _)
        | Op::Unit(dst)
        | Op::FnRef(dst, _)
        | Op::BuiltinRef(dst, _)
        | Op::StructCtorRef(dst, _)
        | Op::VariantRef(dst, _, _)
        | Op::ConstRef(dst, _)
        | Op::Set(dst)
        | Op::Deque(dst)
        | Op::None(dst)
        | Op::CallDefault(dst, _) => def_reg(dst),

        Op::Release(reg) => def_reg(reg),

        Op::Assign(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        )
        | Op::NegInt(dst, src)
        | Op::NegFloat(dst, src)
        | Op::Not(dst, src)
        | Op::Format(dst, src, _)
        | Op::Some(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        )
        | Op::IterLen(dst, src) => {
            use_reg(src);
            def_reg(dst);
        }

        // The cursor is read and written in place, so it is a use as well as
        // a definition.
        Op::IterAdvance(dst, src) => {
            use_reg(src);
            use_reg(dst);
            def_reg(dst);
        }

        Op::Load(
            dst,
            Operand {
                place: Place { root, path: 0 },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        ) => {
            use_root(&mut flow.uses, root);
            if matches!(
                op,
                Op::Load(
                    _,
                    Operand {
                        place: Place { root: _, path: 0 },
                        mode: OperandMode::Move
                    }
                )
            ) && let Some(reg) = root_local(root)
            {
                def_reg(reg);
            }
            def_reg(dst);
        }
        Op::Store(
            Place { root, path: 0 },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        ) => {
            use_reg(src);
            def_root(&mut flow.defs, root);
        }

        Op::AddInt(dst, a, b)
        | Op::SubInt(dst, a, b)
        | Op::MulInt(dst, a, b)
        | Op::DivInt(dst, a, b)
        | Op::RemInt(dst, a, b)
        | Op::AddFloat(dst, a, b)
        | Op::SubFloat(dst, a, b)
        | Op::MulFloat(dst, a, b)
        | Op::DivFloat(dst, a, b)
        | Op::RemFloat(dst, a, b)
        | Op::Eq(dst, a, b)
        | Op::Ne(dst, a, b)
        | Op::Lt(dst, a, b)
        | Op::Le(dst, a, b)
        | Op::Gt(dst, a, b)
        | Op::Ge(dst, a, b) => {
            use_reg(a);
            use_reg(b);
            def_reg(dst);
        }

        Op::AddIntImm(dst, src, _)
        | Op::SubIntImm(dst, src, _)
        | Op::MulIntImm(dst, src, _)
        | Op::DivIntImm(dst, src, _)
        | Op::RemIntImm(dst, src, _) => {
            use_reg(src);
            def_reg(dst);
        }

        Op::Jump(_) | Op::ScopeEnter | Op::ScopeExit => {}
        Op::IncrementInt(reg, _) => {
            use_reg(reg);
            def_reg(reg);
        }
        Op::JumpIfIntGe(a, b, _) => {
            use_reg(a);
            use_reg(b);
        }
        Op::JumpIfFalse(reg, _) | Op::JumpIfTrue(reg, _) | Op::Return(reg) | Op::Panic(reg) => {
            use_reg(reg);
        }
        Op::Cleanup(reg, cleanup) => {
            use_reg(reg);
            def_reg(reg);
            for drop in &cleanups[cleanup as usize].entries {
                use_reg(drop.slot);
            }
        }

        Op::List(dst, start, count) | Op::Tuple(dst, start, count) => {
            for reg in start..start + count {
                use_reg(reg);
            }
            def_reg(dst);
        }
        Op::MapLit(dst, start, count, _) => {
            use_range(&mut flow.uses, start, count * 2);
            def_reg(dst);
        }
        Op::Concat(dst, start, count) => {
            use_range(&mut flow.uses, start, count);
            def_reg(dst);
        }
        Op::Closure(dst, _, capture) => {
            for source in &captures[capture as usize] {
                match source {
                    CaptureSrc::Shared(Root::Local(reg))
                    | CaptureSrc::Boxed(Root::Local(reg))
                    | CaptureSrc::Snapshot(Operand {
                        place:
                            Place {
                                root: Root::Local(reg),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    })
                    | CaptureSrc::Snapshot(Operand {
                        place:
                            Place {
                                root: Root::Local(reg),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    }) => use_reg(*reg),
                    CaptureSrc::Shared(Root::Capture(_))
                    | CaptureSrc::Boxed(Root::Capture(_))
                    | CaptureSrc::Snapshot(Operand {
                        place:
                            Place {
                                root: Root::Capture(_),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    })
                    | CaptureSrc::Snapshot(Operand {
                        place:
                            Place {
                                root: Root::Capture(_),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    }) => {}
                    CaptureSrc::Snapshot(_) => unreachable!("verified snapshot operand"),
                }
            }
            def_reg(dst);
        }

        Op::ReadPath(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
            path,
        )
        | Op::ReadPlace(dst, src, path) => {
            use_reg(src);
            use_path(&mut flow.uses, &paths[path as usize]);
            def_reg(dst);
        }
        Op::WritePath(
            Place { root, path },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        ) => {
            if let Some(reg) = root_local(root) {
                use_reg(reg);
            }
            for proj in &paths[path as usize] {
                match proj {
                    Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => use_reg(*reg),
                    Proj::Field(_) => {}
                }
            }
            use_reg(src);
            def_root(&mut flow.defs, root);
        }
        Op::TupleWrite(root, path, source, source_path) => {
            if let Some(reg) = root_local(root) {
                use_reg(reg);
            }
            for proj in &paths[path as usize] {
                match proj {
                    Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => use_reg(*reg),
                    Proj::Field(_) => {}
                }
            }
            use_reg(source);
            for proj in &paths[source_path as usize] {
                match proj {
                    Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => use_reg(*reg),
                    Proj::Field(_) => {}
                }
            }
            if let Some(reg) = root_local(root) {
                def_reg(reg);
            }
            def_reg(source);
        }
        Op::CheckPlace(root, path) => {
            use_root(&mut flow.uses, root);
            use_path(&mut flow.uses, &paths[path as usize]);
        }
        Op::TakePlace(dst, root, path) => {
            use_root(&mut flow.uses, root);
            use_path(&mut flow.uses, &paths[path as usize]);
            if let Some(reg) = root_local(root) {
                def_reg(reg);
            }
            def_reg(dst);
        }
        Op::Project(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
            _field,
        ) => {
            use_reg(src);
            def_reg(dst);
        }

        Op::Call(dst, callee, start, count, writeback) => {
            if let Callee::Value(reg) = callee {
                use_reg(reg);
            }
            let writebacks = &writebacks[writeback as usize];
            for param in 0..count {
                if !writebacks.iter().any(|writeback| writeback.param == param) {
                    use_reg(start + param);
                }
            }
            for writeback in writebacks {
                if let Some(reg) = root_local(writeback.root) {
                    use_reg(reg);
                    def_reg(reg);
                }
                for proj in &paths[writeback.path as usize] {
                    match proj {
                        Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => use_reg(*reg),
                        Proj::Field(_) => {}
                    }
                }
            }
            def_reg(dst);
        }

        Op::IsVariant(dst, src, _, _) => {
            use_reg(src);
            def_reg(dst);
        }
        Op::IterElem(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
            at,
        ) => {
            use_reg(src);
            use_reg(at);
            def_reg(dst);
        }
        Op::Spawn(dst, src) => {
            use_reg(src);
            def_reg(dst);
        }
        Op::Assign(..)
        | Op::Load(..)
        | Op::Store(..)
        | Op::WritePath(..)
        | Op::Project(..)
        | Op::ReadPath(..)
        | Op::Some(..)
        | Op::IterElem(..) => unreachable!("verified operand domain"),
    }
    flow
}

fn push_once(registers: &mut Vec<Reg>, reg: Reg) {
    if !registers.contains(&reg) {
        registers.push(reg);
    }
}

fn use_range(registers: &mut Vec<Reg>, start: Reg, count: u32) {
    for reg in start..start + count {
        push_once(registers, reg);
    }
}

fn use_path(registers: &mut Vec<Reg>, path: &[Proj]) {
    for proj in path {
        match proj {
            Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => push_once(registers, *reg),
            Proj::Field(_) => {}
        }
    }
}

fn use_root(registers: &mut Vec<Reg>, root: Root) {
    if let Some(reg) = root_local(root) {
        push_once(registers, reg);
    }
}

fn def_root(registers: &mut Vec<Reg>, root: Root) {
    if let Some(reg) = root_local(root) {
        push_once(registers, reg);
    }
}

fn root_local(root: Root) -> Option<Reg> {
    match root {
        Root::Local(reg) => Some(reg),
        Root::Capture(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::types::ModuleId;
    use crate::span::Span;
    use crate::vm::code::Body;

    fn body(registers: u32, code: Vec<Op>) -> Body {
        Body {
            name: "f".into(),
            module: ModuleId(0),
            span: Span::new(0, 0),
            site: None,
            params: vec![
                crate::vm::code::ParamDecl {
                    mode: crate::vm::code::ParamMode::ByValue,
                    ownership: crate::vm::code::OwnershipClass::Counted
                };
                0
            ],
            captures: Vec::new(),
            registers,
            scalar: vec![false; registers as usize],
            scalar_types: vec![None; registers as usize],
            scalar_results: vec![None; code.len()],
            result_scalar: None,
            resource_masks: vec![Vec::new()],
            resource_states: vec![0; code.len()],
            unwind: vec![0; code.len()],
            reuse_capacity: code.len() as u32,
            cells: Vec::new(),
            spans: vec![Span::new(0, 0); code.len()],
            code,
        }
    }

    #[test]
    fn only_the_last_use_moves() {
        let mut program = Program {
            bodies: vec![body(
                3,
                vec![
                    Op::Load(
                        1,
                        Operand {
                            place: Place {
                                root: Root::Local(0),
                                path: 0,
                            },
                            mode: OperandMode::Copy,
                        },
                    ),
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
                    Op::Return(2),
                ],
            )],
            ..Program::default()
        };
        optimize(&mut program);

        assert!(matches!(
            program.bodies[0].code[0],
            Op::Load(
                1,
                Operand {
                    place: Place { root: _, path: 0 },
                    mode: OperandMode::Move
                }
            )
        ));
        assert!(matches!(
            program.bodies[0].code[1],
            Op::Assign(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0
                    },
                    mode: OperandMode::Move
                }
            )
        ));
    }

    #[test]
    fn a_dead_non_consuming_use_is_released_immediately() {
        let mut program = Program {
            bodies: vec![body(
                2,
                vec![Op::Str(0, 0), Op::Format(1, 0, 0), Op::Return(1)],
            )],
            ..Program::default()
        };

        optimize(&mut program);

        assert_eq!(
            program.bodies[0].code,
            vec![
                Op::Str(0, 0),
                Op::Format(1, 0, 0),
                Op::Release(0),
                Op::Return(1),
            ]
        );
    }

    #[test]
    fn a_projection_borrows_a_stable_local_base() {
        let mut program = Program {
            bodies: vec![body(
                4,
                vec![
                    Op::Load(
                        1,
                        Operand {
                            place: Place {
                                root: Root::Local(0),
                                path: 0,
                            },
                            mode: OperandMode::Copy,
                        },
                    ),
                    Op::Int(2, 0),
                    Op::ReadPath(
                        3,
                        Operand {
                            place: Place {
                                root: Root::Local(1),
                                path: 0,
                            },
                            mode: OperandMode::Copy,
                        },
                        0,
                    ),
                    Op::Return(3),
                ],
            )],
            paths: vec![vec![Proj::Index(2)]],
            ..Program::default()
        };
        program.bodies[0].params = vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            1
        ];

        optimize(&mut program);

        assert!(matches!(
            program.bodies[0].code[0],
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0
                    },
                    mode: OperandMode::Borrow
                }
            )
        ));
    }

    #[test]
    fn projection_borrowing_refuses_consumed_and_mutated_owners() {
        for change in [
            Op::Call(4, Callee::Fn(crate::check::types::FnId(0)), 0, 1, 0),
            Op::IterElem(
                4,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
                2,
            ),
        ] {
            let mut caller = body(
                5,
                vec![
                    Op::Load(
                        1,
                        Operand {
                            place: Place {
                                root: Root::Local(0),
                                path: 0,
                            },
                            mode: OperandMode::Copy,
                        },
                    ),
                    Op::Int(2, 0),
                    change,
                    Op::ReadPath(
                        3,
                        Operand {
                            place: Place {
                                root: Root::Local(1),
                                path: 0,
                            },
                            mode: OperandMode::Copy,
                        },
                        0,
                    ),
                    Op::Return(3),
                ],
            );
            caller.params = vec![
                crate::vm::code::ParamDecl {
                    mode: crate::vm::code::ParamMode::ByValue,
                    ownership: crate::vm::code::OwnershipClass::Counted
                };
                1
            ];
            let mut program = Program {
                bodies: vec![caller],
                paths: vec![vec![Proj::Index(2)]],
                ..Program::default()
            };
            optimize(&mut program);
            assert!(matches!(
                program.bodies[0].code[0],
                Op::Load(
                    _,
                    Operand {
                        mode: OperandMode::Copy,
                        ..
                    }
                )
            ));
        }
    }

    fn argument_program(between: Vec<Op>) -> Program {
        let mut code = vec![Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        )];
        code.extend(between);
        code.extend([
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
            Op::Call(3, Callee::Fn(crate::check::types::FnId(0)), 2, 1, 0),
            Op::Return(3),
        ]);
        let mut caller = body(5, code);
        caller.params = vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            1
        ];
        Program {
            bodies: vec![caller],
            ..Program::default()
        }
    }

    #[test]
    fn a_call_argument_borrows_its_stable_owner_through_seating() {
        let mut program = argument_program(vec![Op::Int(4, 7)]);
        optimize(&mut program);
        assert_eq!(
            program.bodies[0].code[0],
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0
                    },
                    mode: OperandMode::Borrow
                }
            )
        );
        assert!(program.bodies[0].code.contains(&Op::Assign(
            2,
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0
                },
                mode: OperandMode::Move
            }
        )));
        assert!(!program.bodies[0].code.contains(&Op::Release(0)));
    }

    #[test]
    fn call_argument_borrowing_refuses_owner_changes_and_unknown_intervals() {
        for between in [
            vec![Op::Int(0, 2)],
            vec![Op::Store(
                Place {
                    root: Root::Local(0),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(4),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            )],
            vec![Op::Release(0)],
            vec![Op::Assign(
                4,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            )],
            vec![Op::Load(
                4,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            )],
            vec![Op::Call(
                4,
                Callee::Fn(crate::check::types::FnId(0)),
                4,
                0,
                0,
            )],
            vec![Op::CallDefault(4, super::super::code::BodyId(0))],
            vec![Op::JumpIfFalse(0, 2)],
        ] {
            let mut program = argument_program(between);
            optimize(&mut program);
            assert!(!matches!(
                program.bodies[0].code[0],
                Op::Load(
                    _,
                    Operand {
                        mode: OperandMode::Borrow,
                        ..
                    }
                )
            ));
        }
    }

    #[test]
    fn call_argument_borrowing_refuses_cells_and_resource_owners() {
        let mut cell = argument_program(Vec::new());
        cell.bodies[0].cells.push(0);
        optimize(&mut cell);
        assert!(matches!(
            cell.bodies[0].code[0],
            Op::Load(
                _,
                Operand {
                    mode: OperandMode::Copy,
                    ..
                }
            )
        ));

        let mut resource = argument_program(Vec::new());
        resource.bodies[0].resource_masks[0] = vec![true];
        optimize(&mut resource);
        assert!(matches!(
            resource.bodies[0].code[0],
            Op::Load(
                _,
                Operand {
                    mode: OperandMode::Copy,
                    ..
                }
            )
        ));
    }

    #[test]
    fn call_argument_borrowing_checks_the_complete_call_boundary() {
        let call = Callee::Fn(crate::check::types::FnId(0));
        for code in [
            vec![
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Call(3, call, 0, 2, 0),
            ],
            vec![
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Call(0, call, 1, 1, 0),
            ],
            vec![
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Call(3, call, 1, 1, 1),
            ],
            vec![
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Call(3, call, 1, 1, 0),
                Op::Assign(
                    4,
                    Operand {
                        place: Place {
                            root: Root::Local(1),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
            ],
        ] {
            let mut program = argument_program(Vec::new());
            program.bodies[0] = body(5, code);
            program.bodies[0].params = vec![
                crate::vm::code::ParamDecl {
                    mode: crate::vm::code::ParamMode::ByValue,
                    ownership: crate::vm::code::OwnershipClass::Counted
                };
                1
            ];
            program.paths.push(Vec::new());
            program.writebacks.push(vec![super::super::code::Writeback {
                param: 0,
                root: Root::Local(4),
                path: 0,
                span: Span::new(0, 0),
                return_plan: 0,
            }]);
            optimize(&mut program);
            assert!(!matches!(
                program.bodies[0].code[0],
                Op::Load(
                    _,
                    Operand {
                        mode: OperandMode::Borrow,
                        ..
                    }
                )
            ));
        }
    }

    #[test]
    fn call_argument_borrowing_stays_inside_one_control_flow_block() {
        let mut program = argument_program(Vec::new());
        program.bodies[0].code.push(Op::Jump(1));
        program.bodies[0].spans.push(Span::new(0, 0));
        program.bodies[0].resource_states.push(0);
        program.bodies[0].scalar_results.push(None);
        program.bodies[0].unwind.push(0);
        optimize(&mut program);
        assert!(matches!(
            program.bodies[0].code[0],
            Op::Load(
                _,
                Operand {
                    mode: OperandMode::Copy,
                    ..
                }
            )
        ));
    }

    #[test]
    fn immediate_scalar_registers_need_no_release() {
        let mut program = Program {
            bodies: vec![body(
                2,
                vec![Op::Int(0, 7), Op::Format(1, 0, 0), Op::Return(1)],
            )],
            ..Program::default()
        };
        program.bodies[0].scalar[0] = true;

        optimize(&mut program);

        assert!(
            !program.bodies[0]
                .code
                .iter()
                .any(|op| matches!(op, Op::Release(0)))
        );
    }

    #[test]
    fn conditional_edges_release_only_the_values_dead_on_that_edge() {
        let mut program = Program {
            bodies: vec![body(
                4,
                vec![
                    Op::Bool(0, true),
                    Op::Str(1, 0),
                    Op::JumpIfFalse(0, 5),
                    Op::Format(2, 1, 0),
                    Op::Return(2),
                    Op::Unit(3),
                    Op::Return(3),
                ],
            )],
            ..Program::default()
        };

        optimize(&mut program);

        let code = &program.bodies[0].code;
        let Op::JumpIfFalse(_, target) = code[2] else {
            panic!("the conditional remains a conditional")
        };
        assert!(matches!(code[3], Op::Release(0)));
        assert!(matches!(code[target as usize], Op::Release(0)));
        assert!(matches!(code[target as usize + 1], Op::Release(1)));
        let Op::Jump(target) = code[target as usize + 2] else {
            panic!("the split edge rejoins the original target")
        };
        assert!(matches!(code[target as usize], Op::Unit(3)));
    }
}
