use cranelift::codegen::ir::MemFlagsData;
use cranelift::prelude::{FloatCC, FunctionBuilder, Ieee64, InstBuilder, IntCC, Value, types};

use crate::native::helpers::scalar_ref;
use crate::native::registers::NativeRegisters;
use crate::native::{
    NativeTrapKind, NativeValue, SLOT_BOOL, SLOT_FLOAT, SLOT_INT, SLOT_UNIT, ScalarKind,
};
use crate::numeric::{FloatKind, IntKind, NumKind, NumOp};
use crate::vm::Program;
use crate::vm::code::{Op, Reg, ScalarType};

use super::{
    EmitContext, fallback_if, load_float, lost_scalar_eligibility, store_condition, store_float,
    store_reg, trap_if,
};

#[derive(Clone, Copy)]
enum FloatOp {
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Clone, Copy)]
pub(super) enum CheckedOp {
    Add,
    Sub,
    Mul,
}

pub(in crate::native) fn native_number(program: &Program, index: u32) -> Option<NativeValue> {
    let number = program.numbers.get(index as usize)?;
    let value = match *number {
        crate::vm::code::Number::Fixed(value) => crate::interp::value::Value::Fixed(value),
        crate::vm::code::Number::Raw(value) => crate::interp::value::Value::Raw(value),
    };
    scalar_ref(&value)
}

/// Cranelift has no raw float remainder, and a 64-bit negation or signed quotient has no wider word to range-check, so those stay on the VM.
pub(in crate::native) fn native_numeric(numeric: crate::vm::code::Numeric) -> bool {
    match (numeric.kind, numeric.op) {
        (NumKind::Raw(_), op) => op != NumOp::Rem,
        (NumKind::Int(kind), NumOp::Neg) if kind.bits() == 64 => false,
        (NumKind::Int(IntKind::I64), NumOp::Div) => false,
        (kind @ NumKind::Int(_), _) => ScalarType::of(kind).is_some(),
    }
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

pub(super) fn emit_count_ones(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    dst: Reg,
    start: Reg,
) {
    let regs = context.regs;
    let value = regs.value(builder, start);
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

pub(super) fn emit_arithmetic_op(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    pc: usize,
    context: EmitContext<'_>,
) -> Result<(), String> {
    let regs = context.regs;
    match op {
        Op::AddInt(dst, a, b) => {
            emit_checked_int(builder, context, pc, dst, (a, b), CheckedOp::Add);
        }
        Op::SubInt(dst, a, b) => {
            emit_checked_int(builder, context, pc, dst, (a, b), CheckedOp::Sub);
        }
        Op::MulInt(dst, a, b) => {
            emit_checked_int(builder, context, pc, dst, (a, b), CheckedOp::Mul);
        }
        Op::AddIntImm(dst, src, immediate) => {
            emit_checked_imm(builder, context, pc, dst, (src, immediate), CheckedOp::Add);
        }
        Op::SubIntImm(dst, src, immediate) => {
            emit_checked_imm(builder, context, pc, dst, (src, immediate), CheckedOp::Sub);
        }
        Op::MulIntImm(dst, src, immediate) => {
            emit_checked_imm(builder, context, pc, dst, (src, immediate), CheckedOp::Mul);
        }
        Op::DivInt(dst, a, b) => emit_div(builder, context, pc, dst, (a, b), false),
        Op::RemInt(dst, a, b) => emit_div(builder, context, pc, dst, (a, b), true),
        Op::DivIntImm(dst, src, value) => {
            emit_div_imm(builder, context, pc, dst, (src, value), false);
        }
        Op::RemIntImm(dst, src, value) => {
            emit_div_imm(builder, context, pc, dst, (src, value), true);
        }
        Op::NegInt(dst, src) => emit_int_negate(builder, context, pc, dst, src),
        Op::AddFloat(dst, a, b) => emit_float(builder, context, pc, dst, (a, b), FloatOp::Add),
        Op::SubFloat(dst, a, b) => emit_float(builder, context, pc, dst, (a, b), FloatOp::Sub),
        Op::MulFloat(dst, a, b) => emit_float(builder, context, pc, dst, (a, b), FloatOp::Mul),
        Op::DivFloat(dst, a, b) => emit_float(builder, context, pc, dst, (a, b), FloatOp::Div),
        Op::NegFloat(dst, src) => {
            let value = load_float(builder, regs, src);
            let value = builder.ins().fneg(value);
            store_float(builder, regs, dst, value);
        }
        Op::Numeric(dst, a, b, numeric) => {
            emit_numeric(builder, context, pc, dst, (a, Some(b)), numeric);
        }
        Op::NumericUnary(dst, src, numeric) => {
            emit_numeric(builder, context, pc, dst, (src, None), numeric);
        }
        Op::Not(dst, src) => {
            let value = regs.value(builder, src);
            let value = builder.ins().icmp_imm_s(IntCC::Equal, value, 0);
            store_condition(builder, regs, dst, value);
        }
        Op::Eq(dst, a, b) | Op::Ne(dst, a, b) => {
            let value = emit_equality(builder, context, pc, a, b, matches!(op, Op::Ne(..)));
            store_condition(builder, regs, dst, value);
        }
        Op::Lt(dst, a, b) => emit_ordering_op(
            builder,
            context,
            pc,
            dst,
            (a, b),
            (IntCC::SignedLessThan, FloatCC::LessThan),
        ),
        Op::Le(dst, a, b) => emit_ordering_op(
            builder,
            context,
            pc,
            dst,
            (a, b),
            (IntCC::SignedLessThanOrEqual, FloatCC::LessThanOrEqual),
        ),
        Op::Gt(dst, a, b) => emit_ordering_op(
            builder,
            context,
            pc,
            dst,
            (a, b),
            (IntCC::SignedGreaterThan, FloatCC::GreaterThan),
        ),
        Op::Ge(dst, a, b) => emit_ordering_op(
            builder,
            context,
            pc,
            dst,
            (a, b),
            (IntCC::SignedGreaterThanOrEqual, FloatCC::GreaterThanOrEqual),
        ),
        _ => return Err(lost_scalar_eligibility(pc)),
    }
    Ok(())
}

fn emit_checked_int(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    (a, b): (Reg, Reg),
    op: CheckedOp,
) {
    let regs = context.regs;
    let a = regs.value(builder, a);
    let b = regs.value(builder, b);
    let value = emit_checked(builder, context, pc, op, a, b);
    store_reg(builder, regs, dst, value, ScalarKind::Int);
}

fn emit_checked_imm(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    (src, immediate): (Reg, i64),
    op: CheckedOp,
) {
    let regs = context.regs;
    let value = regs.value(builder, src);
    let fits = |combine: fn(u64, u64) -> Option<u64>| {
        u64::try_from(immediate).ok().is_some_and(|immediate| {
            context
                .sign
                .upper_bound_at(pc, src)
                .and_then(|bound| combine(bound, immediate))
                .is_some_and(|bound| i64::try_from(bound).is_ok())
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

fn emit_div(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    operands: (Reg, Reg),
    remainder: bool,
) {
    let (lhs, rhs) = operands;
    let lhs = context.regs.value(builder, lhs);
    let rhs = context.regs.value(builder, rhs);
    emit_checked_div(builder, context, pc, dst, (lhs, rhs), remainder);
}

fn emit_div_imm(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    operand: (Reg, i64),
    remainder: bool,
) {
    let EmitContext { regs, sign, .. } = context;
    let (src, immediate) = operand;
    let lhs = regs.value(builder, src);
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
                .iconst(types::I64, i64::from(magnitude.trailing_zeros()));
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

fn emit_int_negate(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
) {
    let regs = context.regs;
    let value = regs.value(builder, src);
    let minimum = builder.ins().iconst(types::I64, i64::MIN);
    let overflow = builder.ins().icmp(IntCC::Equal, value, minimum);
    trap_if(builder, context, overflow, pc, NativeTrapKind::NegOverflow);
    let value = builder.ins().ineg(value);
    store_reg(builder, regs, dst, value, ScalarKind::Int);
}

fn emit_float(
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

/// A result outside the domain, a zero divisor or a wide shift hands the instruction back to the VM.
fn emit_numeric(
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
    let lhs = regs.value(builder, a);
    let rhs = b.map(|operand| regs.value(builder, operand));
    let rhs = || rhs.expect("a binary operand");
    let wide = kind.bits() == 64;
    let mut outside = None;
    let value = match numeric.op {
        NumOp::Add | NumOp::Sub | NumOp::Mul if wide => {
            let (value, overflow) =
                emit_wide_overflowing(builder, numeric.op, kind.signed(), lhs, rhs());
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
            let (value, range_check) = emit_division(builder, numeric.op, kind, lhs, rhs());
            outside = range_check;
            value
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

fn emit_equality(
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
        let a = regs.value(builder, a);
        let b = regs.value(builder, b);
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
    let a_tag = regs.tag(builder, a);
    let b_tag = regs.tag(builder, b);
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
    let a = regs.value(builder, a);
    let b = regs.value(builder, b);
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

fn emit_ordering_op(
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

/// A NaN result becomes the canonical quiet NaN ([ADR-0157]).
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
        let bits = regs.value(builder, reg);
        let bits = if word == types::I64 {
            bits
        } else {
            builder.ins().ireduce(word, bits)
        };
        builder.ins().bitcast(float, MemFlagsData::new(), bits)
    };
    let lhs = load(builder, a);
    let value = if op == NumOp::Neg {
        builder.ins().fneg(lhs)
    } else {
        let rhs = load(builder, b.expect("a binary operand"));
        match op {
            NumOp::Add => builder.ins().fadd(lhs, rhs),
            NumOp::Sub => builder.ins().fsub(lhs, rhs),
            NumOp::Mul => builder.ins().fmul(lhs, rhs),
            NumOp::Div => builder.ins().fdiv(lhs, rhs),
            _ => unreachable!("only arithmetic lowers on a raw float"),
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

/// The result and its overflow flag.
fn emit_wide_overflowing(
    builder: &mut FunctionBuilder<'_>,
    op: NumOp,
    signed: bool,
    lhs: Value,
    rhs: Value,
) -> (Value, Value) {
    match (op, signed) {
        (NumOp::Add, true) => builder.ins().sadd_overflow(lhs, rhs),
        (NumOp::Sub, true) => builder.ins().ssub_overflow(lhs, rhs),
        (_, true) => builder.ins().smul_overflow(lhs, rhs),
        (NumOp::Add, false) => builder.ins().uadd_overflow(lhs, rhs),
        (NumOp::Sub, false) => builder.ins().usub_overflow(lhs, rhs),
        (_, false) => builder.ins().umul_overflow(lhs, rhs),
    }
}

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

/// The quotient or remainder, and for a signed kind whether it left the kind's range.
fn emit_division(
    builder: &mut FunctionBuilder<'_>,
    op: NumOp,
    kind: IntKind,
    lhs: Value,
    rhs: Value,
) -> (Value, Option<Value>) {
    if kind.signed() {
        let value = if op == NumOp::Div {
            builder.ins().sdiv(lhs, rhs)
        } else {
            builder.ins().srem(lhs, rhs)
        };
        let canonical = canonical_word(builder, kind, value);
        let outside = builder.ins().icmp(IntCC::NotEqual, canonical, value);
        (value, Some(outside))
    } else if op == NumOp::Div {
        (builder.ins().udiv(lhs, rhs), None)
    } else {
        (builder.ins().urem(lhs, rhs), None)
    }
}

fn emit_ordering(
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
            let a = regs.value(builder, a);
            let b = regs.value(builder, b);
            return builder.ins().icmp(integer, a, b);
        }
        Some(ScalarKind::Float) => {
            let a = load_float(builder, regs, a);
            let b = load_float(builder, regs, b);
            return builder.ins().fcmp(float, a, b);
        }
        Some(ScalarKind::Fixed(kind)) => {
            let a = regs.value(builder, a);
            let b = regs.value(builder, b);
            let condition = if kind.signed() {
                integer
            } else {
                integer.unsigned()
            };
            return builder.ins().icmp(condition, a, b);
        }
        _ => {}
    }
    let a_tag = regs.tag(builder, a);
    let b_tag = regs.tag(builder, b);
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
    let a = regs.value(builder, a);
    let b = regs.value(builder, b);
    let value = builder.ins().icmp(integer, a, b);
    let value = [value.into()];
    builder.ins().jump(joined, &value);

    builder.switch_to_block(joined);
    builder.block_params(joined)[0]
}
