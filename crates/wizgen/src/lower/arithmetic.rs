use cranelift::codegen::ir::{FuncRef, MemFlagsData};
use cranelift::prelude::{
    Block, FloatCC, FunctionBuilder, Ieee64, InstBuilder, IntCC, Value, types,
};
use wizexec::compiled::abi::TrapKind;
use wizir::code::Op;
use wizir::numeric::FloatKind;

use super::layouts::Scalar;

pub(super) fn emit(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    scalar: Scalar,
    left: Value,
    right: Option<Value>,
    trap: Block,
    rem_float: FuncRef,
) -> Result<Value, String> {
    match op {
        Op::AddInt(..) | Op::AddIntImm(..) => {
            expect_scalar(scalar, Scalar::Int)?;
            let rhs = integer_operand(builder, op, right)?;
            Ok(checked(builder, left, rhs, TrapKind::AddOverflow, trap))
        }
        Op::SubInt(..) | Op::SubIntImm(..) => {
            expect_scalar(scalar, Scalar::Int)?;
            let rhs = integer_operand(builder, op, right)?;
            Ok(checked(builder, left, rhs, TrapKind::SubOverflow, trap))
        }
        Op::MulInt(..) | Op::MulIntImm(..) => {
            expect_scalar(scalar, Scalar::Int)?;
            let rhs = integer_operand(builder, op, right)?;
            Ok(checked(builder, left, rhs, TrapKind::MulOverflow, trap))
        }
        Op::DivInt(..) | Op::DivIntImm(..) => {
            expect_scalar(scalar, Scalar::Int)?;
            let rhs = integer_operand(builder, op, right)?;
            Ok(divide(builder, left, rhs, false, trap))
        }
        Op::RemInt(..) | Op::RemIntImm(..) => {
            expect_scalar(scalar, Scalar::Int)?;
            let rhs = integer_operand(builder, op, right)?;
            Ok(divide(builder, left, rhs, true, trap))
        }
        Op::NegInt(..) => {
            expect_scalar(scalar, Scalar::Int)?;
            expect_unary(right)?;
            let zero = builder.ins().iconst(types::I64, 0);
            Ok(checked(builder, zero, left, TrapKind::NegOverflow, trap))
        }
        Op::AddFloat(..)
        | Op::SubFloat(..)
        | Op::MulFloat(..)
        | Op::DivFloat(..)
        | Op::RemFloat(..) => {
            expect_scalar(scalar, Scalar::Float)?;
            let rhs = binary(right)?;
            Ok(float_binary(builder, op, left, rhs, trap, rem_float))
        }
        Op::NegFloat(..) => {
            expect_scalar(scalar, Scalar::Float)?;
            expect_unary(right)?;
            Ok(builder.ins().fneg(left))
        }
        Op::Not(..) => {
            expect_scalar(scalar, Scalar::Bool)?;
            expect_unary(right)?;
            Ok(builder.ins().icmp_imm_s(IntCC::Equal, left, 0))
        }
        Op::Eq(..) | Op::Ne(..) | Op::Lt(..) | Op::Le(..) | Op::Gt(..) | Op::Ge(..) => {
            let rhs = binary(right)?;
            compare(builder, op, scalar, left, rhs)
        }
        _ => Err(format!("native arithmetic does not lower {op:?}")),
    }
}

fn expect_scalar(actual: Scalar, expected: Scalar) -> Result<(), String> {
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "native arithmetic expected {expected:?}, found {actual:?}"
        ))
    }
}

fn binary(right: Option<Value>) -> Result<Value, String> {
    right.ok_or_else(|| "native arithmetic is missing its right operand".to_owned())
}

fn expect_unary(right: Option<Value>) -> Result<(), String> {
    if right.is_none() {
        Ok(())
    } else {
        Err("native unary arithmetic has a right operand".to_owned())
    }
}

fn integer_operand(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    right: Option<Value>,
) -> Result<Value, String> {
    let immediate = match op {
        Op::AddIntImm(_, _, value)
        | Op::SubIntImm(_, _, value)
        | Op::MulIntImm(_, _, value)
        | Op::DivIntImm(_, _, value)
        | Op::RemIntImm(_, _, value) => Some(value),
        _ => None,
    };
    match immediate {
        Some(value) => {
            expect_unary(right)?;
            Ok(builder.ins().iconst(types::I64, value))
        }
        None => binary(right),
    }
}

fn trap_if(builder: &mut FunctionBuilder<'_>, failed: Value, kind: TrapKind, trap: Block) {
    let continued = builder.create_block();
    let kind = builder.ins().iconst(types::I32, kind as i64);
    builder
        .ins()
        .brif(failed, trap, &[kind.into()], continued, &[]);
    builder.switch_to_block(continued);
}

fn checked(
    builder: &mut FunctionBuilder<'_>,
    left: Value,
    right: Value,
    kind: TrapKind,
    trap: Block,
) -> Value {
    let (value, overflow) = match kind {
        TrapKind::AddOverflow => builder.ins().sadd_overflow(left, right),
        TrapKind::SubOverflow | TrapKind::NegOverflow => builder.ins().ssub_overflow(left, right),
        TrapKind::MulOverflow => builder.ins().smul_overflow(left, right),
        _ => unreachable!("checked only emits integer add, sub, mul or negation"),
    };
    trap_if(builder, overflow, kind, trap);
    value
}

fn divide(
    builder: &mut FunctionBuilder<'_>,
    left: Value,
    right: Value,
    remainder: bool,
    trap: Block,
) -> Value {
    let zero = builder.ins().icmp_imm_s(IntCC::Equal, right, 0);
    let zero_kind = if remainder {
        TrapKind::RemByZero
    } else {
        TrapKind::DivByZero
    };
    trap_if(builder, zero, zero_kind, trap);

    let minimum = builder.ins().iconst(types::I64, i64::MIN);
    let negative_one = builder.ins().iconst(types::I64, -1);
    let minimum = builder.ins().icmp(IntCC::Equal, left, minimum);
    let negative_one = builder.ins().icmp(IntCC::Equal, right, negative_one);
    let overflow = builder.ins().band(minimum, negative_one);
    if !remainder {
        trap_if(builder, overflow, TrapKind::DivOverflow, trap);
        return builder.ins().sdiv(left, right);
    }

    let wrapped = builder.create_block();
    let ordinary = builder.create_block();
    let joined = builder.create_block();
    builder.append_block_param(joined, types::I64);
    builder.ins().brif(overflow, wrapped, &[], ordinary, &[]);

    builder.switch_to_block(wrapped);
    let zero = builder.ins().iconst(types::I64, 0);
    builder.ins().jump(joined, &[zero.into()]);

    builder.switch_to_block(ordinary);
    let value = builder.ins().srem(left, right);
    builder.ins().jump(joined, &[value.into()]);

    builder.switch_to_block(joined);
    builder.block_params(joined)[0]
}

fn float_binary(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    left: Value,
    right: Value,
    trap: Block,
    rem_float: FuncRef,
) -> Value {
    if matches!(op, Op::DivFloat(..) | Op::RemFloat(..)) {
        let zero = builder.ins().f64const(Ieee64::with_bits(0));
        let divisor_zero = builder.ins().fcmp(FloatCC::Equal, right, zero);
        let kind = if matches!(op, Op::RemFloat(..)) {
            TrapKind::RemByZero
        } else {
            TrapKind::DivByZero
        };
        trap_if(builder, divisor_zero, kind, trap);
    }

    let (value, kind) = match op {
        Op::AddFloat(..) => (builder.ins().fadd(left, right), TrapKind::FloatAddOverflow),
        Op::SubFloat(..) => (builder.ins().fsub(left, right), TrapKind::FloatSubOverflow),
        Op::MulFloat(..) => (builder.ins().fmul(left, right), TrapKind::FloatMulOverflow),
        Op::DivFloat(..) => (builder.ins().fdiv(left, right), TrapKind::FloatDivOverflow),
        Op::RemFloat(..) => {
            let call = builder.ins().call(rem_float, &[left, right]);
            (builder.inst_results(call)[0], TrapKind::FloatRemOverflow)
        }
        _ => unreachable!("float_binary only receives binary Float operations"),
    };
    let bits = builder
        .ins()
        .bitcast(types::I64, MemFlagsData::new(), value);
    let exponent = builder.ins().iconst(types::I64, 0x7ff0_0000_0000_0000);
    let masked = builder.ins().band(bits, exponent);
    let nonfinite = builder.ins().icmp(IntCC::Equal, masked, exponent);
    trap_if(builder, nonfinite, kind, trap);
    value
}

fn compare(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    scalar: Scalar,
    left: Value,
    right: Value,
) -> Result<Value, String> {
    if scalar == Scalar::Unit {
        let equal = matches!(op, Op::Eq(..) | Op::Le(..) | Op::Ge(..));
        return Ok(builder.ins().iconst(types::I8, i64::from(equal)));
    }
    if matches!(scalar, Scalar::Fixed(kind) if kind.bits() == 128) {
        return Err("native scalar comparison needs both halves of a 128-bit integer".to_owned());
    }

    let result = match scalar {
        Scalar::Float => {
            let condition = float_condition(op);
            builder.ins().fcmp(condition, left, right)
        }
        Scalar::Raw(kind) if matches!(op, Op::Eq(..) | Op::Ne(..)) => {
            let ty = raw_word(kind);
            let left = builder.ins().bitcast(ty, MemFlagsData::new(), left);
            let right = builder.ins().bitcast(ty, MemFlagsData::new(), right);
            builder
                .ins()
                .icmp(integer_condition(op, false), left, right)
        }
        Scalar::Raw(kind) => {
            let left = raw_total_key(builder, kind, left);
            let right = raw_total_key(builder, kind, right);
            builder
                .ins()
                .icmp(integer_condition(op, false), left, right)
        }
        Scalar::Fixed(kind) => {
            builder
                .ins()
                .icmp(integer_condition(op, !kind.is_signed()), left, right)
        }
        Scalar::Int | Scalar::Bool => builder
            .ins()
            .icmp(integer_condition(op, false), left, right),
        Scalar::Unit => unreachable!(),
    };
    Ok(result)
}

pub(super) fn integer_condition(op: Op, unsigned: bool) -> IntCC {
    let signed = match op {
        Op::Eq(..) => IntCC::Equal,
        Op::Ne(..) => IntCC::NotEqual,
        Op::Lt(..) => IntCC::SignedLessThan,
        Op::Le(..) => IntCC::SignedLessThanOrEqual,
        Op::Gt(..) => IntCC::SignedGreaterThan,
        Op::Ge(..) => IntCC::SignedGreaterThanOrEqual,
        _ => unreachable!("integer_condition only receives comparisons"),
    };
    if unsigned { signed.unsigned() } else { signed }
}

fn float_condition(op: Op) -> FloatCC {
    match op {
        Op::Eq(..) => FloatCC::Equal,
        Op::Ne(..) => FloatCC::NotEqual,
        Op::Lt(..) => FloatCC::LessThan,
        Op::Le(..) => FloatCC::LessThanOrEqual,
        Op::Gt(..) => FloatCC::GreaterThan,
        Op::Ge(..) => FloatCC::GreaterThanOrEqual,
        _ => unreachable!("float_condition only receives comparisons"),
    }
}

fn raw_word(kind: FloatKind) -> cranelift::prelude::Type {
    match kind {
        FloatKind::F32 => types::I32,
        FloatKind::F64 => types::I64,
    }
}

fn raw_total_key(builder: &mut FunctionBuilder<'_>, kind: FloatKind, value: Value) -> Value {
    let bits = builder
        .ins()
        .bitcast(raw_word(kind), MemFlagsData::new(), value);
    let negative = builder.ins().icmp_imm_s(IntCC::SignedLessThan, bits, 0);
    let low_mask = match kind {
        FloatKind::F32 => 0x7fff_ffff,
        FloatKind::F64 => 0x7fff_ffff_ffff_ffff,
    };
    let mask = builder.ins().iconst(raw_word(kind), low_mask);
    let inverted = builder.ins().bxor(bits, mask);
    builder.ins().select(negative, inverted, bits)
}
