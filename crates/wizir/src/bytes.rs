//! The numbers a `Bytes` value reads and writes at an offset, and their byte order
//! ([ADR-0134]).

use crate::numeric::{FixedInt, FloatKind, RawFloat, Target};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Endian {
    Little,
    Big,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Operation {
    Read,
    Write,
    Push,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoded {
    Int(FixedInt),
    Raw(RawFloat),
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
    let little = (0..width).map(|index| (bits >> (8 * index)) as u8);
    match endian {
        Endian::Little => little.collect(),
        Endian::Big => {
            let mut bytes: Vec<u8> = little.collect();
            bytes.reverse();
            bytes
        }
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
