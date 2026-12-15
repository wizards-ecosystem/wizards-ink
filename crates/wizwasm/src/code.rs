use wasm_encoder::{BlockType, Function, Instruction as W, MemArg, ValType};
use wizrt::{Builtin, Callee, ExecutionLimits, Image, Instruction as I};

use crate::{
    BLOCK, Console, Exit, Layout,
    arithmetic::{self, Operation},
    blocks::{Block, Blocks},
    layout::{RECORD, SLOT},
};

const BASE: u32 = 0;
const STACK: u32 = 1;
const STEPS: u32 = 2;
const OUTPUT: u32 = 3;
const ACTIVE: u32 = 4;
pub(super) const GLOBALS: u32 = ACTIVE + 1;

const ADDRESS: u32 = 3;
const LENGTH: u32 = 4;

fn append<const N: usize>(f: &mut Function, code: [W<'_>; N]) {
    for op in code {
        f.instruction(&op);
    }
}

fn word(offset: u32) -> MemArg {
    MemArg {
        offset: u64::from(offset),
        align: 2,
        memory_index: 0,
    }
}

fn slot(register: u32) -> MemArg {
    MemArg {
        offset: u64::from(register) * u64::from(SLOT),
        align: 3,
        memory_index: 0,
    }
}

fn read(f: &mut Function, register: u32) {
    append(f, [W::GlobalGet(BASE), W::I64Load(slot(register))]);
}

fn reject(f: &mut Function, reason: Exit) {
    append(
        f,
        [
            W::If(BlockType::Empty),
            W::I32Const(reason.encoded()),
            W::Return,
            W::End,
        ],
    );
}

pub(super) fn entry(layout: &Layout) -> Function {
    let mut f = Function::new([(1, ValType::I32)]);
    append(
        &mut f,
        [
            W::GlobalGet(ACTIVE),
            W::If(BlockType::Empty),
            W::I32Const(Exit::Reentrant as i32),
            W::Return,
            W::End,
            W::I32Const(1),
            W::GlobalSet(ACTIVE),
            W::I32Const(layout.registers as i32),
            W::GlobalSet(BASE),
            W::I32Const(layout.stack as i32),
            W::GlobalSet(STACK),
            W::I32Const(ExecutionLimits::DEFAULT_MAX_STEPS as i32),
            W::GlobalSet(STEPS),
            W::I32Const(ExecutionLimits::DEFAULT_MAX_OUTPUT_BYTES as i32),
            W::GlobalSet(OUTPUT),
            W::I32Const(0),
            W::I64Const(0),
            W::I64Store(slot(0)),
            W::Loop(BlockType::Empty),
            W::LocalGet(0),
            W::CallIndirect {
                type_index: BLOCK,
                table_index: 0,
            },
            W::LocalTee(0),
            W::I32Const(0),
            W::I32GeS,
            W::BrIf(0),
            W::End,
            W::I32Const(0),
            W::GlobalSet(ACTIVE),
            W::LocalGet(0),
            W::I32Const(-1),
            W::I32Xor,
            W::End,
        ],
    );
    f
}

pub(super) fn compile(
    image: &Image,
    layout: &Layout,
    console: &Console,
    blocks: &Blocks,
    block: Block,
) -> Function {
    let mut f = Function::new([(3, ValType::I64), (2, ValType::I32)]);
    let body = &image.bodies()[block.body];
    let target = |pc: u32| W::I32Const(blocks.id(block.body, pc as usize));
    let next = || W::I32Const(blocks.id(block.body, block.end));
    let mut falls_through = true;
    for &op in &body.code()[block.start..block.end] {
        append(&mut f, [W::GlobalGet(STEPS), W::I32Eqz]);
        reject(&mut f, Exit::Steps);
        append(
            &mut f,
            [
                W::GlobalGet(STEPS),
                W::I32Const(1),
                W::I32Sub,
                W::GlobalSet(STEPS),
            ],
        );
        match op {
            I::Nop | I::Release { .. } => {}
            I::Jump { target: pc } => {
                f.instruction(&target(pc));
                falls_through = false;
            }
            I::JumpIfTrue {
                condition,
                target: pc,
            }
            | I::JumpIfFalse {
                condition,
                target: pc,
            } => {
                append(&mut f, [target(pc), next()]);
                read(&mut f, condition);
                f.instruction(&W::I32WrapI64);
                if matches!(op, I::JumpIfFalse { .. }) {
                    f.instruction(&W::I32Eqz);
                }
                f.instruction(&W::Select);
                falls_through = false;
            }
            I::Call {
                dst,
                callee: Callee::Body(id),
                arguments,
                count,
            } => {
                let callee = &image.bodies()[id as usize];
                let call = Call {
                    caller_slots: body.registers(),
                    callee_slots: callee.registers(),
                    arguments,
                    count,
                    dst,
                    resume: blocks.id(block.body, block.end),
                };
                push(&mut f, layout, &call);
                f.instruction(&W::I32Const(blocks.id(id as usize, 0)));
                falls_through = false;
            }
            I::Call {
                dst,
                callee: Callee::Builtin(builtin),
                arguments,
                ..
            } => {
                builtin_call(&mut f, console, builtin, arguments);
                if builtin == Builtin::Panic {
                    falls_through = false;
                } else {
                    constant(&mut f, dst, 0);
                }
            }
            I::Return { src } => {
                pop(&mut f, layout, src);
                falls_through = false;
            }
            I::Int { dst, value } => constant(&mut f, dst, value),
            I::Bool { dst, value } => constant(&mut f, dst, i64::from(value)),
            I::String { dst, string } => constant(&mut f, dst, i64::from(string)),
            I::Unit { dst } => constant(&mut f, dst, 0),
            I::Copy { dst, src } | I::Move { dst, src } => {
                f.instruction(&W::GlobalGet(BASE));
                read(&mut f, src);
                f.instruction(&W::I64Store(slot(dst)));
            }
            I::Not { dst, src } => {
                f.instruction(&W::GlobalGet(BASE));
                read(&mut f, src);
                append(
                    &mut f,
                    [W::I64Eqz, W::I64ExtendI32U, W::I64Store(slot(dst))],
                );
            }
            I::NegateInt { dst, src } => {
                append(&mut f, [W::GlobalGet(BASE), W::I64Const(0)]);
                read(&mut f, src);
                arithmetic::emit(&mut f, Operation::Sub);
                f.instruction(&W::I64Store(slot(dst)));
            }
            I::AddInt { dst, lhs, rhs } => binary(&mut f, dst, lhs, rhs, Operation::Add),
            I::SubInt { dst, lhs, rhs } => binary(&mut f, dst, lhs, rhs, Operation::Sub),
            I::MulInt { dst, lhs, rhs } => binary(&mut f, dst, lhs, rhs, Operation::Mul),
            I::DivInt { dst, lhs, rhs } => binary(&mut f, dst, lhs, rhs, Operation::Div),
            I::RemInt { dst, lhs, rhs } => binary(&mut f, dst, lhs, rhs, Operation::Rem),
            I::AddIntImmediate { dst, src, value } => {
                immediate(&mut f, dst, src, value, Operation::Add);
            }
            I::SubIntImmediate { dst, src, value } => {
                immediate(&mut f, dst, src, value, Operation::Sub);
            }
            I::MulIntImmediate { dst, src, value } => {
                immediate(&mut f, dst, src, value, Operation::Mul);
            }
            I::DivIntImmediate { dst, src, value } => {
                immediate(&mut f, dst, src, value, Operation::Div);
            }
            I::RemIntImmediate { dst, src, value } => {
                immediate(&mut f, dst, src, value, Operation::Rem);
            }
            I::Equal { dst, lhs, rhs } => compare(&mut f, dst, lhs, rhs, W::I64Eq),
            I::NotEqual { dst, lhs, rhs } => compare(&mut f, dst, lhs, rhs, W::I64Ne),
            I::Less { dst, lhs, rhs } => compare(&mut f, dst, lhs, rhs, W::I64LtS),
            I::LessEqual { dst, lhs, rhs } => compare(&mut f, dst, lhs, rhs, W::I64LeS),
            I::Greater { dst, lhs, rhs } => compare(&mut f, dst, lhs, rhs, W::I64GtS),
            I::GreaterEqual { dst, lhs, rhs } => compare(&mut f, dst, lhs, rhs, W::I64GeS),
        }
    }
    if falls_through {
        f.instruction(&next());
    }
    f.instruction(&W::End);
    f
}

fn constant(f: &mut Function, dst: u32, value: i64) {
    append(
        f,
        [
            W::GlobalGet(BASE),
            W::I64Const(value),
            W::I64Store(slot(dst)),
        ],
    );
}

fn binary(f: &mut Function, dst: u32, lhs: u32, rhs: u32, op: Operation) {
    f.instruction(&W::GlobalGet(BASE));
    read(f, lhs);
    read(f, rhs);
    arithmetic::emit(f, op);
    f.instruction(&W::I64Store(slot(dst)));
}

fn immediate(f: &mut Function, dst: u32, src: u32, value: i64, op: Operation) {
    f.instruction(&W::GlobalGet(BASE));
    read(f, src);
    f.instruction(&W::I64Const(value));
    arithmetic::emit(f, op);
    f.instruction(&W::I64Store(slot(dst)));
}

fn compare(f: &mut Function, dst: u32, lhs: u32, rhs: u32, op: W<'_>) {
    f.instruction(&W::GlobalGet(BASE));
    read(f, lhs);
    read(f, rhs);
    append(f, [op, W::I64ExtendI32U, W::I64Store(slot(dst))]);
}

struct Call {
    caller_slots: u32,
    callee_slots: u32,
    arguments: u32,
    count: u32,
    dst: u32,
    resume: i32,
}

fn push(f: &mut Function, layout: &Layout, call: &Call) {
    append(
        f,
        [
            W::GlobalGet(STACK),
            W::I32Const(layout.end as i32),
            W::I32GeU,
        ],
    );
    reject(f, Exit::Frames);
    append(
        f,
        [
            W::GlobalGet(BASE),
            W::I32Const((call.caller_slots * SLOT) as i32),
            W::I32Add,
            W::LocalTee(ADDRESS),
            W::I32Const((layout.stack - call.callee_slots * SLOT) as i32),
            W::I32GtU,
        ],
    );
    reject(f, Exit::Registers);
    append(
        f,
        [
            W::GlobalGet(STACK),
            W::GlobalGet(BASE),
            W::I32Store(word(0)),
            W::GlobalGet(STACK),
            W::GlobalGet(BASE),
            W::I32Const((call.dst * SLOT) as i32),
            W::I32Add,
            W::I32Store(word(4)),
            W::GlobalGet(STACK),
            W::I32Const(call.resume),
            W::I32Store(word(8)),
            W::GlobalGet(STACK),
            W::I32Const(RECORD as i32),
            W::I32Add,
            W::GlobalSet(STACK),
        ],
    );
    if call.count > 0 {
        append(
            f,
            [
                W::LocalGet(ADDRESS),
                W::GlobalGet(BASE),
                W::I32Const((call.arguments * SLOT) as i32),
                W::I32Add,
                W::I32Const((call.count * SLOT) as i32),
                W::MemoryCopy {
                    src_mem: 0,
                    dst_mem: 0,
                },
            ],
        );
    }
    append(f, [W::LocalGet(ADDRESS), W::GlobalSet(BASE)]);
}

fn pop(f: &mut Function, layout: &Layout, src: u32) {
    append(
        f,
        [
            W::GlobalGet(STACK),
            W::I32Const(layout.stack as i32),
            W::I32Eq,
        ],
    );
    reject(f, Exit::Success);
    append(
        f,
        [
            W::GlobalGet(STACK),
            W::I32Const(RECORD as i32),
            W::I32Sub,
            W::GlobalSet(STACK),
            W::GlobalGet(STACK),
            W::I32Load(word(4)),
        ],
    );
    read(f, src);
    append(
        f,
        [
            W::I64Store(slot(0)),
            W::GlobalGet(STACK),
            W::I32Load(word(0)),
            W::GlobalSet(BASE),
            W::GlobalGet(STACK),
            W::I32Load(word(8)),
        ],
    );
}

fn builtin_call(f: &mut Function, console: &Console, builtin: Builtin, arguments: u32) {
    read(f, arguments);
    append(
        f,
        [
            W::I32WrapI64,
            W::I32Const(3),
            W::I32Shl,
            W::LocalSet(ADDRESS),
        ],
    );
    let (writer, failed) = match builtin {
        Builtin::Panic => {
            append(
                f,
                [
                    W::I32Const(0),
                    W::LocalGet(ADDRESS),
                    W::I64Load(slot(1)),
                    W::I64Store(slot(0)),
                    W::I32Const(Exit::Panic.encoded()),
                ],
            );
            return;
        }
        Builtin::Print => (console.stdout, Exit::Stdout),
        Builtin::Eprint => (console.stderr, Exit::Stderr),
    };
    append(f, [W::LocalGet(ADDRESS), W::I32Load(word(SLOT + 4))]);
    if builtin == Builtin::Print {
        append(f, [W::I32Const(1), W::I32Add]);
    }
    append(f, [W::LocalTee(LENGTH), W::GlobalGet(OUTPUT), W::I32GtU]);
    reject(f, Exit::Output);
    append(
        f,
        [
            W::GlobalGet(OUTPUT),
            W::LocalGet(LENGTH),
            W::I32Sub,
            W::GlobalSet(OUTPUT),
            W::LocalGet(ADDRESS),
            W::I32Load(word(SLOT)),
            W::LocalGet(LENGTH),
            W::Call(writer.expect("the image imports each reachable writer")),
        ],
    );
    reject(f, failed);
}
