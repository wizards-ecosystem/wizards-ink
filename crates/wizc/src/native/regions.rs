use crate::vm::Program;
use crate::vm::code::{
    Body, BodyId, Callee, Mode as OperandMode, Op, OwnershipClass, ParamMode, Reg,
};

use super::dataflow::{
    kills, local_operand, local_place, op_successors, unique_reaching_assignment,
};
use super::eligibility::path_is_empty;

pub(super) fn native_cycle_entries(body: &Body, supported: &[bool]) -> Vec<bool> {
    let cycle: Vec<_> = (0..supported.len())
        .map(|start| {
            supported[start] && on_cycle(body, start, |pc| supported.get(pc) == Some(&true))
        })
        .collect();
    let mut entries = vec![false; supported.len()];
    for (pc, &is_supported) in supported.iter().enumerate() {
        if !is_supported {
            continue;
        }
        for successor in op_successors(body, pc) {
            if successor <= pc && cycle.get(successor) == Some(&true) {
                entries[successor] = true;
            }
        }
    }
    entries
}

pub(super) fn native_computation_entries(
    body: &Body,
    program: &Program,
    native: &[bool],
    capture_prefix: usize,
) -> Vec<bool> {
    let successors: Vec<_> = (0..body.code.len())
        .map(|pc| {
            op_successors(body, pc)
                .into_iter()
                .filter(|&successor| successor < body.code.len())
                .collect::<Vec<_>>()
        })
        .collect();
    let mut predecessors = vec![Vec::new(); body.code.len()];
    for (pc, successors) in successors.iter().enumerate() {
        for &successor in successors {
            predecessors[successor].push(pc);
        }
    }
    let reachable = reachable_instructions(&successors);
    let mut computation: Vec<_> = body
        .code
        .iter()
        .enumerate()
        .map(|(pc, op)| {
            reachable[pc]
                && native[pc]
                && pc >= capture_prefix
                && !staging_op(body, program, pc, *op)
        })
        .collect();
    let mut work: Vec<_> = (0..body.code.len()).filter(|pc| computation[*pc]).collect();
    while let Some(pc) = work.pop() {
        for &predecessor in &predecessors[pc] {
            if reachable[predecessor]
                && native[predecessor]
                && predecessor >= capture_prefix
                && !computation[predecessor]
            {
                computation[predecessor] = true;
                work.push(predecessor);
            }
        }
    }
    computation
        .iter()
        .enumerate()
        .map(|(pc, computation)| {
            *computation
                && (pc == capture_prefix
                    || predecessors[pc]
                        .iter()
                        .any(|predecessor| reachable[*predecessor] && !native[*predecessor]))
        })
        .collect()
}

pub(super) fn cyclic_instructions(body: &Body) -> Vec<bool> {
    (0..body.code.len())
        .map(|start| on_cycle(body, start, |pc| pc < body.code.len()))
        .collect()
}

pub(super) fn function_recurses(program: &Program, start: BodyId) -> bool {
    let mut seen = vec![false; program.bodies.len()];
    let mut work = function_callees(program, start);
    while let Some(body) = work.pop() {
        if body == start {
            return true;
        }
        let index = body.0 as usize;
        if index >= seen.len() || std::mem::replace(&mut seen[index], true) {
            continue;
        }
        work.extend(function_callees(program, body));
    }
    false
}

pub(super) fn guaranteed_tree_value(
    body: &Body,
    program: &Program,
    entries: &[bool],
    mut before: usize,
    mut reg: Reg,
) -> bool {
    for _ in 0..body.code.len() {
        let Some((pc, op)) = unique_reaching_assignment(body, program, before, reg) else {
            return false;
        };
        if entry_intervenes(body, program, entries, pc, before, reg) {
            return false;
        }
        match op {
            Op::VariantRef(..)
            | Op::Call(_, Callee::Struct(_) | Callee::Variant(_, _), _, _, 0) => return true,
            Op::Assign(_, local_operand!(src, OperandMode::Copy | OperandMode::Move)) => {
                before = pc;
                reg = src;
            }
            Op::Load(_, local_operand!(local, OperandMode::Copy | OperandMode::Move)) => {
                let Some((store_pc, store)) = unique_reaching_assignment(body, program, pc, local)
                else {
                    return false;
                };
                if entry_intervenes(body, program, entries, store_pc, pc, local) {
                    return false;
                }
                let Op::Store(
                    local_place!(_),
                    local_operand!(source, OperandMode::Copy | OperandMode::Move),
                ) = store
                else {
                    return false;
                };
                before = store_pc;
                reg = source;
            }
            _ => return false,
        }
    }
    false
}

/// The strongly connected component of every instruction (Tarjan).
pub(super) fn loop_regions(body: &Body) -> Vec<usize> {
    let len = body.code.len();
    let mut order = vec![usize::MAX; len];
    let mut low = vec![0; len];
    let mut regions = vec![usize::MAX; len];
    let mut open = Vec::new();
    let mut visited = 0;
    let mut count = 0;
    for root in 0..len {
        if order[root] != usize::MAX {
            continue;
        }
        order[root] = visited;
        low[root] = visited;
        visited += 1;
        open.push(root);
        let mut work = vec![(root, op_successors(body, root).into_iter())];
        while let Some((pc, successors)) = work.last_mut() {
            let pc = *pc;
            if let Some(next) = successors.next() {
                if next >= len {
                    continue;
                }
                if order[next] == usize::MAX {
                    order[next] = visited;
                    low[next] = visited;
                    visited += 1;
                    open.push(next);
                    work.push((next, op_successors(body, next).into_iter()));
                } else if regions[next] == usize::MAX {
                    low[pc] = low[pc].min(order[next]);
                }
                continue;
            }
            work.pop();
            if let Some((parent, _)) = work.last() {
                low[*parent] = low[*parent].min(low[pc]);
            }
            if low[pc] == order[pc] {
                while let Some(member) = open.pop() {
                    regions[member] = count;
                    if member == pc {
                        break;
                    }
                }
                count += 1;
            }
        }
    }
    regions
}

fn on_cycle(body: &Body, start: usize, passable: impl Fn(usize) -> bool) -> bool {
    let mut seen = vec![false; body.code.len()];
    let mut work = op_successors(body, start);
    while let Some(pc) = work.pop() {
        if pc == start {
            return true;
        }
        if !passable(pc) || std::mem::replace(&mut seen[pc], true) {
            continue;
        }
        work.extend(op_successors(body, pc));
    }
    false
}

fn reachable_instructions(successors: &[Vec<usize>]) -> Vec<bool> {
    let mut reachable = vec![false; successors.len()];
    let mut work = vec![0];
    while let Some(pc) = work.pop() {
        if std::mem::replace(&mut reachable[pc], true) {
            continue;
        }
        work.extend(&successors[pc]);
    }
    reachable
}

fn staging_op(body: &Body, program: &Program, pc: usize, op: Op) -> bool {
    match op {
        Op::Int(..)
        | Op::Float(..)
        | Op::Bool(..)
        | Op::Unit(..)
        | Op::Release(..)
        | Op::Jump(..)
        | Op::Return(..) => true,
        Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), start, count, 0) => {
            call_only_stages(body, program, pc, callee, start, count)
        }
        Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), _, _, _) => true,
        Op::Load(_, local_operand!(_, path, OperandMode::Borrow))
            if path_is_empty(program, path) =>
        {
            false
        }
        Op::Assign(_, local_operand!(_, path, _)) | Op::Load(_, local_operand!(_, path, _)) => {
            path_is_empty(program, path)
        }
        Op::Store(local_place!(_, destination), local_operand!(_, source, _)) => {
            path_is_empty(program, destination) && path_is_empty(program, source)
        }
        _ => false,
    }
}

fn function_callees(program: &Program, body: BodyId) -> Vec<BodyId> {
    let caller = program.body(body);
    caller
        .code
        .iter()
        .enumerate()
        .filter_map(|(pc, op)| match *op {
            Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, _) => {
                program.call_body(caller, pc, callee)
            }
            _ => None,
        })
        .collect()
}

/// Whether a path from `producer` to `before` keeping `reg` enters native code, which holds it as the VM passed it.
fn entry_intervenes(
    body: &Body,
    program: &Program,
    entries: &[bool],
    producer: usize,
    before: usize,
    reg: Reg,
) -> bool {
    let mut seen = vec![[false; 2]; body.code.len()];
    let mut work: Vec<_> = op_successors(body, producer)
        .into_iter()
        .map(|pc| (pc, false))
        .collect();
    while let Some((pc, entered)) = work.pop() {
        let Some(&entry) = entries.get(pc) else {
            continue;
        };
        let entered = entered || entry;
        if pc == before && entered {
            return true;
        }
        if std::mem::replace(&mut seen[pc][usize::from(entered)], true)
            || kills(body.code[pc], program).contains(&reg)
        {
            continue;
        }
        work.extend(
            op_successors(body, pc)
                .into_iter()
                .map(|next| (next, entered)),
        );
    }
    false
}

fn call_only_stages(
    body: &Body,
    program: &Program,
    pc: usize,
    callee: Callee,
    start: Reg,
    count: u32,
) -> bool {
    let params = match callee {
        Callee::Fn(_) => program
            .call_body(body, pc, callee)
            .map(|target| program.body(target).params.as_slice()),
        _ => program.call_params(callee),
    };
    let Some(params) = params else {
        return true;
    };
    if params.len() != count as usize {
        return true;
    }
    let mut counted = false;
    for (index, param) in params.iter().enumerate() {
        if param.mode == ParamMode::ByValue && param.ownership == OwnershipClass::Counted {
            counted = true;
            let source = u32::try_from(index)
                .ok()
                .and_then(|index| start.checked_add(index));
            if source.and_then(|source| body.params.get(source as usize)) != Some(param) {
                return true;
            }
        }
    }
    !counted
}
