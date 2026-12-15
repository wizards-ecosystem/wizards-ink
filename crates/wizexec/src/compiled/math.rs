use wizir::builtin::Builtin;
use wizir::expr::BinOp;
use wizir::numeric::{
    Family, FixedInt, FloatKind, IntFault, IntKind, IntOp, RawFloat, Target, overflow_message,
};

use super::abi::{Context, RETURNED, SiteId, Status};
use crate::interp::builtins::number::{self, Number};
use crate::interp::value::{checked_float, float_binary};

pub const NONE: u32 = 2;

const FLOAT: u32 = IntKind::ALL.len() as u32;
const RAW: u32 = FLOAT + 1;
const SOURCES: u32 = RAW + FloatKind::ALL.len() as u32;
const INTEGER_OPS: [IntOp; 10] = [
    IntOp::Add,
    IntOp::Sub,
    IntOp::Mul,
    IntOp::Div,
    IntOp::Rem,
    IntOp::Neg,
    IntOp::Abs,
    IntOp::Shl,
    IntOp::Shr,
    IntOp::Pow,
];
const FAMILIES: [Family; 3] = [Family::Checked, Family::Wrapping, Family::Saturating];
const SIMPLE: &[Builtin] = &[
    Builtin::Sqrt,
    Builtin::AbsInt,
    Builtin::AbsFloat,
    Builtin::MinInt,
    Builtin::MinFloat,
    Builtin::MaxInt,
    Builtin::MaxFloat,
    Builtin::ToBits,
    Builtin::FromBits,
    Builtin::TotalKey,
    Builtin::CountOnes,
    Builtin::CheckedAddFloat,
    Builtin::CheckedSubFloat,
    Builtin::CheckedMulFloat,
    Builtin::CheckedDivFloat,
    Builtin::CheckedRemFloat,
    Builtin::CheckedSqrt,
];
const CONVERT: u32 = SIMPLE.len() as u32;
const INTEGER: u32 = CONVERT + 2 * SOURCES;

pub fn opcode(kind: Builtin, source: Target) -> Option<u32> {
    let valid = match kind {
        Builtin::Sqrt
        | Builtin::AbsFloat
        | Builtin::MinFloat
        | Builtin::MaxFloat
        | Builtin::CheckedAddFloat
        | Builtin::CheckedSubFloat
        | Builtin::CheckedMulFloat
        | Builtin::CheckedDivFloat
        | Builtin::CheckedRemFloat
        | Builtin::CheckedSqrt => source == Target::Float,
        Builtin::AbsInt | Builtin::MinInt | Builtin::MaxInt | Builtin::CountOnes => {
            matches!(source, Target::Int(_))
        }
        Builtin::ToBits | Builtin::TotalKey => matches!(source, Target::Raw(_)),
        Builtin::FromBits => matches!(source, Target::Int(IntKind::U32 | IntKind::U64)),
        Builtin::Convert { to, .. } => matches!(
            (source, to),
            (Target::Float | Target::Int(_), Target::Int(_))
                | (Target::Int(_) | Target::Raw(_), Target::Float)
                | (Target::Float | Target::Raw(_), Target::Raw(_))
        ),
        Builtin::Integer(family, op) => {
            matches!(source, Target::Int(_))
                && (family == Family::Checked
                    || !matches!(op, IntOp::Rem | IntOp::Shl | IntOp::Shr))
        }
        _ => false,
    };
    if !valid {
        return None;
    }
    let action = match kind {
        Builtin::Convert { to, checked } => CONVERT + u32::from(checked) * SOURCES + domain(to),
        Builtin::Integer(family, op) => {
            let family = FAMILIES.iter().position(|&item| item == family)?;
            let operation = INTEGER_OPS.iter().position(|&item| item == op)?;
            INTEGER + (family * INTEGER_OPS.len() + operation) as u32
        }
        _ => SIMPLE.iter().position(|&item| item == kind)? as u32,
    };
    Some(action * SOURCES + domain(source))
}

/// # Safety
/// `context` is the running task; `out` names two writable `u64` words. `opcode` comes from
/// `opcode` for the verified source domain. Counts and exponents use their declared widths.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_math))]
pub unsafe extern "C" fn wizzy_math(
    context: *mut Context,
    opcode: u32,
    left_low: u64,
    left_high: u64,
    right_low: u64,
    right_high: u64,
    out: *mut u64,
    site: SiteId,
) -> Status {
    let action = opcode / SOURCES;
    let source = decode_domain(opcode % SOURCES);
    let kind = decode_action(action);
    let result = source
        .zip(kind)
        .ok_or_else(|| "invalid math opcode".to_owned())
        .and_then(|(source, kind)| {
            evaluate(kind, source, left_low, left_high, right_low, right_high)
        });
    let bits = match result {
        Ok(Some(bits)) => bits,
        Ok(None) => return NONE,
        Err(message) => {
            // SAFETY: The caller supplies an active context and this instruction's site.
            return unsafe { super::start::panic_at(context, site, message) };
        }
    };
    // SAFETY: The caller supplies two writable words; failure paths never write them.
    unsafe {
        out.write(bits as u64);
        out.add(1).write((bits >> 64) as u64);
    }
    RETURNED
}

fn evaluate(
    kind: Builtin,
    source: Target,
    left_low: u64,
    left_high: u64,
    right_low: u64,
    right_high: u64,
) -> Result<Option<u128>, String> {
    let left_bits = u128::from(left_low) | (u128::from(left_high) << 64);
    let right_bits = u128::from(right_low) | (u128::from(right_high) << 64);
    let left = number(source, left_bits);
    let right = number(source, right_bits);
    let answer = match kind {
        Builtin::Convert { to, checked } => match number::convert(left, to) {
            Some(value) => Some(bits(value)),
            None if checked => None,
            None => {
                return Err(format!(
                    "{} does not fit in {}",
                    number::shown(left),
                    to.name()
                ));
            }
        },
        Builtin::Sqrt => {
            let value = float(left).sqrt();
            Some(f64_bits(checked_float(value).map_err(|()| {
                format!("sqrt has no real result for {:?}", float(left))
            })?))
        }
        Builtin::CheckedSqrt => checked_float(float(left).sqrt()).ok().map(f64_bits),
        Builtin::AbsInt => {
            let value = integer(left);
            Some(
                value
                    .checked_abs()
                    .ok_or_else(|| overflow_message(value.kind(), "`abs`"))?
                    .bits(),
            )
        }
        Builtin::AbsFloat => Some(f64_bits(float(left).abs())),
        Builtin::MinInt | Builtin::MaxInt => {
            let (left, right) = (integer(left), integer(right));
            let first = match left.compare(right) {
                std::cmp::Ordering::Greater => kind == Builtin::MaxInt,
                std::cmp::Ordering::Less => kind == Builtin::MinInt,
                std::cmp::Ordering::Equal => true,
            };
            Some(if first { left.bits() } else { right.bits() })
        }
        Builtin::MinFloat | Builtin::MaxFloat => {
            let (left, right) = (float(left), float(right));
            let choose_right = (kind == Builtin::MinFloat && left > right)
                || (kind == Builtin::MaxFloat && left < right);
            Some(f64_bits(if choose_right { right } else { left }))
        }
        Builtin::Integer(family, op) => {
            let left = integer(left);
            let right = if matches!(op, IntOp::Neg | IntOp::Abs | IntOp::Shl | IntOp::Shr) {
                None
            } else if op == IntOp::Pow {
                Some(FixedInt::wrap(IntKind::U32, right_bits))
            } else {
                Some(integer(right))
            };
            let count = matches!(op, IntOp::Shl | IntOp::Shr).then_some(right_low as i64);
            op.apply(family, left, right, count)
                .map_err(|fault| match fault {
                    IntFault::DivideByZero => "division by zero".to_owned(),
                    IntFault::Overflow => overflow_message(left.kind(), "`/`"),
                })?
                .map(FixedInt::bits)
        }
        Builtin::ToBits => Some(raw(left).bits_value().bits()),
        Builtin::FromBits => {
            let kind = if source == Target::Int(IntKind::U32) {
                FloatKind::F32
            } else {
                FloatKind::F64
            };
            Some(u128::from(RawFloat::from_bits(kind, left_low).bits()))
        }
        Builtin::TotalKey => Some(raw(left).total_key().bits()),
        Builtin::CountOnes => Some(u128::from(integer(left).count_ones())),
        Builtin::CheckedAddFloat
        | Builtin::CheckedSubFloat
        | Builtin::CheckedMulFloat
        | Builtin::CheckedDivFloat
        | Builtin::CheckedRemFloat => {
            let op = match kind {
                Builtin::CheckedAddFloat => BinOp::Add,
                Builtin::CheckedSubFloat => BinOp::Sub,
                Builtin::CheckedMulFloat => BinOp::Mul,
                Builtin::CheckedDivFloat => BinOp::Div,
                _ => BinOp::Rem,
            };
            float_binary(op, float(left), float(right))
                .ok()
                .map(f64_bits)
        }
        _ => return Err("invalid math opcode".to_owned()),
    };
    Ok(answer)
}

fn number(domain: Target, bits: u128) -> Number {
    match domain {
        Target::Int(kind) => Number::Integer(FixedInt::wrap(kind, bits)),
        Target::Float => Number::Float(f64::from_bits(bits as u64)),
        Target::Raw(kind) => Number::Raw(RawFloat::from_bits(kind, bits as u64)),
    }
}

fn bits(value: Number) -> u128 {
    match value {
        Number::Integer(value) => value.bits(),
        Number::Float(value) => u128::from(value.to_bits()),
        Number::Raw(value) => u128::from(value.bits()),
    }
}

fn integer(value: Number) -> FixedInt {
    let Number::Integer(value) = value else {
        unreachable!("an integer math opcode")
    };
    value
}

fn float(value: Number) -> f64 {
    let Number::Float(value) = value else {
        unreachable!("a Float math opcode")
    };
    value
}

fn raw(value: Number) -> RawFloat {
    let Number::Raw(value) = value else {
        unreachable!("a raw float math opcode")
    };
    value
}

fn f64_bits(value: f64) -> u128 {
    u128::from(value.to_bits())
}

fn domain(target: Target) -> u32 {
    match target {
        Target::Int(kind) => IntKind::ALL
            .iter()
            .position(|&item| item == kind)
            .expect("an Int kind") as u32,
        Target::Float => FLOAT,
        Target::Raw(kind) => {
            RAW + FloatKind::ALL
                .iter()
                .position(|&item| item == kind)
                .expect("a raw float kind") as u32
        }
    }
}

fn decode_domain(code: u32) -> Option<Target> {
    match code {
        0..FLOAT => Some(Target::Int(IntKind::ALL[code as usize])),
        FLOAT => Some(Target::Float),
        _ => Some(Target::Raw(*FloatKind::ALL.get((code - RAW) as usize)?)),
    }
}

fn decode_action(action: u32) -> Option<Builtin> {
    match action {
        0..CONVERT => Some(SIMPLE[action as usize]),
        CONVERT..INTEGER => {
            let offset = action - CONVERT;
            Some(Builtin::Convert {
                to: decode_domain(offset % SOURCES)?,
                checked: offset >= SOURCES,
            })
        }
        _ => {
            let offset = (action - INTEGER) as usize;
            let family = *FAMILIES.get(offset / INTEGER_OPS.len())?;
            Some(Builtin::Integer(
                family,
                INTEGER_OPS[offset % INTEGER_OPS.len()],
            ))
        }
    }
}
