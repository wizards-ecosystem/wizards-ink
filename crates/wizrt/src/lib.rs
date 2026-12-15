#![no_std]
#![forbid(unsafe_code)]
#![warn(clippy::unwrap_used)]
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

extern crate alloc;

/// How a host binary ends when the reader of its output has gone.
#[cfg(feature = "std")]
pub mod closed;
mod codec;
mod driver;
mod execute;
mod image;

pub use codec::{DecodeError, EncodeError, decode, encode};
pub use driver::{
    Completion, FailureKind, Fault, Handle, Request, RingOp, TargetDriver, Ticket, WasmConsole,
    WriteFailed,
};
pub use execute::{
    CallSite, ExecutionError, ExecutionLimits, Outcome, ResourceLimit, Trap, execute,
    execute_with_limits, run, run_with_limits,
};
pub use image::{
    Body, Builtin, Callee, Image, ImportSet, Instruction, MAX_ARTIFACT_BYTES, ValidationError,
    ValueType,
};

pub const ARTIFACT_ABI: &str = "wizzy.bytecode-v1";
pub const RUNTIME_ABI: &str = "wizzy.runtime-v1";
pub const EFFECTS_ABI: &str = "wizzy.effects-v1";
