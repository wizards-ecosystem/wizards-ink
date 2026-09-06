//! The incremental database behind batch compilation and persistent tooling.

mod accounting;
mod frontend;
mod input;
pub(crate) mod operation;
pub(crate) mod phase;
mod queries;

pub(crate) use accounting::{AnalysisPurpose, AnalysisRole};
pub use input::ModuleFile;
pub(crate) use queries::single_source;
pub use queries::{analyze, check_program, lex, lower_source, parse};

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

#[salsa::input]
pub struct SourceFile {
    #[returns(ref)]
    pub path: String,
    #[returns(ref)]
    pub text: String,
}

#[salsa::input]
pub struct Program {
    #[returns(ref)]
    pub files: Vec<ModuleFile>,
    #[returns(copy)]
    pub entry: usize,
}

#[salsa::db]
pub trait Db: salsa::Database {
    fn query_counters(&self) -> &QueryCounters;
    fn operation_context(&self) -> &operation::OperationContext;
    fn implicit_prelude(&self) -> &input::ImplicitPrelude;
}

#[salsa::db]
#[derive(Default)]
pub struct RootDatabase {
    storage: salsa::Storage<Self>,
    counters: Arc<QueryCounters>,
    operation: operation::OperationContext,
    prelude: Arc<input::ImplicitPrelude>,
}

impl Clone for RootDatabase {
    fn clone(&self) -> Self {
        Self {
            storage: self.storage.clone(),
            counters: self.counters.clone(),
            operation: operation::OperationContext::default(),
            prelude: self.prelude.clone(),
        }
    }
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

    fn operation_context(&self) -> &operation::OperationContext {
        &self.operation
    }

    fn implicit_prelude(&self) -> &input::ImplicitPrelude {
        &self.prelude
    }
}
