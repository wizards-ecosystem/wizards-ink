use crate::check::types::Ty;
use crate::check::world::BuiltinSig;
use crate::check::world::builtins::Builtin as B;
use crate::check::world::materialize::{WorldProducer, leaf, map, signature, tuple, unary, vector};

use super::{bytes, checked, collections, numeric, runtime, strings};

pub(super) fn builtins<M: WorldProducer>(
    meter: &M,
    capacity: &mut u64,
) -> Result<Vec<BuiltinSig>, M::Error> {
    let mut signatures = vector(meter)?;
    append(meter, &mut signatures, capacity)?;
    checked::append(meter, &mut signatures, capacity)?;
    numeric::append(meter, &mut signatures, capacity)?;
    collections::append(meter, &mut signatures, capacity)?;
    strings::append(meter, &mut signatures, capacity)?;
    bytes::append(meter, &mut signatures, capacity)?;
    runtime::append(meter, &mut signatures, capacity)?;
    meter.poll()?;
    Ok(signatures)
}

fn append<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    constructors(meter, signatures, capacity)?;
    reports(meter, signatures, capacity)?;
    arithmetic(meter, signatures, capacity)?;
    bits(meter, signatures, capacity)?;
    Ok(())
}

fn constructors<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "List",
            1,
            sequence![meter; ],
            unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?,
            B::ListNew
        )?,
        signature(
            meter,
            "Map",
            2,
            sequence![meter; ],
            map(meter, leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?)?,
            B::MapNew
        )?,
        signature(
            meter,
            "Set",
            1,
            sequence![meter; ],
            unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?,
            B::SetNew
        )?,
        signature(
            meter,
            "Deque",
            1,
            sequence![meter; ],
            unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Deque)?,
            B::DequeNew
        )?
    ];
    Ok(())
}

fn reports<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "print",
            0,
            sequence![meter; leaf(meter, || Ty::Str)?],
            tuple(meter, sequence![meter; ])?,
            B::Print
        )?,
        signature(
            meter,
            "panic",
            0,
            sequence![meter; leaf(meter, || Ty::Str)?],
            leaf(meter, || Ty::Never)?,
            B::Panic
        )?
    ];
    Ok(())
}

fn arithmetic<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "sqrt",
            0,
            sequence![meter; leaf(meter, || Ty::Float)?],
            leaf(meter, || Ty::Float)?,
            B::Sqrt
        )?,
        signature(
            meter,
            "abs",
            0,
            sequence![meter; leaf(meter, || Ty::Int)?],
            leaf(meter, || Ty::Int)?,
            B::AbsInt
        )?,
        signature(
            meter,
            "abs",
            0,
            sequence![meter; leaf(meter, || Ty::Float)?],
            leaf(meter, || Ty::Float)?,
            B::AbsFloat
        )?,
        signature(
            meter,
            "min",
            0,
            sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?],
            leaf(meter, || Ty::Int)?,
            B::MinInt
        )?,
        signature(
            meter,
            "min",
            0,
            sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?],
            leaf(meter, || Ty::Float)?,
            B::MinFloat
        )?,
        signature(
            meter,
            "max",
            0,
            sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?],
            leaf(meter, || Ty::Int)?,
            B::MaxInt
        )?,
        signature(
            meter,
            "max",
            0,
            sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?],
            leaf(meter, || Ty::Float)?,
            B::MaxFloat
        )?
    ];
    Ok(())
}

fn bits<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "bit_and",
            0,
            sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?],
            leaf(meter, || Ty::Int)?,
            B::BitAnd
        )?,
        signature(
            meter,
            "bit_or",
            0,
            sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?],
            leaf(meter, || Ty::Int)?,
            B::BitOr
        )?,
        signature(
            meter,
            "bit_xor",
            0,
            sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?],
            leaf(meter, || Ty::Int)?,
            B::BitXor
        )?,
        signature(
            meter,
            "bit_not",
            0,
            sequence![meter; leaf(meter, || Ty::Int)?],
            leaf(meter, || Ty::Int)?,
            B::BitNot
        )?,
        signature(
            meter,
            "shl",
            0,
            sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?],
            leaf(meter, || Ty::Int)?,
            B::Shl
        )?,
        signature(
            meter,
            "shr",
            0,
            sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?],
            leaf(meter, || Ty::Int)?,
            B::Shr
        )?
    ];
    Ok(())
}
