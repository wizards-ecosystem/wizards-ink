pub mod diagnostics;
pub mod span;
pub mod syntax;

mod db;

pub use db::{Db, RootDatabase, SourceFile, lex};
