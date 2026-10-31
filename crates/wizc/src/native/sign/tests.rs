use crate::check::types::FnId;
use crate::native::dataflow::tests::round_robin;
use crate::native::tests::program;
use crate::native::{NativeOutcome, NativeProgram, NativeTrap, NativeTrapKind, NativeValue};
use crate::span::Span;
use crate::vm::code::{
    BodyId, Callee, CleanupDrop, CleanupPlan, Mode as OperandMode, Operand, Place, PlanKind, Proj,
    ScalarType, Writeback,
};

use super::*;

mod compiled;
mod facts;
mod generated;
mod guards;

fn scalar_results(code: &[Op]) -> Vec<Option<ScalarType>> {
    code.iter()
        .map(|op| match op {
            Op::Int(..)
            | Op::Assign(
                _,
                Operand {
                    mode: OperandMode::Copy | OperandMode::Move,
                    ..
                },
            )
            | Op::Load(
                _,
                Operand {
                    mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
                    ..
                },
            )
            | Op::AddInt(..)
            | Op::SubInt(..)
            | Op::MulInt(..)
            | Op::DivInt(..)
            | Op::RemInt(..)
            | Op::AddIntImm(..)
            | Op::SubIntImm(..)
            | Op::MulIntImm(..)
            | Op::DivIntImm(..)
            | Op::RemIntImm(..)
            | Op::NegInt(..)
            | Op::IncrementInt(..)
            | Op::Call(..) => Some(ScalarType::Int),
            Op::Bool(..)
            | Op::Not(..)
            | Op::Eq(..)
            | Op::Ne(..)
            | Op::Lt(..)
            | Op::Le(..)
            | Op::Gt(..)
            | Op::Ge(..) => Some(ScalarType::Bool),
            _ => None,
        })
        .collect()
}

/// A body over the integer subset: `params` leading registers are incoming,
/// `bools` hold `Bool`, every other register holds `Int`.
pub(super) fn integer_program(
    code: Vec<Op>,
    registers: u32,
    params: u32,
    bools: &[Reg],
) -> Program {
    let mut program = program(code, registers);
    let body = &mut program.bodies[0];
    body.params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::None
        };
        params as usize
    ];
    for &reg in bools {
        body.scalar_types[reg as usize] = Some(ScalarType::Bool);
    }
    body.scalar_results = scalar_results(&body.code);
    program.writebacks = vec![Vec::new()];
    program.paths = vec![Vec::new()];
    program
}

pub(super) fn writeback(root: Reg, path: u32) -> Vec<Writeback> {
    vec![Writeback {
        param: 0,
        ownership: crate::vm::code::OwnershipClass::None,
        source: crate::vm::code::Operand {
            place: crate::vm::code::Place {
                root: Root::Local(root),
                path,
            },
            mode: crate::vm::code::Mode::Move,
        },
        span: Span::new(0, 0),
        return_plan: 0,
    }]
}

pub(super) fn facts(program: &Program) -> SignFacts {
    SignFacts::analyze(&program.bodies[0], program)
}

/// The example from the loop review: `r0` an incoming `Bool`, `r1` x, `r2` y.
pub(super) fn loop_review() -> Program {
    integer_program(
        vec![
            Op::Int(1, 0),
            Op::Int(2, 1),
            Op::Int(4, 0),
            Op::Int(5, 2),
            Op::JumpIfIntGe(4, 5, 13),
            Op::JumpIfFalse(0, 8),
            Op::Assign(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Jump(9),
            Op::AddIntImm(2, 1, 1),
            Op::RemIntImm(3, 1, 8),
            Op::Not(0, 0),
            Op::AddIntImm(4, 4, 1),
            Op::Jump(4),
            Op::Return(3),
        ],
        6,
        1,
        &[0],
    )
}

// ---- the concrete oracle ----

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Slot {
    Uninit,
    Int(i64),
    Bool(bool),
}

#[derive(Clone)]
pub(super) struct Machine {
    pc: usize,
    regs: Vec<Slot>,
    steps: usize,
}

pub(super) enum Exit {
    Completed,
    Forked,
    Malformed,
    Runaway,
}

fn read_int(regs: &[Slot], reg: Reg) -> Result<i64, Exit> {
    match regs[reg as usize] {
        Slot::Int(value) => Ok(value),
        _ => Err(Exit::Malformed),
    }
}

fn read_bool(regs: &[Slot], reg: Reg) -> Result<bool, Exit> {
    match regs[reg as usize] {
        Slot::Bool(value) => Ok(value),
        _ => Err(Exit::Malformed),
    }
}

fn read(regs: &[Slot], reg: Reg) -> Result<Slot, Exit> {
    match regs[reg as usize] {
        Slot::Uninit => Err(Exit::Malformed),
        slot => Ok(slot),
    }
}

fn divide(lhs: i64, rhs: i64, remainder: bool) -> Result<i64, Exit> {
    if rhs == 0 {
        return Err(Exit::Completed);
    }
    if lhs == i64::MIN && rhs == -1 {
        return if remainder {
            Ok(0)
        } else {
            Err(Exit::Completed)
        };
    }
    Ok(if remainder { lhs % rhs } else { lhs / rhs })
}

/// One instruction of the integer subset with the VM's trapping semantics: a
/// trap completes the execution, and a `Call` is handed back so the caller can
/// fork over what it may write.
pub(super) fn step(op: Op, machine: &mut Machine) -> Result<Option<(Reg, Reg, u32, u32)>, Exit> {
    let regs = &mut machine.regs;
    let mut next = machine.pc + 1;
    let checked = |value: Option<i64>| value.ok_or(Exit::Completed);
    match op {
        Op::Int(dst, value) => regs[dst as usize] = Slot::Int(value),
        Op::Bool(dst, value) => regs[dst as usize] = Slot::Bool(value),
        Op::Assign(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        )
        | Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow,
            },
        )
        | Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => regs[dst as usize] = read(regs, src)?,
        Op::Assign(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        )
        | Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        )
        | Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => {
            let value = read(regs, src)?;
            regs[src as usize] = Slot::Uninit;
            regs[dst as usize] = value;
        }
        Op::Release(reg) => regs[reg as usize] = Slot::Uninit,
        Op::AddInt(dst, a, b) => {
            regs[dst as usize] =
                Slot::Int(checked(read_int(regs, a)?.checked_add(read_int(regs, b)?))?);
        }
        Op::SubInt(dst, a, b) => {
            regs[dst as usize] =
                Slot::Int(checked(read_int(regs, a)?.checked_sub(read_int(regs, b)?))?);
        }
        Op::MulInt(dst, a, b) => {
            regs[dst as usize] =
                Slot::Int(checked(read_int(regs, a)?.checked_mul(read_int(regs, b)?))?);
        }
        Op::DivInt(dst, a, b) => {
            regs[dst as usize] = Slot::Int(divide(read_int(regs, a)?, read_int(regs, b)?, false)?);
        }
        Op::RemInt(dst, a, b) => {
            regs[dst as usize] = Slot::Int(divide(read_int(regs, a)?, read_int(regs, b)?, true)?);
        }
        Op::AddIntImm(dst, src, immediate) => {
            regs[dst as usize] = Slot::Int(checked(read_int(regs, src)?.checked_add(immediate))?);
        }
        Op::SubIntImm(dst, src, immediate) => {
            regs[dst as usize] = Slot::Int(checked(read_int(regs, src)?.checked_sub(immediate))?);
        }
        Op::MulIntImm(dst, src, immediate) => {
            regs[dst as usize] = Slot::Int(checked(read_int(regs, src)?.checked_mul(immediate))?);
        }
        Op::DivIntImm(dst, src, immediate) => {
            regs[dst as usize] = Slot::Int(divide(read_int(regs, src)?, immediate, false)?);
        }
        Op::RemIntImm(dst, src, immediate) => {
            regs[dst as usize] = Slot::Int(divide(read_int(regs, src)?, immediate, true)?);
        }
        Op::NegInt(dst, src) => {
            regs[dst as usize] = Slot::Int(checked(read_int(regs, src)?.checked_neg())?);
        }
        Op::Not(dst, src) => regs[dst as usize] = Slot::Bool(!read_bool(regs, src)?),
        Op::Eq(dst, a, b) | Op::Ne(dst, a, b) => {
            let equal = match (read(regs, a)?, read(regs, b)?) {
                (Slot::Int(a), Slot::Int(b)) => a == b,
                (Slot::Bool(a), Slot::Bool(b)) => a == b,
                _ => return Err(Exit::Malformed),
            };
            regs[dst as usize] = Slot::Bool(equal == matches!(op, Op::Eq(..)));
        }
        Op::Lt(dst, a, b) => {
            regs[dst as usize] = Slot::Bool(read_int(regs, a)? < read_int(regs, b)?);
        }
        Op::Le(dst, a, b) => {
            regs[dst as usize] = Slot::Bool(read_int(regs, a)? <= read_int(regs, b)?);
        }
        Op::Gt(dst, a, b) => {
            regs[dst as usize] = Slot::Bool(read_int(regs, a)? > read_int(regs, b)?);
        }
        Op::Ge(dst, a, b) => {
            regs[dst as usize] = Slot::Bool(read_int(regs, a)? >= read_int(regs, b)?);
        }
        Op::Jump(target) => next = target as usize,
        Op::JumpIfFalse(cond, target) => {
            if !read_bool(regs, cond)? {
                next = target as usize;
            }
        }
        Op::JumpIfTrue(cond, target) => {
            if read_bool(regs, cond)? {
                next = target as usize;
            }
        }
        Op::JumpIfIntGe(value, limit, target) => {
            if read_int(regs, value)? >= read_int(regs, limit)? {
                next = target as usize;
            }
        }
        Op::IncrementInt(reg, target) => {
            regs[reg as usize] = Slot::Int(checked(read_int(regs, reg)?.checked_add(1))?);
            next = target as usize;
        }
        Op::Return(reg) => {
            read(regs, reg)?;
            return Err(Exit::Completed);
        }
        Op::Panic(_) => return Err(Exit::Completed),
        Op::Call(dst, _, start, count, writebacks) => {
            for reg in start..start + count {
                read(regs, reg)?;
                regs[reg as usize] = Slot::Uninit;
            }
            machine.pc = next;
            return Ok(Some((dst, start, count, writebacks)));
        }
        other => unreachable!("{other:?} is outside the oracle's integer subset"),
    }
    machine.pc = next;
    Ok(None)
}

// ---- range guards ----

pub(super) fn guards(program: &Program) -> RangeGuards {
    RangeGuards::analyze(&program.bodies[0], program)
}

// ---- compiled loop forms ----

// ---- native execution ----
