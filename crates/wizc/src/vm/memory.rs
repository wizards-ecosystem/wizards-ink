//! WIR-M ownership insertion.
//!
//! Source moves remain fixed; liveness strengthens copies and retires residues.

use super::code::{Body, Op, OwnershipClass, Program, Proj, Reg, Root};
use crate::vm::code::{Mode as OperandMode, Operand, Place};

mod borrows;
#[cfg(debug_assertions)]
mod invariants;
mod liveness;
mod physical;
mod releases;

use borrows::{borrow_call_arguments, borrow_projection_bases, plan_owned_registers};
#[cfg(not(target_family = "wasm"))]
pub(crate) use liveness::live_in;
use liveness::{flow, root_local, solve_liveness, successors};
pub(crate) use physical::{annotate_disposition, annotate_vacancies};
use releases::{clears, consumes, insert_releases};

pub(crate) struct OwnershipFlow {
    entries: Vec<(usize, Vec<OwnershipClass>)>,
}

fn block_starts(body: &Body) -> Vec<usize> {
    let mut starts = std::collections::BTreeSet::from([0]);
    for (pc, op) in body.code.iter().enumerate() {
        if matches!(
            op,
            Op::Jump(..)
                | Op::JumpIfFalse(..)
                | Op::JumpIfTrue(..)
                | Op::JumpIfIntGe(..)
                | Op::IncrementInt(..)
                | Op::Return(..)
                | Op::Panic(..)
                | Op::Unreachable
        ) {
            starts.extend(
                successors(&body.code, pc)
                    .into_iter()
                    .filter(|&next| next < body.code.len()),
            );
            if pc + 1 < body.code.len() {
                starts.insert(pc + 1);
            }
        }
    }
    starts.into_iter().collect()
}

impl OwnershipFlow {
    pub(crate) fn new(program: &Program, body: &Body) -> Self {
        let starts = block_starts(body);
        let mut states = vec![None; starts.len()];
        let mut initial = vec![OwnershipClass::None; body.registers as usize];
        for (slot, param) in body.params.iter().enumerate() {
            initial[slot] = param.ownership;
        }
        states[0] = Some(initial);
        let mut queue = std::collections::VecDeque::from([0]);
        while let Some(block) = queue.pop_front() {
            let end = starts.get(block + 1).copied().unwrap_or(body.code.len());
            let mut state = states[block].clone().expect("a scheduled ownership block");
            for pc in starts[block]..end {
                Self::step(program, body, pc, &mut state);
            }
            if end == 0 {
                continue;
            }
            for next in successors(&body.code, end - 1) {
                if next >= body.code.len() {
                    continue;
                }
                let target = starts
                    .binary_search(&next)
                    .expect("a successor starts a block");
                let changed = match &mut states[target] {
                    None => {
                        states[target] = Some(state.clone());
                        true
                    }
                    Some(previous) => {
                        let mut changed = false;
                        for (old, new) in previous.iter_mut().zip(&state) {
                            let joined = match (*old, *new) {
                                (OwnershipClass::Linear, _) | (_, OwnershipClass::Linear) => {
                                    OwnershipClass::Linear
                                }
                                (OwnershipClass::Counted, _) | (_, OwnershipClass::Counted) => {
                                    OwnershipClass::Counted
                                }
                                _ => OwnershipClass::None,
                            };
                            changed |= *old != joined;
                            *old = joined;
                        }
                        changed
                    }
                };
                if changed && !queue.contains(&target) {
                    queue.push_back(target);
                }
            }
        }
        Self {
            entries: starts
                .into_iter()
                .zip(states)
                .map(|(pc, state)| {
                    (
                        pc,
                        state
                            .unwrap_or_else(|| vec![OwnershipClass::None; body.registers as usize]),
                    )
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
            .entries
            .partition_point(|(start, _)| *start <= pc)
            .saturating_sub(1);
        let (start, entry) = &self.entries[block];
        let mut state = entry.clone();
        for at in *start..pc {
            Self::step(program, body, at, &mut state);
        }
        state
    }

    pub(crate) fn walk(
        &self,
        program: &Program,
        body: &Body,
        mut visit: impl FnMut(usize, &[OwnershipClass]),
    ) {
        for (block, (start, entry)) in self.entries.iter().enumerate() {
            let end = self
                .entries
                .get(block + 1)
                .map(|(pc, _)| *pc)
                .unwrap_or(body.code.len());
            let mut state = entry.clone();
            for pc in *start..end {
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
            ) => {
                let class = match operand.place.root {
                    Root::Local(src) => state[src as usize],
                    Root::Capture(src) => body.captures[src as usize].ownership,
                };
                Some((dst, class))
            }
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

#[cfg(test)]
mod oracle;

#[derive(Default)]
struct Flow {
    uses: Vec<Reg>,
    defs: Vec<Reg>,
}

fn strengthen_inout_seating(program: &mut Program) {
    let mut replacements = Vec::new();
    for (body_index, body) in program.bodies.iter().enumerate() {
        let borrowed: Vec<_> = body
            .code
            .iter()
            .filter_map(|op| match op {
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
            .collect();
        let cleanup =
            plan_owned_registers(&program.cleanups, &program.writebacks, &program.paths, body);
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

pub(crate) fn optimize(program: &mut Program) {
    strengthen_inout_seating(program);
    let borrowable: Vec<Vec<bool>> = program
        .bodies
        .iter()
        .map(|body| {
            body.params
                .iter()
                .map(|param| {
                    param.ownership != OwnershipClass::Linear
                        && param.mode == super::code::ParamMode::ByValue
                })
                .collect()
        })
        .collect();
    let fns = &program.fns;
    let dictionary_calls = &program.dictionary_calls;
    let paths = &program.paths;
    let captures = &program.captures;
    let cleanups = &program.cleanups;
    let writebacks = &program.writebacks;

    let load_classes: Vec<Vec<OwnershipClass>> = program
        .bodies
        .iter()
        .map(|body| {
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
        })
        .collect();
    for (body, load_classes) in program.bodies.iter_mut().zip(&load_classes) {
        let unwound = plan_owned_registers(cleanups, writebacks, paths, body);
        let flows: Vec<Flow> = body
            .code
            .iter()
            .map(|op| flow(op, paths, captures, cleanups, writebacks))
            .collect();
        let (_, live_out) = solve_liveness(&body.code, &flows, body.registers as usize);
        borrow_call_arguments(
            body,
            &flows,
            &live_out,
            writebacks,
            load_classes,
            (fns, dictionary_calls),
            &borrowable,
        );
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
                                path: _,
                            },
                        mode: OperandMode::Borrow,
                    },
                ) => Some(*slot),
                _ => None,
            })
            .collect();

        let mut borrowed_values = vec![false; body.registers as usize];
        let mut transfers = vec![Vec::new(); body.registers as usize];
        let mut pending_borrows = Vec::new();
        for op in &body.code {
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
        let params = body.param_count();
        for (pc, op) in body.code.iter_mut().enumerate() {
            #[cfg(debug_assertions)]
            let before = *op;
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
                Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path,
                            },
                        mode: OperandMode::Copy,
                    },
                ) if path != 0
                    && src >= params
                    && !borrowed_values[src as usize]
                    && !live[src as usize]
                    && !cells.contains(&src)
                    && !cleanup_slots.contains(&src)
                    && !unwound.contains(&src)
                    && !borrowed_roots.contains(&src) =>
                {
                    Op::Load(
                        dst,
                        Operand {
                            place: Place {
                                root: Root::Local(src),
                                path,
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
            #[cfg(debug_assertions)]
            assert!(
                invariants::rewrite(before, *op),
                "ownership strengthening relation"
            );
        }

        // The rewrites preserve liveness: a moving load's added definition is also a use.
        borrow_projection_bases(body, paths, captures, cleanups, writebacks, &live_out);
        insert_releases(body, paths, captures, cleanups, writebacks, &unwound);
    }
}

#[cfg(test)]
mod tests;
