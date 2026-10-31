#[cfg(not(target_family = "wasm"))]
use crate::vm::code::Program;
use crate::vm::code::{
    Body, Callee, CaptureSrc, Mode as OperandMode, Op, Operand, Place, Proj, Reg, Root,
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
        use_root(&mut self.uses, root);
    }

    fn read_path(&mut self, path: &[Proj]) {
        use_path(&mut self.uses, path);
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
        use_root(&mut self.defs, root);
    }
}

pub(super) fn body_flows(body: &Body, tables: Tables<'_>) -> Vec<Flow> {
    body.code.iter().map(|op| flow(op, tables)).collect()
}

pub(super) fn use_path(registers: &mut Vec<Reg>, path: &[Proj]) {
    for proj in path {
        match proj {
            Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => push_once(registers, *reg),
            Proj::Field(_) => {}
        }
    }
}

pub(super) fn use_root(registers: &mut Vec<Reg>, root: Root) {
    if let Some(reg) = root_local(root) {
        push_once(registers, reg);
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

pub(super) fn flow(op: &Op, tables: Tables<'_>) -> Flow {
    let mut flow = Flow::default();
    match *op {
        Op::Int(dst, _)
        | Op::Float(dst, _)
        | Op::Number(dst, _)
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
        | Op::CallDefault(dst, _) => flow.define(dst),

        Op::Release(reg) | Op::IncrementInt(reg, _) => {
            flow.read(reg);
            flow.define(reg);
        }

        Op::Decompose(
            dst,
            Operand {
                place: Place { root, path: 0 },
                ..
            },
            _,
        ) => {
            flow.read_root(root);
            flow.define_root(root);
            flow.define(dst);
        }

        Op::Load(
            dst,
            Operand {
                place: Place { root, path },
                mode,
            },
        ) => {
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

        Op::NegInt(dst, src)
        | Op::NegFloat(dst, src)
        | Op::NumericUnary(dst, src, _)
        | Op::Not(dst, src)
        | Op::Format(dst, src, _)
        | Op::IterLen(dst, src)
        | Op::AddIntImm(dst, src, _)
        | Op::SubIntImm(dst, src, _)
        | Op::MulIntImm(dst, src, _)
        | Op::DivIntImm(dst, src, _)
        | Op::RemIntImm(dst, src, _)
        | Op::IsVariant(dst, src, _, _)
        | Op::Spawn(dst, src) => {
            flow.read(src);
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
        | Op::Numeric(dst, a, b, _)
        | Op::Eq(dst, a, b)
        | Op::Ne(dst, a, b)
        | Op::Lt(dst, a, b)
        | Op::Le(dst, a, b)
        | Op::Gt(dst, a, b)
        | Op::Ge(dst, a, b) => {
            flow.read(a);
            flow.read(b);
            flow.define(dst);
        }

        Op::Jump(_) | Op::ScopeEnter | Op::ScopeExit | Op::Unreachable => {}
        Op::JumpIfIntGe(a, b, _) => {
            flow.read(a);
            flow.read(b);
        }
        Op::JumpIfFalse(reg, _) | Op::JumpIfTrue(reg, _) | Op::Return(reg) | Op::Panic(reg) => {
            flow.read(reg);
        }
        Op::Cleanup(reg, cleanup) => {
            flow.define(reg);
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
        Op::MapLit(dst, start, count, _) => {
            flow.read_range(start, count * 2);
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

        Op::ReadPath(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        ) => {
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

        Op::Call(dst, callee, start, count, writeback) => {
            read_call(&mut flow, tables, callee, (start, count), writeback);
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

pub(super) fn root_local(root: Root) -> Option<Reg> {
    match root {
        Root::Local(reg) => Some(reg),
        Root::Capture(_) => None,
    }
}

fn push_once(registers: &mut Vec<Reg>, reg: Reg) {
    if !registers.contains(&reg) {
        registers.push(reg);
    }
}

fn union(into: &mut [bool], from: &[bool]) {
    for (into, from) in into.iter_mut().zip(from) {
        *into |= *from;
    }
}

fn read_call(
    flow: &mut Flow,
    tables: Tables<'_>,
    callee: Callee,
    (start, count): (Reg, u32),
    writeback: u32,
) {
    if let Callee::Value(reg) = callee {
        flow.read(reg);
    }
    let writebacks = &tables.writebacks[writeback as usize];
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

fn whole_local(operand: Operand) -> Reg {
    match operand {
        Operand {
            place:
                Place {
                    root: Root::Local(src),
                    path: 0,
                },
            mode: OperandMode::Copy | OperandMode::Move,
        } => src,
        _ => unreachable!("verified operand domain"),
    }
}

fn captured_local(source: &CaptureSrc) -> Option<Reg> {
    match *source {
        CaptureSrc::Shared(root) | CaptureSrc::Boxed(root) => root_local(root),
        CaptureSrc::Snapshot(Operand {
            place: Place { root, path: 0 },
            mode: OperandMode::Copy | OperandMode::Move,
        }) => root_local(root),
        CaptureSrc::Snapshot(_) => unreachable!("verified snapshot operand"),
    }
}
