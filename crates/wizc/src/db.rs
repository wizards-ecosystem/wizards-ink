use crate::syntax::lexer::{self, Lexed};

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
