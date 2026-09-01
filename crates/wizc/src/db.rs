//! The incremental database behind batch compilation and persistent tooling.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::check::Checked;
use crate::lower::{self as lowering, Lowered};
use crate::project::{self, ModuleData};
use crate::syntax::lexer::{self, Lexed};
use crate::syntax::parser::{self, Parsed};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueryCounts {
    pub lex: u64,
    pub parse: u64,
    pub lower: u64,
    pub analyze: u64,
    pub check: u64,
}

#[derive(Default)]
#[doc(hidden)]
pub struct QueryCounters {
    lex: AtomicU64,
    parse: AtomicU64,
    lower: AtomicU64,
    analyze: AtomicU64,
    check: AtomicU64,
}

impl QueryCounters {
    fn snapshot(&self) -> QueryCounts {
        QueryCounts {
            lex: self.lex.load(Ordering::Relaxed),
            parse: self.parse.load(Ordering::Relaxed),
            lower: self.lower.load(Ordering::Relaxed),
            analyze: self.analyze.load(Ordering::Relaxed),
            check: self.check.load(Ordering::Relaxed),
        }
    }
}

#[salsa::input]
pub struct SourceFile {
    #[returns(ref)]
    pub path: String,
    #[returns(ref)]
    pub text: String,
}

#[salsa::input]
pub struct ModuleFile {
    pub source: SourceFile,
    #[returns(ref)]
    pub name: String,
    pub is_prelude: bool,
}

#[salsa::input]
pub struct Program {
    #[returns(ref)]
    pub files: Vec<ModuleFile>,
    pub entry: u32,
}

#[salsa::db]
pub trait Db: salsa::Database {
    fn query_counters(&self) -> &QueryCounters;
}

#[salsa::db]
#[derive(Clone, Default)]
pub struct RootDatabase {
    storage: salsa::Storage<Self>,
    counters: Arc<QueryCounters>,
}

impl RootDatabase {
    pub fn query_counts(&self) -> QueryCounts {
        self.counters.snapshot()
    }
}

#[salsa::db]
impl salsa::Database for RootDatabase {}

#[salsa::db]
impl Db for RootDatabase {
    fn query_counters(&self) -> &QueryCounters {
        &self.counters
    }
}

#[salsa::tracked]
pub fn lex(db: &dyn Db, file: SourceFile) -> Arc<Lexed> {
    db.query_counters().lex.fetch_add(1, Ordering::Relaxed);
    Arc::new(lexer::lex(file.text(db)))
}

#[salsa::tracked]
pub fn parse(db: &dyn Db, file: SourceFile) -> Arc<Parsed> {
    db.query_counters().parse.fetch_add(1, Ordering::Relaxed);
    Arc::new(parser::parse(file.text(db), &lex(db, file)))
}

// SAFETY: these return values are owned graphs with no database-borrowed data.
#[salsa::tracked(no_eq, unsafe(non_update_return_type))]
pub fn lower_source(db: &dyn Db, file: SourceFile) -> Arc<Lowered> {
    db.query_counters().lower.fetch_add(1, Ordering::Relaxed);
    let lexed = lex(db, file);
    let parsed = parse(db, file);
    Arc::new(lowering::lower(file.text(db), &lexed, &parsed.tree))
}

#[salsa::tracked(no_eq, unsafe(non_update_return_type))]
pub fn analyze(db: &dyn Db, module: ModuleFile) -> Arc<ModuleData> {
    db.query_counters().analyze.fetch_add(1, Ordering::Relaxed);
    let file = module.source(db);
    Arc::new(ModuleData::from_analysis(
        module.name(db).clone(),
        file.path(db).clone(),
        file.text(db).clone(),
        lex(db, file),
        parse(db, file),
        lower_source(db, file),
        module.is_prelude(db),
    ))
}

#[salsa::tracked(no_eq, unsafe(non_update_return_type))]
pub fn check_program(db: &dyn Db, program: Program) -> Arc<Checked> {
    db.query_counters().check.fetch_add(1, Ordering::Relaxed);
    let modules: Vec<ModuleData> = program
        .files(db)
        .iter()
        .map(|module| (*analyze(db, *module)).clone())
        .collect();
    Arc::new(project::check_modules(&modules, program.entry(db) as usize))
}
