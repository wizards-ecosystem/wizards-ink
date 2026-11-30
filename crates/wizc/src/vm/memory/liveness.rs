#[cfg(not(target_family = "wasm"))]
use crate::vm::code::Program;
use crate::vm::code::{
    Body, Callee, CaptureSrc, Mode as OperandMode, Op, Operand, Place, Proj, Reg, Root, binary,
    constant, local_operand, operand, unary,
};
use crate::vm::verify;

use super::Tables;

#[derive(Default)]
pub(super) struct Flow {
    pub(super) uses: Vec<Reg>,
    pub(super) defs: Vec<Reg>,
}

impl Flow {
    fn read(&mut self, reg: Reg) {
        push_once(&mut self.uses, reg);
    }

    fn read_root(&mut self, root: Root) {
        push_root(&mut self.uses, root);
    }

    fn read_path(&mut self, path: &[Proj]) {
        push_path(&mut self.uses, path);
    }

    fn read_range(&mut self, start: Reg, count: u32) {
        for reg in start..start + count {
            self.read(reg);
        }
    }

    fn define(&mut self, reg: Reg) {
        push_once(&mut self.defs, reg);
    }

    fn define_root(&mut self, root: Root) {
        push_root(&mut self.defs, root);
    }
}

pub(super) fn body_flows(body: &Body, tables: Tables<'_>) -> Vec<Flow> {
    body.code.iter().map(|op| flow(op, tables)).collect()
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
    let tables = Tables::of(program);
    let flows: Vec<_> = body
        .code
        .iter()
        .enumerate()
        .map(|(pc, op)| {
            let mut flow = flow(op, tables);
            for drop in &program.cleanups[body.unwind[pc] as usize].entries {
                flow.read(drop.slot);
            }
            for vacancy in &program.cleanups[body.unwind[pc] as usize].vacancies {
                flow.read_root(vacancy.root);
                flow.read_path(&program.paths[vacancy.path as usize]);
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

#[expect(clippy::too_many_lines, reason = "one arm per bytecode instruction")]
#[expect(
    clippy::unnested_or_patterns,
    reason = "an instruction family macro sits beside single instructions"
)]
fn flow(op: &Op, tables: Tables<'_>) -> Flow {
    let mut flow = Flow::default();
    match *op {
        constant!(dst) | Op::ConstRef(dst, _) | Op::CallDefault(dst, _) => flow.define(dst),

        Op::Release(reg) | Op::IncrementInt(reg, _) => {
            flow.read(reg);
            flow.define(reg);
        }

        Op::Decompose(dst, operand!(root, 0, _), _) => {
            flow.read_root(root);
            flow.define_root(root);
            flow.define(dst);
        }

        Op::Load(dst, operand!(root, path, mode)) => {
            flow.read_root(root);
            if path != 0 {
                flow.read_path(&tables.paths[path as usize]);
            } else if mode == OperandMode::Move {
                flow.define_root(root);
            }
            flow.define(dst);
        }

        Op::Assign(dst, source) | Op::Some(dst, source) => {
            flow.read(whole_local(source));
            flow.define(dst);
        }

        unary!(dst, src)
        | Op::Format(dst, src, _)
        | Op::IterLen(dst, src)
        | Op::IsVariant(dst, src, _, _)
        | Op::Spawn(dst, src) => {
            flow.read(src);
            flow.define(dst);
        }

        Op::Supervise(dst, closure, policy) => {
            flow.read(closure);
            if let Some(policy) = policy {
                flow.read(policy);
            }
            flow.define(dst);
        }

        // The cursor is read and written in place.
        Op::IterAdvance(dst, src) => {
            flow.read(src);
            flow.read(dst);
            flow.define(dst);
        }

        Op::Store(Place { root, path: 0 }, source) => {
            flow.read(whole_local(source));
            flow.define_root(root);
        }

        binary!(dst, left, right) => {
            flow.read(left);
            flow.read(right);
            flow.define(dst);
        }

        Op::Jump(_) | Op::BackEdge(_) | Op::ScopeEnter | Op::ScopeExit | Op::Unreachable => {}
        Op::JumpIfIntGe(left, right, _) => {
            flow.read(left);
            flow.read(right);
        }
        Op::JumpIfFalse(reg, _) | Op::JumpIfTrue(reg, _) | Op::Return(reg) | Op::Panic(reg) => {
            flow.read(reg);
        }
        Op::Cleanup(scratch, cleanup) => {
            flow.define(scratch);
            for drop in &tables.cleanups[cleanup as usize].entries {
                flow.read(drop.slot);
            }
        }

        Op::List(dst, start, count)
        | Op::Tuple(dst, start, count)
        | Op::Concat(dst, start, count) => {
            flow.read_range(start, count);
            flow.define(dst);
        }
        Op::MapLit(dst, start, pairs, _) => {
            flow.read_range(start, pairs * 2);
            flow.define(dst);
        }
        Op::Closure(dst, _, capture) => {
            for source in &tables.captures[capture as usize] {
                if let Some(reg) = captured_local(source) {
                    flow.read(reg);
                }
            }
            flow.define(dst);
        }

        Op::ReadPath(dst, local_operand!(src, path, OperandMode::Copy | OperandMode::Move)) => {
            flow.read(src);
            flow.read_path(&tables.paths[path as usize]);
            flow.define(dst);
        }
        Op::WritePath(Place { root, path }, source) => {
            flow.read_root(root);
            flow.read_path(&tables.paths[path as usize]);
            flow.read(whole_local(source));
            flow.define_root(root);
        }
        Op::TupleWrite(root, path, source, source_path, _) => {
            let path = &tables.paths[path as usize];
            if !path.is_empty() {
                flow.read_root(root);
            }
            flow.read_path(path);
            flow.read(source);
            flow.read_path(&tables.paths[source_path as usize]);
            flow.define_root(root);
            flow.define(source);
        }
        Op::CheckPlace(root, path) => {
            flow.read_root(root);
            flow.read_path(&tables.paths[path as usize]);
        }

        Op::Call(dst, callee, start, count, writebacks) => {
            read_call(&mut flow, tables, callee, (start, count), writebacks);
            flow.define(dst);
        }

        Op::IterElem(dst, source, cursor) => {
            flow.read(whole_local(source));
            flow.read(cursor);
            flow.define(dst);
        }
        Op::Store(..) | Op::Decompose(..) | Op::ReadPath(..) => {
            unreachable!("verified operand domain")
        }
    }
    flow
}

fn union(into: &mut [bool], from: &[bool]) {
    for (into, from) in into.iter_mut().zip(from) {
        *into |= *from;
    }
}

fn whole_local(operand: Operand) -> Reg {
    match operand {
        local_operand!(src, OperandMode::Copy | OperandMode::Move) => src,
        _ => unreachable!("verified operand domain"),
    }
}

fn captured_local(source: &CaptureSrc) -> Option<Reg> {
    match *source {
        CaptureSrc::Shared(root) | CaptureSrc::Boxed(root) => root_local(root),
        CaptureSrc::Snapshot(operand!(root, 0, OperandMode::Copy | OperandMode::Move)) => {
            root_local(root)
        }
        CaptureSrc::Snapshot(_) => unreachable!("verified snapshot operand"),
    }
}

fn read_call(
    flow: &mut Flow,
    tables: Tables<'_>,
    callee: Callee,
    (start, count): (Reg, u32),
    writebacks: u32,
) {
    if let Callee::Value(reg) | Callee::Bound(reg, _) = callee {
        flow.read(reg);
    }
    let writebacks = &tables.writebacks[writebacks as usize];
    for param in 0..count {
        if !writebacks.iter().any(|writeback| writeback.param == param) {
            flow.read(start + param);
        }
    }
    for writeback in writebacks {
        if let Some(reg) = root_local(writeback.source.place.root) {
            flow.read(reg);
            flow.define(reg);
        }
        flow.read_path(&tables.paths[writeback.source.place.path as usize]);
    }
}
