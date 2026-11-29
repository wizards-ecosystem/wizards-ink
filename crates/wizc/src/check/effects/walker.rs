use crate::ast::{self, ExprId};
use crate::check::linear::{Crossing, Refusal, written_empty};
use crate::check::traits::Trait;
use crate::check::transaction::retire::{self, Transferred, TransferredVec};
use crate::check::types::materialize::{Controlled, Producer};
use crate::check::types::{BuiltinId, EffectRow, FnId, InterfaceId, ModuleId, Row, Ty};
use crate::check::world::{self, Evidence, World};
use crate::check::{CaptureSource, ModuleTables, NameRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::reserve_vec;
use crate::diagnostics::Diagnostic;
use crate::foreign::evidence::{EvidenceClass, EvidenceEntry, ForeignId, binding_class};
use crate::span::Span;

use super::solver::retire_effects;
use super::summary::OrderedSet;
use super::{
    BehaviorFacet, CaptureOrigin, CaptureProvenance, EffectAnalysis, EffectId, EffectSet,
    FnEffects, SlotEffects, ambient, module_ast, tables_of,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Position {
    Value,
    PolyArg,
    Callee,
    Bind(usize, u32),
    /// A value position whose row `fn_flows` records, inherited by the branches that produce its value.
    Flow(ExprId),
    /// A binding whose initializer's row `fn_flows` records.
    BindFlow(usize, u32, ExprId),
    /// A constant's whole value: the constant's type is the row of what reaches it.
    Constant,
    /// An `&` argument: the callee may write back any value its parameter's row admits.
    Inout,
}

pub(super) struct Scope<'captures> {
    body: Option<ExprId>,
    captures: &'captures [CaptureSource],
    fn_id: Option<FnId>,
}

pub(super) struct Outcome {
    pub(super) effects: FnEffects,
    pub(super) slots: SlotEffects,
    pub(super) slots_grew: bool,
    pub(super) calls: OrderedSet<FnId>,
    pub(super) diagnostics: Transferred<Vec<Diagnostic>>,
    pub(super) erased: bool,
}

#[derive(Clone, Copy)]
pub(super) struct WalkInputs<'budget> {
    pub(super) budget: &'budget dyn Budget,
    pub(super) world: &'budget World,
    pub(super) module: ModuleId,
    pub(super) ast: &'budget ast::Module,
    pub(super) analysis: &'budget EffectAnalysis,
    pub(super) tables: &'budget ModuleTables,
    pub(super) program: &'budget [ModuleTables],
    pub(super) modules: &'budget [(String, &'budget ast::Module)],
}

pub(super) struct Walk<'budget> {
    pub(super) budget: &'budget dyn Budget,
    pub(super) report: bool,
    pub(super) world: &'budget World,
    module: ModuleId,
    pub(super) ast: &'budget ast::Module,
    pub(super) analysis: &'budget EffectAnalysis,
    pub(super) tables: &'budget ModuleTables,
    program: &'budget [ModuleTables],
    modules: &'budget [(String, &'budget ast::Module)],
    pub(super) scopes: Vec<Scope<'budget>>,
    scopes_capacity: u64,
    pub(super) effects: FnEffects,
    pub(super) slots: SlotEffects,
    slots_grew: bool,
    pub(super) calls: OrderedSet<FnId>,
    pub(super) diagnostics: TransferredVec<Diagnostic>,
    erased: bool,
    /// The function's, test's or value's own body, whose cleanup plans hold outside any closure.
    root: Option<ExprId>,
}

impl<'budget> Walk<'budget> {
    pub(super) fn new(
        inputs: WalkInputs<'budget>,
        report: bool,
        slots: SlotEffects,
    ) -> Result<Self, CompilerError> {
        let WalkInputs {
            budget,
            world,
            module,
            ast,
            analysis,
            tables,
            program,
            modules,
        } = inputs;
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
            ast,
            analysis,
            tables,
            program,
            modules,
            scopes: Vec::new(),
            scopes_capacity: 0,
            effects,
            slots,
            slots_grew: false,
            calls,
            diagnostics,
            erased: false,
            root: None,
        })
    }

    pub(super) fn enter_fn(&mut self, id: FnId) -> Result<(), CompilerError> {
        self.root = Some(self.world.fn_info(id).body);
        self.push_scope(None, &[], Some(id))?;
        for (index, param) in self.world.fn_info(id).params.iter().enumerate() {
            self.budget.work(1)?;
            self.abandon(self.ast.pat(param.pattern).span)?;
            if let Some(default) = param.default
                && self.default_builds(default)?
            {
                self.effects.default_builds |= 1 << index.min(63);
            }
        }
        let info = self.world.fn_info(id);
        if info.public {
            let marker = ambient::marker(self.budget, self.world)?;
            if info.declared_effects.contains_in(self.budget, marker)? {
                self.effects.ground.insert_in(self.budget, marker)?;
            }
        }
        Ok(())
    }

    /// Whether the default's expression, or anything inside it, builds a heap value each time it is evaluated.
    fn default_builds(&self, default: ExprId) -> Result<bool, CompilerError> {
        let mut pending = vec![default];
        while let Some(expr) = pending.pop() {
            self.budget.work(1)?;
            if self.builds_heap_value(expr, &self.ast.expr(expr).kind)? {
                return Ok(true);
            }
            pending.extend(self.ast.expression_children_in(self.budget, expr)?);
        }
        Ok(false)
    }

    pub(super) fn enter_test(&mut self, body: ExprId) -> Result<(), CompilerError> {
        self.root = Some(body);
        self.push_scope(None, &[], None)
    }

    pub(super) fn push_scope(
        &mut self,
        body: Option<ExprId>,
        captures: &'budget [CaptureSource],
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

    pub(super) fn retire_sequence(&self, length: usize) -> Result<(), CompilerError> {
        let count = u64::try_from(length).map_err(|_| self.budget.overflow_error())?;
        let count = count
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        self.budget.work(count)?;
        self.budget.work(count)
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "retiring takes the value out of use"
    )]
    pub(super) fn retire_ty(&self, ty: Ty) -> Result<(), CompilerError> {
        self.budget.work(ty.retirement_work_in(self.budget)?)?;
        Ok(())
    }

    pub(super) fn name_effects(&mut self, expr: ExprId) -> Result<FnEffects, CompilerError> {
        self.budget.lookup(4)?;
        let Some(resolution) = self.tables.name_resolutions.get(&expr).copied() else {
            return FnEffects::new_in(self.budget);
        };
        match resolution {
            NameRes::Fn(id) => {
                if self.report {
                    self.budget.work(1)?;
                    let found = &self.analysis.fns[id.0 as usize];
                    let polymorphic = if found.params.is_empty() {
                        self.budget.work(1)?;
                        !found.cleanup_params.is_empty()
                    } else {
                        true
                    };
                    if polymorphic {
                        self.budget.work(1)?;
                        self.report_polymorphic(expr, &self.world.fn_info(id).name, false)?;
                    }
                }
                self.fn_value_effects(id)
            }
            NameRes::Builtin(id) => {
                let found = self.builtin_value_effects(id)?;
                if self.report {
                    self.budget.work(1)?;
                    if !found.cleanup_params.is_empty() {
                        self.report_polymorphic(expr, self.world.builtin(id).name, true)?;
                    }
                }
                Ok(found)
            }
            NameRes::Const(id) => {
                let mut found = self.typed_value_effects(self.tables, expr)?;
                let world = self.world;
                let info = world.const_info(id);
                self.absorb_held(info.module, info.value, &mut found)?;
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

    /// What a default argument of `callee` may do, resolved in the module that declares it.
    pub(super) fn default_effects(
        &mut self,
        callee: FnId,
        default: ExprId,
    ) -> Result<FnEffects, CompilerError> {
        self.budget.work(1)?;
        let module = self.world.fn_info(callee).module;
        let tables = tables_of(self.program, module);
        self.budget.lookup(4)?;
        match tables.name_resolutions.get(&default).copied() {
            Some(NameRes::Fn(id)) => self.fn_value_effects(id),
            Some(NameRes::Builtin(id)) => self.builtin_value_effects(id),
            _ => {
                let mut found = self.typed_value_effects(tables, default)?;
                self.absorb_held(module, default, &mut found)?;
                Ok(found)
            }
        }
    }

    /// What a default of `callee` that a call leaves out reaches, apart from what its parameter does with it.
    pub(super) fn default_held(
        &mut self,
        callee: FnId,
        default: ExprId,
    ) -> Result<FnEffects, CompilerError> {
        let mut found = FnEffects::new_in(self.budget)?;
        self.absorb_held(self.world.fn_info(callee).module, default, &mut found)?;
        Ok(found)
    }

    /// A compile-time value reaches every function it holds, through the constants it names: their evidence and ambient uses join `found`.
    fn absorb_held(
        &mut self,
        module: ModuleId,
        value: ExprId,
        found: &mut FnEffects,
    ) -> Result<(), CompilerError> {
        let (world, analysis, program, modules) =
            (self.world, self.analysis, self.program, self.modules);
        let mut pending = vec![(module, value)];
        let mut named = Vec::new();
        while let Some((module, expr)) = pending.pop() {
            self.budget.work(1)?;
            self.budget.lookup(4)?;
            match tables_of(program, module)
                .name_resolutions
                .get(&expr)
                .copied()
            {
                Some(NameRes::Fn(id)) => {
                    self.calls.insert_in(self.budget, id)?;
                    let reached = &analysis.fns[id.0 as usize];
                    found.absorb_evidence_in(self.budget, reached)?;
                    found.ambient.extend_in(self.budget, &reached.ambient)?;
                }
                Some(NameRes::Builtin(id)) => {
                    let reached = self.builtin_value_effects(id)?;
                    found.ambient.extend_in(self.budget, &reached.ambient)?;
                    retire_effects(self.budget, reached)?;
                }
                Some(NameRes::Const(id)) if !named.contains(&id) => {
                    named.push(id);
                    let info = world.const_info(id);
                    pending.push((info.module, info.value));
                }
                _ => {}
            }
            for child in module_ast(modules, module).expression_children_in(self.budget, expr)? {
                pending.push((module, child));
            }
        }
        self.retire_sequence(named.len())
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

    /// What calling a value of row `row` may do: the row's authority with every behavior, or whatever reached the row variable.
    pub(super) fn row_summary(&self, row: &Row) -> Result<FnEffects, CompilerError> {
        match row {
            Row::Uses(row) => self.supplied_summary(row.effects().iter().copied()),
            Row::Var(var) => match self.slots.row_in(self.budget, *var)? {
                Some(found) => found.copy_in(self.budget),
                None => FnEffects::new_in(self.budget),
            },
            Row::Forwarded => {
                let mut found = FnEffects::new_in(self.budget)?;
                found.unknown = true;
                Ok(found)
            }
        }
    }

    /// The position the branches of `expr` place their value in.
    pub(super) fn branch_position(
        &self,
        expr: ExprId,
        position: Position,
    ) -> Result<Position, CompilerError> {
        if !matches!(position, Position::Value | Position::Bind(..)) {
            return Ok(position);
        }
        self.budget.lookup(4)?;
        if !self.tables.fn_flows.contains_key(&expr) {
            return Ok(position);
        }
        Ok(match position {
            Position::Bind(scope, slot) => Position::BindFlow(scope, slot, expr),
            _ => Position::Flow(expr),
        })
    }

    /// What a call through a bound may do: its ceiling, supplied, and every behavior, because the implementation is the type argument's. Its authority may be ambient.
    pub(super) fn requirement_summary(
        &self,
        interface: InterfaceId,
        requirement: u32,
    ) -> Result<FnEffects, CompilerError> {
        let info = &self.world.interface_info(interface).requirements[requirement as usize];
        let mut found = self.supplied_summary(info.declared_effects.iter())?;
        for effect in found.ground.iter() {
            self.budget.work(1)?;
            found.ambient.insert_in(self.budget, effect)?;
        }
        self.budget.poll()?;
        Ok(found)
    }

    /// A call that meets a bound with a conformance reaches that conformance's implementations, so their evidence is the caller's.
    pub(super) fn absorb_conformance_evidence(
        &mut self,
        call: ExprId,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        let Some(steps) = self.tables.dictionaries.get(&call) else {
            return Ok(());
        };
        let (world, analysis) = (self.world, self.analysis);
        for step in steps {
            self.budget.work(1)?;
            let Evidence::Conformance(id) = step else {
                continue;
            };
            for implementation in world.conformance_info(*id).implementations.iter().flatten() {
                self.budget.work(1)?;
                self.calls.insert_in(self.budget, *implementation)?;
                self.effects
                    .absorb_evidence_in(self.budget, &analysis.fns[implementation.0 as usize])?;
            }
        }
        Ok(())
    }

    /// The tuple a component primitive is called with, whose leading numbers name the declaration, the member and the method.
    fn component_operands(&self, call: ExprId) -> Option<&'budget [ExprId]> {
        let ast = self.ast;
        let ast::ExprKind::Call { args, .. } = &ast.expr(call).kind else {
            return None;
        };
        match &ast.expr(args.first()?.value).kind {
            ast::ExprKind::Tuple(items) => Some(items),
            _ => None,
        }
    }

    fn component_number(&self, operands: &[ExprId], at: usize) -> Option<u32> {
        match operands.get(at).map(|item| &self.ast.expr(*item).kind) {
            Some(ast::ExprKind::Int(exact)) if !exact.is_negative() => {
                u32::try_from(exact.magnitude()).ok()
            }
            _ => None,
        }
    }

    /// The effects a foreign declaration writes in a `uses` row, which a call through it exercises.
    fn absorb_uses(
        &self,
        uses: &ast::UsesClause,
        found: &mut FnEffects,
    ) -> Result<(), CompilerError> {
        for path in &uses.effects {
            self.budget.work(1)?;
            let Some(effect) = self.world.effects.lookup_in(self.budget, &path.text())? else {
                continue;
            };
            found.ground.insert_in(self.budget, effect)?;
            found.origins.insert_in(
                self.budget,
                CaptureOrigin {
                    effect,
                    provenance: CaptureProvenance::Supplied,
                },
            )?;
        }
        Ok(())
    }

    /// A component primitive runs guest code and the callables its instance was handed, so it exercises what its imports declare and carries the evidence of what it reaches: the instance, an export or a resource's destructor.
    pub(super) fn component_summary(
        &self,
        call: ExprId,
        kind: world::Builtin,
        found: &mut FnEffects,
    ) -> Result<(), CompilerError> {
        if !matches!(
            kind,
            world::Builtin::ComponentInstantiate
                | world::Builtin::ComponentCall
                | world::Builtin::ComponentClose
        ) {
            return Ok(());
        }
        self.budget.work(4)?;
        let ast = self.ast;
        let operands = self.component_operands(call);
        let item = operands
            .and_then(|operands| self.component_number(operands, 0))
            .or_else(|| {
                // A component without imports instantiates with the bare number.
                match &ast.expr(call).kind {
                    ast::ExprKind::Call { args, .. } => match &ast.expr(args.first()?.value).kind {
                        ast::ExprKind::Int(exact) => u32::try_from(exact.magnitude()).ok(),
                        _ => None,
                    },
                    _ => None,
                }
            });
        let Some(ast::Item::Foreign(def)) = item.and_then(|item| ast.items.get(item as usize))
        else {
            return Ok(());
        };
        for import in def
            .members
            .iter()
            .filter(|member| member.kind == ast::MemberKind::Import)
        {
            if let Some(uses) = &import.uses {
                self.absorb_uses(uses, found)?;
            }
        }
        let module = self
            .scopes
            .first()
            .and_then(|scope| scope.fn_id)
            .map(|id| self.world.fn_info(id).module);
        let (Some(module), Some(item), Ok(own)) = (module, item, u32::try_from(def.members.len()))
        else {
            return Ok(());
        };
        let number = |at: usize| operands.and_then(|operands| self.component_number(operands, at));
        // The instance is the declaration's own slot, one past its members; closing a resource is that resource's member.
        let reach = match kind {
            world::Builtin::ComponentInstantiate => Some((own, None)),
            world::Builtin::ComponentClose => {
                number(1).map(|closed| (closed.checked_sub(1).unwrap_or(own), None))
            }
            _ => number(1)
                .zip(number(2))
                .map(|(member, method)| (member, method.checked_sub(1))),
        };
        if let Some((member, method)) = reach {
            found.evidence.insert_in(
                self.budget,
                EvidenceEntry {
                    class: EvidenceClass::ComponentEnforced,
                    via: ForeignId {
                        module: module.0,
                        item,
                        member,
                        method,
                    },
                },
            )?;
        }
        Ok(())
    }

    /// A binding call exercises the `uses` row its contract writes and carries the evidence class its `trust` clause names.
    pub(super) fn native_summary(
        &self,
        call: ExprId,
        kind: world::Builtin,
        found: &mut FnEffects,
    ) -> Result<(), CompilerError> {
        if kind != world::Builtin::NativeCall {
            return Ok(());
        }
        self.budget.work(4)?;
        let operands = self.component_operands(call);
        let module = self
            .scopes
            .first()
            .and_then(|scope| scope.fn_id)
            .map(|id| self.world.fn_info(id).module);
        let (Some(operands), Some(module)) = (operands, module) else {
            return Ok(());
        };
        let (Some(item), Some(member)) = (
            self.component_number(operands, 0),
            self.component_number(operands, 1),
        ) else {
            return Ok(());
        };
        let Some(ast::Item::Foreign(def)) = self.ast.items.get(item as usize) else {
            return Ok(());
        };
        if let Some(uses) = def
            .members
            .get(member as usize)
            .and_then(|member| member.uses.as_ref())
        {
            self.absorb_uses(uses, found)?;
        }
        found.evidence.insert_in(
            self.budget,
            EvidenceEntry {
                class: binding_class(def),
                via: ForeignId {
                    module: module.0,
                    item,
                    member,
                    method: None,
                },
            },
        )?;
        Ok(())
    }

    pub(super) fn primitive_summary(
        &self,
        kind: world::Builtin,
    ) -> Result<FnEffects, CompilerError> {
        let mut found = FnEffects::new_in(self.budget)?;
        self.budget.work(1)?;
        for path in world::builtin_effects(kind) {
            self.budget.work(1)?;
            if let Some(effect) = self.world.effects.lookup_in(self.budget, path)? {
                found.ground.insert_in(self.budget, effect)?;
                if !matches!(kind, world::Builtin::Cap(op) if !op.is_ambient()) {
                    found.ambient.insert_in(self.budget, effect)?;
                }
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
        if world::builtin_allocates(kind) {
            found
                .facets
                .insert_in(self.budget, BehaviorFacet::Allocate)?;
        }
        for &param in world::builtin_cleanup_params(kind) {
            self.budget.work(1)?;
            found.cleanup_params.insert_in(self.budget, param)?;
        }
        self.budget.poll()?;
        Ok(found)
    }

    pub(super) fn abandon(&mut self, at: Span) -> Result<(), CompilerError> {
        let tables = self.tables;
        let Some(body) = self
            .scopes
            .last()
            .and_then(|scope| scope.body)
            .or(self.root)
        else {
            return Ok(());
        };
        self.budget.lookup(12)?;
        if let Some(drops) = tables.drops(body, at) {
            for drop in drops {
                self.budget.work(1)?;
                self.absorb_cleanup(&drop.ty)?;
            }
        }
        self.budget.lookup(12)?;
        if let Some(drops) = tables.unwind_drops(body, at) {
            for drop in drops {
                self.budget.work(1)?;
                self.absorb_cleanup(&drop.ty)?;
            }
        }
        Ok(())
    }

    pub(super) fn absorb_cleanup(&mut self, ty: &Ty) -> Result<(), CompilerError> {
        let params = self.world.cleanup_params_in(self.budget, ty)?;
        let world = self.world;
        let bounds = self
            .scopes
            .first()
            .and_then(|scope| scope.fn_id)
            .map_or(&[][..], |id| world.fn_info(id).bounds.as_slice());
        for &param in &params {
            self.budget.work(1)?;
            if !bounds
                .get(param as usize)
                .is_some_and(|bound| bound.contains(&Trait::Copy))
            {
                self.effects.cleanup_params.insert_in(self.budget, param)?;
            }
        }
        self.retire_sequence(params.len())?;
        drop(params);
        let calls = self.world.cleanup_fns_in(self.budget, ty)?;
        for &close in &calls {
            self.budget.work(1)?;
            match close {
                world::Close::Fn(close) => {
                    self.calls.insert_in(self.budget, close)?;
                    self.budget.work(1)?;
                    self.absorb_direct(&self.analysis.fns[close.0 as usize])?;
                }
                world::Close::Builtin(close) => {
                    let found = self.primitive_summary(self.world.builtin(close).kind)?;
                    self.absorb_direct(&found)?;
                    retire_effects(self.budget, found)?;
                }
            }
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
        if !found.is_empty_in(self.budget)? || self.public_ceiling(expr)?.is_some() {
            self.flow_fn_value(expr, position, &found)?;
        }
        retire_effects(self.budget, found)
    }

    /// A local lent to an `inout` parameter may hold whatever the callee writes back: it fits the row the two share.
    pub(super) fn lend_slot(&mut self, expr: ExprId) -> Result<(), CompilerError> {
        let tables = self.tables;
        self.budget.lookup(8)?;
        let (Some(resolution), Some(Ty::Fn(_, _, row))) = (
            tables.name_resolutions.get(&expr).copied(),
            tables.expr_tys.get(&expr),
        ) else {
            return Ok(());
        };
        let slot = match resolution {
            NameRes::Local(slot) => Some((self.scopes.len() - 1, slot)),
            NameRes::Capture(index) => self.resolve_capture(self.scopes.len() - 1, index)?,
            _ => None,
        };
        let Some((scope, slot)) = slot else {
            return Ok(());
        };
        let written = self.row_summary(row)?;
        self.budget.work(1)?;
        let key = (self.scopes[scope].body, slot);
        self.slots_grew |= self.slots.absorb_in(self.budget, key, &written)?;
        retire_effects(self.budget, written)
    }

    pub(super) fn place_structural_fn(
        &mut self,
        expr: ExprId,
        position: Position,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        let row = match self.tables.expr_tys.get(&expr) {
            Some(Ty::Fn(_, _, row)) => row.clone(),
            _ => return Ok(()),
        };
        let found = self.row_summary(&row)?;
        self.place_fn_value(expr, position, found)
    }

    fn fn_value_effects(&mut self, id: FnId) -> Result<FnEffects, CompilerError> {
        self.calls.insert_in(self.budget, id)?;
        self.budget.work(1)?;
        let mut found = FnEffects::new_in(self.budget)?;
        found.absorb_direct_in(self.budget, &self.analysis.fns[id.0 as usize])?;
        Ok(found)
    }

    fn builtin_value_effects(&self, id: BuiltinId) -> Result<FnEffects, CompilerError> {
        self.budget.work(1)?;
        let builtin = self.world.builtin(id);
        let mut found = self.primitive_summary(builtin.kind)?;
        for &param in world::builtin_value_cleanup_params(builtin.kind) {
            self.budget.work(1)?;
            found.cleanup_params.insert_in(self.budget, param)?;
        }
        Ok(found)
    }

    fn typed_value_effects(
        &self,
        tables: &ModuleTables,
        expr: ExprId,
    ) -> Result<FnEffects, CompilerError> {
        self.budget.lookup(4)?;
        match tables.expr_tys.get(&expr) {
            Some(Ty::Fn(_, _, row)) => self.row_summary(row),
            _ => FnEffects::new_in(self.budget),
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
        match self.slots.effects_in(self.budget, &key)? {
            Some(found) if captured => found.captured_in(self.budget),
            Some(found) => found.copy_in(self.budget),
            None => {
                // Bound by no initializer here: a parameter, whose type's row says what calling it may do.
                let found = match self.slot_row(scope, slot)? {
                    Some(row) => self.row_summary(&row)?,
                    None => return FnEffects::new_in(self.budget),
                };
                if captured {
                    let captured = found.captured_in(self.budget);
                    retire_effects(self.budget, found)?;
                    captured
                } else {
                    Ok(found)
                }
            }
        }
    }

    fn supplied_summary(
        &self,
        effects: impl Iterator<Item = EffectId>,
    ) -> Result<FnEffects, CompilerError> {
        let mut found = FnEffects::new_in(self.budget)?;
        for effect in effects {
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
            BehaviorFacet::Allocate,
        ] {
            self.budget.work(1)?;
            found.facets.insert_in(self.budget, facet)?;
        }
        Ok(found)
    }

    /// The public function `expr` names, when it declares a ceiling.
    fn public_ceiling(&self, expr: ExprId) -> Result<Option<FnId>, CompilerError> {
        self.budget.lookup(4)?;
        let Some(NameRes::Fn(id)) = self.tables.name_resolutions.get(&expr).copied() else {
            return Ok(None);
        };
        self.budget.work(1)?;
        let info = self.world.fn_info(id);
        Ok((info.public && !info.declared_effects.is_empty()).then_some(id))
    }

    fn flow_fn_value(
        &mut self,
        expr: ExprId,
        position: Position,
        found: &FnEffects,
    ) -> Result<(), CompilerError> {
        if !matches!(
            position,
            Position::PolyArg | Position::Callee | Position::Bind(..) | Position::BindFlow(..)
        ) {
            self.effects.absorb_evidence_in(self.budget, found)?;
        }
        self.effects
            .ambient
            .extend_in(self.budget, &found.ambient)?;
        let row = self.flow_row(expr, position)?;
        let stored = match &row {
            Some(Row::Uses(allowed)) => {
                let empty = row.as_ref().is_some_and(written_empty);
                self.hold_to_row(expr, found, allowed, empty)?;
                true
            }
            Some(Row::Var(var)) => {
                self.slots_grew |= self.slots.absorb_row_in(self.budget, *var, found)?;
                false
            }
            Some(Row::Forwarded) | None => false,
        };
        match position {
            Position::PolyArg | Position::Callee => {
                self.effects.absorb_in(self.budget, found)?;
            }
            Position::Bind(scope, slot) | Position::BindFlow(scope, slot, _) => {
                self.budget.work(1)?;
                let key = (self.scopes[scope].body, slot);
                self.slots_grew |= self.slots.absorb_in(self.budget, key, found)?;
            }
            Position::Constant | Position::Inout => {}
            Position::Value | Position::Flow(_) => {
                if row.is_none() && !found.is_authority_free_in(self.budget)? {
                    self.erased = true;
                    self.report_escape(expr, found)?;
                } else if stored {
                    self.retain_ground_origins(found)?;
                }
            }
        }
        Ok(())
    }

    /// The row of a function-typed slot of the body `scope` walks.
    fn slot_row(&self, scope: usize, slot: u32) -> Result<Option<Row>, CompilerError> {
        let body = match (self.scopes[scope].body, self.scopes[scope].fn_id) {
            (Some(body), _) => body,
            (None, Some(id)) => self.world.fn_info(id).body,
            (None, None) => return Ok(None),
        };
        self.budget.lookup(4)?;
        let Some(info) = self.tables.bodies.get(&body) else {
            return Ok(None);
        };
        self.budget.work(1)?;
        Ok(match info.slot_tys.get(slot as usize) {
            Some(Ty::Fn(_, _, row)) => Some(row.clone()),
            _ => None,
        })
    }

    /// The row of the position `expr` flows into, recorded for it or for the expression whose value it produces.
    fn flow_row(&self, expr: ExprId, position: Position) -> Result<Option<Row>, CompilerError> {
        self.budget.lookup(4)?;
        if let Some(row) = self.tables.fn_flows.get(&expr) {
            return Ok(Some(row.clone()));
        }
        let (Position::Flow(inherited) | Position::BindFlow(_, _, inherited)) = position else {
            return Ok(None);
        };
        self.budget.lookup(4)?;
        Ok(self.tables.fn_flows.get(&inherited).cloned())
    }

    /// A function value held to its position's row: it exercises what fits, forwards nothing it cannot name, nothing about it is unknown, and a row written empty holds no capability.
    fn hold_to_row(
        &mut self,
        expr: ExprId,
        found: &FnEffects,
        allowed: &EffectRow,
        empty: bool,
    ) -> Result<(), CompilerError> {
        if found.unknown {
            self.erased = true;
            return self.report_unknown_row(expr, allowed);
        }
        self.budget.work(2)?;
        if !found.params.is_empty() || !found.cleanup_params.is_empty() {
            self.erased = true;
            return self.report_escape(expr, found);
        }
        let mut beyond = EffectSet::new_in(self.budget)?;
        for effect in found.ground.iter() {
            if !self.world.row_admits_in(self.budget, allowed, effect)? {
                beyond.insert_in(self.budget, effect)?;
            }
        }
        // A public function is held to its ceiling: its body may grow into it.
        if let Some(id) = self.public_ceiling(expr)? {
            for effect in self.world.fn_info(id).declared_effects.iter() {
                if !self.world.row_admits_in(self.budget, allowed, effect)? {
                    beyond.insert_in(self.budget, effect)?;
                }
            }
        }
        if !beyond.is_empty() {
            self.erased = true;
            self.report_beyond_row(expr, &beyond, allowed)?;
        } else if let Some((name, refusal)) = found.holds
            && empty
        {
            self.erased = true;
            self.report_held(expr, name, refusal)?;
        }
        beyond.retire_in(self.budget)
    }

    /// The first own capture of `closure` that a crossing clause refuses.
    pub(super) fn held_by(
        &self,
        closure: ExprId,
    ) -> Result<Option<(ExprId, Refusal)>, CompilerError> {
        let world = self.world;
        let bounds = self
            .scopes
            .first()
            .and_then(|scope| scope.fn_id)
            .map_or(&[][..], |id| world.fn_info(id).bounds.as_slice());
        let crossing = Crossing {
            budget: self.budget,
            world,
            module: self.module,
            ast: self.ast,
            tables: self.tables,
            bounds,
        };
        let refusals = crossing.refusals(closure, false, true)?;
        let first = refusals.first().copied();
        retire::finish(self.budget, refusals, Ok(()))?;
        Ok(first)
    }

    fn retain_ground_origins(&mut self, found: &FnEffects) -> Result<(), CompilerError> {
        for effect in found.ground.iter() {
            self.budget.work(1)?;
            self.effects.origins.insert_in(
                self.budget,
                CaptureOrigin {
                    effect,
                    provenance: CaptureProvenance::Retained,
                },
            )?;
        }
        Ok(())
    }
}
