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
pub mod bytes;
pub mod check;
pub mod compiler_control;
mod db;
pub mod diagnostics;
pub mod docgen;
pub mod execution;
pub mod explain;
pub mod fmt;
pub mod foreign;
pub mod interp;
pub mod inventory;
pub mod lower;
pub mod memory;
pub mod merge;
pub mod naming;
#[cfg(not(target_family = "wasm"))]
pub mod native;
pub mod numeric;
pub mod package;
pub mod project;
pub mod repl;
pub mod runtime;
#[cfg(not(target_family = "wasm"))]
pub mod service;
pub mod sha256;
pub mod span;
#[cfg(feature = "stack-profile")]
pub mod stack_profile;
mod standard;
pub mod syntax;
pub mod vm;

pub use db::{QueryCounts, RootDatabase, SemanticQueryCounts};
