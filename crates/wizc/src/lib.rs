// Three frontends frame JSON on stdout, so one stray `println!` anywhere in
// the library corrupts every protocol frame. Every writer takes its stream.
#![deny(clippy::print_stdout, clippy::print_stderr)]

pub mod api;
pub mod artifact;
pub mod ast;
pub mod authority;
pub mod check;
pub mod diagnostics;
pub mod docgen;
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

/// How much stack every pass in this crate needs.
///
/// Recursive descent mirrors the source into a tree that the lowering, the
/// checker, the formatter and both backends all walk recursively too, so the
/// depth a program is allowed to reach is a stack requirement on all of them.
/// The parser bounds that depth, and this is what the bound is measured
/// against; a default thread stack is not enough for it, and the failure is a
/// process abort with no diagnostic rather than an error anyone can act on.
///
/// This lives here rather than in each frontend because it is the library's
/// requirement, not the CLI's: an editor plugin, a test, or an embedder that
/// calls [check] or [fmt] on its own thread needs the same room.
pub fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(f)
        .expect("a thread for the compiler")
        .join()
        .expect("the compiler thread finishes")
}
