use crate::ast::{self, ExprId};
use crate::check::transaction::retire::{Transferred, TransferredVec};
use crate::check::types::materialize::{Controlled, Producer};
use crate::check::types::{FnId, InterfaceId, Ty};
use crate::check::world::{self, World};
use crate::check::{CaptureSource, ModuleTables, NameRes};
use crate::compiler_control::{
    CompilerError,
    materialize::{Budget, reserve_vec},
};
use crate::diagnostics::Diagnostic;
use crate::span::Span;

use super::summary::OrderedSet;
use super::{
    BehaviorFacet, CaptureOrigin, CaptureProvenance, EffectAnalysis, FnEffects, SlotEffects,
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Position {
    Value,
    PolyArg,
    Callee,
    Bind(usize, u32),
}

pub(super) struct Scope<'a> {
    pub(super) body: Option<ExprId>,
    pub(super) captures: &'a [CaptureSource],
    pub(super) fn_id: Option<FnId>,
}

pub(super) struct Outcome {
    pub(super) effects: FnEffects,
    pub(super) slots: SlotEffects,
    pub(super) slots_grew: bool,
    pub(super) calls: OrderedSet<FnId>,
    pub(super) diagnostics: Transferred<Vec<Diagnostic>>,
    pub(super) erased: bool,
}

pub(super) struct Walker<'a> {
    pub(super) budget: &'a dyn Budget,
    pub(super) report: bool,
    pub(super) world: &'a World,
    pub(super) module: &'a ast::Module,
    pub(super) analysis: &'a EffectAnalysis,
    pub(super) tables: &'a ModuleTables,
    pub(super) scopes: Vec<Scope<'a>>,
    scopes_capacity: u64,
    pub(super) effects: FnEffects,
    pub(super) slots: SlotEffects,
    pub(super) slots_grew: bool,
    pub(super) calls: OrderedSet<FnId>,
    pub(super) diagnostics: TransferredVec<Diagnostic>,
    pub(super) erased: bool,
}

impl<'a> Walker<'a> {
    pub(super) fn new(
        budget: &'a dyn Budget,
        report: bool,
        world: &'a World,
        module: &'a ast::Module,
        analysis: &'a EffectAnalysis,
        tables: &'a ModuleTables,
        slots: SlotEffects,
    ) -> Result<Self, CompilerError> {
        budget.work(1)?;
        budget.nodes(3)?;
        Controlled(budget).prepay_retirement(3)?;
        let effects = FnEffects::new_in(budget)?;
        let calls = OrderedSet::new_in(budget)?;
        let diagnostics = TransferredVec::new(budget)?;
        budget.poll()?;
        Ok(Self {
            budget,
            report,
            world,
            module,
            analysis,
            tables,
            scopes: Vec::new(),
            scopes_capacity: 0,
            effects,
            slots,
            slots_grew: false,
            calls,
            diagnostics,
            erased: false,
        })
    }

    pub(super) fn enter_fn(&mut self, id: FnId) -> Result<(), CompilerError> {
        self.push_scope(None, &[], Some(id))?;
        for param in &self.world.fn_info(id).params {
            self.budget.work(1)?;
            self.abandon(self.ast().pat(param.pattern).span)?;
        }
        Ok(())
    }

    pub(super) fn enter_test(&mut self) -> Result<(), CompilerError> {
        self.push_scope(None, &[], None)
    }

    pub(super) fn push_scope(
        &mut self,
        body: Option<ExprId>,
        captures: &'a [CaptureSource],
        fn_id: Option<FnId>,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        self.budget.nodes(1)?;
        let required = self
            .scopes
            .len()
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_vec(
            self.budget,
            &mut self.scopes,
            &mut self.scopes_capacity,
            required,
        )?;
        Controlled(self.budget).prepay_retirement(1)?;
        self.scopes.push(Scope {
            body,
            captures,
            fn_id,
        });
        Ok(())
    }

    pub(super) fn pop_scope(&mut self) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        assert!(!self.scopes.is_empty(), "an effect closure scope");
        self.budget.work(1)?;
        self.budget.poll()?;
        self.scopes.pop().expect("an effect closure scope");
        Ok(())
    }

    pub(super) fn finish(self) -> Result<Outcome, CompilerError> {
        self.budget.work(1)?;
        self.budget.nodes(1)?;
        Controlled(self.budget).prepay_retirement(1)?;
        self.retire_sequence(self.scopes.len())?;
        self.budget.work(1)?;
        self.budget.poll()?;
        let Self {
            effects,
            slots,
            slots_grew,
            calls,
            diagnostics,
            erased,
            scopes,
            ..
        } = self;
        drop(scopes);
        Ok(Outcome {
            effects,
            slots,
            slots_grew,
            calls,
            diagnostics: diagnostics.finish(),
            erased,
        })
    }

    pub(super) fn ast(&self) -> &'a ast::Module {
        self.module
    }

    pub(super) fn retire_sequence(&self, length: usize) -> Result<(), CompilerError> {
        let count = u64::try_from(length).map_err(|_| self.budget.overflow_error())?;
        let count = count
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        self.budget.work(count)?;
        self.budget.work(count)
    }

    pub(super) fn retire_effects(&self, effects: FnEffects) -> Result<(), CompilerError> {
        self.budget.work(effects.retirement_work_in(self.budget)?)?;
        Ok(())
    }

    pub(super) fn name_effects(&mut self, expr: ExprId) -> Result<FnEffects, CompilerError> {
        self.budget.lookup(4)?;
        let Some(res) = self.tables.name_res.get(&expr).copied() else {
            return FnEffects::new_in(self.budget);
        };
        match res {
            NameRes::Fn(id) => {
                self.calls.insert_in(self.budget, id)?;
                self.budget.work(1)?;
                let found = &self.analysis.fns[id.0 as usize];
                if self.report {
                    self.budget.work(1)?;
                    let polymorphic = if !found.params.is_empty() {
                        true
                    } else {
                        self.budget.work(1)?;
                        !found.cleanup_params.is_empty()
                    };
                    if polymorphic {
                        self.budget.work(1)?;
                        self.report_polymorphic(expr, &self.world.fn_info(id).name, false)?;
                    }
                }
                let mut result = FnEffects::new_in(self.budget)?;
                result.absorb_direct_in(self.budget, found)?;
                Ok(result)
            }
            NameRes::Builtin(id) => {
                self.budget.work(1)?;
                let builtin = self.world.builtin(id);
                let found = self.primitive_summary(builtin.kind)?;
                if self.report {
                    self.budget.work(1)?;
                    if !found.cleanup_params.is_empty() {
                        self.report_polymorphic(expr, builtin.name, true)?;
                    }
                }
                Ok(found)
            }
            NameRes::Local(slot) => self.slot_effects(self.scopes.len() - 1, slot, false),
            NameRes::Capture(index) => match self.resolve_capture(self.scopes.len() - 1, index)? {
                Some((scope, slot)) => self.slot_effects(scope, slot, true),
                None => FnEffects::new_in(self.budget),
            },
            _ => FnEffects::new_in(self.budget),
        }
    }

    pub(super) fn resolve_capture(
        &self,
        mut scope: usize,
        mut index: u32,
    ) -> Result<Option<(usize, u32)>, CompilerError> {
        loop {
            self.budget.work(1)?;
            let Some(frame) = self.scopes.get(scope) else {
                return Ok(None);
            };
            self.budget.work(1)?;
            let Some(source) = frame.captures.get(index as usize) else {
                return Ok(None);
            };
            self.budget.work(1)?;
            if scope == 0 {
                return Ok(None);
            }
            match *source {
                CaptureSource::Local(slot) => return Ok(Some((scope - 1, slot))),
                CaptureSource::Capture(outer) => {
                    scope -= 1;
                    index = outer;
                }
            }
        }
    }

    fn slot_effects(
        &self,
        scope: usize,
        slot: u32,
        captured: bool,
    ) -> Result<FnEffects, CompilerError> {
        self.budget.work(1)?;
        if scope == 0
            && let Some(id) = self.scopes[0].fn_id
        {
            self.budget.work(1)?;
            let params = &self.world.fn_info(id).effect_params;
            for &param in params {
                self.budget.work(2)?;
                if param == slot {
                    let mut found = FnEffects::new_in(self.budget)?;
                    found.params.insert_in(self.budget, slot)?;
                    return Ok(found);
                }
            }
        }
        self.budget.work(1)?;
        let key = (self.scopes[scope].body, slot);
        match self.slots.get_in(self.budget, &key)? {
            Some(found) if captured => found.captured_in(self.budget),
            Some(found) => found.copy_in(self.budget),
            None => FnEffects::new_in(self.budget),
        }
    }

    /// What a call through an interface bound may do: whatever its
    /// requirement's ceiling admits, supplied by the caller's type argument,
    /// and every behavior, because the implementation it reaches is the type
    /// argument's.
    pub(super) fn requirement_summary(
        &self,
        interface: InterfaceId,
        requirement: u32,
    ) -> Result<FnEffects, CompilerError> {
        let info = &self.world.interface_info(interface).requirements[requirement as usize];
        let mut found = FnEffects::new_in(self.budget)?;
        for effect in info.declared_effects.iter() {
            self.budget.work(1)?;
            found.ground.insert_in(self.budget, effect)?;
            found.origins.insert_in(
                self.budget,
                CaptureOrigin {
                    effect,
                    provenance: CaptureProvenance::Supplied,
                },
            )?;
        }
        for facet in [
            BehaviorFacet::State,
            BehaviorFacet::Suspend,
            BehaviorFacet::Nondeterministic,
            BehaviorFacet::Terminate,
            BehaviorFacet::Nonportable,
        ] {
            self.budget.work(1)?;
            found.facets.insert_in(self.budget, facet)?;
        }
        self.budget.poll()?;
        Ok(found)
    }

    pub(super) fn primitive_summary(
        &self,
        kind: world::Builtin,
    ) -> Result<FnEffects, CompilerError> {
        let mut found = FnEffects::new_in(self.budget)?;
        self.budget.work(1)?;
        for path in world::builtin_effects(kind) {
            self.budget.work(1)?;
            if let Some(effect) = self.world.effects.lookup_with_budget(self.budget, path)? {
                found.ground.insert_in(self.budget, effect)?;
                found.origins.insert_in(
                    self.budget,
                    CaptureOrigin {
                        effect,
                        provenance: CaptureProvenance::Ambient,
                    },
                )?;
            }
        }
        self.budget.work(1)?;
        let behavior = world::builtin_behavior(kind);
        for (enabled, facet) in [
            (behavior.state, BehaviorFacet::State),
            (behavior.suspend, BehaviorFacet::Suspend),
            (behavior.nondeterministic, BehaviorFacet::Nondeterministic),
            (behavior.terminate, BehaviorFacet::Terminate),
            (behavior.nonportable, BehaviorFacet::Nonportable),
        ] {
            self.budget.work(1)?;
            if enabled {
                found.facets.insert_in(self.budget, facet)?;
            }
        }
        self.budget.work(1)?;
        for &param in world::builtin_cleanup_params(kind) {
            self.budget.work(1)?;
            found.cleanup_params.insert_in(self.budget, param)?;
        }
        self.budget.poll()?;
        Ok(found)
    }

    pub(super) fn abandon(&mut self, at: Span) -> Result<(), CompilerError> {
        let tables = self.tables;
        self.budget.lookup(8)?;
        if let Some(drops) = tables.drops.get(&at) {
            for drop in drops {
                self.budget.work(1)?;
                self.absorb_cleanup(&drop.ty)?;
            }
        }
        self.budget.lookup(8)?;
        if let Some(drops) = tables.unwind_drops.get(&at) {
            for drop in drops {
                self.budget.work(1)?;
                self.absorb_cleanup(&drop.ty)?;
            }
        }
        Ok(())
    }

    pub(super) fn absorb_cleanup(&mut self, ty: &Ty) -> Result<(), CompilerError> {
        let params = self.world.cleanup_params_in(self.budget, ty)?;
        for &param in &params {
            self.budget.work(1)?;
            self.effects.cleanup_params.insert_in(self.budget, param)?;
        }
        self.retire_sequence(params.len())?;
        drop(params);
        let calls = self.world.cleanup_fns_in(self.budget, ty)?;
        for &close in &calls {
            self.budget.work(1)?;
            self.calls.insert_in(self.budget, close)?;
            self.budget.work(1)?;
            self.absorb_direct(&self.analysis.fns[close.0 as usize])?;
        }
        self.retire_sequence(calls.len())?;
        Ok(())
    }

    pub(super) fn absorb_direct(&mut self, found: &FnEffects) -> Result<(), CompilerError> {
        self.effects.absorb_direct_in(self.budget, found)?;
        Ok(())
    }

    pub(super) fn place_fn_value(
        &mut self,
        expr: ExprId,
        position: Position,
        found: FnEffects,
    ) -> Result<(), CompilerError> {
        if !found.is_empty_in(self.budget)? {
            match position {
                Position::PolyArg | Position::Callee => {
                    self.effects.absorb_in(self.budget, &found)?;
                }
                Position::Bind(scope, slot) => {
                    self.budget.work(1)?;
                    let key = (self.scopes[scope].body, slot);
                    self.slots_grew |= self.slots.absorb_in(self.budget, key, &found)?;
                }
                Position::Value => {
                    if !found.is_authority_free_in(self.budget)? {
                        self.erased = true;
                        self.report_escape(expr, &found)?;
                    }
                }
            }
        }
        self.retire_effects(found)
    }

    pub(super) fn place_structural_fn(
        &mut self,
        expr: ExprId,
        position: Position,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        if matches!(self.tables.expr_tys.get(&expr), Some(Ty::Fn(..))) {
            let mut found = FnEffects::new_in(self.budget)?;
            found.unknown = true;
            self.place_fn_value(expr, position, found)?;
        }
        Ok(())
    }
}
