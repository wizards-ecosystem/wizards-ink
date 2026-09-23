//! The incremental database behind batch compilation and persistent tooling.

mod accounting;
mod arena;
mod check_output;
mod frontend;
mod input;
mod intern;
pub(crate) mod operation;
pub(crate) mod phase;
mod queries;
mod root;
#[cfg(test)]
mod salsa_tests;

pub use accounting::ArenaCounts;
pub(crate) use accounting::{AnalysisPurpose, AnalysisRole};
pub(crate) use input::ModuleFile;
pub(crate) use queries::{single_source, single_source_with_request};

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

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

#[salsa::input(constructor = new_salsa)]
pub(crate) struct SourceFile {
    #[returns(ref)]
    pub path: String,
    #[returns(ref)]
    pub text: String,
}

impl SourceFile {
    pub(crate) fn new(
        request: &operation::Request,
        db: &dyn Db,
        path: String,
        text: String,
    ) -> Result<Self, crate::compiler_control::CompilerError> {
        request.poll()?;
        Ok(Self::new_salsa(db, path, text))
    }
}

#[salsa::input(constructor = new_salsa)]
pub(crate) struct Program {
    #[returns(ref)]
    pub files: Vec<ModuleFile>,
    #[returns(copy)]
    pub entry: usize,
}

impl Program {
    pub(crate) fn new(
        request: &operation::Request,
        db: &dyn Db,
        files: Vec<ModuleFile>,
        entry: usize,
    ) -> Result<Self, crate::compiler_control::CompilerError> {
        request.poll()?;
        Ok(Self::new_salsa(db, files, entry))
    }
}

#[salsa::db]
pub(crate) trait Db: salsa::Database {
    fn query_counters(&self) -> &QueryCounters;
    fn operation_context(&self) -> &operation::OperationContext;
    fn implicit_prelude(&self) -> &input::ImplicitPrelude;
    fn arena_store(&self) -> &Arc<accounting::ArenaStore>;
}

// Memos release the arena records they own, so the storage drops first.
#[salsa::db]
#[derive(Default)]
pub(crate) struct SalsaDatabase {
    storage: salsa::Storage<Self>,
    counters: Arc<QueryCounters>,
    operation: operation::OperationContext,
    prelude: Arc<input::ImplicitPrelude>,
    arenas: Arc<accounting::ArenaStore>,
}

#[cfg(test)]
impl SalsaDatabase {
    pub(crate) fn query_counts(&self) -> QueryCounts {
        self.counters.snapshot()
    }
}

/// The exclusive owner of one incremental compiler database.
#[derive(Default)]
pub struct RootDatabase {
    database: SalsaDatabase,
}

impl RootDatabase {
    pub fn query_counts(&self) -> QueryCounts {
        self.database.counters.snapshot()
    }

    /// Live arena records and reserved slots, for retention measurements.
    #[doc(hidden)]
    pub fn arena_counts(&self) -> ArenaCounts {
        self.database.arenas.counts()
    }

    pub(crate) fn with_database<'db, T>(
        &'db self,
        work: impl FnOnce(&'db SalsaDatabase) -> T,
    ) -> T {
        work(&self.database)
    }

    pub(crate) fn with_database_mut<'db, T>(
        &'db mut self,
        work: impl FnOnce(&'db mut SalsaDatabase) -> T,
    ) -> T {
        work(&mut self.database)
    }
}

#[salsa::db]
impl salsa::Database for SalsaDatabase {}

#[salsa::db]
impl Db for SalsaDatabase {
    fn query_counters(&self) -> &QueryCounters {
        &self.counters
    }

    fn operation_context(&self) -> &operation::OperationContext {
        &self.operation
    }

    fn implicit_prelude(&self) -> &input::ImplicitPrelude {
        &self.prelude
    }

    fn arena_store(&self) -> &Arc<accounting::ArenaStore> {
        &self.arenas
    }
}
