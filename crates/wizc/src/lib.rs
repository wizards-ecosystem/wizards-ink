// Three frontends frame JSON on stdout, so one stray `println!` anywhere in
// the library corrupts every protocol frame. Every writer takes its stream.
#![deny(clippy::print_stdout, clippy::print_stderr)]

pub mod api;
pub mod artifact;
pub mod ast;
pub mod authority;
pub mod check;
pub mod compiler_control;
pub mod diagnostics;
pub mod docgen;
pub mod execution;
pub mod explain;
pub mod fmt;
pub mod interp;
pub mod inventory;
pub mod lower;
pub mod memory;
pub mod merge;
pub mod naming;
#[cfg(not(target_family = "wasm"))]
pub mod native;
pub mod project;
pub mod repl;
pub mod runtime;
pub mod span;
#[cfg(feature = "stack-profile")]
pub mod stack_profile;
pub mod syntax;
pub mod vm;

mod db;

/// The incremental spine. `Setter` comes with it: an input that cannot be
/// changed is not an input, and a downstream frontend should not need its own
/// dependency on `salsa` to say so.
pub use db::{
    Db, ModuleFile, Program, QueryCounts, RootDatabase, SourceFile, analyze, check_program, lex,
    lower_source, parse,
};
pub use salsa::Setter;
