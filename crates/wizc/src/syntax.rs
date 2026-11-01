mod diagnostics;
#[cfg(debug_assertions)]
pub(super) mod invariants;
pub mod kind;
pub mod lexer;
pub mod parser;
pub mod token;
pub mod tree;

pub use diagnostics::diagnostics;
pub(super) use diagnostics::diagnostics_with_budget;
pub(super) use diagnostics::visit_with_budget;

use std::sync::Arc;

use crate::compiler_control::{CompilerError, CompilerRequest};

pub fn lex_with_request(
    request: &CompilerRequest,
    source: &str,
) -> Result<Arc<lexer::Lexed>, CompilerError> {
    crate::db::single_source_with_request(request, source, |request, db, file| {
        request.lex(db, file)
    })
}

pub fn lex(source: &str) -> Result<Arc<lexer::Lexed>, CompilerError> {
    crate::db::single_source(source, |request, db, file| request.lex(db, file))
}

pub fn parse_with_request(
    request: &CompilerRequest,
    source: &str,
) -> Result<Arc<parser::Parsed>, CompilerError> {
    crate::db::single_source_with_request(request, source, |request, db, file| {
        request.parse(db, file)
    })
}

pub fn parse(source: &str) -> Result<Arc<parser::Parsed>, CompilerError> {
    crate::db::single_source(source, |request, db, file| request.parse(db, file))
}
