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
mod spine;

pub use accounting::ArenaCounts;
pub(crate) use accounting::{AnalysisPurpose, AnalysisRole};
pub(crate) use input::{ModuleFile, Program, SourceFile};
pub(crate) use queries::{single_source, single_source_with_request};
pub(crate) use spine::Versions;

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct QueryCounts {
    pub lex: u64,
    pub parse: u64,
    pub lower: u64,
    pub analyze: u64,
    pub check: u64,
}

#[derive(Default)]
#[doc(hidden)]
pub(crate) struct QueryCounters {
    lex: AtomicU64,
    parse: AtomicU64,
    lower: AtomicU64,
    analyze: AtomicU64,
    check: AtomicU64,
    inference: crate::check::InferenceCounters,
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

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct SemanticQueryCounts {
    pub inference_executions: u64,
    pub inference_reuses: u64,
    pub linearity_executions: u64,
    pub linearity_reuses: u64,
    pub effect_executions: u64,
    pub effect_reuses: u64,
    pub effect_iterations: u64,
    pub effect_component_solves: u64,
    pub reach_executions: u64,
    pub reach_reuses: u64,
    pub determinism_executions: u64,
    pub determinism_reuses: u64,
    pub shape_executions: u64,
    pub shape_reuses: u64,
    pub shape_iterations: u64,
    pub shape_component_solves: u64,
}

pub(crate) trait Db {
    fn query_counters(&self) -> &QueryCounters;
    fn operation_context(&self) -> &operation::OperationContext;
    fn arena_store(&self) -> &Arc<accounting::ArenaStore>;
    fn uses(&self) -> &root::scoped::Uses;
}

#[derive(Default)]
pub(crate) struct Database {
    counters: QueryCounters,
    operation: operation::OperationContext,
    arenas: Arc<accounting::ArenaStore>,
    uses: root::scoped::Uses,
}

#[cfg(test)]
impl Database {
    pub(crate) fn query_counts(&self) -> QueryCounts {
        self.counters.snapshot()
    }
}

impl Db for Database {
    fn query_counters(&self) -> &QueryCounters {
        &self.counters
    }

    fn operation_context(&self) -> &operation::OperationContext {
        &self.operation
    }

    fn arena_store(&self) -> &Arc<accounting::ArenaStore> {
        &self.arenas
    }

    fn uses(&self) -> &root::scoped::Uses {
        &self.uses
    }
}

/// The exclusive owner of one incremental compiler database.
#[derive(Default)]
pub struct RootDatabase {
    database: Database,
}

impl RootDatabase {
    pub fn semantic_query_counts(&self) -> SemanticQueryCounts {
        let counters = &self.database.counters.inference;
        SemanticQueryCounts {
            inference_executions: counters.executions.load(Ordering::Relaxed),
            inference_reuses: counters.reuses.load(Ordering::Relaxed),
            linearity_executions: counters.linearity_executions.load(Ordering::Relaxed),
            linearity_reuses: counters.linearity_reuses.load(Ordering::Relaxed),
            effect_executions: counters.effect_executions.load(Ordering::Relaxed),
            effect_reuses: counters.effect_reuses.load(Ordering::Relaxed),
            effect_iterations: counters.effect_iterations.load(Ordering::Relaxed),
            effect_component_solves: counters.effect_component_solves.load(Ordering::Relaxed),
            reach_executions: counters.reach_executions.load(Ordering::Relaxed),
            reach_reuses: counters.reach_reuses.load(Ordering::Relaxed),
            determinism_executions: counters.determinism_executions.load(Ordering::Relaxed),
            determinism_reuses: counters.determinism_reuses.load(Ordering::Relaxed),
            shape_executions: counters.shape_executions.load(Ordering::Relaxed),
            shape_reuses: counters.shape_reuses.load(Ordering::Relaxed),
            shape_iterations: counters.shape_iterations.load(Ordering::Relaxed),
            shape_component_solves: counters.shape_component_solves.load(Ordering::Relaxed),
        }
    }
    pub fn query_counts(&self) -> QueryCounts {
        self.database.counters.snapshot()
    }

    /// Live arena records and reserved slots, for retention measurements.
    #[doc(hidden)]
    pub fn arena_counts(&self) -> ArenaCounts {
        self.database.arenas.counts()
    }

    /// Runs `work` as one use of this database, or inside the use already open
    /// on it. A request that binds to the database during the use gets a root
    /// private to the use, which owns what the request admits; the guard of the
    /// use that opened it releases those roots when that use ends, on success,
    /// error, cancellation or panic. Helpers run inside one use therefore share
    /// their roots and what they computed.
    pub(crate) fn with_database<'db, T>(&'db self, work: impl FnOnce(&'db Database) -> T) -> T {
        let _use = self.database.uses.open();
        work(&self.database)
    }

    /// The database for a session's own requests. What they admit stays with
    /// each request's root until the request drops, so the session's versions
    /// can adopt it.
    pub(crate) fn database(&self) -> &Database {
        &self.database
    }
}

impl fmt::Debug for RootDatabase {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RootDatabase")
            .finish_non_exhaustive()
    }
}
