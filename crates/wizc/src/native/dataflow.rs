mod kills;

pub(super) use kills::kills;

use crate::check::world::Builtin;
use crate::vm::Program;
use crate::vm::code::{
    Body, Callee, CaptureSrc, Mode as OperandMode, Op, Place, Proj, Reg, Root, binary, constant,
    local_operand, operand, unary,
};

use super::registers::is_builtin;
use kills::each_kill;

/// States at block entries only; `replay` recomputes the states inside a block.
pub(super) struct Fixpoint<D> {
    pub(super) leader: Vec<bool>,
    /// The state before each block's first instruction; `None` inside a block and where pc 0 cannot reach.
    pub(super) entries: Vec<Option<D>>,
    #[cfg(test)]
    pub(super) sweeps: usize,
}

impl<D: Clone> Fixpoint<D> {
    /// Visits every instruction pc 0 reaches, in order, with the state before it.
    pub(super) fn replay(
        &self,
        mut transfer: impl FnMut(usize, usize, &D) -> D,
        mut visit: impl FnMut(usize, &D),
    ) {
        for (start, entry) in self.entries.iter().enumerate() {
            let Some(entry) = entry else {
                continue;
            };
            let mut state = entry.clone();
            let mut pc = start;
            loop {
                visit(pc, &state);
                if self.leader.get(pc + 1) != Some(&false) {
                    break;
                }
                state = transfer(pc, pc + 1, &state);
                pc += 1;
            }
        }
    }

    /// The state before every instruction; `None` where pc 0 cannot reach.
    pub(super) fn states(&self, transfer: impl FnMut(usize, usize, &D) -> D) -> Vec<Option<D>> {
        let mut states = vec![None; self.entries.len()];
        self.replay(transfer, |pc, state| states[pc] = Some(state.clone()));
        states
    }
}

/// The one write reaching `before`, only when it produces `reg`; a consumed register has no producer.
pub(super) fn unique_reaching_assignment(
    body: &Body,
    program: &Program,
    before: usize,
    reg: Reg,
) -> Option<(usize, Op)> {
    if entry_reaches_without_write(body, program, before, reg) {
        return None;
    }
    let writes = reaching_writes(body, program, before, reg);
    let [(pc, op)] = writes.as_slice() else {
        return None;
    };
    (op.assigned_reg() == Some(reg)).then_some((*pc, *op))
}

pub(super) fn entry_reaches_without_write(
    body: &Body,
    program: &Program,
    before: usize,
    reg: Reg,
) -> bool {
    reaches_without(body, 0, before, &|op| writes(op, program, reg))
}

/// Every write of `reg`, producer or not, with a path to `before` that writes it no further.
pub(super) fn reaching_writes(
    body: &Body,
    program: &Program,
    before: usize,
    reg: Reg,
) -> Vec<(usize, Op)> {
    reaching(body, before, &|op| writes(op, program, reg))
}

pub(super) fn owning_registers(body: &Body, program: &Program) -> Vec<Vec<bool>> {
    let registers = body.registers as usize;
    let mut entry = vec![false; registers];
    for (slot, scalar) in entry
        .iter_mut()
        .zip(&body.scalar)
        .take(body.param_count() as usize)
    {
        *slot = !*scalar;
    }
    for &reg in &body.cells {
        entry[reg as usize] = true;
    }
    let step = |pc: usize, _: usize, input: &Vec<bool>| {
        preserved_after(body, program, body.code[pc], input)
    };
    let fixpoint = forward(body, entry, step, |_, _, current, incoming| {
        let mut changed = false;
        for (slot, incoming) in current.iter_mut().zip(incoming) {
            changed |= *incoming && !*slot;
            *slot |= *incoming;
        }
        changed
    });
    let mut states: Vec<Vec<bool>> = fixpoint
        .states(step)
        .into_iter()
        .map(|state| state.unwrap_or_else(|| vec![false; registers]))
        .collect();
    for state in &mut states {
        for &reg in &body.cells {
            state[reg as usize] = true;
        }
    }
    states
}

/// Parameters and assignments, less what an instruction consumes.
pub(super) fn initialized_registers(body: &Body, program: &Program) -> Vec<Option<Vec<bool>>> {
    let mut entry = vec![false; body.registers as usize];
    entry[..body.param_count() as usize].fill(true);
    let transfer = |pc: usize, _: usize, input: &Vec<bool>| {
        let op = body.code[pc];
        let mut output = input.clone();
        for reg in kills(op, program) {
            output[reg as usize] = false;
        }
        if let Some(dst) = op.assigned_reg() {
            output[dst as usize] = true;
        }
        if let Op::Call(_, _, _, _, writebacks) = op {
            for writeback in &program.writebacks[writebacks as usize] {
                if let Root::Local(root) = writeback.source.place.root {
                    output[root as usize] = true;
                }
            }
        }
        output
    };
    let join = |_: usize, _: bool, current: &mut Vec<bool>, incoming: &Vec<bool>| {
        let mut changed = false;
        for (current, incoming) in current.iter_mut().zip(incoming) {
            changed |= *current && !*incoming;
            *current &= *incoming;
        }
        changed
    };
    forward(body, entry, transfer, join).states(transfer)
}

/// A block's outgoing states are computed before any join, so its edge to itself reads the old state.
/// `join` learns whether its edge is retreating: its target does not come after its source in reverse
/// postorder. Every cycle has such an edge.
pub(super) fn forward<D: Clone + PartialEq>(
    body: &Body,
    entry: D,
    mut transfer: impl FnMut(usize, usize, &D) -> D,
    mut join: impl FnMut(usize, bool, &mut D, &D) -> bool,
) -> Fixpoint<D> {
    let len = body.code.len();
    let mut fixpoint = Fixpoint {
        leader: leaders(body),
        entries: vec![None; len],
        #[cfg(test)]
        sweeps: 0,
    };
    if len == 0 {
        return fixpoint;
    }
    let order = reverse_postorder(body);
    let mut position = vec![usize::MAX; len];
    for (index, &pc) in order.iter().enumerate() {
        position[pc] = index;
    }
    fixpoint.entries[0] = Some(entry);
    let mut pending = vec![false; len];
    pending[0] = true;
    let mut again = true;
    while again {
        again = false;
        #[cfg(test)]
        {
            fixpoint.sweeps += 1;
        }
        for &start in &order {
            if !std::mem::replace(&mut pending[start], false) {
                continue;
            }
            let mut state = fixpoint.entries[start]
                .clone()
                .expect("a pending block has an entry state");
            let mut last = start;
            while fixpoint.leader.get(last + 1) == Some(&false) {
                state = transfer(last, last + 1, &state);
                last += 1;
            }
            let outgoing: Vec<_> = op_successors(body, last)
                .into_iter()
                .filter(|successor| *successor < len)
                .map(|successor| (successor, transfer(last, successor, &state)))
                .collect();
            for (successor, incoming) in outgoing {
                let retreating = position[successor] <= position[last];
                let slot = &mut fixpoint.entries[successor];
                let changed = join_entry(slot, incoming, |current, incoming| {
                    join(successor, retreating, current, incoming)
                });
                if changed {
                    pending[successor] = true;
                    again |= retreating;
                }
            }
        }
    }
    #[cfg(debug_assertions)]
    assert!(
        super::invariants::is_dataflow_sound(body, &fixpoint.leader, &fixpoint.entries),
        "native dataflow block coverage"
    );
    fixpoint
}

/// No wildcard arm, so a new opcode must say where control goes.
pub(super) fn op_successors(body: &Body, pc: usize) -> Vec<usize> {
    match body.code[pc] {
        Op::Jump(target) | Op::IncrementInt(_, target) => vec![target as usize],
        Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target) | Op::JumpIfIntGe(_, _, target) => {
            vec![pc + 1, target as usize]
        }
        Op::Return(_) | Op::Panic(_) | Op::Unreachable => Vec::new(),
        #[expect(
            clippy::unnested_or_patterns,
            reason = "the vm::code pattern macros expand to or-patterns; expanding them here would repeat their lists"
        )]
        constant!(_)
        | Op::Assign(..)
        | Op::Release(..)
        | Op::ConstRef(..)
        | Op::Load(..)
        | Op::Store(..)
        | binary!(_, _, _)
        | unary!(_, _)
        | Op::Cleanup(..)
        | Op::List(..)
        | Op::Tuple(..)
        | Op::MapLit(..)
        | Op::Closure(..)
        | Op::ReadPath(..)
        | Op::WritePath(..)
        | Op::TupleWrite(..)
        | Op::CheckPlace(..)
        | Op::Decompose(..)
        | Op::Call(..)
        | Op::CallDefault(..)
        | Op::Concat(..)
        | Op::Format(..)
        | Op::IsVariant(..)
        | Op::Some(..)
        | Op::IterLen(..)
        | Op::IterAdvance(..)
        | Op::IterElem(..)
        | Op::Spawn(..)
        | Op::Supervise(..)
        | Op::ScopeEnter
        | Op::ScopeExit => vec![pc + 1],
    }
}

pub(super) fn abnormal_cleanup_publication(
    body: &Body,
    program: &Program,
    owners: &[Vec<bool>],
    initialized: &[Option<Vec<bool>>],
) -> Result<Vec<Vec<bool>>, String> {
    let mut publication = owners.to_vec();
    for (pc, state) in initialized.iter().enumerate() {
        let Some(state) = state else { continue };
        let plan = body
            .unwind
            .get(pc)
            .and_then(|&plan| program.cleanups.get(plan as usize))
            .ok_or_else(|| format!("instruction {pc} has no declared unwind plan"))?;
        for vacancy in &plan.vacancies {
            let path = program
                .paths
                .get(vacancy.path as usize)
                .ok_or_else(|| format!("instruction {pc} has no declared vacancy path"))?;
            for projection in path {
                let reg = match *projection {
                    Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => reg as usize,
                    Proj::Field(_) => continue,
                };
                if state.get(reg) != Some(&true) {
                    return Err(format!(
                        "instruction {pc} vacancy operand {reg} is not initialized"
                    ));
                }
                publication[pc][reg] = true;
            }
        }
    }
    Ok(publication)
}

fn writes(op: Op, program: &Program, reg: Reg) -> bool {
    let mut written = false;
    each_kill(op, program, |killed| written |= killed == reg);
    written
}

fn reaches_without(body: &Body, from: usize, target: usize, blocks: &dyn Fn(Op) -> bool) -> bool {
    let mut seen = vec![false; body.code.len()];
    let mut work = vec![from];
    while let Some(pc) = work.pop() {
        if pc == target {
            return true;
        }
        if pc >= body.code.len() || std::mem::replace(&mut seen[pc], true) {
            continue;
        }
        if blocks(body.code[pc]) {
            continue;
        }
        work.extend(op_successors(body, pc));
    }
    false
}

fn reaching(body: &Body, before: usize, blocks: &dyn Fn(Op) -> bool) -> Vec<(usize, Op)> {
    body.code
        .iter()
        .copied()
        .enumerate()
        .filter(|(pc, op)| {
            blocks(*op)
                && op_successors(body, *pc)
                    .into_iter()
                    .any(|successor| reaches_without(body, successor, before, blocks))
        })
        .collect()
}

fn preserved_after(body: &Body, program: &Program, op: Op, input: &[bool]) -> Vec<bool> {
    let result = op
        .assigned_reg()
        .map(|dst| (dst, assignment_owns(body, op, dst, input)));
    let mut state = input.to_vec();
    release_consumed(body, program, op, &mut state);
    if let Some((dst, owned)) = result {
        state[dst as usize] = owned;
    }
    state
}

/// Whether each instruction starts a block: pc 0, a jump target, or after one that does more than fall through.
fn leaders(body: &Body) -> Vec<bool> {
    let len = body.code.len();
    let mut leader = vec![false; len];
    if let Some(first) = leader.first_mut() {
        *first = true;
    }
    for pc in 0..len {
        let successors = op_successors(body, pc);
        if successors != [pc + 1] {
            for successor in successors.into_iter().chain([pc + 1]) {
                if let Some(slot) = leader.get_mut(successor) {
                    *slot = true;
                }
            }
        }
    }
    leader
}

fn reverse_postorder(body: &Body) -> Vec<usize> {
    let len = body.code.len();
    let mut order = Vec::with_capacity(len);
    if len == 0 {
        return order;
    }
    let mut seen = vec![false; len];
    seen[0] = true;
    let mut stack = vec![(0, op_successors(body, 0).into_iter())];
    while let Some((pc, successors)) = stack.last_mut() {
        let Some(next) = successors.next() else {
            order.push(*pc);
            stack.pop();
            continue;
        };
        if next < len && !seen[next] {
            seen[next] = true;
            stack.push((next, op_successors(body, next).into_iter()));
        }
    }
    order.reverse();
    order
}

fn join_entry<D: Clone + PartialEq>(
    slot: &mut Option<D>,
    incoming: D,
    join: impl FnOnce(&mut D, &D) -> bool,
) -> bool {
    let Some(current) = slot else {
        *slot = Some(incoming);
        return true;
    };
    #[cfg(debug_assertions)]
    let before = current.clone();
    let changed = join(current, &incoming);
    #[cfg(debug_assertions)]
    assert!(
        changed == (*current != before),
        "native join reports its actual change"
    );
    changed
}

fn assignment_owns(body: &Body, op: Op, dst: Reg, input: &[bool]) -> bool {
    match op {
        #[expect(
            clippy::unnested_or_patterns,
            reason = "the vm::code pattern macros expand to or-patterns; expanding them here would repeat their lists"
        )]
        Op::Int(..)
        | Op::Float(..)
        | Op::Bool(..)
        | Op::Unit(..)
        | binary!(_, _, _)
        | unary!(_, _)
        | Op::IncrementInt(..)
        | Op::IterLen(..)
        | Op::Load(_, operand!(_, 0, OperandMode::Borrow)) => false,
        Op::Assign(_, local_operand!(src, OperandMode::Copy | OperandMode::Move))
        | Op::Load(_, local_operand!(src, OperandMode::Copy | OperandMode::Move))
        | Op::Store(_, local_operand!(src, OperandMode::Copy | OperandMode::Move)) => {
            input[src as usize]
        }
        _ => !body.scalar[dst as usize],
    }
}

fn release_consumed(body: &Body, program: &Program, op: Op, state: &mut [bool]) {
    match op {
        Op::Assign(_, local_operand!(src, OperandMode::Move))
        | Op::Load(_, local_operand!(src, OperandMode::Move))
        | Op::Store(_, local_operand!(src, OperandMode::Move))
        | Op::Release(src)
        | Op::Spawn(_, src)
        | Op::Supervise(_, src, _)
        | Op::Some(_, local_operand!(src, OperandMode::Move))
        | Op::WritePath(Place { root: _, path: _ }, local_operand!(src, OperandMode::Move)) => {
            state[src as usize] = false;
        }
        Op::List(_, start, count) | Op::Tuple(_, start, count) => {
            for reg in start..start + count {
                state[reg as usize] = false;
            }
        }
        Op::MapLit(_, start, pairs, _) => {
            for reg in start..start + pairs * 2 {
                state[reg as usize] = false;
            }
        }
        Op::Closure(_, _, captures) => {
            for source in &program.captures[captures as usize] {
                if let CaptureSrc::Snapshot(local_operand!(reg, OperandMode::Move)) = *source {
                    state[reg as usize] = false;
                }
            }
        }
        Op::Call(_, Callee::Builtin(id), _, 1, 0) if is_builtin(program, id, Builtin::TaskJoin) => {
        }
        Op::Call(_, _, start, count, writebacks) => {
            for reg in start..start + count {
                state[reg as usize] = false;
            }
            for writeback in &program.writebacks[writebacks as usize] {
                if let Root::Local(root) = writeback.source.place.root {
                    state[root as usize] = !body.scalar[root as usize];
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
pub(super) mod test_support;

#[cfg(test)]
mod tests;
