#[cfg(not(target_family = "wasm"))]
use crate::code::Program;
use crate::code::{Access, Body, Effects, Op, ParamMode, Reg, Root, Tables};
use crate::verify;

use super::{block_heads, block_range, forward_blocks};

/// The registers an instruction reads, and those whose value it may change.
pub(super) struct Flow {
    pub(super) uses: Vec<Reg>,
    pub(super) defs: Vec<Reg>,
}

pub(super) fn body_flows(body: &Body, tables: Tables<'_>) -> Vec<Flow> {
    body.code.iter().map(|&op| flow(body, op, tables)).collect()
}

pub(super) fn root_local(root: Root) -> Option<Reg> {
    match root {
        Root::Local(reg) => Some(reg),
        Root::Capture(_) => None,
    }
}

/// Each instruction's flow with its abnormal-exit plan's reads as uses: a register a plan hands on
/// lives until that plan can no longer run.
pub(super) fn plan_flows(body: &Body, tables: Tables<'_>) -> Vec<Flow> {
    body.code
        .iter()
        .enumerate()
        .map(|(pc, &op)| {
            let mut flow = flow(body, op, tables);
            for reg in Effects::of_plan(tables, body.unwind[pc]).uses() {
                if !flow.uses.contains(&reg) {
                    flow.uses.push(reg);
                }
            }
            flow
        })
        .collect()
}

/// Per instruction, the registers its unwind plan names and, for a call, the plans it runs when a
/// write back fails.
pub(super) fn plan_named(body: &Body, tables: Tables<'_>) -> Vec<Vec<Reg>> {
    body.code
        .iter()
        .zip(&body.unwind)
        .map(|(&op, &unwind)| {
            let returns = match op {
                Op::Call(_, _, _, _, writebacks) => tables.writebacks[writebacks as usize]
                    .iter()
                    .map(|entry| entry.return_plan)
                    .collect(),
                _ => Vec::new(),
            };
            let mut named: Vec<Reg> = std::iter::once(unwind)
                .chain(returns)
                .flat_map(|plan| Effects::of_plan(tables, plan).uses().collect::<Vec<_>>())
                .collect();
            named.sort_unstable();
            named.dedup();
            named
        })
        .collect()
}

/// Per instruction, before and after it, the registers holding a value that one of `named` names
/// at some point between the write that gives the value and the instruction that ends it. A
/// trapping instruction hands that value to its plan, however dead normal flow makes it look; an
/// earlier or later value of the same register is an ordinary one.
pub(super) struct PlanOwned {
    registers: Vec<Reg>,
    before: Vec<Vec<bool>>,
    after: Vec<Vec<bool>>,
}

impl PlanOwned {
    pub(super) fn of(body: &Body, tables: Tables<'_>, named: &[Vec<Reg>]) -> Self {
        let mut registers: Vec<Reg> = named.iter().flatten().copied().collect();
        registers.sort_unstable();
        registers.dedup();
        if registers.is_empty() {
            return Self {
                registers,
                before: Vec::new(),
                after: Vec::new(),
            };
        }
        let index = |reg: Reg| registers.binary_search(&reg).ok().map(|at| at as Reg);
        let flows: Vec<Flow> = body
            .code
            .iter()
            .zip(named)
            .map(|(&op, named)| Flow {
                uses: named.iter().filter_map(|&reg| index(reg)).collect(),
                defs: op
                    .effects(tables)
                    .accesses
                    .into_iter()
                    .filter(|&(_, access)| access.changes() && !matches!(access, Access::Update(_)))
                    .filter_map(|(reg, _)| index(reg))
                    .collect(),
            })
            .collect();
        let (mut before, mut after) = solve_liveness(&body.code, &flows, registers.len());
        let step = |flow: &Flow, named: &mut Vec<bool>| {
            for &at in &flow.uses {
                named[at as usize] = true;
            }
            for &at in &flow.defs {
                named[at as usize] = false;
            }
        };
        let starts = block_heads(body);
        let entries = forward_blocks(
            &body.code,
            &starts,
            vec![false; registers.len()],
            |_, pcs, named: &mut Vec<bool>| {
                for pc in pcs {
                    step(&flows[pc], named);
                }
            },
            |previous, incoming| {
                let mut changed = false;
                for (held, &arriving) in previous.iter_mut().zip(incoming) {
                    changed |= arriving && !*held;
                    *held |= arriving;
                }
                changed
            },
        );
        for (block, entry) in entries.into_iter().enumerate() {
            let Some(mut named) = entry else { continue };
            for pc in block_range(&starts, block, body.code.len()) {
                union(&mut before[pc], &named);
                step(&flows[pc], &mut named);
                union(&mut after[pc], &named);
            }
        }
        Self {
            registers,
            before,
            after,
        }
    }

    pub(super) fn names(&self, reg: Reg) -> bool {
        self.registers.binary_search(&reg).is_ok()
    }

    pub(super) fn before(&self, pc: usize, reg: Reg) -> bool {
        self.held(&self.before, pc, reg)
    }

    pub(super) fn after(&self, pc: usize, reg: Reg) -> bool {
        self.held(&self.after, pc, reg)
    }

    fn held(&self, states: &[Vec<bool>], pc: usize, reg: Reg) -> bool {
        self.registers
            .binary_search(&reg)
            .is_ok_and(|at| states[pc][at])
    }
}

#[cfg(not(target_family = "wasm"))]
pub fn live_in(program: &Program, body: &Body) -> Vec<Vec<bool>> {
    let flows = plan_flows(body, program.tables());
    solve_liveness(&body.code, &flows, body.registers as usize).0
}

pub(super) fn solve_liveness(
    code: &[Op],
    flows: &[Flow],
    registers: usize,
) -> (Vec<Vec<bool>>, Vec<Vec<bool>>) {
    let mut live_in = vec![vec![false; registers]; code.len()];
    let mut live_out = live_in.clone();

    loop {
        let mut changed = false;
        for pc in (0..code.len()).rev() {
            let mut live_after = vec![false; registers];
            for successor in verify::successors(code[pc], pc + 1).into_iter().flatten() {
                if successor < code.len() {
                    union(&mut live_after, &live_in[successor]);
                }
            }

            let mut live_before = live_after.clone();
            for &reg in &flows[pc].defs {
                live_before[reg as usize] = false;
            }
            for &reg in &flows[pc].uses {
                live_before[reg as usize] = true;
            }

            if live_out[pc] != live_after {
                live_out[pc] = live_after;
                changed = true;
            }
            if live_in[pc] != live_before {
                live_in[pc] = live_before;
                changed = true;
            }
        }
        if !changed {
            return (live_in, live_out);
        }
    }
}

fn flow(body: &Body, op: Op, tables: Tables<'_>) -> Flow {
    let effects = op.effects(tables);
    let mut uses: Vec<_> = effects.uses().collect();
    // A normal return delivers every inout parameter as well as the explicit
    // result. Its final store is observable even if the callee never reads it.
    if let Op::Return(result) = op {
        for (slot, param) in body.params.iter().enumerate() {
            let reg = slot as Reg;
            if param.mode == ParamMode::Inout && reg != result {
                uses.push(reg);
            }
        }
    }
    Flow {
        uses,
        defs: effects.changes().collect(),
    }
}

fn union(into: &mut [bool], from: &[bool]) {
    for (into, from) in into.iter_mut().zip(from) {
        *into |= *from;
    }
}
