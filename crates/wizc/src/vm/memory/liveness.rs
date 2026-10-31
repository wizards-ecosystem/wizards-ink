#[cfg(not(target_family = "wasm"))]
use crate::vm::code::{Body, Program};
use crate::vm::code::{
    Callee, CaptureSrc, CleanupPlan, Mode as OperandMode, Op, Operand, Place, Proj, Reg, Root,
    Writeback,
};

use super::Flow;

#[cfg(not(target_family = "wasm"))]
pub(crate) fn live_in(program: &Program, body: &Body) -> Vec<Vec<bool>> {
    let flows: Vec<_> = body
        .code
        .iter()
        .enumerate()
        .map(|(pc, op)| {
            let mut flow = flow(
                op,
                &program.paths,
                &program.captures,
                &program.cleanups,
                &program.writebacks,
            );
            for vacancy in &program.cleanups[body.unwind[pc] as usize].vacancies {
                use_root(&mut flow.uses, vacancy.root);
                use_path(&mut flow.uses, &program.paths[vacancy.path as usize]);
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
            let mut out = vec![false; registers];
            for successor in successors(code, pc) {
                if successor < code.len() {
                    union(&mut out, &live_in[successor]);
                }
            }

            let mut input = out.clone();
            for &reg in &flows[pc].defs {
                input[reg as usize] = false;
            }
            for &reg in &flows[pc].uses {
                input[reg as usize] = true;
            }

            if live_out[pc] != out {
                live_out[pc] = out;
                changed = true;
            }
            if live_in[pc] != input {
                live_in[pc] = input;
                changed = true;
            }
        }
        if !changed {
            return (live_in, live_out);
        }
    }
}

pub(super) fn successors(code: &[Op], pc: usize) -> Vec<usize> {
    match code[pc] {
        Op::Jump(target) | Op::IncrementInt(_, target) => vec![target as usize],
        Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target) | Op::JumpIfIntGe(_, _, target) => {
            vec![pc + 1, target as usize]
        }
        Op::Return(_) | Op::Panic(_) | Op::Unreachable => Vec::new(),
        _ => vec![pc + 1],
    }
}

pub(super) fn flow(
    op: &Op,
    paths: &[Vec<Proj>],
    captures: &[Vec<CaptureSrc>],
    cleanups: &[CleanupPlan],
    writebacks: &[Vec<Writeback>],
) -> Flow {
    let mut flow = Flow::default();
    let mut use_reg = |reg| push_once(&mut flow.uses, reg);
    let mut def_reg = |reg| push_once(&mut flow.defs, reg);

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
        | Op::CallDefault(dst, _) => def_reg(dst),

        Op::Release(reg) => {
            use_reg(reg);
            def_reg(reg);
        }

        Op::Decompose(
            dst,
            Operand {
                place: Place { root, path: 0 },
                ..
            },
            _,
        ) => {
            use_root(&mut flow.uses, root);
            def_root(&mut flow.defs, root);
            push_once(&mut flow.defs, dst);
        }

        Op::Load(
            dst,
            Operand {
                place: Place { root, path },
                ..
            },
        ) if path != 0 => {
            if let Root::Local(src) = root {
                use_reg(src);
            }
            use_path(&mut flow.uses, &paths[path as usize]);
            def_reg(dst);
        }

        Op::Assign(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        )
        | Op::NegInt(dst, src)
        | Op::NegFloat(dst, src)
        | Op::NumericUnary(dst, src, _)
        | Op::Not(dst, src)
        | Op::Format(dst, src, _)
        | Op::Some(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        )
        | Op::IterLen(dst, src) => {
            use_reg(src);
            def_reg(dst);
        }

        // The cursor is read and written in place, so it is a use as well as
        // a definition.
        Op::IterAdvance(dst, src) => {
            use_reg(src);
            use_reg(dst);
            def_reg(dst);
        }

        Op::Load(
            dst,
            Operand {
                place: Place { root, path: 0 },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        ) => {
            use_root(&mut flow.uses, root);
            if matches!(
                op,
                Op::Load(
                    _,
                    Operand {
                        place: Place { root: _, path: 0 },
                        mode: OperandMode::Move
                    }
                )
            ) && let Some(reg) = root_local(root)
            {
                def_reg(reg);
            }
            def_reg(dst);
        }
        Op::Store(
            Place { root, path: 0 },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        ) => {
            use_reg(src);
            def_root(&mut flow.defs, root);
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
            use_reg(a);
            use_reg(b);
            def_reg(dst);
        }

        Op::AddIntImm(dst, src, _)
        | Op::SubIntImm(dst, src, _)
        | Op::MulIntImm(dst, src, _)
        | Op::DivIntImm(dst, src, _)
        | Op::RemIntImm(dst, src, _) => {
            use_reg(src);
            def_reg(dst);
        }

        Op::Jump(_) | Op::ScopeEnter | Op::ScopeExit | Op::Unreachable => {}
        Op::IncrementInt(reg, _) => {
            use_reg(reg);
            def_reg(reg);
        }
        Op::JumpIfIntGe(a, b, _) => {
            use_reg(a);
            use_reg(b);
        }
        Op::JumpIfFalse(reg, _) | Op::JumpIfTrue(reg, _) | Op::Return(reg) | Op::Panic(reg) => {
            use_reg(reg);
        }
        Op::Cleanup(reg, cleanup) => {
            def_reg(reg);
            for drop in &cleanups[cleanup as usize].entries {
                use_reg(drop.slot);
            }
        }

        Op::List(dst, start, count) | Op::Tuple(dst, start, count) => {
            for reg in start..start + count {
                use_reg(reg);
            }
            def_reg(dst);
        }
        Op::MapLit(dst, start, count, _) => {
            use_range(&mut flow.uses, start, count * 2);
            def_reg(dst);
        }
        Op::Concat(dst, start, count) => {
            use_range(&mut flow.uses, start, count);
            def_reg(dst);
        }
        Op::Closure(dst, _, capture) => {
            for source in &captures[capture as usize] {
                match source {
                    CaptureSrc::Shared(Root::Local(reg))
                    | CaptureSrc::Boxed(Root::Local(reg))
                    | CaptureSrc::Snapshot(Operand {
                        place:
                            Place {
                                root: Root::Local(reg),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    })
                    | CaptureSrc::Snapshot(Operand {
                        place:
                            Place {
                                root: Root::Local(reg),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    }) => use_reg(*reg),
                    CaptureSrc::Shared(Root::Capture(_))
                    | CaptureSrc::Boxed(Root::Capture(_))
                    | CaptureSrc::Snapshot(Operand {
                        place:
                            Place {
                                root: Root::Capture(_),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    })
                    | CaptureSrc::Snapshot(Operand {
                        place:
                            Place {
                                root: Root::Capture(_),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    }) => {}
                    CaptureSrc::Snapshot(_) => unreachable!("verified snapshot operand"),
                }
            }
            def_reg(dst);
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
            use_reg(src);
            use_path(&mut flow.uses, &paths[path as usize]);
            def_reg(dst);
        }
        Op::WritePath(
            Place { root, path },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        ) => {
            if let Some(reg) = root_local(root) {
                use_reg(reg);
            }
            for proj in &paths[path as usize] {
                match proj {
                    Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => use_reg(*reg),
                    Proj::Field(_) => {}
                }
            }
            use_reg(src);
            def_root(&mut flow.defs, root);
        }
        Op::TupleWrite(root, path, source, source_path, _) => {
            if !paths[path as usize].is_empty()
                && let Some(reg) = root_local(root)
            {
                use_reg(reg);
            }
            for proj in &paths[path as usize] {
                match proj {
                    Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => use_reg(*reg),
                    Proj::Field(_) => {}
                }
            }
            use_reg(source);
            for proj in &paths[source_path as usize] {
                match proj {
                    Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => use_reg(*reg),
                    Proj::Field(_) => {}
                }
            }
            if let Some(reg) = root_local(root) {
                def_reg(reg);
            }
            def_reg(source);
        }
        Op::CheckPlace(root, path) => {
            use_root(&mut flow.uses, root);
            use_path(&mut flow.uses, &paths[path as usize]);
        }

        Op::Call(dst, callee, start, count, writeback) => {
            if let Callee::Value(reg) = callee {
                use_reg(reg);
            }
            let writebacks = &writebacks[writeback as usize];
            for param in 0..count {
                if !writebacks.iter().any(|writeback| writeback.param == param) {
                    use_reg(start + param);
                }
            }
            for writeback in writebacks {
                if let Some(reg) = root_local(writeback.source.place.root) {
                    use_reg(reg);
                    def_reg(reg);
                }
                for proj in &paths[writeback.source.place.path as usize] {
                    match proj {
                        Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => use_reg(*reg),
                        Proj::Field(_) => {}
                    }
                }
            }
            def_reg(dst);
        }

        Op::IsVariant(dst, src, _, _) => {
            use_reg(src);
            def_reg(dst);
        }
        Op::IterElem(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
            at,
        ) => {
            use_reg(src);
            use_reg(at);
            def_reg(dst);
        }
        Op::Spawn(dst, src) => {
            use_reg(src);
            def_reg(dst);
        }
        Op::Assign(..)
        | Op::Load(..)
        | Op::Store(..)
        | Op::WritePath(..)
        | Op::Decompose(..)
        | Op::ReadPath(..)
        | Op::Some(..)
        | Op::IterElem(..) => unreachable!("verified operand domain"),
    }
    flow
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

pub(super) fn root_local(root: Root) -> Option<Reg> {
    match root {
        Root::Local(reg) => Some(reg),
        Root::Capture(_) => None,
    }
}

fn union(into: &mut [bool], from: &[bool]) {
    for (into, from) in into.iter_mut().zip(from) {
        *into |= *from;
    }
}

fn push_once(registers: &mut Vec<Reg>, reg: Reg) {
    if !registers.contains(&reg) {
        registers.push(reg);
    }
}

fn def_root(registers: &mut Vec<Reg>, root: Root) {
    if let Some(reg) = root_local(root) {
        push_once(registers, reg);
    }
}

fn use_range(registers: &mut Vec<Reg>, start: Reg, count: u32) {
    for reg in start..start + count {
        push_once(registers, reg);
    }
}
