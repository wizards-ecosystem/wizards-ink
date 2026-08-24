pub mod api;
pub mod ast;
pub mod authority;
pub mod check;
pub mod diagnostics;
pub mod docgen;
pub mod explain;
pub mod fmt;
pub mod interp;
pub mod lower;
pub mod memory;
pub mod merge;
pub mod project;
pub mod repl;
pub mod span;
pub mod syntax;
pub mod vm;

mod db;

pub use db::{Db, RootDatabase, SourceFile, lex, parse};
