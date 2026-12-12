#[cfg(not(target_family = "wasm"))]
use crate::code::Program;
use crate::code::{Body, Effects, Op, ParamMode, Reg, Root, Tables};
use crate::verify;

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
    if matches!(op, Op::Return(_)) {
        for (slot, param) in body.params.iter().enumerate() {
            let reg = slot as Reg;
            if param.mode == ParamMode::Inout && !uses.contains(&reg) {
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
