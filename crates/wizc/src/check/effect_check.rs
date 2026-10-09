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

mod report;
mod slots;
mod solver;
mod summary;
mod verify;
mod walk;
mod walker;

pub use slots::SlotEffects;
pub(crate) use solver::check;
pub(in crate::check) use solver::{check_reusing, components as recursive_components};
pub(in crate::check) use summary::OrderedSet;
pub use summary::{BehaviorFacet, CaptureOrigin, CaptureProvenance, FnEffects};

use crate::ast;
use crate::check::ModuleTables;
use crate::check::transaction::retire::{Retirement, record};
use crate::check::types::ModuleId;
use crate::check::world;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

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

impl Retirement for FnEffects {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        FnEffects::retirement_work_in(self, budget)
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
        for callee in self.calls.iter() {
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

impl Retirement for SlotEffects {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        SlotEffects::retirement_work_in(self, budget)
    }
}

impl Retirement for summary::OrderedSet<crate::check::types::FnId> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        summary::OrderedSet::retirement_work_in(self, budget)
    }
}

impl Retirement for summary::OrderedSet<u32> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        summary::OrderedSet::retirement_work_in(self, budget)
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

fn module_ast<'a>(modules: &'a [(String, &'a ast::Module)], module: ModuleId) -> &'a ast::Module {
    modules[module.0 as usize - world::STD_MODULES].1
}

fn tables_of(tables: &[ModuleTables], module: ModuleId) -> &ModuleTables {
    &tables[module.0 as usize - world::STD_MODULES]
}

fn tables_mut(tables: &mut [ModuleTables], module: ModuleId) -> &mut ModuleTables {
    &mut tables[module.0 as usize - world::STD_MODULES]
}
