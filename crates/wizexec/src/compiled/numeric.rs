use wizir::code::Numeric;
use wizir::numeric::{FixedInt, FloatKind, IntKind, NumKind, NumOp, RawFloat};

use super::abi::{Context, RETURNED, SiteId, Status};
use crate::interp::value::{fixed_binary, fixed_unary, raw_binary, raw_unary};

const OPERATIONS: [NumOp; 12] = [
    NumOp::Add,
    NumOp::Sub,
    NumOp::Mul,
    NumOp::Div,
    NumOp::Rem,
    NumOp::BitAnd,
    NumOp::BitOr,
    NumOp::BitXor,
    NumOp::Shl,
    NumOp::Shr,
    NumOp::Neg,
    NumOp::BitNot,
];

const F32: u32 = IntKind::ALL.len() as u32;
const F64: u32 = F32 + 1;

pub fn opcode(numeric: Numeric) -> u32 {
    let kind = match numeric.kind {
        NumKind::Int(kind) => IntKind::ALL
            .iter()
            .position(|&candidate| candidate == kind)
            .expect("every integer kind has an opcode") as u32,
        NumKind::Raw(FloatKind::F32) => F32,
        NumKind::Raw(FloatKind::F64) => F64,
    };
    let operation = OPERATIONS
        .iter()
        .position(|&candidate| candidate == numeric.op)
        .expect("every numeric operation has an opcode") as u32;
    kind * OPERATIONS.len() as u32 + operation
}

/// # Safety
/// `context` is the running task, and `out` points to two writable `u64` words.
/// `opcode` names a verified numeric instruction with operands in its declared domain.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_numeric))]
pub unsafe extern "C" fn wizzy_numeric(
    context: *mut Context,
    opcode: u32,
    left_low: u64,
    left_high: u64,
    right_low: u64,
    right_high: u64,
    out: *mut u64,
    site: SiteId,
) -> Status {
    let domain = opcode / OPERATIONS.len() as u32;
    let operation = OPERATIONS[(opcode as usize) % OPERATIONS.len()];
    let left_bits = u128::from(left_low) | (u128::from(left_high) << 64);
    let right_bits = u128::from(right_low) | (u128::from(right_high) << 64);
    let bits = match domain {
        0..F32 => {
            let kind = IntKind::ALL[domain as usize];
            let left = FixedInt::wrap(kind, left_bits);
            let result = if matches!(operation, NumOp::Neg | NumOp::BitNot) {
                fixed_unary(operation, left)
            } else {
                let right = if matches!(operation, NumOp::Shl | NumOp::Shr) {
                    FixedInt::from_i64(right_low as i64)
                } else {
                    FixedInt::wrap(kind, right_bits)
                };
                fixed_binary(operation, left, right)
            };
            match result {
                Ok(result) => result.bits(),
                Err(message) => {
                    // SAFETY: The caller holds the active task context, and the site belongs to it.
                    return unsafe { super::start::panic_at(context, site, message) };
                }
            }
        }
        F32 | F64 => {
            let kind = if domain == F32 {
                FloatKind::F32
            } else {
                FloatKind::F64
            };
            let left = RawFloat::from_bits(kind, left_low);
            let result = match operation {
                NumOp::Neg => raw_unary(operation, left),
                NumOp::Add | NumOp::Sub | NumOp::Mul | NumOp::Div | NumOp::Rem => {
                    raw_binary(operation, left, RawFloat::from_bits(kind, right_low))
                }
                _ => {
                    // SAFETY: An invalid opcode is an internal compiled call failure.
                    return unsafe {
                        super::start::panic_at(
                            context,
                            site,
                            "invalid raw numeric opcode".to_owned(),
                        )
                    };
                }
            };
            u128::from(result.bits())
        }
        _ => {
            // SAFETY: An invalid opcode is an internal compiled call failure.
            return unsafe {
                super::start::panic_at(context, site, "invalid numeric opcode".to_owned())
            };
        }
    };
    // SAFETY: The caller supplies two writable output words, and no failure wrote either word.
    unsafe {
        out.write(bits as u64);
        out.add(1).write((bits >> 64) as u64);
    }
    RETURNED
}
