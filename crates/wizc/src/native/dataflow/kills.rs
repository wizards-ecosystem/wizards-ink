use crate::vm::Program;
use crate::vm::code::{CaptureSrc, Mode as OperandMode, Op, Operand, Place, Reg, Root};

/// Every register the instruction may change; `Spawn`'s thunk and `Concat`'s window are killed though only read.
pub(crate) fn kills(op: Op, program: &Program) -> Vec<Reg> {
    let mut killed = Vec::new();
    each_kill(op, program, |reg| killed.push(reg));
    killed
}

pub(super) fn each_kill(op: Op, program: &Program, mut kill: impl FnMut(Reg)) {
    match op {
        Op::Decompose(
            dst,
            Operand {
                place: Place { root, .. },
                ..
            },
            _,
        ) => {
            if let Some(reg) = local(root) {
                kill(reg);
            }
            kill(dst);
        }
        Op::Load(
            dst,
            Operand {
                place: Place { root, path },
                mode,
            },
        ) if path != 0 => {
            if mode == OperandMode::Move
                && let Some(reg) = local(root)
            {
                kill(reg);
            }
            kill(dst);
        }
        Op::Int(dst, _)
        | Op::Float(dst, _)
        | Op::Number(dst, _)
        | Op::Bool(dst, _)
        | Op::Str(dst, _)
        | Op::Unit(dst)
        | Op::Assign(dst, local_operand!(_, OperandMode::Copy))
        | Op::FnRef(dst, _)
        | Op::BuiltinRef(dst, _)
        | Op::StructCtorRef(dst, _)
        | Op::VariantRef(dst, _, _)
        | Op::ConstRef(dst, _)
        | Op::Load(
            dst,
            Operand {
                place: Place { root: _, path: 0 },
                mode: OperandMode::Copy | OperandMode::Borrow,
            },
        )
        | Op::AddInt(dst, _, _)
        | Op::SubInt(dst, _, _)
        | Op::MulInt(dst, _, _)
        | Op::DivInt(dst, _, _)
        | Op::RemInt(dst, _, _)
        | Op::AddIntImm(dst, _, _)
        | Op::SubIntImm(dst, _, _)
        | Op::MulIntImm(dst, _, _)
        | Op::DivIntImm(dst, _, _)
        | Op::RemIntImm(dst, _, _)
        | Op::NegInt(dst, _)
        | Op::AddFloat(dst, _, _)
        | Op::SubFloat(dst, _, _)
        | Op::MulFloat(dst, _, _)
        | Op::DivFloat(dst, _, _)
        | Op::RemFloat(dst, _, _)
        | Op::Numeric(dst, _, _, _)
        | Op::NegFloat(dst, _)
        | Op::NumericUnary(dst, _, _)
        | Op::Not(dst, _)
        | Op::Eq(dst, _, _)
        | Op::Ne(dst, _, _)
        | Op::Lt(dst, _, _)
        | Op::Le(dst, _, _)
        | Op::Gt(dst, _, _)
        | Op::Ge(dst, _, _)
        | Op::IncrementInt(dst, _)
        | Op::Set(dst)
        | Op::Deque(dst)
        | Op::ReadPath(dst, local_operand!(_, _, OperandMode::Copy))
        | Op::CallDefault(dst, _)
        | Op::Format(dst, _, _)
        | Op::IsVariant(dst, _, _, _)
        | Op::Some(dst, local_operand!(_, OperandMode::Copy))
        | Op::None(dst)
        | Op::IterLen(dst, _)
        | Op::IterAdvance(dst, _)
        | Op::IterElem(dst, local_operand!(_, OperandMode::Copy), _) => kill(dst),
        Op::Assign(dst, local_operand!(src, OperandMode::Move))
        | Op::ReadPath(dst, local_operand!(src, _, OperandMode::Move))
        | Op::Some(dst, local_operand!(src, OperandMode::Move))
        | Op::IterElem(dst, local_operand!(src, OperandMode::Move), _)
        | Op::Spawn(dst, src) => {
            kill(dst);
            kill(src);
        }
        Op::Release(reg) | Op::Return(reg) | Op::Panic(reg) => kill(reg),
        Op::Load(
            dst,
            Operand {
                place: Place { root, path: 0 },
                mode: OperandMode::Move,
            },
        ) => {
            kill(dst);
            if let Some(reg) = local(root) {
                kill(reg);
            }
        }
        Op::Store(Place { root, path: 0 }, local_operand!(_, OperandMode::Copy))
        | Op::WritePath(Place { root, path: _ }, local_operand!(_, OperandMode::Copy)) => {
            if let Some(reg) = local(root) {
                kill(reg);
            }
        }
        Op::Store(Place { root, path: 0 }, local_operand!(src, OperandMode::Move))
        | Op::WritePath(Place { root, path: _ }, local_operand!(src, OperandMode::Move))
        | Op::TupleWrite(root, _, src, _, _) => {
            kill(src);
            if let Some(reg) = local(root) {
                kill(reg);
            }
        }
        Op::Cleanup(reg, plan) => {
            kill(reg);
            for drop in &program.cleanups[plan as usize].entries {
                kill(drop.slot);
            }
        }
        Op::List(dst, start, count)
        | Op::Tuple(dst, start, count)
        | Op::Concat(dst, start, count) => {
            kill(dst);
            for reg in start..start + count {
                kill(reg);
            }
        }
        Op::MapLit(dst, start, pairs, _) => {
            kill(dst);
            for reg in start..start + pairs * 2 {
                kill(reg);
            }
        }
        Op::Closure(dst, _, captures) => {
            kill(dst);
            for source in &program.captures[captures as usize] {
                if let CaptureSrc::Snapshot(local_operand!(reg, OperandMode::Move)) = *source {
                    kill(reg);
                }
            }
        }
        Op::Call(dst, _, start, count, writebacks) => {
            kill(dst);
            for reg in start..start + count {
                kill(reg);
            }
            for writeback in &program.writebacks[writebacks as usize] {
                if let Some(reg) = local(writeback.source.place.root) {
                    kill(reg);
                }
            }
        }
        Op::Jump(_)
        | Op::JumpIfFalse(_, _)
        | Op::JumpIfTrue(_, _)
        | Op::JumpIfIntGe(_, _, _)
        | Op::CheckPlace(_, _)
        | Op::ScopeEnter
        | Op::ScopeExit
        | Op::Unreachable => {}
        Op::Assign(..)
        | Op::Load(..)
        | Op::Store(..)
        | Op::WritePath(..)
        | Op::ReadPath(..)
        | Op::Some(..)
        | Op::IterElem(..) => unreachable!("verified operand domain"),
    }
}

fn local(root: Root) -> Option<Reg> {
    match root {
        Root::Local(reg) => Some(reg),
        Root::Capture(_) => None,
    }
}
