#[cfg(not(target_family = "wasm"))]
use crate::vm::code::Program;
use crate::vm::code::{Body, Op, Proj, Reg, Root, Tables};
use crate::vm::verify;

/// The registers an instruction reads, and those whose value it may change.
pub(super) struct Flow {
    pub(super) uses: Vec<Reg>,
    pub(super) defs: Vec<Reg>,
}

pub(super) fn body_flows(body: &Body, tables: Tables<'_>) -> Vec<Flow> {
    body.code.iter().map(|&op| flow(op, tables)).collect()
}

pub(super) fn push_path(registers: &mut Vec<Reg>, path: &[Proj]) {
    for proj in path {
        match proj {
            Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => push_once(registers, *reg),
            Proj::Field(_) => {}
        }
    }
}

pub(super) fn push_root(registers: &mut Vec<Reg>, root: Root) {
    if let Some(reg) = root_local(root) {
        push_once(registers, reg);
    }
}

pub(super) fn root_local(root: Root) -> Option<Reg> {
    match root {
        Root::Local(reg) => Some(reg),
        Root::Capture(_) => None,
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn live_in(program: &Program, body: &Body) -> Vec<Vec<bool>> {
    let tables = program.tables();
    let flows: Vec<_> = body
        .code
        .iter()
        .enumerate()
        .map(|(pc, &op)| {
            let mut flow = flow(op, tables);
            for drop in &program.cleanups[body.unwind[pc] as usize].entries {
                push_once(&mut flow.uses, drop.slot);
            }
            for vacancy in &program.cleanups[body.unwind[pc] as usize].vacancies {
                push_root(&mut flow.uses, vacancy.root);
                push_path(&mut flow.uses, &program.paths[vacancy.path as usize]);
            }
            flow
        })
        .collect();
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

fn push_once(registers: &mut Vec<Reg>, reg: Reg) {
    if !registers.contains(&reg) {
        registers.push(reg);
    }
}

fn flow(op: Op, tables: Tables<'_>) -> Flow {
    let effects = op.effects(tables);
    Flow {
        uses: effects.uses().collect(),
        defs: effects.changes().collect(),
    }
}

fn union(into: &mut [bool], from: &[bool]) {
    for (into, from) in into.iter_mut().zip(from) {
        *into |= *from;
    }
}
