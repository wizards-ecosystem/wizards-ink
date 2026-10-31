//! Effects: the static labels a `uses` clause renders.
//!
//! The compiler has no built-in effect list ([docs/design/effects.md]). Effects
//! are *declared*: by the std modules that own the primitives, and by any
//! module writing `effect ai`. Declaring `fs.read` also declares the namespace
//! `fs`, which is what makes `uses fs` a rollup of everything under it.
//!
//! Dial-3 effect checking: infer what every function really does, then check its
//! exact private clause or public authority ceiling.
//!
//! Inference is set-based and rank-1 (Koka/Flix's shape). A function's effect is
//! its **ground** set (what its own body and its non-polymorphic callees do)
//! plus a set of **parameter positions** it forwards: `map(xs, f)` has whatever
//! effects `f` has, and writes nothing in its signature to say so. Only the
//! ground set is rendered, which is why a bare-looking higher-order signature is
//! polymorphic rather than a claim of purity (docs/design/effects.md).
//!
//! The rank-1 boundary is where a function value stops being an argument: a
//! function value that is stored, returned, or otherwise escapes must be
//! authority-free, because a bare `fn` type in data constrains authority, not
//! the other behavior facets. Effect rows in types (the
//! escape hatch for storing an effectful callback) arrive with v0.3.

mod canonical;
mod registry;
mod report;
mod set;
mod slots;
mod solver;
mod summary;
mod verify;
mod walk;
mod walker;

pub(in crate::check) use registry::EffectDeclarations;
pub use set::EffectSet;
pub use slots::SlotEffects;
pub(crate) use solver::check;
pub(in crate::check) use solver::{check_reusing, components as recursive_components};
pub(in crate::check) use summary::OrderedSet;
pub use summary::{BehaviorFacet, CaptureOrigin, CaptureProvenance, FnEffects};

use std::collections::HashMap;

use crate::ast;
use crate::check::ModuleTables;
use crate::check::transaction::retire::{Retirement, record};
use crate::check::types::ModuleId;
use crate::check::world;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct EffectId(pub u32);

struct EffectInfo {
    path: String,
    parent: Option<EffectId>,
    children: Vec<EffectId>,
    children_capacity: u64,
    /// Written by someone, rather than conjured as an ancestor. An effect a
    /// primitive can actually carry is never rolled up into or out of.
    declared: bool,
    /// The module that wrote it, and whether that module exported it. `None`
    /// means the standard library, which every module can name.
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
        (0..self.infos.len()).map(|i| EffectId(i as u32))
    }

    pub fn is_declared(&self, id: EffectId) -> bool {
        self.infos[id.0 as usize].declared
    }
}

/// Why a `effect` declaration was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeclareError {
    /// Already declared in the same module.
    Duplicate,
}

/// Every function's inferred effects, plus the effects of each test block.
#[derive(Default, Debug)]
pub struct EffectAnalysis {
    pub fns: Vec<FnEffects>,
    pub tests: Vec<FnEffects>,
}

impl Retirement for EffectAnalysis {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        record(budget, [&self.fns, &self.tests])
    }
}

pub(in crate::check) struct BodyEffects {
    pub(in crate::check) summary: FnEffects,
    pub(in crate::check) slots: SlotEffects,
    pub(in crate::check) calls: summary::OrderedSet<crate::check::types::FnId>,
    pub(in crate::check) diagnostics:
        crate::check::transaction::retire::TransferredVec<crate::diagnostics::Diagnostic>,
    pub(in crate::check) erased: bool,
}

impl BodyEffects {
    pub(in crate::check) fn rebound(
        &self,
        rebind: &crate::check::definitions::rebind::Rebinding<'_>,
    ) -> Result<Self, CompilerError> {
        use crate::check::transaction::retire::TransferredVec;
        let budget = rebind.budget;
        let summary = self.summary.rebound(rebind)?;
        let slots = self.slots.rebound(rebind)?;
        let mut calls = summary::OrderedSet::<crate::check::types::FnId>::new_in(budget)?;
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
        let owner = crate::compiler_control::materialize::RetirementPermit::new(budget, 1)?;
        budget.poll()?;
        Ok(owner
            .create(|| Self {
                summary,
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

impl Retirement for summary::OrderedSet<crate::check::types::FnId> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        Self::retirement_work_in(self, budget)
    }
}

impl Retirement for summary::OrderedSet<u32> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        Self::retirement_work_in(self, budget)
    }
}

fn module_ast<'modules>(
    modules: &'modules [(String, &'modules ast::Module)],
    module: ModuleId,
) -> &'modules ast::Module {
    modules[module.0 as usize - world::STD_MODULES].1
}

fn tables_of(tables: &[ModuleTables], module: ModuleId) -> &ModuleTables {
    &tables[module.0 as usize - world::STD_MODULES]
}

fn tables_mut(tables: &mut [ModuleTables], module: ModuleId) -> &mut ModuleTables {
    &mut tables[module.0 as usize - world::STD_MODULES]
}

#[cfg(test)]
mod tests;
