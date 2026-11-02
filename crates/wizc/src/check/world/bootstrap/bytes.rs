use crate::bytes::{ENCODED, Operation, orders};
use crate::check::types::Ty;
use crate::check::world::BuiltinSig;
use crate::check::world::builtins::Builtin as B;
use crate::check::world::materialize::{
    WorldProducer, leaf, nominal, push, signature, tuple, unary,
};
use crate::numeric::{IntKind, Target};

use super::{OPTION, RESULT, UTF8_ERROR};

/// `Bytes`: construction, `Byte` access, encoded numbers and checked UTF-8 ([ADR-0134]).
pub(super) fn append<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    values(meter, signatures, capacity)?;
    encoded_numbers(meter, signatures, capacity)?;
    meter.poll()
}

fn values<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    let bytes = || leaf(meter, || Ty::Bytes);
    let byte = || leaf(meter, || Ty::Fixed(IntKind::U8));
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(meter, "Bytes", 0, sequence![meter; ], bytes()?, B::BytesNew)?,
        signature(
            meter,
            "len",
            0,
            sequence![meter; bytes()?],
            leaf(meter, || Ty::Int)?,
            B::BytesLen
        )?,
        signature(
            meter,
            "get",
            0,
            sequence![meter; bytes()?, leaf(meter, || Ty::Int)?],
            nominal(meter, OPTION, sequence![meter; byte()?], Ty::Enum)?,
            B::BytesGet
        )?,
        signature(
            meter,
            "push",
            0,
            sequence![meter; bytes()?, byte()?],
            tuple(meter, sequence![meter; ])?,
            B::BytesPush
        )?,
        signature(
            meter,
            "concat",
            0,
            sequence![meter; bytes()?, bytes()?],
            bytes()?,
            B::BytesConcat
        )?,
        signature(
            meter,
            "to_bytes",
            0,
            sequence![meter; unary(meter, byte()?, Ty::List)?],
            bytes()?,
            B::ListToBytes
        )?,
        signature(
            meter,
            "encode_utf8",
            0,
            sequence![meter; leaf(meter, || Ty::Str)?],
            bytes()?,
            B::StrEncodeUtf8
        )?,
        signature(
            meter,
            "decode_utf8",
            0,
            sequence![meter; bytes()?],
            nominal(
                meter,
                RESULT,
                sequence![
                    meter;
                    leaf(meter, || Ty::Str)?,
                    nominal(meter, UTF8_ERROR, sequence![meter; ], Ty::Struct)?
                ],
                Ty::Enum
            )?,
            B::BytesDecodeUtf8
        )?
    ];
    Ok(())
}

fn encoded_numbers<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    let bytes = || leaf(meter, || Ty::Bytes);
    for target in ENCODED {
        let value = || {
            leaf(meter, || match target {
                Target::Int(kind) => Ty::integer(kind),
                Target::Raw(kind) => Ty::Raw(kind),
                Target::Float => unreachable!("finite Float has no byte encoding"),
            })
        };
        for &endian in orders(target) {
            for operation in [Operation::Read, Operation::Write, Operation::Push] {
                let name = crate::bytes::name(operation, target, endian);
                let kind = B::BytesNumber(operation, target, endian);
                let sig = match operation {
                    Operation::Read => signature(
                        meter,
                        name,
                        0,
                        sequence![meter; bytes()?, leaf(meter, || Ty::Int)?],
                        nominal(meter, OPTION, sequence![meter; value()?], Ty::Enum)?,
                        kind,
                    )?,
                    Operation::Write => signature(
                        meter,
                        name,
                        0,
                        sequence![meter; bytes()?, leaf(meter, || Ty::Int)?, value()?],
                        tuple(meter, sequence![meter; ])?,
                        kind,
                    )?,
                    Operation::Push => signature(
                        meter,
                        name,
                        0,
                        sequence![meter; bytes()?, value()?],
                        tuple(meter, sequence![meter; ])?,
                        kind,
                    )?,
                };
                push(meter, signatures, capacity, sig)?;
            }
        }
    }
    Ok(())
}
