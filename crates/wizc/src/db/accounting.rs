mod arenas;
mod ledger;
mod plan;
mod store;

pub(super) use ledger::{Ledger, PhaseAccount};
pub(super) use store::ArenaStore;
#[cfg(test)]
pub(super) use store::{RELEASE_ON_LEASING_THREAD, observe_returns};

use std::sync::Arc;

use crate::compiler_control::budget::Budget;
use crate::compiler_control::{CompilerError, CompilerUsage};
use crate::lower::Lowered;
use crate::package::Packages;
use crate::project::ModuleData;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;

use super::arena::Handle;
use super::intern::TextHandle;
use super::queries::CheckedProgram;
use arenas::Arenas;
use ledger::RoleEntry;

const MAX_PHASE_NODES: usize = 4;
const MAP_KEY_BYTES: u64 = 8;

/// The lex, parse and lower results of one source version.
type SourceCells = [Option<Arc<CompletedPhase>>; 3];

pub(super) type SourceHandle = Handle<Stored<SourceRecord, SourceCells>>;

/// The analysis of one module version.
type ModuleCells = [Option<Arc<CompletedPhase>>; 1];

pub(super) type ModuleHandle = Handle<Stored<ModuleRecord, ModuleCells>>;

pub(super) type ProgramHandle = Handle<ProgramRecord>;

pub(super) type RoleHandle = Handle<Stored<RoleRecord, ()>>;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum AnalysisPurpose {
    Check,
    ImportDiscovery,
    Speculation { selection: Arc<str> },
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) struct AnalysisRole {
    pub(crate) root: Arc<str>,
    pub(crate) purpose: AnalysisPurpose,
}

/// A record and the phase results published for it, which live and die with it.
pub(super) struct Stored<R, C> {
    record: R,
    cells: C,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct SourceRecord {
    file: TextHandle,
    text: TextHandle,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct ModuleRecord {
    name: TextHandle,
    original_path: TextHandle,
    source: SourceHandle,
    standard: bool,
}

pub(super) struct ProgramRecord {
    modules: Vec<ModuleHandle>,
    entry: usize,
    implicit_prelude: Option<ModuleHandle>,
    packages: Option<Arc<Packages>>,
    fingerprint: u64,
    position: u32,
    /// The whole-program check of this version.
    check: Option<Arc<CheckedProgram>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum RolePurpose {
    Check,
    ImportDiscovery,
    Speculation(TextHandle),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct RoleRecord {
    root: TextHandle,
    purpose: RolePurpose,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum PhaseKey {
    Lex(SourceHandle),
    Parse(SourceHandle),
    Lower(SourceHandle),
    Analyze {
        module: ModuleHandle,
        source: SourceHandle,
    },
}

impl PhaseKey {
    fn kind(&self) -> PhaseKind {
        match self {
            Self::Lex(_) => PhaseKind::Lex,
            Self::Parse(_) => PhaseKind::Parse,
            Self::Lower(_) => PhaseKind::Lower,
            Self::Analyze { .. } => PhaseKind::Analyze,
        }
    }
}

pub(super) struct ModuleTexts {
    pub(super) name: Arc<str>,
    pub(super) path: Arc<str>,
    pub(super) text: Arc<str>,
    pub(super) standard: bool,
    pub(super) source: SourceHandle,
}

pub(super) struct ProgramParts {
    pub(super) modules: Vec<ModuleHandle>,
    pub(super) entry: usize,
    pub(super) implicit_prelude: Option<ModuleHandle>,
    pub(super) packages: Option<Arc<Packages>>,
}

/// One store's live records, published cells, buckets, free slots and reserved slots.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
#[doc(hidden)]
pub struct ArenaCounts {
    pub texts: usize,
    pub sources: usize,
    pub modules: usize,
    pub programs: usize,
    pub roles: usize,
    pub roots: usize,
    pub cache_cells: usize,
    pub buckets: usize,
    pub free_slots: usize,
    pub logical_capacity: u64,
}

#[derive(Clone)]
pub(super) enum PhaseValue {
    Lex(Arc<Lexed>),
    Parse(Arc<Parsed>),
    Lower(Arc<Lowered>),
    Analyze(Arc<ModuleData>),
}

impl PhaseValue {
    fn kind(&self) -> PhaseKind {
        match self {
            Self::Lex(_) => PhaseKind::Lex,
            Self::Parse(_) => PhaseKind::Parse,
            Self::Lower(_) => PhaseKind::Lower,
            Self::Analyze(_) => PhaseKind::Analyze,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PhaseKind {
    Lex,
    Parse,
    Lower,
    Analyze,
}

/// A phase result. It owns no record: the record whose cell holds it owns it.
pub(super) struct CompletedPhase {
    pub(super) value: PhaseValue,
    pub(super) exclusive: CompilerUsage,
    pub(super) dependencies: PhaseDependencies,
    key: PhaseKey,
}

impl CompletedPhase {
    pub(super) fn new(
        key: PhaseKey,
        value: PhaseValue,
        exclusive: CompilerUsage,
        dependencies: PhaseDependencies,
    ) -> Arc<Self> {
        Arc::new(Self {
            value,
            exclusive,
            dependencies,
            key,
        })
    }

    pub(super) fn key(&self) -> PhaseKey {
        self.key
    }
}

pub(super) enum PhaseDependencies {
    Lex,
    Parse {
        lex: Arc<CompletedPhase>,
    },
    Lower {
        lex: Arc<CompletedPhase>,
        parse: Arc<CompletedPhase>,
    },
    Analyze {
        lower: Arc<CompletedPhase>,
    },
}

impl PhaseDependencies {
    fn kind(&self) -> PhaseKind {
        match self {
            Self::Lex => PhaseKind::Lex,
            Self::Parse { .. } => PhaseKind::Parse,
            Self::Lower { .. } => PhaseKind::Lower,
            Self::Analyze { .. } => PhaseKind::Analyze,
        }
    }
}

fn invalid<T>(budget: &dyn Budget) -> Result<T, CompilerError> {
    Err(budget.stop_error(CompilerError::Invalidated))
}

#[cfg(test)]
mod tests;
