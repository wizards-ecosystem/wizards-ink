use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::image::{MAX_ARTIFACT_BYTES, MAX_ITEMS};
use crate::{Body, Builtin, Callee, Image, ImportSet, Instruction, ValidationError, ValueType};

const MAGIC: &[u8; 8] = b"WIZART\0\0";
const MAJOR: u16 = 1;
const MINOR: u16 = 0;
const LENGTH_OFFSET: usize = 12;
const HEADER_BYTES: usize = 32;

struct Cursor<'bytes> {
    bytes: &'bytes [u8],
    offset: usize,
}

impl<'bytes> Cursor<'bytes> {
    fn new(bytes: &'bytes [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }

    fn take(&mut self, length: usize) -> Result<&'bytes [u8], DecodeError> {
        let end = self
            .offset
            .checked_add(length)
            .ok_or(DecodeError::Truncated)?;
        let value = self
            .bytes
            .get(self.offset..end)
            .ok_or(DecodeError::Truncated)?;
        self.offset = end;
        Ok(value)
    }

    fn array<const LENGTH: usize>(&mut self) -> Result<[u8; LENGTH], DecodeError> {
        self.take(LENGTH)?
            .try_into()
            .map_err(|_| DecodeError::Truncated)
    }

    fn u16(&mut self) -> Result<u16, DecodeError> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn i64(&mut self) -> Result<i64, DecodeError> {
        Ok(i64::from_le_bytes(self.array()?))
    }

    fn count(&mut self) -> Result<usize, DecodeError> {
        let value = self.u32()? as usize;
        if value > MAX_ITEMS {
            return Err(DecodeError::CountOutOfBounds);
        }
        Ok(value)
    }

    fn done(&self) -> bool {
        self.offset == self.bytes.len()
    }

    fn require(&self, length: usize) -> Result<(), DecodeError> {
        if length > self.bytes.len().saturating_sub(self.offset) {
            return Err(DecodeError::Truncated);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EncodeError {
    TooLarge,
    AllocationFailed,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => formatter.write_str("artifact exceeds the format bound"),
            Self::AllocationFailed => formatter.write_str("artifact storage allocation failed"),
        }
    }
}

impl core::error::Error for EncodeError {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DecodeError {
    TooLarge,
    UnknownFormat,
    UnknownVersion,
    LengthMismatch,
    Truncated,
    CountOutOfBounds,
    AllocationFailed,
    InvalidUtf8,
    InvalidBoolean,
    UnknownOpcode,
    UnknownBuiltin,
    UnknownValueType,
    UnknownImports,
    ImportsMismatch,
    TrailingBytes,
    InvalidImage(ValidationError),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => formatter.write_str("artifact exceeds the format bound"),
            Self::UnknownFormat => formatter.write_str("artifact magic is unsupported"),
            Self::UnknownVersion => formatter.write_str("artifact version is unsupported"),
            Self::LengthMismatch => {
                formatter.write_str("artifact length does not match its header")
            }
            Self::Truncated => formatter.write_str("artifact is truncated"),
            Self::CountOutOfBounds => {
                formatter.write_str("artifact count exceeds its format bound")
            }
            Self::AllocationFailed => formatter.write_str("artifact storage allocation failed"),
            Self::InvalidUtf8 => formatter.write_str("artifact string is not UTF-8"),
            Self::InvalidBoolean => formatter.write_str("artifact boolean is not canonical"),
            Self::UnknownOpcode => formatter.write_str("artifact opcode is unsupported"),
            Self::UnknownBuiltin => formatter.write_str("artifact builtin is unsupported"),
            Self::UnknownValueType => formatter.write_str("artifact value type is unsupported"),
            Self::UnknownImports => formatter.write_str("artifact import set is unsupported"),
            Self::ImportsMismatch => {
                formatter.write_str("artifact import set does not match its instructions")
            }
            Self::TrailingBytes => formatter.write_str("artifact has trailing bytes"),
            Self::InvalidImage(error) => write!(formatter, "invalid artifact image: {error}"),
        }
    }
}

impl core::error::Error for DecodeError {}

pub fn encode(image: &Image) -> Result<Vec<u8>, EncodeError> {
    let length = encoded_length(image)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| EncodeError::AllocationFailed)?;
    bytes.extend_from_slice(MAGIC);
    push_u16(&mut bytes, MAJOR);
    push_u16(&mut bytes, MINOR);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, image.entry());
    push_u32(&mut bytes, count(image.strings().len())?);
    push_u32(&mut bytes, count(image.bodies().len())?);
    push_u32(&mut bytes, u32::from(image.imports().bits()));

    for string in image.strings() {
        push_u32(&mut bytes, count(string.len())?);
        bytes.extend_from_slice(string.as_bytes());
    }
    for body in image.bodies() {
        push_u32(&mut bytes, body.parameter_count());
        push_u32(&mut bytes, body.registers());
        bytes.push(encode_value_type(body.result()));
        for parameter in body.parameter_types() {
            bytes.push(encode_value_type(*parameter));
        }
        push_u32(&mut bytes, count(body.code().len())?);
        for instruction in body.code() {
            encode_instruction(&mut bytes, *instruction);
        }
    }
    debug_assert_eq!(bytes.len(), length);
    bytes[LENGTH_OFFSET..LENGTH_OFFSET + 4].copy_from_slice(&(length as u32).to_le_bytes());
    Ok(bytes)
}

pub fn decode(bytes: &[u8]) -> Result<Image, DecodeError> {
    if bytes.len() > MAX_ARTIFACT_BYTES {
        return Err(DecodeError::TooLarge);
    }
    let mut cursor = Cursor::new(bytes);
    if cursor.take(MAGIC.len())? != MAGIC {
        return Err(DecodeError::UnknownFormat);
    }
    if cursor.u16()? != MAJOR || cursor.u16()? != MINOR {
        return Err(DecodeError::UnknownVersion);
    }
    if cursor.u32()? as usize != bytes.len() {
        return Err(DecodeError::LengthMismatch);
    }
    let entry = cursor.u32()?;
    let string_count = cursor.count()?;
    let body_count = cursor.count()?;
    let imports = u8::try_from(cursor.u32()?)
        .ok()
        .and_then(ImportSet::from_bits)
        .ok_or(DecodeError::UnknownImports)?;
    let minimum_sections = string_count
        .checked_mul(4)
        .and_then(|length| {
            body_count
                .checked_mul(13)
                .and_then(|bodies| length.checked_add(bodies))
        })
        .ok_or(DecodeError::Truncated)?;
    cursor.require(minimum_sections)?;

    let strings = decode_strings(&mut cursor, string_count)?;
    let bodies = decode_bodies(&mut cursor, body_count)?;
    if !cursor.done() {
        return Err(DecodeError::TrailingBytes);
    }
    let image = Image::new(entry, strings, bodies).map_err(DecodeError::InvalidImage)?;
    if image.imports() != imports {
        return Err(DecodeError::ImportsMismatch);
    }
    Ok(image)
}

fn count(value: usize) -> Result<u32, EncodeError> {
    u32::try_from(value).map_err(|_| EncodeError::TooLarge)
}

fn encoded_length(image: &Image) -> Result<usize, EncodeError> {
    let mut length = HEADER_BYTES;
    for string in image.strings() {
        add_length(&mut length, 4)?;
        add_length(&mut length, string.len())?;
    }
    for body in image.bodies() {
        add_length(&mut length, 13)?;
        add_length(&mut length, body.parameter_types().len())?;
        for instruction in body.code() {
            add_length(&mut length, instruction_length(*instruction))?;
        }
    }
    if length > MAX_ARTIFACT_BYTES || length > u32::MAX as usize {
        return Err(EncodeError::TooLarge);
    }
    Ok(length)
}

fn push_u16(bytes: &mut Vec<u8>, value: u16) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

const fn encode_value_type(ty: ValueType) -> u8 {
    match ty {
        ValueType::Int => 0,
        ValueType::Bool => 1,
        ValueType::String => 2,
        ValueType::Unit => 3,
    }
}

fn encode_instruction(bytes: &mut Vec<u8>, instruction: Instruction) {
    use Instruction as I;
    match instruction {
        I::Nop => bytes.push(0),
        I::Int { dst, value } => {
            bytes.push(1);
            push_u32(bytes, dst);
            push_i64(bytes, value);
        }
        I::Bool { dst, value } => {
            bytes.push(2);
            push_u32(bytes, dst);
            bytes.push(u8::from(value));
        }
        I::String { dst, string } => {
            bytes.push(3);
            push_u32(bytes, dst);
            push_u32(bytes, string);
        }
        I::Unit { dst } => unary(bytes, 4, dst),
        I::Copy { dst, src } => binary(bytes, 5, dst, src),
        I::Move { dst, src } => binary(bytes, 6, dst, src),
        I::Release { register } => unary(bytes, 7, register),
        I::AddInt { dst, lhs, rhs } => ternary(bytes, 8, dst, lhs, rhs),
        I::SubInt { dst, lhs, rhs } => ternary(bytes, 9, dst, lhs, rhs),
        I::MulInt { dst, lhs, rhs } => ternary(bytes, 10, dst, lhs, rhs),
        I::DivInt { dst, lhs, rhs } => ternary(bytes, 11, dst, lhs, rhs),
        I::RemInt { dst, lhs, rhs } => ternary(bytes, 12, dst, lhs, rhs),
        I::AddIntImmediate { dst, src, value } => immediate(bytes, 13, dst, src, value),
        I::SubIntImmediate { dst, src, value } => immediate(bytes, 14, dst, src, value),
        I::MulIntImmediate { dst, src, value } => immediate(bytes, 15, dst, src, value),
        I::DivIntImmediate { dst, src, value } => immediate(bytes, 16, dst, src, value),
        I::RemIntImmediate { dst, src, value } => immediate(bytes, 17, dst, src, value),
        I::NegateInt { dst, src } => binary(bytes, 18, dst, src),
        I::Not { dst, src } => binary(bytes, 19, dst, src),
        I::Equal { dst, lhs, rhs } => ternary(bytes, 20, dst, lhs, rhs),
        I::NotEqual { dst, lhs, rhs } => ternary(bytes, 21, dst, lhs, rhs),
        I::Less { dst, lhs, rhs } => ternary(bytes, 22, dst, lhs, rhs),
        I::LessEqual { dst, lhs, rhs } => ternary(bytes, 23, dst, lhs, rhs),
        I::Greater { dst, lhs, rhs } => ternary(bytes, 24, dst, lhs, rhs),
        I::GreaterEqual { dst, lhs, rhs } => ternary(bytes, 25, dst, lhs, rhs),
        I::Jump { target } => unary(bytes, 26, target),
        I::JumpIfFalse { condition, target } => binary(bytes, 27, condition, target),
        I::JumpIfTrue { condition, target } => binary(bytes, 28, condition, target),
        I::Call {
            dst,
            callee,
            arguments,
            count,
        } => {
            match callee {
                Callee::Body(body) => {
                    bytes.push(29);
                    push_u32(bytes, dst);
                    push_u32(bytes, body);
                }
                Callee::Builtin(builtin) => {
                    bytes.push(30);
                    push_u32(bytes, dst);
                    bytes.push(encode_builtin(builtin));
                }
            }
            push_u32(bytes, arguments);
            push_u32(bytes, count);
        }
        I::Return { src } => unary(bytes, 31, src),
    }
}

fn decode_strings(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<String>, DecodeError> {
    let mut strings = Vec::new();
    strings
        .try_reserve_exact(count)
        .map_err(|_| DecodeError::AllocationFailed)?;
    for _ in 0..count {
        let length = cursor.count()?;
        let source = cursor.take(length)?;
        let mut owned = Vec::new();
        owned
            .try_reserve_exact(length)
            .map_err(|_| DecodeError::AllocationFailed)?;
        owned.extend_from_slice(source);
        strings.push(String::from_utf8(owned).map_err(|_| DecodeError::InvalidUtf8)?);
    }
    Ok(strings)
}

fn decode_bodies(cursor: &mut Cursor<'_>, count: usize) -> Result<Vec<Body>, DecodeError> {
    let mut bodies = Vec::new();
    cursor.require(count.checked_mul(13).ok_or(DecodeError::Truncated)?)?;
    bodies
        .try_reserve_exact(count)
        .map_err(|_| DecodeError::AllocationFailed)?;
    let mut total_instructions = 0_usize;
    for _ in 0..count {
        bodies.push(decode_body(cursor, &mut total_instructions)?);
    }
    Ok(bodies)
}

fn add_length(length: &mut usize, additional: usize) -> Result<(), EncodeError> {
    *length = length
        .checked_add(additional)
        .ok_or(EncodeError::TooLarge)?;
    if *length > MAX_ARTIFACT_BYTES || *length > u32::MAX as usize {
        return Err(EncodeError::TooLarge);
    }
    Ok(())
}

const fn instruction_length(instruction: Instruction) -> usize {
    use Instruction as I;
    match instruction {
        I::Nop => 1,
        I::Int { .. } => 13,
        I::Bool { .. } => 6,
        I::String { .. }
        | I::Copy { .. }
        | I::Move { .. }
        | I::NegateInt { .. }
        | I::Not { .. }
        | I::JumpIfFalse { .. }
        | I::JumpIfTrue { .. } => 9,
        I::Unit { .. } | I::Release { .. } | I::Jump { .. } | I::Return { .. } => 5,
        I::AddInt { .. }
        | I::SubInt { .. }
        | I::MulInt { .. }
        | I::DivInt { .. }
        | I::RemInt { .. }
        | I::Equal { .. }
        | I::NotEqual { .. }
        | I::Less { .. }
        | I::LessEqual { .. }
        | I::Greater { .. }
        | I::GreaterEqual { .. } => 13,
        I::AddIntImmediate { .. }
        | I::SubIntImmediate { .. }
        | I::MulIntImmediate { .. }
        | I::DivIntImmediate { .. }
        | I::RemIntImmediate { .. }
        | I::Call {
            callee: Callee::Body(_),
            ..
        } => 17,
        I::Call {
            callee: Callee::Builtin(_),
            ..
        } => 14,
    }
}

fn push_i64(bytes: &mut Vec<u8>, value: i64) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn unary(bytes: &mut Vec<u8>, opcode: u8, value: u32) {
    bytes.push(opcode);
    push_u32(bytes, value);
}

fn binary(bytes: &mut Vec<u8>, opcode: u8, first: u32, second: u32) {
    bytes.push(opcode);
    push_u32(bytes, first);
    push_u32(bytes, second);
}

fn ternary(bytes: &mut Vec<u8>, opcode: u8, first: u32, second: u32, third: u32) {
    bytes.push(opcode);
    push_u32(bytes, first);
    push_u32(bytes, second);
    push_u32(bytes, third);
}

fn immediate(bytes: &mut Vec<u8>, opcode: u8, dst: u32, src: u32, value: i64) {
    bytes.push(opcode);
    push_u32(bytes, dst);
    push_u32(bytes, src);
    push_i64(bytes, value);
}

fn encode_builtin(builtin: Builtin) -> u8 {
    match builtin {
        Builtin::Print => 0,
        Builtin::Eprint => 1,
        Builtin::Panic => 2,
    }
}

fn decode_body(
    cursor: &mut Cursor<'_>,
    total_instructions: &mut usize,
) -> Result<Body, DecodeError> {
    let parameter_count = cursor.count()?;
    let registers = cursor.u32()?;
    if parameter_count > registers as usize {
        return Err(DecodeError::InvalidImage(
            ValidationError::ParametersExceedRegisters,
        ));
    }
    let result = decode_value_type(cursor.u8()?)?;
    cursor.require(
        parameter_count
            .checked_add(4)
            .ok_or(DecodeError::Truncated)?,
    )?;
    let mut parameters = Vec::new();
    parameters
        .try_reserve_exact(parameter_count)
        .map_err(|_| DecodeError::AllocationFailed)?;
    for _ in 0..parameter_count {
        parameters.push(decode_value_type(cursor.u8()?)?);
    }
    let instruction_count = cursor.count()?;
    *total_instructions = total_instructions
        .checked_add(instruction_count)
        .ok_or(DecodeError::CountOutOfBounds)?;
    if *total_instructions > MAX_ITEMS {
        return Err(DecodeError::CountOutOfBounds);
    }
    cursor.require(instruction_count)?;
    let mut code = Vec::new();
    code.try_reserve_exact(instruction_count)
        .map_err(|_| DecodeError::AllocationFailed)?;
    for _ in 0..instruction_count {
        code.push(decode_instruction(cursor)?);
    }
    Body::new(parameters, result, registers, code).map_err(DecodeError::InvalidImage)
}

fn decode_value_type(value: u8) -> Result<ValueType, DecodeError> {
    match value {
        0 => Ok(ValueType::Int),
        1 => Ok(ValueType::Bool),
        2 => Ok(ValueType::String),
        3 => Ok(ValueType::Unit),
        _ => Err(DecodeError::UnknownValueType),
    }
}

fn decode_instruction(cursor: &mut Cursor<'_>) -> Result<Instruction, DecodeError> {
    use Instruction as I;
    Ok(match cursor.u8()? {
        0 => I::Nop,
        1 => I::Int {
            dst: cursor.u32()?,
            value: cursor.i64()?,
        },
        2 => I::Bool {
            dst: cursor.u32()?,
            value: match cursor.u8()? {
                0 => false,
                1 => true,
                _ => return Err(DecodeError::InvalidBoolean),
            },
        },
        3 => I::String {
            dst: cursor.u32()?,
            string: cursor.u32()?,
        },
        4 => I::Unit { dst: cursor.u32()? },
        5 => decode_binary(cursor, |dst, src| I::Copy { dst, src })?,
        6 => decode_binary(cursor, |dst, src| I::Move { dst, src })?,
        7 => I::Release {
            register: cursor.u32()?,
        },
        8 => decode_ternary(cursor, |dst, lhs, rhs| I::AddInt { dst, lhs, rhs })?,
        9 => decode_ternary(cursor, |dst, lhs, rhs| I::SubInt { dst, lhs, rhs })?,
        10 => decode_ternary(cursor, |dst, lhs, rhs| I::MulInt { dst, lhs, rhs })?,
        11 => decode_ternary(cursor, |dst, lhs, rhs| I::DivInt { dst, lhs, rhs })?,
        12 => decode_ternary(cursor, |dst, lhs, rhs| I::RemInt { dst, lhs, rhs })?,
        13 => decode_immediate(cursor, |dst, src, value| I::AddIntImmediate {
            dst,
            src,
            value,
        })?,
        14 => decode_immediate(cursor, |dst, src, value| I::SubIntImmediate {
            dst,
            src,
            value,
        })?,
        15 => decode_immediate(cursor, |dst, src, value| I::MulIntImmediate {
            dst,
            src,
            value,
        })?,
        16 => decode_immediate(cursor, |dst, src, value| I::DivIntImmediate {
            dst,
            src,
            value,
        })?,
        17 => decode_immediate(cursor, |dst, src, value| I::RemIntImmediate {
            dst,
            src,
            value,
        })?,
        18 => decode_binary(cursor, |dst, src| I::NegateInt { dst, src })?,
        19 => decode_binary(cursor, |dst, src| I::Not { dst, src })?,
        20 => decode_ternary(cursor, |dst, lhs, rhs| I::Equal { dst, lhs, rhs })?,
        21 => decode_ternary(cursor, |dst, lhs, rhs| I::NotEqual { dst, lhs, rhs })?,
        22 => decode_ternary(cursor, |dst, lhs, rhs| I::Less { dst, lhs, rhs })?,
        23 => decode_ternary(cursor, |dst, lhs, rhs| I::LessEqual { dst, lhs, rhs })?,
        24 => decode_ternary(cursor, |dst, lhs, rhs| I::Greater { dst, lhs, rhs })?,
        25 => decode_ternary(cursor, |dst, lhs, rhs| I::GreaterEqual { dst, lhs, rhs })?,
        26 => I::Jump {
            target: cursor.u32()?,
        },
        27 => decode_binary(cursor, |condition, target| I::JumpIfFalse {
            condition,
            target,
        })?,
        28 => decode_binary(cursor, |condition, target| I::JumpIfTrue {
            condition,
            target,
        })?,
        29 => I::Call {
            dst: cursor.u32()?,
            callee: Callee::Body(cursor.u32()?),
            arguments: cursor.u32()?,
            count: cursor.u32()?,
        },
        30 => I::Call {
            dst: cursor.u32()?,
            callee: Callee::Builtin(decode_builtin(cursor.u8()?)?),
            arguments: cursor.u32()?,
            count: cursor.u32()?,
        },
        31 => I::Return { src: cursor.u32()? },
        _ => return Err(DecodeError::UnknownOpcode),
    })
}

fn decode_binary(
    cursor: &mut Cursor<'_>,
    build: impl FnOnce(u32, u32) -> Instruction,
) -> Result<Instruction, DecodeError> {
    Ok(build(cursor.u32()?, cursor.u32()?))
}

fn decode_ternary(
    cursor: &mut Cursor<'_>,
    build: impl FnOnce(u32, u32, u32) -> Instruction,
) -> Result<Instruction, DecodeError> {
    Ok(build(cursor.u32()?, cursor.u32()?, cursor.u32()?))
}

fn decode_immediate(
    cursor: &mut Cursor<'_>,
    build: impl FnOnce(u32, u32, i64) -> Instruction,
) -> Result<Instruction, DecodeError> {
    Ok(build(cursor.u32()?, cursor.u32()?, cursor.i64()?))
}

fn decode_builtin(value: u8) -> Result<Builtin, DecodeError> {
    match value {
        0 => Ok(Builtin::Print),
        1 => Ok(Builtin::Eprint),
        2 => Ok(Builtin::Panic),
        _ => Err(DecodeError::UnknownBuiltin),
    }
}
