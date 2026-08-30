pub mod kind;
pub mod lexer;
pub mod parser;
pub mod token;
pub mod tree;

use crate::diagnostics::Diagnostic;

/// Everything wrong with a file's syntax, from both passes, in source order.
///
/// The lexer reads a `{` as opening a hole and lexes what follows as code. When
/// the parser then finds that text is not an expression it retracts the
/// reading, and the lexical complaints about those characters go with it —
/// they are about a program nobody wrote
/// ([ADR-0047](../../../../docs/decisions/0047-diagnostics-are-answerable.md)).
pub fn diagnostics(lexed: &lexer::Lexed, parsed: &parser::Parsed) -> Vec<Diagnostic> {
    let mut out: Vec<Diagnostic> = lexed
        .diagnostics
        .iter()
        .filter(|d| {
            !parsed
                .unparsed_holes
                .iter()
                .any(|hole| d.span.start >= hole.start && d.span.end <= hole.end)
        })
        .cloned()
        .collect();
    out.extend(parsed.diagnostics.iter().cloned());
    out.sort_by_key(|d| (d.span.start, d.span.end));
    out
}
