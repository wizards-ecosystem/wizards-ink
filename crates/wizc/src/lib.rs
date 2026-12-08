// Three frontends frame JSON on stdout, so one stray `println!` anywhere in
// the library corrupts every protocol frame. Every writer takes its stream.
#![deny(clippy::print_stdout, clippy::print_stderr)]
#![cfg_attr(not(test), warn(clippy::too_many_lines))]
#![warn(clippy::unwrap_used)]

pub mod admission;
pub mod api;
pub mod artifact;
pub mod ast;
pub mod authority;
pub mod check;
pub mod compiler_control;
mod db;
pub mod diagnostics;
pub mod docgen;
pub mod explain;
pub mod fmt;
pub mod foreign;
pub mod interp;
pub mod inventory;
pub mod level;
pub mod lower;
pub mod memory;
pub mod merge;
pub mod mono;
pub mod naming;
#[cfg(not(target_family = "wasm"))]
pub mod native {
    pub use wizexec::native::{
        CompiledProgram as NativeProgram, NativeTransitions, NativeTrap, NativeTrapKind,
        NativeValue, reset_transitions, transitions,
    };
    pub(crate) use wizexec::native::{
        NativeChunk, NativeHost, NativeObject, NativePendingHandle, NativeScalarTask, NativeSlot,
        NativeState, NativeTaskStatus,
    };
    pub use wizgen::{compile, compile_unoptimized, require_native_hot_paths};
}
pub mod package;
pub mod project;
pub mod repl;
#[cfg(not(target_family = "wasm"))]
pub mod service;
pub mod span;
mod standard;
pub mod syntax;
pub mod vm;

pub use wizexec::{execution, runtime, sha256};
pub use wizir::{bytes, numeric};

pub use db::{QueryCounts, RootDatabase, SemanticQueryCounts};
