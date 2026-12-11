use wizir::code::Program;
use wizir::code::{
    Body, BodyId, Callee, Mode as OperandMode, Op, OwnershipClass, ParamMode, Reg, local_operand,
    local_place,
};

use super::dataflow::op_successors;
use super::eligibility::path_is_empty;

pub(super) fn native_cycle_entries(body: &Body, native: &[bool]) -> Vec<bool> {
    let cycles = components(body, |pc| native[pc]).cycle_members();
    let mut entries = vec![false; native.len()];
    for pc in (0..native.len()).filter(|&pc| native[pc]) {
        for successor in op_successors(body, pc) {
            if successor <= pc && cycles.get(successor) == Some(&true) {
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
            reachable[pc] && native[pc] && pc >= capture_prefix && !setup_op(body, program, *op)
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
    components(body, |_| true).cycle_members()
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

/// The strongly connected component of every instruction (Tarjan).
pub(super) fn loop_regions(body: &Body) -> Vec<usize> {
    components(body, |_| true).by_instruction
}

struct Components {
    by_instruction: Vec<usize>,
    cyclic: Vec<bool>,
}

impl Components {
    fn cycle_members(&self) -> Vec<bool> {
        self.by_instruction
            .iter()
            .map(|&region| self.cyclic.get(region) == Some(&true))
            .collect()
    }
}

fn components(body: &Body, included: impl Fn(usize) -> bool) -> Components {
    let len = body.code.len();
    let mut order = vec![usize::MAX; len];
    let mut low = vec![0; len];
    let mut regions = vec![usize::MAX; len];
    let mut open = Vec::new();
    let mut visited = 0;
    let mut cyclic = Vec::new();
    for root in 0..len {
        if order[root] != usize::MAX || !included(root) {
            continue;
        }
        order[root] = visited;
        low[root] = visited;
        visited += 1;
        open.push(root);
        let mut work = vec![(root, op_successors(body, root).into_iter(), false)];
        while let Some((pc, successors, self_edge)) = work.last_mut() {
            let pc = *pc;
            if let Some(next) = successors.next() {
                if next >= len || !included(next) {
                    continue;
                }
                *self_edge |= next == pc;
                if order[next] == usize::MAX {
                    order[next] = visited;
                    low[next] = visited;
                    visited += 1;
                    open.push(next);
                    work.push((next, op_successors(body, next).into_iter(), false));
                } else if regions[next] == usize::MAX {
                    low[pc] = low[pc].min(order[next]);
                }
                continue;
            }
            let self_edge = *self_edge;
            work.pop();
            if let Some((parent, ..)) = work.last() {
                low[*parent] = low[*parent].min(low[pc]);
            }
            if low[pc] == order[pc] {
                let region = cyclic.len();
                cyclic.push(self_edge || open.last() != Some(&pc));
                while let Some(member) = open.pop() {
                    regions[member] = region;
                    if member == pc {
                        break;
                    }
                }
            }
        }
    }
    Components {
        by_instruction: regions,
        cyclic,
    }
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

fn setup_op(body: &Body, program: &Program, op: Op) -> bool {
    match op {
        Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), start, count, 0) => {
            call_only_stages(body, program, callee, start, count)
        }
        Op::Int(..)
        | Op::Float(..)
        | Op::Bool(..)
        | Op::Unit(..)
        | Op::Release(..)
        | Op::Jump(..)
        | Op::BackEdge(..)
        | Op::Return(..) => true,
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
        .filter_map(|op| match *op {
            Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, _) => {
                program.callee_body(callee)
            }
            _ => None,
        })
        .collect()
}

fn call_only_stages(
    body: &Body,
    program: &Program,
    callee: Callee,
    start: Reg,
    count: u32,
) -> bool {
    let Some(params) = program.call_params(callee) else {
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
