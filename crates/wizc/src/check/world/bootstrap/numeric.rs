use crate::check::types::materialize::Producer;
use crate::check::types::{EnumId, Ty};
use crate::check::world::BuiltinSig;
use crate::check::world::builtins::Builtin;
use crate::numeric::{Family, FloatKind, IntKind, IntOp, Target};

use super::materialize::{BootstrapProducer, leaf, nominal, signature, vector};

/// The fixed-width and raw IEEE surface: one signature per domain, so the argument selects the overload ([ADR-0134]).
pub(super) fn append<M: BootstrapProducer>(
    meter: &M,
    output: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    conversions(meter, output, capacity)?;
    integer_operations(meter, output, capacity)?;
    raw_float_bits(meter, output, capacity)?;
    meter.poll()
}

fn conversions<M: BootstrapProducer>(
    meter: &M,
    output: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    use Builtin as B;
    let option = EnumId(0);
    let integers = IntKind::ALL.map(Target::Int);
    let raws = [Target::Raw(FloatKind::F32), Target::Raw(FloatKind::F64)];
    for to in integers {
        for from in integers.into_iter().chain([Target::Float]) {
            if from == to {
                continue;
            }
            let kind = B::Convert { to, checked: false };
            let sig = signature(
                meter,
                to.name(),
                0,
                types(meter, &[from])?,
                ty(meter, to)?,
                kind,
            )?;
            push(meter, output, capacity, sig)?;
            let kind = B::Convert { to, checked: true };
            let return_type = nominal(meter, option, types(meter, &[to])?, Ty::Enum)?;
            let sig = signature(
                meter,
                to.checked_name(),
                0,
                types(meter, &[from])?,
                return_type,
                kind,
            )?;
            push(meter, output, capacity, sig)?;
        }
    }
    for from in integers.into_iter().chain(raws) {
        let to = Target::Float;
        let kind = B::Convert { to, checked: false };
        let sig = signature(
            meter,
            "Float",
            0,
            types(meter, &[from])?,
            ty(meter, to)?,
            kind,
        )?;
        push(meter, output, capacity, sig)?;
        if let Target::Raw(_) = from {
            let kind = B::Convert { to, checked: true };
            let return_type = nominal(meter, option, types(meter, &[to])?, Ty::Enum)?;
            let sig = signature(
                meter,
                "checked_float",
                0,
                types(meter, &[from])?,
                return_type,
                kind,
            )?;
            push(meter, output, capacity, sig)?;
        }
    }
    for to in raws {
        for from in [Target::Float].into_iter().chain(raws) {
            if from == to {
                continue;
            }
            let kind = B::Convert { to, checked: false };
            let sig = signature(
                meter,
                to.name(),
                0,
                types(meter, &[from])?,
                ty(meter, to)?,
                kind,
            )?;
            push(meter, output, capacity, sig)?;
        }
    }
    Ok(())
}

fn integer_operations<M: BootstrapProducer>(
    meter: &M,
    output: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    use Builtin as B;
    let option = EnumId(0);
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
            ] {
                if !op.exists(family, kind) {
                    continue;
                }
                let params = match op {
                    IntOp::Neg | IntOp::Abs => types(meter, &[value])?,
                    IntOp::Shl | IntOp::Shr => types(meter, &[value, count])?,
                    _ => types(meter, &[value, value])?,
                };
                let return_type = match family {
                    Family::Checked => nominal(meter, option, types(meter, &[value])?, Ty::Enum)?,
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
                push(meter, output, capacity, sig)?;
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
        push(meter, output, capacity, sig)?;
        if kind == IntKind::I64 {
            continue;
        }
        if kind.signed() {
            let sig = signature(
                meter,
                "abs",
                0,
                types(meter, &[value])?,
                ty(meter, value)?,
                B::AbsInt,
            )?;
            push(meter, output, capacity, sig)?;
        }
        for (name, builtin) in [("min", B::MinInt), ("max", B::MaxInt)] {
            let params = types(meter, &[value, value])?;
            let sig = signature(meter, name, 0, params, ty(meter, value)?, builtin)?;
            push(meter, output, capacity, sig)?;
        }
    }
    Ok(())
}

fn raw_float_bits<M: BootstrapProducer>(
    meter: &M,
    output: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    use Builtin as B;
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
            push(meter, output, capacity, sig)?;
        }
    }
    Ok(())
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

fn push<M: Producer>(
    meter: &M,
    output: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
    sig: BuiltinSig,
) -> Result<(), M::Error> {
    meter.work(1)?;
    meter.grow(output, capacity, 1)?;
    output.push(sig);
    Ok(())
}
