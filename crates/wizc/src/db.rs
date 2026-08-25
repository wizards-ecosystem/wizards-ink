//! The incremental query spine.
//!
//! Salsa memoizes a query against its inputs and recomputes only what an edit
//! reaches, which is the shape an editor needs: a keystroke should re-lex one
//! file and re-check what depends on it, not the program
//! ([docs/design/compiler-architecture.md]).
//!
//! **Nothing in the toolchain runs through it yet.** `project::analyze_source`
//! calls [lexer::lex] and [parser::parse] directly, and so therefore do the
//! CLI, the LSP, the JSON-RPC service and the MCP server — every one of them
//! recomputes from scratch on every request. What is here is the spine and two
//! queries on it, tested to give the same answers as a fresh database after an
//! edit and after reverting one, so that wiring it up is a matter of routing
//! rather than of finding out whether it is right.
//!
//! Routing it is what makes an editor fast, and that is [ROADMAP.md]'s v0.3
//! tooling work rather than something to bolt on beside a batch compiler.
//! Saying so here is the point: a spine nothing calls looks like
//! incrementality until someone measures it.

use crate::syntax::lexer::{self, Lexed};
use crate::syntax::parser::{self, Parsed};

#[salsa::input]
pub struct SourceFile {
    #[returns(ref)]
    pub path: String,
    #[returns(ref)]
    pub text: String,
}

#[salsa::db]
pub trait Db: salsa::Database {}

#[salsa::db]
#[derive(Default, Clone)]
pub struct RootDatabase {
    storage: salsa::Storage<Self>,
}

#[salsa::db]
impl salsa::Database for RootDatabase {}

#[salsa::db]
impl Db for RootDatabase {}

#[salsa::tracked(returns(ref))]
pub fn lex(db: &dyn Db, file: SourceFile) -> Lexed {
    lexer::lex(file.text(db))
}

#[salsa::tracked(returns(ref))]
pub fn parse(db: &dyn Db, file: SourceFile) -> Parsed {
    parser::parse(file.text(db), lex(db, file))
}
