mod diagnostics;
pub mod kind;
pub mod lexer;
pub mod parser;
pub mod token;
pub mod tree;

pub use diagnostics::diagnostics;
pub(crate) use diagnostics::diagnostics_with_budget;

use crate::compiler_control::CompilerError;
use std::sync::Arc;

pub fn lex(source: &str) -> Result<Arc<lexer::Lexed>, CompilerError> {
    crate::db::single_source(source, |request, db, file| request.lex(db, file))
}

pub fn parse(source: &str) -> Result<Arc<parser::Parsed>, CompilerError> {
    crate::db::single_source(source, |request, db, file| request.parse(db, file))
}
