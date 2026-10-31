//! The numbers a `Bytes` value reads and writes at an offset, and their byte
//! order ([ADR-0134](../../../docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md)).
//! One spelling per width and order: `read_uint32_le`.

use crate::numeric::{FixedInt, FloatKind, IntKind, RawFloat, Target};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Endian {
    Little,
    Big,
}

/// What reads and writes as a fixed number of bytes. `Uint8` is not here:
/// a `Byte` is `b[i]`, `b.get(i)` and `b.push(v)`.
pub const ENCODED: [Target; 11] = [
    Target::Int(IntKind::I8),
    Target::Int(IntKind::I16),
    Target::Int(IntKind::I32),
    Target::Int(IntKind::I64),
    Target::Int(IntKind::I128),
    Target::Int(IntKind::U16),
    Target::Int(IntKind::U32),
    Target::Int(IntKind::U64),
    Target::Int(IntKind::U128),
    Target::Raw(FloatKind::F32),
    Target::Raw(FloatKind::F64),
];

/// The byte orders a target has: one byte has no order.
pub fn orders(target: Target) -> &'static [Endian] {
    if width(target) == 1 {
        &[Endian::Little]
    } else {
        &[Endian::Little, Endian::Big]
    }
}

pub fn width(target: Target) -> usize {
    match target {
        Target::Int(kind) => kind.bits() as usize / 8,
        Target::Raw(FloatKind::F32) => 4,
        Target::Raw(FloatKind::F64) => 8,
        Target::Float => unreachable!("finite Float has no byte encoding"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Operation {
    Read,
    Write,
    Push,
}

macro_rules! spelled {
    ($operation:literal, $target:expr, $endian:expr) => {
        match ($target, $endian) {
            (Target::Int(IntKind::I8), _) => concat!($operation, "_int8"),
            (Target::Int(IntKind::I16), Endian::Little) => concat!($operation, "_int16_le"),
            (Target::Int(IntKind::I16), Endian::Big) => concat!($operation, "_int16_be"),
            (Target::Int(IntKind::I32), Endian::Little) => concat!($operation, "_int32_le"),
            (Target::Int(IntKind::I32), Endian::Big) => concat!($operation, "_int32_be"),
            (Target::Int(IntKind::I64), Endian::Little) => concat!($operation, "_int64_le"),
            (Target::Int(IntKind::I64), Endian::Big) => concat!($operation, "_int64_be"),
            (Target::Int(IntKind::I128), Endian::Little) => concat!($operation, "_int128_le"),
            (Target::Int(IntKind::I128), Endian::Big) => concat!($operation, "_int128_be"),
            (Target::Int(IntKind::U16), Endian::Little) => concat!($operation, "_uint16_le"),
            (Target::Int(IntKind::U16), Endian::Big) => concat!($operation, "_uint16_be"),
            (Target::Int(IntKind::U32), Endian::Little) => concat!($operation, "_uint32_le"),
            (Target::Int(IntKind::U32), Endian::Big) => concat!($operation, "_uint32_be"),
            (Target::Int(IntKind::U64), Endian::Little) => concat!($operation, "_uint64_le"),
            (Target::Int(IntKind::U64), Endian::Big) => concat!($operation, "_uint64_be"),
            (Target::Int(IntKind::U128), Endian::Little) => concat!($operation, "_uint128_le"),
            (Target::Int(IntKind::U128), Endian::Big) => concat!($operation, "_uint128_be"),
            (Target::Raw(FloatKind::F32), Endian::Little) => concat!($operation, "_float32_le"),
            (Target::Raw(FloatKind::F32), Endian::Big) => concat!($operation, "_float32_be"),
            (Target::Raw(FloatKind::F64), Endian::Little) => concat!($operation, "_float64_le"),
            (Target::Raw(FloatKind::F64), Endian::Big) => concat!($operation, "_float64_be"),
            (Target::Int(IntKind::U8) | Target::Float, _) => {
                unreachable!("a Byte and a finite Float have no encoded operation")
            }
        }
    };
}

/// `read_uint32_le`, `write_int8`, `push_float64_be`: the operation, the
/// encoded type with its width, and the order when there is one.
pub fn name(operation: Operation, target: Target, endian: Endian) -> &'static str {
    match operation {
        Operation::Read => spelled!("read", target, endian),
        Operation::Write => spelled!("write", target, endian),
        Operation::Push => spelled!("push", target, endian),
    }
}

/// Every encoded operation's name, in registration order.
pub fn names() -> impl Iterator<Item = &'static str> {
    ENCODED.into_iter().flat_map(|target| {
        orders(target).iter().flat_map(move |&endian| {
            [Operation::Read, Operation::Write, Operation::Push]
                .map(|operation| name(operation, target, endian))
        })
    })
}

/// The value `bytes` encode, which are exactly `width(target)` long.
pub fn decode(target: Target, endian: Endian, bytes: &[u8]) -> Encoded {
    debug_assert_eq!(bytes.len(), width(target));
    let mut bits = 0u128;
    let mut push = |byte: u8| bits = (bits << 8) | u128::from(byte);
    match endian {
        Endian::Big => {
            for &byte in bytes {
                push(byte);
            }
        }
        Endian::Little => {
            for &byte in bytes.iter().rev() {
                push(byte);
            }
        }
    }
    match target {
        Target::Int(kind) => Encoded::Int(FixedInt::wrap(kind, bits)),
        Target::Raw(kind) => Encoded::Raw(RawFloat::from_bits(kind, bits as u64)),
        Target::Float => unreachable!("finite Float has no byte encoding"),
    }
}

/// The bytes that encode `bits`, the value's two's-complement or IEEE pattern.
pub fn encode(target: Target, endian: Endian, bits: u128) -> Vec<u8> {
    let width = width(target);
    let little = (0..width).map(|at| (bits >> (8 * at)) as u8);
    match endian {
        Endian::Little => little.collect(),
        Endian::Big => {
            let mut bytes: Vec<u8> = little.collect();
            bytes.reverse();
            bytes
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoded {
    Int(FixedInt),
    Raw(RawFloat),
}

#[cfg(test)]
mod tests;
