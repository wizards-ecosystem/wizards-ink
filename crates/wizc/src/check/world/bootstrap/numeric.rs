use crate::check::types::Ty;
use crate::check::types::materialize::Producer;
use crate::check::world::BuiltinSig;
use crate::check::world::builtins::Builtin as B;
use crate::check::world::materialize::{WorldProducer, leaf, nominal, push, signature, vector};
use crate::numeric::{Family, FloatKind, IntKind, IntOp, Target};

use super::OPTION;

/// The fixed-width and raw IEEE surface: one signature per domain, so the argument selects the overload ([ADR-0134]).
pub(super) fn append<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    conversions(meter, signatures, capacity)?;
    integer_operations(meter, signatures, capacity)?;
    raw_float_bits(meter, signatures, capacity)?;
    meter.poll()
}

fn conversions<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    let integers = IntKind::ALL.map(Target::Int);
    let raws = [Target::Raw(FloatKind::F32), Target::Raw(FloatKind::F64)];
    for to in integers {
        for from in integers.into_iter().chain([Target::Float]) {
            if from == to {
                continue;
            }
            unchecked_conversion(meter, signatures, capacity, to.name(), from, to)?;
            checked_conversion(meter, signatures, capacity, to.checked_name(), from, to)?;
        }
    }
    for from in integers.into_iter().chain(raws) {
        let to = Target::Float;
        unchecked_conversion(meter, signatures, capacity, "Float", from, to)?;
        if let Target::Raw(_) = from {
            checked_conversion(meter, signatures, capacity, "checked_float", from, to)?;
        }
    }
    for to in raws {
        for from in [Target::Float].into_iter().chain(raws) {
            if from == to {
                continue;
            }
            unchecked_conversion(meter, signatures, capacity, to.name(), from, to)?;
        }
    }
    Ok(())
}

fn integer_operations<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    for kind in IntKind::ALL {
        let value = Target::Int(kind);
        let count = Target::Int(IntKind::I64);
        for family in [Family::Checked, Family::Wrapping, Family::Saturating] {
            for op in [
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
            ] {
                if !op.exists(family, kind) {
                    continue;
                }
                let params = match op {
                    IntOp::Neg | IntOp::Abs => types(meter, &[value])?,
                    IntOp::Shl | IntOp::Shr => types(meter, &[value, count])?,
                    IntOp::Pow => types(meter, &[value, Target::Int(IntKind::U32)])?,
                    _ => types(meter, &[value, value])?,
                };
                let return_type = match family {
                    Family::Checked => nominal(meter, OPTION, types(meter, &[value])?, Ty::Enum)?,
                    Family::Wrapping | Family::Saturating => ty(meter, value)?,
                };
                let sig = signature(
                    meter,
                    op.name(family),
                    0,
                    params,
                    return_type,
                    B::Integer(family, op),
                )?;
                push(meter, signatures, capacity, sig)?;
            }
        }
        let sig = signature(
            meter,
            "count_ones",
            0,
            types(meter, &[value])?,
            ty(meter, count)?,
            B::CountOnes,
        )?;
        push(meter, signatures, capacity, sig)?;
        if kind == IntKind::I64 {
            continue;
        }
        if kind.is_signed() {
            let sig = signature(
                meter,
                "abs",
                0,
                types(meter, &[value])?,
                ty(meter, value)?,
                B::AbsInt,
            )?;
            push(meter, signatures, capacity, sig)?;
        }
        for (name, builtin) in [("min", B::MinInt), ("max", B::MaxInt)] {
            let params = types(meter, &[value, value])?;
            let sig = signature(meter, name, 0, params, ty(meter, value)?, builtin)?;
            push(meter, signatures, capacity, sig)?;
        }
    }
    Ok(())
}

fn raw_float_bits<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    for raw in [FloatKind::F32, FloatKind::F64] {
        let float = Target::Raw(raw);
        let bits = Target::Int(raw.bits_kind());
        let key = Target::Int(raw.key_kind());
        for (name, from, to, builtin) in [
            ("to_bits", float, bits, B::ToBits),
            ("from_bits", bits, float, B::FromBits),
            ("total_key", float, key, B::TotalKey),
        ] {
            let sig = signature(
                meter,
                name,
                0,
                types(meter, &[from])?,
                ty(meter, to)?,
                builtin,
            )?;
            push(meter, signatures, capacity, sig)?;
        }
    }
    Ok(())
}

fn unchecked_conversion<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
    name: &'static str,
    from: Target,
    to: Target,
) -> Result<(), M::Error> {
    let kind = B::Convert { to, checked: false };
    let sig = signature(meter, name, 0, types(meter, &[from])?, ty(meter, to)?, kind)?;
    push(meter, signatures, capacity, sig)
}

fn checked_conversion<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
    name: &'static str,
    from: Target,
    to: Target,
) -> Result<(), M::Error> {
    let kind = B::Convert { to, checked: true };
    let return_type = nominal(meter, OPTION, types(meter, &[to])?, Ty::Enum)?;
    let sig = signature(meter, name, 0, types(meter, &[from])?, return_type, kind)?;
    push(meter, signatures, capacity, sig)
}

fn types<M: Producer>(meter: &M, targets: &[Target]) -> Result<Vec<Ty>, M::Error> {
    let mut values = vector(meter)?;
    let mut capacity = 0;
    for target in targets {
        meter.work(1)?;
        meter.grow(&mut values, &mut capacity, 1)?;
        values.push(ty(meter, *target)?);
    }
    Ok(values)
}

fn ty<M: Producer>(meter: &M, target: Target) -> Result<Ty, M::Error> {
    leaf(meter, || match target {
        Target::Int(kind) => Ty::integer(kind),
        Target::Float => Ty::Float,
        Target::Raw(kind) => Ty::Raw(kind),
    })
}
