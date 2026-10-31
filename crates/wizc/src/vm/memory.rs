//! WIR-M ownership insertion: source moves stay fixed, liveness strengthens copies and
//! retires residues.

mod borrows;
#[cfg(debug_assertions)]
mod invariants;
mod liveness;
mod physical;
mod releases;

#[cfg(not(target_family = "wasm"))]
pub(crate) use liveness::live_in;
pub(crate) use physical::{annotate_disposition, annotate_vacancies};

use std::collections::VecDeque;
use std::ops::Range;

use crate::vm::code::{Mode as OperandMode, Operand, Place};

use super::code::{
    Body, BodyId, CaptureSrc, CleanupPlan, DictionaryCallDecl, Op, OwnershipClass, ParamMode,
    Program, Proj, Reg, Root, Writeback,
};
use super::verify;
use borrows::{CallBorrows, borrow_call_arguments, borrow_projection_bases, plan_owned_registers};
use liveness::{body_flows, root_local, solve_liveness};
use releases::{clears, consumes, insert_releases};

pub(crate) struct OwnershipFlow {
    starts: Vec<usize>,
    states: Vec<Vec<OwnershipClass>>,
}

impl OwnershipFlow {
    pub(crate) fn new(program: &Program, body: &Body) -> Self {
        let starts = block_heads(body);
        let mut initial = vec![OwnershipClass::None; body.registers as usize];
        for (slot, param) in body.params.iter().enumerate() {
            initial[slot] = param.ownership;
        }
        let states = forward_blocks(
            &body.code,
            &starts,
            initial,
            |_, pcs, state: &mut Vec<OwnershipClass>| {
                for pc in pcs {
                    Self::step(program, body, pc, state);
                }
            },
            |previous, state| join_classes(previous, state),
        );
        Self {
            starts,
            states: states
                .into_iter()
                .map(|state| {
                    state.unwrap_or_else(|| vec![OwnershipClass::None; body.registers as usize])
                })
                .collect(),
        }
    }

    pub(crate) fn state_before(
        &self,
        program: &Program,
        body: &Body,
        pc: usize,
    ) -> Vec<OwnershipClass> {
        let block = self
            .starts
            .partition_point(|start| *start <= pc)
            .saturating_sub(1);
        let mut state = self.states[block].clone();
        for earlier in self.starts[block]..pc {
            Self::step(program, body, earlier, &mut state);
        }
        state
    }

    pub(crate) fn walk(
        &self,
        program: &Program,
        body: &Body,
        mut visit: impl FnMut(usize, &[OwnershipClass]),
    ) {
        for (block, entry) in self.states.iter().enumerate() {
            let mut state = entry.clone();
            for pc in block_range(&self.starts, block, body.code.len()) {
                visit(pc, &state);
                Self::step(program, body, pc, &mut state);
            }
        }
    }

    fn step(program: &Program, body: &Body, pc: usize, state: &mut [OwnershipClass]) {
        let op = body.code[pc];
        let stored = match op {
            Op::TupleWrite(Root::Local(dst), 0, _, _, ownership) => Some((dst, ownership)),
            Op::Store(
                Place {
                    root: Root::Local(dst),
                    path: 0,
                },
                operand,
            ) => Some((dst, root_class(body, state, operand.place.root))),
            _ => None,
        };
        let restored: Vec<_> = match op {
            Op::Call(_, _, _, _, table) => program.writebacks[table as usize]
                .iter()
                .filter_map(|wb| match wb.source.place.root {
                    Root::Local(reg) if program.paths[wb.source.place.path as usize].is_empty() => {
                        Some((reg, state[reg as usize]))
                    }
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        for reg in 0..state.len() as Reg {
            if consumes(op, reg, &program.captures) || clears(op, reg) {
                state[reg as usize] = OwnershipClass::None;
            }
        }
        if let Op::Cleanup(_, plan) = op {
            for drop in &program.cleanups[plan as usize].entries {
                state[drop.slot as usize] = OwnershipClass::None;
            }
        }
        if let Some(dst) = op.assigned_reg()
            && !matches!(op, Op::Store(..))
        {
            state[dst as usize] = body.result_ownership[pc];
        }
        if let Some((dst, class)) = stored {
            state[dst as usize] = class;
        }
        for (reg, class) in restored {
            state[reg as usize] = class;
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Acquisition {
    pub pc: usize,
    pub reg: Reg,
    pub binding: bool,
}

#[derive(Clone, Copy)]
struct Tables<'program> {
    paths: &'program [Vec<Proj>],
    captures: &'program [Vec<CaptureSrc>],
    cleanups: &'program [CleanupPlan],
    writebacks: &'program [Vec<Writeback>],
}

impl<'program> Tables<'program> {
    fn of(program: &'program Program) -> Self {
        Self {
            paths: &program.paths,
            captures: &program.captures,
            cleanups: &program.cleanups,
            writebacks: &program.writebacks,
        }
    }
}

struct RetainedRegisters<'body> {
    params: Reg,
    cells: &'body [Reg],
    cleanup_slots: Vec<Reg>,
    unwound: &'body [Reg],
    borrowed_roots: Vec<Reg>,
    borrowed_values: Vec<bool>,
}

impl RetainedRegisters<'_> {
    fn load_moves(&self, source: Operand, live: &[bool]) -> bool {
        let Operand {
            place:
                Place {
                    root: Root::Local(src),
                    path,
                },
            mode: OperandMode::Copy,
        } = source
        else {
            return false;
        };
        !live[src as usize]
            && src >= self.params
            && (path == 0 || !self.borrowed_values[src as usize])
            && !self.cells.contains(&src)
            && !self.cleanup_slots.contains(&src)
            && !self.unwound.contains(&src)
            && !self.borrowed_roots.contains(&src)
    }
}

pub(crate) fn optimize(program: &mut Program) {
    strengthen_inout_seating(program);
    let borrowable = borrowable_params(program);
    let load_classes: Vec<_> = program
        .bodies
        .iter()
        .map(|body| copy_load_classes(program, body))
        .collect();
    let Program {
        bodies,
        fns,
        dictionary_calls,
        paths,
        captures,
        cleanups,
        writebacks,
        ..
    } = program;
    let tables = Tables {
        paths,
        captures,
        cleanups,
        writebacks,
    };
    for (body, load_classes) in bodies.iter_mut().zip(&load_classes) {
        optimize_body(
            body,
            tables,
            (fns, dictionary_calls),
            load_classes,
            &borrowable,
        );
    }
}

fn borrowed_roots(code: &[Op]) -> impl Iterator<Item = Reg> {
    code.iter().filter_map(|op| match op {
        Op::Load(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Local(root),
                        ..
                    },
                mode: OperandMode::Borrow,
            },
        ) => Some(*root),
        _ => None,
    })
}

fn borrowed_values(code: &[Op], registers: usize) -> Vec<bool> {
    let mut borrowed_values = vec![false; registers];
    let mut transfers = vec![Vec::new(); registers];
    let mut pending_borrows = Vec::new();
    for op in code {
        match *op {
            Op::Load(
                dst,
                Operand {
                    mode: OperandMode::Borrow,
                    ..
                },
            ) => pending_borrows.push(dst),
            Op::Assign(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    ..
                },
            )
            | Op::Load(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            )
            | Op::Store(
                Place {
                    root: Root::Local(dst),
                    path: 0,
                },
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => transfers[src as usize].push(dst),
            _ => {}
        }
    }
    while let Some(reg) = pending_borrows.pop() {
        if std::mem::replace(&mut borrowed_values[reg as usize], true) {
            continue;
        }
        pending_borrows.extend_from_slice(&transfers[reg as usize]);
    }
    borrowed_values
}

fn block_heads(body: &Body) -> Vec<usize> {
    let mut starts = verify::block_starts(body);
    starts.retain(|&start| start == 0 || start < body.code.len());
    starts
}

fn forward_blocks<State: Clone>(
    code: &[Op],
    starts: &[usize],
    initial: State,
    mut transfer: impl FnMut(usize, Range<usize>, &mut State),
    mut join: impl FnMut(&mut State, &State) -> bool,
) -> Vec<Option<State>> {
    let mut states = vec![None; starts.len()];
    states[0] = Some(initial);
    let mut queue = VecDeque::from([0]);
    while let Some(block) = queue.pop_front() {
        let pcs = block_range(starts, block, code.len());
        let end = pcs.end;
        let mut state = states[block].clone().expect("a scheduled block");
        transfer(block, pcs, &mut state);
        if end == 0 {
            continue;
        }
        for next in verify::successors(code[end - 1], end).into_iter().flatten() {
            if next >= code.len() {
                continue;
            }
            let target = starts
                .binary_search(&next)
                .expect("a successor starts a block");
            let changed = if let Some(previous) = &mut states[target] {
                join(previous, &state)
            } else {
                states[target] = Some(state.clone());
                true
            };
            if changed && !queue.contains(&target) {
                queue.push_back(target);
            }
        }
    }
    states
}

fn join_classes(previous: &mut [OwnershipClass], state: &[OwnershipClass]) -> bool {
    let mut changed = false;
    for (old, new) in previous.iter_mut().zip(state) {
        let joined = match (*old, *new) {
            (OwnershipClass::Linear, _) | (_, OwnershipClass::Linear) => OwnershipClass::Linear,
            (OwnershipClass::Counted, _) | (_, OwnershipClass::Counted) => OwnershipClass::Counted,
            _ => OwnershipClass::None,
        };
        changed |= *old != joined;
        *old = joined;
    }
    changed
}

fn block_range(starts: &[usize], block: usize, code_len: usize) -> Range<usize> {
    starts[block]..starts.get(block + 1).copied().unwrap_or(code_len)
}

fn root_class(body: &Body, classes: &[OwnershipClass], root: Root) -> OwnershipClass {
    match root {
        Root::Local(reg) => classes[reg as usize],
        Root::Capture(capture) => body.captures[capture as usize].ownership,
    }
}

fn strengthen_inout_seating(program: &mut Program) {
    let mut replacements = Vec::new();
    for (body_index, body) in program.bodies.iter().enumerate() {
        let borrowed: Vec<_> = borrowed_roots(&body.code).collect();
        let cleanup = plan_owned_registers(Tables::of(program), body);
        let flow = OwnershipFlow::new(program, body);
        flow.walk(program, body, |pc, classes| {
            let Op::Call(_, _, _, _, table) = body.code[pc] else {
                return;
            };
            let mut entries = program.writebacks[table as usize].clone();
            let mut changed = false;
            for entry in &mut entries {
                let Operand {
                    place:
                        Place {
                            root: Root::Local(root),
                            path,
                        },
                    mode: OperandMode::Copy,
                } = entry.source
                else {
                    continue;
                };
                if !program.paths[path as usize]
                    .iter()
                    .any(|proj| matches!(proj, Proj::Slice(_)))
                    && classes[root as usize] != OwnershipClass::Linear
                    && !body.cells.contains(&root)
                    && !borrowed.contains(&root)
                    && !cleanup.contains(&root)
                {
                    entry.source.mode = OperandMode::Move;
                    changed = true;
                }
            }
            if changed {
                replacements.push((body_index, pc, entries));
            }
        });
    }
    for (body, pc, entries) in replacements {
        #[cfg(debug_assertions)]
        if let Op::Call(_, _, _, _, before) = program.bodies[body].code[pc] {
            assert!(
                invariants::seating(&program.writebacks[before as usize], &entries),
                "inout seating relation"
            );
        }
        let table = program.intern_writebacks(entries);
        if let Op::Call(_, _, _, _, current) = &mut program.bodies[body].code[pc] {
            *current = table;
        }
    }
}

fn borrowable_params(program: &Program) -> Vec<Vec<bool>> {
    program
        .bodies
        .iter()
        .map(|body| {
            body.params
                .iter()
                .map(|param| {
                    param.ownership != OwnershipClass::Linear && param.mode == ParamMode::ByValue
                })
                .collect()
        })
        .collect()
}

fn copy_load_classes(program: &Program, body: &Body) -> Vec<OwnershipClass> {
    let classes = OwnershipFlow::new(program, body);
    let mut loads = vec![OwnershipClass::None; body.code.len()];
    classes.walk(program, body, |pc, state| {
        if let Op::Load(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Local(owner),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) = body.code[pc]
        {
            loads[pc] = state[owner as usize];
        }
    });
    loads
}

fn optimize_body(
    body: &mut Body,
    tables: Tables<'_>,
    named_calls: (&[BodyId], &[DictionaryCallDecl]),
    load_classes: &[OwnershipClass],
    borrowable: &[Vec<bool>],
) {
    let (fns, dictionary_calls) = named_calls;
    let unwound = plan_owned_registers(tables, body);
    let flows = body_flows(body, tables);
    let (_, live_out) = solve_liveness(&body.code, &flows, body.registers as usize);
    borrow_call_arguments(
        body,
        load_classes,
        &CallBorrows {
            flows: &flows,
            live_out: &live_out,
            writebacks: tables.writebacks,
            fns,
            dictionary_calls,
            borrowable,
        },
    );
    strengthen_copies(body, tables.cleanups, &unwound, &live_out);
    // The rewrites preserve liveness: a moving load's added definition is also a use.
    borrow_projection_bases(body, tables, &live_out);
    insert_releases(body, tables, &unwound);
}

fn strengthen_copies(
    body: &mut Body,
    cleanups: &[CleanupPlan],
    unwound: &[Reg],
    live_out: &[Vec<bool>],
) {
    let retained = RetainedRegisters {
        params: body.param_count(),
        cells: &body.cells,
        cleanup_slots: body
            .code
            .iter()
            .filter_map(|op| match op {
                Op::Cleanup(_, cleanup) => Some(&cleanups[*cleanup as usize].entries),
                _ => None,
            })
            .flatten()
            .map(|drop| drop.slot)
            .collect(),
        unwound,
        // A callee's borrowed parameter reads the root while the borrow is live.
        borrowed_roots: borrowed_roots(&body.code).collect(),
        borrowed_values: borrowed_values(&body.code, body.registers as usize),
    };
    for (pc, op) in body.code.iter_mut().enumerate() {
        #[cfg(debug_assertions)]
        let before = *op;
        *op = strengthen_copy(*op, &live_out[pc], &retained);
        #[cfg(debug_assertions)]
        assert!(
            invariants::rewrite(before, *op),
            "ownership strengthening relation"
        );
    }
}

fn strengthen_copy(op: Op, live: &[bool], retained: &RetainedRegisters<'_>) -> Op {
    match op {
        Op::Assign(dst, source) if dead_copy(source, live).is_some() => {
            Op::Assign(dst, as_move(source))
        }
        Op::Load(dst, source) if retained.load_moves(source, live) => {
            Op::Load(dst, as_move(source))
        }
        Op::Store(target @ Place { path: 0, .. }, source)
            if dead_copy(source, live).is_some_and(|src| root_local(target.root) != Some(src)) =>
        {
            Op::Store(target, as_move(source))
        }
        Op::WritePath(target, source) if dead_copy(source, live).is_some() => {
            Op::WritePath(target, as_move(source))
        }
        Op::Some(dst, source) if dead_copy(source, live).is_some() => {
            Op::Some(dst, as_move(source))
        }
        other => other,
    }
}

fn dead_copy(source: Operand, live: &[bool]) -> Option<Reg> {
    match source {
        Operand {
            place:
                Place {
                    root: Root::Local(src),
                    path: 0,
                },
            mode: OperandMode::Copy,
        } if !live[src as usize] => Some(src),
        _ => None,
    }
}

fn as_move(source: Operand) -> Operand {
    Operand {
        mode: OperandMode::Move,
        ..source
    }
}

#[cfg(test)]
mod oracle;

#[cfg(test)]
mod tests;
