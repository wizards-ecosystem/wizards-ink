pub mod ast;
pub mod check;
pub mod diagnostics;
pub mod fmt;
pub mod interp;
pub mod lower;
pub mod project;
pub mod span;
pub mod syntax;

mod db;

pub use db::{Db, RootDatabase, SourceFile, lex, parse};
