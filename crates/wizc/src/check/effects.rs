//! Effects: the static labels a `uses` clause renders, and the pass that infers and checks them.
//! Inference is set-based and rank-1: a function's effect is its ground set plus the parameters it forwards, and a function value that escapes must be authority-free.

mod ambient;
mod canonical;
mod registry;
mod report;
mod schedule;
mod set;
mod slots;
mod solver;
mod summary;
mod verify;
mod walker;

pub(super) use registry::EffectDeclarations;
pub use set::EffectSet;
pub use slots::SlotEffects;
pub(super) use solver::check;
pub(super) use summary::OrderedSet;
pub use summary::{
    BehaviorFacet, CaptureOrigin, CaptureProvenance, CloseReason, EffectSource, Entering,
    EvidenceSet, FnEffects, SourceKind, SourceName,
};

use std::collections::HashMap;

use crate::ast;
use crate::check::ModuleTables;
use crate::check::definitions::rebind::Rebinding;
use crate::check::transaction::retire::{Retirement, TransferredVec, record};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::RetirementPermit;
use crate::diagnostics::Diagnostic;
use wizir::ids::{FnId, ModuleId};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct EffectId(pub u32);

struct EffectInfo {
    path: String,
    parent: Option<EffectId>,
    children: Vec<EffectId>,
    children_capacity: u64,
    /// Written rather than conjured as an ancestor; a declared effect is never rolled up into or out of.
    declared: bool,
    /// The module that wrote it and whether it exported it; `None` means the standard library, which every module can name.
    owner: Option<(ModuleId, bool)>,
}

/// Every effect known to a program, as a forest of dotted paths.
pub struct Effects {
    infos: Vec<EffectInfo>,
    by_path: HashMap<(Option<ModuleId>, String), EffectId>,
    infos_capacity: u64,
    paths_capacity: u64,
    path_hash_work: usize,
}

impl Effects {
    pub(crate) fn declaration_owner(&self, id: EffectId) -> Option<(ModuleId, bool)> {
        self.infos[id.0 as usize].owner
    }

    pub fn path(&self, id: EffectId) -> &str {
        &self.infos[id.0 as usize].path
    }

    pub fn parent(&self, id: EffectId) -> Option<EffectId> {
        self.infos[id.0 as usize].parent
    }

    pub fn children(&self, id: EffectId) -> &[EffectId] {
        &self.infos[id.0 as usize].children
    }

    pub(in crate::check) fn len(&self) -> usize {
        self.infos.len()
    }

    pub fn all(&self) -> impl Iterator<Item = EffectId> + '_ {
        (0..self.infos.len()).map(|index| EffectId(index as u32))
    }

    pub fn is_declared(&self, id: EffectId) -> bool {
        self.infos[id.0 as usize].declared
    }
}

#[derive(Default, Debug)]
pub struct EffectAnalysis {
    pub fns: Vec<FnEffects>,
    pub tests: Vec<FnEffects>,
    /// Where each function's effects enter its body, by function.
    pub sources: Vec<OrderedSet<EffectSource>>,
    pub test_sources: Vec<OrderedSet<EffectSource>>,
}

impl Retirement for EffectAnalysis {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        record(
            budget,
            [
                &self.fns as &dyn Retirement,
                &self.tests,
                &self.sources,
                &self.test_sources,
            ],
        )
    }
}

pub(super) struct BodyEffects {
    summary: FnEffects,
    sources: OrderedSet<EffectSource>,
    slots: SlotEffects,
    pub(super) calls: OrderedSet<FnId>,
    diagnostics: TransferredVec<Diagnostic>,
    erased: bool,
}

impl BodyEffects {
    pub(super) fn rebound(&self, rebind: &Rebinding<'_>) -> Result<Self, CompilerError> {
        let budget = rebind.budget;
        let summary = self.summary.rebound(rebind)?;
        let mut sources = OrderedSet::<EffectSource>::new_in(budget)?;
        for source in &self.sources {
            budget.work(1)?;
            sources.insert_in(budget, source.rebound(rebind)?)?;
        }
        let slots = self.slots.rebound(rebind)?;
        let mut calls = OrderedSet::<FnId>::new_in(budget)?;
        for callee in &self.calls {
            budget.work(1)?;
            calls.insert_in(budget, rebind.function_id(*callee)?)?;
        }
        let mut diagnostics = TransferredVec::new(budget)?;
        for diagnostic in self.diagnostics.as_slice() {
            budget.work(1)?;
            diagnostics.try_push_with(budget, || rebind.diagnostic_transferred(diagnostic))?;
        }
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        budget.poll()?;
        Ok(owner
            .create(|| Self {
                summary,
                sources,
                slots,
                calls,
                diagnostics,
                erased: self.erased,
            })
            .into_inner())
    }
}

impl Retirement for BodyEffects {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        record(
            budget,
            [
                &self.summary as &dyn Retirement,
                &self.sources,
                &self.slots,
                &self.calls,
                &self.diagnostics,
            ],
        )
    }
}

impl Retirement for FnEffects {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        Self::retirement_work_in(self, budget)
    }
}

impl Retirement for SlotEffects {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        Self::retirement_work_in(self, budget)
    }
}

impl Retirement for OrderedSet<FnId> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        Self::retirement_work_in(self, budget)
    }
}

impl Retirement for OrderedSet<EffectSource> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        Self::retirement_work_in(self, budget)
    }
}

impl Retirement for OrderedSet<u32> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        Self::retirement_work_in(self, budget)
    }
}

fn module_ast<'modules>(
    modules: &'modules [(String, &'modules ast::Module)],
    module: ModuleId,
) -> &'modules ast::Module {
    modules[module.0 as usize - wizir::language::std_modules()].1
}

fn tables_of(tables: &[ModuleTables], module: ModuleId) -> &ModuleTables {
    &tables[module.0 as usize - wizir::language::std_modules()]
}

fn tables_mut(tables: &mut [ModuleTables], module: ModuleId) -> &mut ModuleTables {
    &mut tables[module.0 as usize - wizir::language::std_modules()]
}
