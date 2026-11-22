mod diagnostics;
pub mod dump;
#[cfg(debug_assertions)]
pub(super) mod invariants;
pub mod kind;
pub mod lexer;
pub mod parser;
pub mod token;
pub mod tree;

pub use diagnostics::diagnostics;
pub(super) use diagnostics::diagnostics_in;
pub(super) use diagnostics::visit_in;

use std::sync::Arc;

use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::u64_len;
use crate::compiler_control::{CompilerError, CompilerRequest, CompilerUsage};
use crate::db::{Db, SourceFile};

pub fn lex_with_request(
    request: &CompilerRequest,
    source: &str,
) -> Result<Arc<lexer::Lexed>, CompilerError> {
    crate::db::single_source_with_request(request, source, |request, db, file| {
        lexed_answer(request, db, file)
    })
}

pub fn lex(source: &str) -> Result<Arc<lexer::Lexed>, CompilerError> {
    crate::db::single_source(source, |request, db, file| lexed_answer(request, db, file))
}

/// A lexing given as the answer is made as a speculation and charged for every complaint it holds, since no
/// parse follows to charge those made inside holes.
fn lexed_answer(
    request: &CompilerRequest,
    db: &dyn Db,
    file: SourceFile,
) -> Result<Arc<lexer::Lexed>, CompilerError> {
    let meter = request.control();
    let lexed = meter.speculate(|| request.lex(db, file))?;
    charge_answer(meter, lexed.diagnostics.len())?;
    Ok(lexed)
}

pub(crate) fn charge_answer(
    meter: &crate::compiler_control::CompilerControl,
    diagnostics: usize,
) -> Result<(), CompilerError> {
    if diagnostics == 0 || meter.speculating() {
        return Ok(());
    }
    meter.charge(CompilerUsage {
        diagnostics: u64_len(meter, diagnostics)?,
        ..CompilerUsage::default()
    })
}

pub fn parse_with_request(
    request: &CompilerRequest,
    source: &str,
) -> Result<Arc<parser::Parsed>, CompilerError> {
    crate::db::single_source_with_request(request, source, |request, db, file| {
        parsed_answer(request, db, file)
    })
}

pub fn parse(source: &str) -> Result<Arc<parser::Parsed>, CompilerError> {
    crate::db::single_source(source, |request, db, file| parsed_answer(request, db, file))
}

/// A parse given as the answer is made as a speculation and charged for the complaints it holds, not its
/// lexer's.
fn parsed_answer(
    request: &CompilerRequest,
    db: &dyn Db,
    file: SourceFile,
) -> Result<Arc<parser::Parsed>, CompilerError> {
    let meter = request.control();
    let parsed = meter.speculate(|| request.parse(db, file))?;
    charge_answer(meter, parsed.diagnostics.len())?;
    Ok(parsed)
}
