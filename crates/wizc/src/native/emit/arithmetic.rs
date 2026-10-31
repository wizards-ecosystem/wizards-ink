use cranelift::codegen::ir::MemFlagsData;
use cranelift::prelude::{FloatCC, FunctionBuilder, Ieee64, InstBuilder, IntCC, Value, types};

use crate::native::helpers::scalar_ref;
use crate::native::registers::NativeRegisters;
use crate::native::{
    NativeTrapKind, NativeValue, SLOT_BOOL, SLOT_FLOAT, SLOT_INT, SLOT_UNIT, ScalarKind,
};
use crate::numeric::{FloatKind, IntKind, NumKind, NumOp};
use crate::vm::Program;
use crate::vm::code::{Reg, ScalarType};

use super::{
    EmitContext, fallback_if, load_float, load_reg, load_tag, store_condition, store_reg, trap_if,
};

#[derive(Clone, Copy)]
pub(super) enum FloatOp {
    Add,
    Sub,
    Mul,
    Div,
}

pub(super) fn emit_equality(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    a: Reg,
    b: Reg,
    negated: bool,
) -> Value {
    let EmitContext {
        regs, exit, kinds, ..
    } = context;
    let kind = kinds[a as usize];
    if let Some(kind) = kind {
        if kind == ScalarKind::Float {
            let a = load_float(builder, regs, a);
            let b = load_float(builder, regs, b);
            return builder.ins().fcmp(
                if negated {
                    FloatCC::NotEqual
                } else {
                    FloatCC::Equal
                },
                a,
                b,
            );
        }
        let a = load_reg(builder, regs, a);
        let b = load_reg(builder, regs, b);
        return builder.ins().icmp(
            if negated {
                IntCC::NotEqual
            } else {
                IntCC::Equal
            },
            a,
            b,
        );
    }
    let a_tag = load_tag(builder, regs, a);
    let b_tag = load_tag(builder, regs, b);
    let matching = builder.ins().icmp(IntCC::Equal, a_tag, b_tag);
    let mut scalar = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_INT);
    for tag in [SLOT_FLOAT, SLOT_BOOL, SLOT_UNIT] {
        let matches = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, tag);
        scalar = builder.ins().bor(scalar, matches);
    }
    let supported = builder.ins().band(matching, scalar);
    let unsupported = builder.ins().icmp_imm_s(IntCC::Equal, supported, 0);
    fallback_if(builder, regs, unsupported, exit, pc);

    let floating = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_FLOAT);
    let floats = builder.create_block();
    let integers = builder.create_block();
    let joined = builder.create_block();
    builder.append_block_param(joined, types::I8);
    builder.ins().brif(floating, floats, &[], integers, &[]);

    builder.switch_to_block(floats);
    let a_float = load_float(builder, regs, a);
    let b_float = load_float(builder, regs, b);
    let value = builder.ins().fcmp(
        if negated {
            FloatCC::NotEqual
        } else {
            FloatCC::Equal
        },
        a_float,
        b_float,
    );
    let value = [value.into()];
    builder.ins().jump(joined, &value);

    builder.switch_to_block(integers);
    let a = load_reg(builder, regs, a);
    let b = load_reg(builder, regs, b);
    let value = builder.ins().icmp(
        if negated {
            IntCC::NotEqual
        } else {
            IntCC::Equal
        },
        a,
        b,
    );
    let value = [value.into()];
    builder.ins().jump(joined, &value);

    builder.switch_to_block(joined);
    builder.block_params(joined)[0]
}

pub(super) fn emit_ordering(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    a: Reg,
    b: Reg,
    integer: IntCC,
    float: FloatCC,
) -> Value {
    let EmitContext {
        regs, exit, kinds, ..
    } = context;
    let kind = kinds[a as usize];
    match kind {
        Some(ScalarKind::Int) => {
            let a = load_reg(builder, regs, a);
            let b = load_reg(builder, regs, b);
            return builder.ins().icmp(integer, a, b);
        }
        Some(ScalarKind::Float) => {
            let a = load_float(builder, regs, a);
            let b = load_float(builder, regs, b);
            return builder.ins().fcmp(float, a, b);
        }
        Some(ScalarKind::Fixed(kind)) => {
            let a = load_reg(builder, regs, a);
            let b = load_reg(builder, regs, b);
            let condition = if kind.signed() {
                integer
            } else {
                integer.unsigned()
            };
            return builder.ins().icmp(condition, a, b);
        }
        _ => {}
    }
    let a_tag = load_tag(builder, regs, a);
    let b_tag = load_tag(builder, regs, b);
    let different = builder.ins().icmp(IntCC::NotEqual, a_tag, b_tag);
    let integer_tag = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_INT);
    let float_tag = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_FLOAT);
    let scalar = builder.ins().bor(integer_tag, float_tag);
    let unsupported_tag = builder.ins().icmp_imm_s(IntCC::Equal, scalar, 0);
    let unsupported = builder.ins().bor(different, unsupported_tag);
    fallback_if(builder, regs, unsupported, exit, pc);

    let floats = builder.create_block();
    let integers = builder.create_block();
    let joined = builder.create_block();
    builder.append_block_param(joined, types::I8);
    builder.ins().brif(float_tag, floats, &[], integers, &[]);

    builder.switch_to_block(floats);
    let a_float = load_float(builder, regs, a);
    let b_float = load_float(builder, regs, b);
    let value = builder.ins().fcmp(float, a_float, b_float);
    let value = [value.into()];
    builder.ins().jump(joined, &value);

    builder.switch_to_block(integers);
    let a = load_reg(builder, regs, a);
    let b = load_reg(builder, regs, b);
    let value = builder.ins().icmp(integer, a, b);
    let value = [value.into()];
    builder.ins().jump(joined, &value);

    builder.switch_to_block(joined);
    builder.block_params(joined)[0]
}

pub(super) fn emit_div(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    operands: (Reg, Reg),
    remainder: bool,
) {
    let (lhs, rhs) = operands;
    let lhs = load_reg(builder, context.regs, lhs);
    let rhs = load_reg(builder, context.regs, rhs);
    emit_checked_div(builder, context, pc, dst, (lhs, rhs), remainder);
}

pub(super) fn emit_float(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    operands: (Reg, Reg),
    operation: FloatOp,
) {
    let regs = context.regs;
    let (a, b) = operands;
    let a = load_float(builder, regs, a);
    let b = load_float(builder, regs, b);
    if matches!(operation, FloatOp::Div) {
        let zero = builder.ins().f64const(Ieee64::with_bits(0));
        let zero = builder.ins().fcmp(FloatCC::Equal, b, zero);
        trap_if(builder, context, zero, pc, NativeTrapKind::DivByZero);
    }
    let value = match operation {
        FloatOp::Add => builder.ins().fadd(a, b),
        FloatOp::Sub => builder.ins().fsub(a, b),
        FloatOp::Mul => builder.ins().fmul(a, b),
        FloatOp::Div => builder.ins().fdiv(a, b),
    };
    let kind = match operation {
        FloatOp::Add => NativeTrapKind::FloatAddOverflow,
        FloatOp::Sub => NativeTrapKind::FloatSubOverflow,
        FloatOp::Mul => NativeTrapKind::FloatMulOverflow,
        FloatOp::Div => NativeTrapKind::FloatDivOverflow,
    };
    let bits = builder
        .ins()
        .bitcast(types::I64, MemFlagsData::new(), value);
    let exponent = builder
        .ins()
        .iconst(types::I64, 0x7ff0_0000_0000_0000_u64 as i64);
    let masked = builder.ins().band(bits, exponent);
    let non_finite = builder.ins().icmp(IntCC::Equal, masked, exponent);
    trap_if(builder, context, non_finite, pc, kind);
    store_reg(builder, regs, dst, bits, ScalarKind::Float);
}

pub(super) fn emit_div_imm(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    operand: (Reg, i64),
    remainder: bool,
) {
    let EmitContext { regs, sign, .. } = context;
    let (src, immediate) = operand;
    let lhs = load_reg(builder, regs, src);
    let magnitude = immediate.unsigned_abs();
    if magnitude.is_power_of_two() {
        let mask = builder.ins().iconst(types::I64, (magnitude - 1) as i64);
        let nonnegative = sign.nonnegative_at(pc, src);
        let (adjusted, bias) = if nonnegative {
            (lhs, builder.ins().iconst(types::I64, 0))
        } else {
            let shift = builder.ins().iconst(types::I64, 63);
            let sign = builder.ins().sshr(lhs, shift);
            let bias = builder.ins().band(sign, mask);
            (builder.ins().iadd(lhs, bias), bias)
        };
        let value = if remainder {
            let masked = builder.ins().band(adjusted, mask);
            builder.ins().isub(masked, bias)
        } else {
            let shift = builder
                .ins()
                .iconst(types::I64, magnitude.trailing_zeros() as i64);
            let quotient = builder.ins().sshr(adjusted, shift);
            if immediate < 0 {
                if immediate == -1 {
                    let overflow = builder.ins().icmp_imm_s(IntCC::Equal, lhs, i64::MIN);
                    trap_if(builder, context, overflow, pc, NativeTrapKind::DivOverflow);
                }
                builder.ins().ineg(quotient)
            } else {
                quotient
            }
        };
        store_reg(builder, regs, dst, value, ScalarKind::Int);
        return;
    }
    let rhs = builder.ins().iconst(types::I64, immediate);
    emit_checked_div(builder, context, pc, dst, (lhs, rhs), remainder);
}

/// A pooled constant as the native scalar it is, when it fits a machine word.
pub(crate) fn native_number(program: &Program, index: u32) -> Option<NativeValue> {
    let number = program.numbers.get(index as usize)?;
    let value = match *number {
        crate::vm::code::Number::Fixed(value) => crate::interp::value::Value::Fixed(value),
        crate::vm::code::Number::Raw(value) => crate::interp::value::Value::Raw(value),
    };
    scalar_ref(&value)
}

/// Whether a numeric instruction lowers: its domain fits a machine word, and
/// a raw float remainder, which Cranelift has no instruction for, stays on
/// the VM.
pub(crate) fn native_numeric(numeric: crate::vm::code::Numeric) -> bool {
    match numeric.kind {
        NumKind::Raw(_) => numeric.op != NumOp::Rem,
        kind => ScalarType::of(kind).is_some(),
    }
}

/// Fixed-width and raw float arithmetic and bits. A result outside the
/// domain, a zero divisor or a shift count outside the width hands the
/// instruction back to the VM, which reports the panic with its domain.
pub(super) fn emit_numeric(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    (a, b): (Reg, Option<Reg>),
    numeric: crate::vm::code::Numeric,
) {
    let EmitContext { regs, exit, .. } = context;
    let kind = match numeric.kind {
        NumKind::Raw(kind) => {
            emit_raw(builder, regs, dst, (a, b), numeric.op, kind);
            return;
        }
        NumKind::Int(kind) => kind,
    };
    let lhs = load_reg(builder, regs, a);
    let rhs = b.map(|b| load_reg(builder, regs, b));
    let rhs = || rhs.expect("a binary operand");
    let wide = kind.bits() == 64;
    let mut outside = None;
    let value = match numeric.op {
        NumOp::Add | NumOp::Sub | NumOp::Mul if wide && kind.signed() => {
            let (value, overflow) = match numeric.op {
                NumOp::Add => builder.ins().sadd_overflow(lhs, rhs()),
                NumOp::Sub => builder.ins().ssub_overflow(lhs, rhs()),
                _ => builder.ins().smul_overflow(lhs, rhs()),
            };
            outside = Some(overflow);
            value
        }
        NumOp::Add | NumOp::Sub | NumOp::Mul if wide => {
            let (value, overflow) = match numeric.op {
                NumOp::Add => builder.ins().uadd_overflow(lhs, rhs()),
                NumOp::Sub => builder.ins().usub_overflow(lhs, rhs()),
                _ => builder.ins().umul_overflow(lhs, rhs()),
            };
            outside = Some(overflow);
            value
        }
        NumOp::Add | NumOp::Sub | NumOp::Mul | NumOp::Neg => {
            let value = match numeric.op {
                NumOp::Add => builder.ins().iadd(lhs, rhs()),
                NumOp::Sub => builder.ins().isub(lhs, rhs()),
                NumOp::Mul => builder.ins().imul(lhs, rhs()),
                _ => builder.ins().ineg(lhs),
            };
            let canonical = canonical_word(builder, kind, value);
            outside = Some(builder.ins().icmp(IntCC::NotEqual, canonical, value));
            value
        }
        NumOp::Div | NumOp::Rem => {
            let zero = builder.ins().icmp_imm_s(IntCC::Equal, rhs(), 0);
            fallback_if(builder, regs, zero, exit, pc);
            if kind.signed() {
                let value = if numeric.op == NumOp::Div {
                    builder.ins().sdiv(lhs, rhs())
                } else {
                    builder.ins().srem(lhs, rhs())
                };
                let canonical = canonical_word(builder, kind, value);
                outside = Some(builder.ins().icmp(IntCC::NotEqual, canonical, value));
                value
            } else if numeric.op == NumOp::Div {
                builder.ins().udiv(lhs, rhs())
            } else {
                builder.ins().urem(lhs, rhs())
            }
        }
        NumOp::BitAnd => builder.ins().band(lhs, rhs()),
        NumOp::BitOr => builder.ins().bor(lhs, rhs()),
        NumOp::BitXor => builder.ins().bxor(lhs, rhs()),
        NumOp::BitNot => {
            let value = builder.ins().bnot(lhs);
            canonical_word(builder, kind, value)
        }
        NumOp::Shl | NumOp::Shr => {
            let count = rhs();
            let invalid = builder.ins().icmp_imm_u(
                IntCC::UnsignedGreaterThanOrEqual,
                count,
                i64::from(kind.bits()),
            );
            fallback_if(builder, regs, invalid, exit, pc);
            match (numeric.op, kind.signed()) {
                (NumOp::Shl, _) => {
                    let value = builder.ins().ishl(lhs, count);
                    canonical_word(builder, kind, value)
                }
                (_, true) => builder.ins().sshr(lhs, count),
                (_, false) => builder.ins().ushr(lhs, count),
            }
        }
    };
    if let Some(outside) = outside {
        fallback_if(builder, regs, outside, exit, pc);
    }
    let stored = match kind {
        IntKind::I64 => ScalarKind::Int,
        kind => ScalarKind::Fixed(kind),
    };
    store_reg(builder, regs, dst, value, stored);
}

fn emit_checked_div(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    operands: (Value, Value),
    remainder: bool,
) {
    let (lhs, rhs) = operands;
    let zero = builder.ins().icmp_imm_s(IntCC::Equal, rhs, 0);
    trap_if(
        builder,
        context,
        zero,
        pc,
        if remainder {
            NativeTrapKind::RemByZero
        } else {
            NativeTrapKind::DivByZero
        },
    );
    let minimum = builder.ins().iconst(types::I64, i64::MIN);
    let negative_one = builder.ins().iconst(types::I64, -1);
    let minimum = builder.ins().icmp(IntCC::Equal, lhs, minimum);
    let negative_one = builder.ins().icmp(IntCC::Equal, rhs, negative_one);
    let overflow = builder.ins().band(minimum, negative_one);
    let value = if remainder {
        let wrapped = builder.create_block();
        let ordinary = builder.create_block();
        let joined = builder.create_block();
        builder.append_block_param(joined, types::I64);
        builder.ins().brif(overflow, wrapped, &[], ordinary, &[]);
        builder.switch_to_block(wrapped);
        let zero = builder.ins().iconst(types::I64, 0);
        let zero = [zero.into()];
        builder.ins().jump(joined, &zero);
        builder.switch_to_block(ordinary);
        let value = builder.ins().srem(lhs, rhs);
        let value = [value.into()];
        builder.ins().jump(joined, &value);
        builder.switch_to_block(joined);
        builder.block_params(joined)[0]
    } else {
        trap_if(builder, context, overflow, pc, NativeTrapKind::DivOverflow);
        builder.ins().sdiv(lhs, rhs)
    };
    store_reg(builder, context.regs, dst, value, ScalarKind::Int);
}

/// IEEE 754 arithmetic in the value's width; a NaN result becomes the
/// canonical quiet NaN ([ADR-0157]).
fn emit_raw(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    dst: Reg,
    (a, b): (Reg, Option<Reg>),
    op: NumOp,
    kind: FloatKind,
) {
    let (float, word) = match kind {
        FloatKind::F32 => (types::F32, types::I32),
        FloatKind::F64 => (types::F64, types::I64),
    };
    let load = |builder: &mut FunctionBuilder<'_>, reg: Reg| {
        let bits = load_reg(builder, regs, reg);
        let bits = if word == types::I64 {
            bits
        } else {
            builder.ins().ireduce(word, bits)
        };
        builder.ins().bitcast(float, MemFlagsData::new(), bits)
    };
    let lhs = load(builder, a);
    let value = match op {
        NumOp::Neg => builder.ins().fneg(lhs),
        _ => {
            let rhs = load(builder, b.expect("a binary operand"));
            match op {
                NumOp::Add => builder.ins().fadd(lhs, rhs),
                NumOp::Sub => builder.ins().fsub(lhs, rhs),
                NumOp::Mul => builder.ins().fmul(lhs, rhs),
                NumOp::Div => builder.ins().fdiv(lhs, rhs),
                _ => unreachable!("only arithmetic lowers on a raw float"),
            }
        }
    };
    let nan = builder.ins().fcmp(FloatCC::Unordered, value, value);
    let bits = builder.ins().bitcast(word, MemFlagsData::new(), value);
    let bits = if word == types::I64 {
        bits
    } else {
        builder.ins().uextend(types::I64, bits)
    };
    let canonical = builder
        .ins()
        .iconst(types::I64, kind.canonical_nan() as i64);
    let bits = builder.ins().select(nan, canonical, bits);
    store_reg(builder, regs, dst, bits, ScalarKind::Raw(kind));
}

/// An integer word brought back to its domain's canonical form: the low
/// `bits` sign- or zero-extended.
fn canonical_word(builder: &mut FunctionBuilder<'_>, kind: IntKind, value: Value) -> Value {
    let narrow = match kind.bits() {
        8 => types::I8,
        16 => types::I16,
        32 => types::I32,
        _ => return value,
    };
    let low = builder.ins().ireduce(narrow, value);
    if kind.signed() {
        builder.ins().sextend(types::I64, low)
    } else {
        builder.ins().uextend(types::I64, low)
    }
}

#[derive(Clone, Copy)]
pub(super) enum CheckedOp {
    Add,
    Sub,
    Mul,
}

pub(super) fn emit_checked(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    op: CheckedOp,
    a: Value,
    b: Value,
) -> Value {
    let (value, overflow, trap) = match op {
        CheckedOp::Add => {
            let (value, overflow) = builder.ins().sadd_overflow(a, b);
            (value, overflow, NativeTrapKind::AddOverflow)
        }
        CheckedOp::Sub => {
            let (value, overflow) = builder.ins().ssub_overflow(a, b);
            (value, overflow, NativeTrapKind::SubOverflow)
        }
        CheckedOp::Mul => {
            let (value, overflow) = builder.ins().smul_overflow(a, b);
            (value, overflow, NativeTrapKind::MulOverflow)
        }
    };
    trap_if(builder, context, overflow, pc, trap);
    value
}

pub(super) fn emit_checked_int(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    (a, b): (Reg, Reg),
    op: CheckedOp,
) {
    let regs = context.regs;
    let a = load_reg(builder, regs, a);
    let b = load_reg(builder, regs, b);
    let value = emit_checked(builder, context, pc, op, a, b);
    store_reg(builder, regs, dst, value, ScalarKind::Int);
}

pub(super) fn emit_checked_imm(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    (src, immediate): (Reg, i64),
    op: CheckedOp,
) {
    let regs = context.regs;
    let value = load_reg(builder, regs, src);
    let fits = |combine: fn(u64, u64) -> Option<u64>| {
        u64::try_from(immediate).ok().is_some_and(|immediate| {
            context
                .sign
                .upper_bound_at(pc, src)
                .and_then(|bound| combine(bound, immediate))
                .is_some_and(|bound| bound <= i64::MAX as u64)
        })
    };
    let proven = match op {
        CheckedOp::Add => {
            fits(u64::checked_add).then(|| builder.ins().iadd_imm_s(value, immediate))
        }
        CheckedOp::Mul => {
            fits(u64::checked_mul).then(|| builder.ins().imul_imm_s(value, immediate))
        }
        CheckedOp::Sub => None,
    };
    let value = proven.unwrap_or_else(|| {
        let immediate = builder.ins().iconst(types::I64, immediate);
        emit_checked(builder, context, pc, op, value, immediate)
    });
    store_reg(builder, regs, dst, value, ScalarKind::Int);
}

pub(super) fn emit_int_negate(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
) {
    let regs = context.regs;
    let value = load_reg(builder, regs, src);
    let minimum = builder.ins().iconst(types::I64, i64::MIN);
    let overflow = builder.ins().icmp(IntCC::Equal, value, minimum);
    trap_if(builder, context, overflow, pc, NativeTrapKind::NegOverflow);
    let value = builder.ins().ineg(value);
    store_reg(builder, regs, dst, value, ScalarKind::Int);
}

pub(super) fn emit_ordering_op(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    (a, b): (Reg, Reg),
    (integer, float): (IntCC, FloatCC),
) {
    let value = emit_ordering(builder, context, pc, a, b, integer, float);
    store_condition(builder, context.regs, dst, value);
}

pub(super) fn emit_count_ones(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    dst: Reg,
    start: Reg,
) {
    let regs = context.regs;
    let value = load_reg(builder, regs, start);
    // A narrow signed word is sign-extended; count only its own width.
    let value = match context.kinds[start as usize] {
        Some(ScalarKind::Fixed(kind)) if kind.bits() < 64 => {
            builder.ins().band_imm_u(value, (1i64 << kind.bits()) - 1)
        }
        _ => value,
    };
    let count = builder.ins().popcnt(value);
    store_reg(builder, regs, dst, count, ScalarKind::Int);
}
