use crate::vm::Program;
use crate::vm::code::{
    CaptureSrc, Mode as OperandMode, Op, Place, Reg, Root, binary, constant, local_operand,
    operand, unary,
};

/// Every register the instruction may change; `Spawn`'s thunk and `Concat`'s window are killed though only read.
pub(in crate::native) fn kills(op: Op, program: &Program) -> Vec<Reg> {
    let mut killed = Vec::new();
    each_kill(op, program, |reg| killed.push(reg));
    killed
}

#[expect(clippy::too_many_lines, reason = "one exhaustive match over Op")]
pub(super) fn each_kill(op: Op, program: &Program, mut kill: impl FnMut(Reg)) {
    match op {
        Op::Decompose(dst, operand!(root, _, _), _) => {
            if let Some(reg) = local(root) {
                kill(reg);
            }
            kill(dst);
        }
        Op::Load(dst, operand!(root, path, mode)) if path != 0 => {
            if mode == OperandMode::Move
                && let Some(reg) = local(root)
            {
                kill(reg);
            }
            kill(dst);
        }
        #[expect(
            clippy::unnested_or_patterns,
            reason = "the vm::code pattern macros expand to or-patterns; expanding them here would repeat their lists"
        )]
        constant!(dst)
        | Op::Assign(dst, local_operand!(_, OperandMode::Copy))
        | Op::ConstRef(dst, _)
        | Op::Load(dst, operand!(_, 0, OperandMode::Copy | OperandMode::Borrow))
        | binary!(dst, _, _)
        | unary!(dst, _)
        | Op::IncrementInt(dst, _)
        | Op::ReadPath(dst, local_operand!(_, _, OperandMode::Copy))
        | Op::CallDefault(dst, _)
        | Op::Format(dst, _, _)
        | Op::IsVariant(dst, _, _, _)
        | Op::Some(dst, local_operand!(_, OperandMode::Copy))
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
        Op::Supervise(dst, closure, policy) => {
            kill(dst);
            kill(closure);
            policy.into_iter().for_each(&mut kill);
        }
        Op::Release(reg) | Op::Return(reg) | Op::Panic(reg) => kill(reg),
        Op::Load(dst, operand!(root, 0, OperandMode::Move)) => {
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
        Op::Cleanup(scratch, plan) => {
            kill(scratch);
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
        | Op::BackEdge(_)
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
