use crate::ast::{self, ExprKind, StmtKind};
use crate::check::transaction::retire;
use crate::check::types::materialize::{Controlled, Producer};
use crate::check::types::{Row, Ty};
use crate::check::{ArgSource, CallRes, CallTarget, IndexKind, NameRes, PatRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{reserve_next, reserve_vec};
use wizir::ids::FnId;
use wizir::ids::{ExprId, Site};

use super::solver::retire_effects;
use super::walker::{Position, Walk};
use super::{
    BehaviorFacet, CloseReason, EffectSource, Entering, FnEffects, OrderedSet, SourceKind,
    SourceName,
};

enum Step<'statement> {
    Expr(ExprId, Position),
    Stmt(Site, &'statement ast::Stmt),
    Pattern(wizir::ids::PatId),
    Abandon(Site),
    /// An assignment target and, when the source pairs them, the value that reaches it.
    Assign(ExprId, Option<ExprId>),
    Structural(ExprId, Position),
    /// A forwarded parameter's default a call leaves out: the callee, the default and the call.
    Default(FnId, ExprId, ExprId),
    /// A default left out of a call, whose value reaches what it holds whatever its parameter does with it.
    Held(FnId, ExprId),
    CallTarget(ExprId, Option<ExprId>, Option<CallTarget>),
    /// The end of a `scope`, back in the one around it.
    LeaveScope(Option<ExprId>),
    Closure {
        expr: ExprId,
        position: Option<Position>,
        outer: Box<FnEffects>,
    },
}

struct Pending<'budget> {
    budget: &'budget dyn Budget,
    steps: Vec<Step<'budget>>,
    capacity: u64,
}

impl<'budget> Pending<'budget> {
    fn new(budget: &'budget dyn Budget) -> Result<Self, CompilerError> {
        budget.work(1)?;
        budget.nodes(1)?;
        Controlled(budget).prepay_retirement(2)?;
        let pending = Self {
            budget,
            steps: Vec::new(),
            capacity: 0,
        };
        budget.poll()?;
        Ok(pending)
    }

    fn prepare_step(&mut self) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        self.budget.nodes(1)?;
        let required = self
            .steps
            .len()
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_vec(self.budget, &mut self.steps, &mut self.capacity, required)?;
        Controlled(self.budget).prepay_retirement(1)
    }

    fn push(&mut self, make: impl FnOnce() -> Step<'budget>) -> Result<(), CompilerError> {
        self.prepare_step()?;
        let step = make();
        self.budget.poll()?;
        self.steps.push(step);
        Ok(())
    }

    fn push_value(&mut self, expr: ExprId) -> Result<(), CompilerError> {
        self.push(|| Step::Expr(expr, Position::Value))
    }

    fn extend(
        &mut self,
        steps: impl ExactSizeIterator<Item = Step<'budget>>,
    ) -> Result<(), CompilerError> {
        let mut steps = steps;
        for _ in 0..steps.len() {
            self.prepare_step()?;
            let step = steps.next().expect("a scheduled effect step");
            self.budget.poll()?;
            self.steps.push(step);
        }
        self.budget.poll()
    }

    fn pop(&mut self) -> Result<Option<Step<'budget>>, CompilerError> {
        self.budget.work(1)?;
        self.budget.nodes(1)?;
        Controlled(self.budget).prepay_retirement(1)?;
        if self.steps.is_empty() {
            self.budget.poll()?;
            return Ok(None);
        }
        self.budget.work(2)?;
        self.budget.poll()?;
        Ok(self.steps.pop())
    }

    fn finish(self) -> Result<(), CompilerError> {
        assert!(self.steps.is_empty(), "settled effect steps");
        self.budget.work(2)?;
        self.budget.poll()
    }
}

impl<'budget> Walk<'budget> {
    pub(super) fn expr(&mut self, expr: ExprId, position: Position) -> Result<(), CompilerError> {
        let mut pending = Pending::new(self.budget)?;
        pending.push(|| Step::Expr(expr, position))?;
        loop {
            let step = pending.pop()?;
            self.budget.work(1)?;
            self.budget.poll()?;
            let Some(step) = step else { break };
            match step {
                Step::Expr(expr, position) => self.schedule_expr(expr, position, &mut pending)?,
                Step::Stmt(site, statement) => {
                    self.schedule_statement(site, statement, &mut pending)?;
                }
                Step::Pattern(pat) => self.schedule_pattern(pat, &mut pending)?,
                Step::Abandon(site) => self.abandon(site)?,
                Step::Assign(target, value) => self.schedule_assign(target, value, &mut pending)?,
                Step::Structural(expr, position) => self.place_structural_fn(expr, position)?,
                Step::Default(callee, default, call) => {
                    let found = self.default_effects(callee, default)?;
                    self.effects.absorb_in(self.budget, &found)?;
                    let kind = SourceKind::Argument(SourceName::Fn(callee));
                    self.note(&found.unplaced, found.suspends(), kind, self.start(call))?;
                    retire_effects(self.budget, found)?;
                }
                Step::Held(callee, default) => {
                    let found = self.default_held(callee, default)?;
                    self.effects.absorb_in(self.budget, &found)?;
                    retire_effects(self.budget, found)?;
                }
                Step::CallTarget(expr, callee, target) => {
                    self.call_target(expr, callee, target, &mut pending)?;
                }
                Step::LeaveScope(outer) => self.waiting = outer,
                Step::Closure {
                    expr,
                    position,
                    outer,
                } => {
                    self.pop_scope()?;
                    let mut found = std::mem::replace(&mut self.effects, *outer);
                    if let Some(position) = position {
                        found.holds = self.held_by(expr)?;
                        self.place_fn_value(expr, position, found)?;
                    } else {
                        // The task suspends inside its body, not the function that started it.
                        let mut kept = OrderedSet::<EffectSource>::new_in(self.budget)?;
                        for &source in &found.sources {
                            self.budget.work(1)?;
                            if source.entering != Entering::Suspend {
                                kept.insert_in(self.budget, source)?;
                            }
                        }
                        let all = std::mem::replace(&mut found.sources, kept);
                        retire::finish(self.budget, all, Ok(()))?;
                        self.effects.absorb_in(self.budget, &found)?;
                        retire_effects(self.budget, found)?;
                    }
                }
            }
        }
        pending.finish()?;
        self.budget.poll()
    }

    fn schedule_expr(
        &mut self,
        expr: ExprId,
        position: Position,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        let expression = self.ast.expr(expr);
        pending.push(|| Step::Abandon(Site::Expr(expr)))?;
        self.note_allocation(expr, &expression.kind)?;
        match &expression.kind {
            ExprKind::Closure { body, .. } => {
                self.schedule_closure(expr, *body, Some(position), pending)?;
            }
            ExprKind::Name(_) if position == Position::Inout => self.lend_slot(expr)?,
            ExprKind::Name(_) => {
                let found = self.name_effects(expr)?;
                self.place_fn_value(expr, position, found)?;
            }
            ExprKind::Field { .. } if self.names_module_value(expr)? => {
                let found = self.name_effects(expr)?;
                self.place_fn_value(expr, position, found)?;
            }
            ExprKind::Call { callee, args, .. } => {
                pending.push(|| Step::Structural(expr, position))?;
                self.schedule_call(expr, Some(*callee), args, None, pending)?;
            }
            ExprKind::MethodCall { base, args, .. } => {
                pending.push(|| Step::Structural(expr, position))?;
                self.schedule_call(expr, None, args, Some(*base), pending)?;
            }
            ExprKind::Field { base, .. } => {
                pending.push(|| Step::Structural(expr, position))?;
                pending.push_value(*base)?;
            }
            ExprKind::Index { base, index } => {
                pending.push(|| Step::Structural(expr, position))?;
                pending.push_value(*index)?;
                pending.push_value(*base)?;
            }
            ExprKind::Range { start, end, .. } => {
                pending.push_value(*end)?;
                pending.push_value(*start)?;
            }
            ExprKind::Unary { operand, .. } => pending.push_value(*operand)?,
            ExprKind::Binary { lhs, rhs, .. } => {
                pending.push(|| Step::Structural(expr, position))?;
                pending.push_value(*rhs)?;
                pending.push_value(*lhs)?;
            }
            ExprKind::Chain { operands, .. } => {
                for operand in operands.iter().rev() {
                    self.budget.work(1)?;
                    pending.push_value(*operand)?;
                }
            }
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => self.schedule_if(
                expr,
                position,
                *condition,
                *then_branch,
                *else_branch,
                pending,
            )?,
            ExprKind::Match {
                scrutinee, arms, ..
            } => self.schedule_match(expr, position, *scrutinee, arms, pending)?,
            ExprKind::Block(block) => self.schedule_block(expr, position, block, pending)?,
            ExprKind::Hole | ExprKind::Missing(_) => {
                self.schedule_unknown(expr, position, &expression.kind, pending)?;
            }
            ExprKind::Return(Some(value)) => pending.push_value(*value)?,
            ExprKind::Try(inner) => self.schedule_try(expr, position, *inner, pending)?,
            ExprKind::Spawn(thunk) => {
                self.schedule_spawn(*thunk, SourceKind::Scope, self.scope_end(), pending)?;
            }
            ExprKind::Supervise { policy, thunk } => {
                let at = Some(self.start(expr));
                self.schedule_spawn(*thunk, SourceKind::Supervise, at, pending)?;
                if let Some(policy) = policy {
                    pending.push_value(*policy)?;
                }
            }
            ExprKind::Scope { body } => self.schedule_scope(expr, position, *body, pending)?,
            ExprKind::List(elements) | ExprKind::Tuple(elements) => {
                pending.extend(
                    elements
                        .iter()
                        .rev()
                        .map(|&element| Step::Expr(element, Position::Value)),
                )?;
            }
            ExprKind::MapLit(entries) => self.schedule_map_entries(entries, pending)?,
            ExprKind::Str(parts) => self.schedule_holes(parts, pending)?,
            ExprKind::Return(None)
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_) => {}
        }
        Ok(())
    }

    fn schedule_statement(
        &mut self,
        site: Site,
        statement: &'budget ast::Stmt,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        pending.push(|| Step::Abandon(site))?;
        match &statement.kind {
            StmtKind::RejectedFunction(_) => self.effects.unknown = true,
            StmtKind::Let { target, value, .. } => {
                pending.push(|| Step::Abandon(Site::Pat(*target)))?;
                pending.push(|| Step::Pattern(*target))?;
                self.budget.lookup(4)?;
                let position = match self.tables.pattern_resolutions.get(target) {
                    Some(PatRes::Binding(slot)) => {
                        self.initialize_slot(*slot)?;
                        Position::Bind(self.scopes.len() - 1, *slot)
                    }
                    _ => Position::Value,
                };
                pending.push(|| Step::Expr(*value, position))?;
            }
            StmtKind::Assign { target, value, .. } => {
                self.schedule_assign(*target, Some(*value), pending)?;
            }
            StmtKind::Expr(expr) => pending.push_value(*expr)?,
            StmtKind::Loop(kind) => match kind {
                ast::LoopKind::Iter {
                    pat,
                    iterable,
                    body,
                } => {
                    pending.push(|| Step::Pattern(*pat))?;
                    pending.push_value(*body)?;
                    pending.push(|| Step::Abandon(Site::Pat(*pat)))?;
                    self.schedule_iterable(*iterable, pending)?;
                }
                ast::LoopKind::While { condition, body } => {
                    pending.push_value(*body)?;
                    pending.push_value(*condition)?;
                }
                ast::LoopKind::Infinite { body } => pending.push_value(*body)?,
            },
            StmtKind::Assert { condition, message } => {
                if let Some(message) = message {
                    pending.push_value(*message)?;
                }
                pending.push_value(*condition)?;
            }
        }
        Ok(())
    }

    /// A `for` over a range counts it and builds no range value; over a map it builds a tuple for each entry.
    fn schedule_iterable(
        &mut self,
        iterable: ExprId,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        if matches!(self.tables.expr_tys.get(&iterable), Some(Ty::Map(..))) {
            self.allocates()?;
        }
        let expression = self.ast.expr(iterable);
        let ExprKind::Range { start, end, .. } = &expression.kind else {
            return pending.push_value(iterable);
        };
        self.budget.work(1)?;
        pending.push(|| Step::Abandon(Site::Expr(iterable)))?;
        pending.push_value(*end)?;
        pending.push_value(*start)
    }

    fn schedule_pattern(
        &mut self,
        pat: wizir::ids::PatId,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        match &self.ast.pat(pat).kind {
            ast::PatKind::Missing(_) => self.effects.unknown = true,
            ast::PatKind::Path {
                args: Some(args), ..
            } => {
                pending.extend(args.args.iter().rev().map(|arg| Step::Pattern(arg.pat)))?;
            }
            ast::PatKind::Tuple(parts)
            | ast::PatKind::Or(parts)
            | ast::PatKind::Wildcard(parts) => {
                pending.extend(parts.iter().rev().copied().map(Step::Pattern))?;
            }
            _ => {}
        }
        Ok(())
    }

    fn schedule_assign(
        &mut self,
        target: ExprId,
        value: Option<ExprId>,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        let expression = self.ast.expr(target);
        match &expression.kind {
            ExprKind::Name(_) => return self.schedule_assign_name(target, value, pending),
            ExprKind::Field { base, .. } => {
                self.allocates()?;
                if let Some(value) = value {
                    pending.push_value(value)?;
                }
                pending.push(|| Step::Abandon(Site::Expr(target)))?;
                pending.push_value(*base)?;
            }
            ExprKind::Index { base, index } => {
                self.allocates()?;
                if let Some(value) = value {
                    pending.push_value(value)?;
                }
                pending.push(|| Step::Abandon(Site::Expr(target)))?;
                pending.push_value(*index)?;
                pending.push_value(*base)?;
            }
            ExprKind::Tuple(targets) => {
                let values = value.and_then(|value| match &self.ast.expr(value).kind {
                    ExprKind::Tuple(values) if values.len() == targets.len() => {
                        Some((value, values.as_slice()))
                    }
                    _ => None,
                });
                pending.push(|| Step::Abandon(Site::Expr(target)))?;
                if let Some((value, values)) = values {
                    pending.push(|| Step::Abandon(Site::Expr(value)))?;
                    pending.extend(
                        targets
                            .iter()
                            .zip(values)
                            .rev()
                            .map(|(&target, &value)| Step::Assign(target, Some(value))),
                    )?;
                } else {
                    if let Some(value) = value {
                        pending.push_value(value)?;
                    }
                    pending.extend(
                        targets
                            .iter()
                            .rev()
                            .map(|&target| Step::Assign(target, None)),
                    )?;
                }
            }
            _ => {
                if let Some(value) = value {
                    pending.push_value(value)?;
                }
                pending.push_value(target)?;
            }
        }
        Ok(())
    }

    fn call_target(
        &mut self,
        expr: ExprId,
        callee: Option<ExprId>,
        target: Option<CallTarget>,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        if matches!(
            target,
            Some(CallTarget::Fn(_) | CallTarget::Requirement { .. } | CallTarget::Value)
        ) {
            self.absorb_pre_call_cleanup(expr)?;
        }
        match target {
            Some(CallTarget::Fn(id)) => {
                self.calls.insert_in(self.budget, id)?;
                self.budget.work(1)?;
                let analysis = self.analysis;
                self.apply_call_summary(expr, &analysis.fns[id.0 as usize], SourceName::Fn(id))?;
                self.absorb_conformance_evidence(expr)?;
            }
            Some(CallTarget::Builtin(id)) => {
                self.budget.work(1)?;
                let builtin = self.world.builtin(id);
                let kind = builtin.written.kind;
                let mut found = self.primitive_summary(builtin)?;
                self.component_summary(expr, kind, &mut found)?;
                self.native_summary(expr, kind, &mut found)?;
                self.apply_call_summary(expr, &found, SourceName::Builtin(id))?;
                retire_effects(self.budget, found)?;
            }
            Some(CallTarget::Requirement {
                interface,
                requirement,
                ..
            }) => {
                self.budget.work(1)?;
                let found = self.requirement_summary(interface, requirement)?;
                self.apply_call_summary(expr, &found, self.written_name(expr)?)?;
                retire_effects(self.budget, found)?;
            }
            Some(
                CallTarget::StructCtor(_) | CallTarget::StructUpdate(_) | CallTarget::Variant(..),
            ) => {}
            Some(CallTarget::Value) | None => {
                self.allocates()?;
                if let Some(callee) = callee {
                    pending.push(|| Step::Expr(callee, Position::Callee))?;
                } else if let Some(row) = self.method_field_row(expr, target)? {
                    let found = self.row_summary(&row)?;
                    self.effects.absorb_in(self.budget, &found)?;
                    let kind = SourceKind::Call(self.written_name(expr)?);
                    self.note(&found.unplaced, found.suspends(), kind, self.start(expr))?;
                    retire_effects(self.budget, found)?;
                } else {
                    self.effects.unknown = true;
                }
            }
        }
        if !matches!(target, Some(CallTarget::Value) | None)
            && let Some(callee) = callee
        {
            self.budget.work(1)?;
            if let ExprKind::Field { base, .. } = self.ast.expr(callee).kind {
                pending.push_value(base)?;
            }
        }
        Ok(())
    }

    fn note_allocation(&mut self, expr: ExprId, kind: &ExprKind) -> Result<(), CompilerError> {
        if self.builds_heap_value(expr, kind)? {
            self.allocates()?;
        }
        Ok(())
    }

    /// Whether evaluating `kind` builds a heap value of its own, apart from its operands.
    pub(super) fn builds_heap_value(
        &self,
        expr: ExprId,
        kind: &ExprKind,
    ) -> Result<bool, CompilerError> {
        Ok(match kind {
            ExprKind::Closure { .. }
            | ExprKind::Range { .. }
            | ExprKind::Spawn(_)
            | ExprKind::Supervise { .. }
            | ExprKind::MapLit(_) => true,
            ExprKind::List(elements) | ExprKind::Tuple(elements) => !elements.is_empty(),
            ExprKind::Str(parts) => parts
                .iter()
                .any(|part| matches!(part, ast::StrPart::Hole { .. })),
            ExprKind::Call { .. } | ExprKind::MethodCall { .. } => {
                self.budget.lookup(4)?;
                match self
                    .tables
                    .call_resolutions
                    .get(&expr)
                    .map(|found| found.target)
                {
                    Some(CallTarget::StructCtor(_) | CallTarget::StructUpdate(_)) => true,
                    Some(CallTarget::Variant(enumeration, variant)) => {
                        !self.world.enum_info(enumeration).variants[variant as usize]
                            .1
                            .is_empty()
                    }
                    _ => false,
                }
            }
            ExprKind::Index { .. } => {
                self.budget.lookup(4)?;
                self.tables.index_kind.get(&expr) == Some(&IndexKind::MapKey)
            }
            ExprKind::Unary { .. } | ExprKind::Binary { .. } => {
                self.budget.lookup(4)?;
                !matches!(
                    self.tables.expr_tys.get(&expr),
                    Some(Ty::Int | Ty::Float | Ty::Fixed(_) | Ty::Raw(_) | Ty::Bool | Ty::Never)
                )
            }
            _ => false,
        })
    }

    fn allocates(&mut self) -> Result<(), CompilerError> {
        self.effects
            .facets
            .insert_in(self.budget, BehaviorFacet::Allocate)?;
        Ok(())
    }

    fn schedule_closure(
        &mut self,
        expr: ExprId,
        body: ExprId,
        position: Option<Position>,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        let captures = self
            .tables
            .closures
            .get(&expr)
            .map_or(&[][..], |info| info.captures.as_slice());
        let inner = FnEffects::new_in(self.budget)?;
        self.push_scope(Some(expr), captures, None)?;
        let outer = std::mem::replace(&mut self.effects, inner);
        pending.push(|| Step::Closure {
            expr,
            position,
            outer: Box::new(outer),
        })?;
        pending.push_value(body)?;
        if let ExprKind::Closure { params, .. } = &self.ast.expr(expr).kind {
            for param in params {
                self.budget.work(1)?;
                pending.push(|| Step::Abandon(Site::Pat(param.pat)))?;
            }
        }
        Ok(())
    }

    fn schedule_call(
        &mut self,
        expr: ExprId,
        callee: Option<ExprId>,
        args: &[ast::Arg],
        receiver: Option<ExprId>,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        let resolved = self.tables.call_resolutions.get(&expr);
        if resolved.is_none() {
            self.effects.unknown = true;
        }
        let poly: Option<&[u32]> = match resolved.map(|resolution| resolution.target) {
            Some(CallTarget::Fn(id)) => {
                self.budget.work(1)?;
                Some(self.analysis.fns[id.0 as usize].params.as_slice())
            }
            Some(CallTarget::Requirement {
                interface,
                requirement,
                ..
            }) => {
                self.budget.work(1)?;
                Some(
                    &self.world.interface_info(interface).requirements[requirement as usize]
                        .effect_params,
                )
            }
            _ => None,
        };
        pending.push(|| {
            Step::CallTarget(expr, callee, resolved.map(|resolution| resolution.target))
        })?;
        if let (Some(resolution), Some(poly)) = (resolved, poly)
            && let CallTarget::Fn(callee) = resolution.target
        {
            for (param, source) in resolution.args.iter().enumerate().rev() {
                self.budget.work(2)?;
                let ArgSource::Default(default) = source else {
                    continue;
                };
                if poly.iter().any(|&forwarded| forwarded as usize == param) {
                    pending.push(|| Step::Default(callee, *default, expr))?;
                } else {
                    pending.push(|| Step::Held(callee, *default))?;
                }
            }
        }
        if self.report
            && let Some(CallTarget::Fn(callee)) = resolved.map(|resolution| resolution.target)
            && self.wraps_foreign(callee)?
        {
            for arg in args {
                self.hand_over(arg.value)?;
            }
        }
        let poly_args = poly_args(self.budget, resolved, poly)?;
        for (index, arg) in args.iter().enumerate().rev() {
            self.budget.work(1)?;
            let mut is_poly = false;
            for &given in &poly_args {
                self.budget.work(2)?;
                if given == index {
                    is_poly = true;
                    break;
                }
            }
            let position = if arg.by_ref {
                Position::Inout
            } else if is_poly {
                Position::PolyArg(expr)
            } else {
                Position::Value
            };
            pending.push(|| Step::Expr(arg.value, position))?;
        }
        if let Some(base) = receiver {
            let mut is_poly = false;
            if let (Some(resolution), Some(poly)) = (resolved, poly) {
                for &param in poly {
                    self.budget.work(2)?;
                    if matches!(
                        resolution.args.get(param as usize),
                        Some(ArgSource::Receiver)
                    ) {
                        is_poly = true;
                        break;
                    }
                }
            }
            let position = if self.receiver_is_inout(resolved)? {
                Position::Inout
            } else if is_poly {
                Position::PolyArg(expr)
            } else {
                Position::Value
            };
            pending.push(|| Step::Expr(base, position))?;
        }
        self.retire_sequence(poly_args.len())?;
        self.budget.poll()?;
        drop(poly_args);
        Ok(())
    }

    fn schedule_if(
        &mut self,
        expr: ExprId,
        position: Position,
        condition: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        let position = self.branch_position(expr, position)?;
        if let Some(other) = else_branch {
            pending.push(|| Step::Expr(other, position))?;
        }
        pending.push(|| Step::Expr(then_branch, position))?;
        pending.push_value(condition)
    }

    fn schedule_match(
        &mut self,
        expr: ExprId,
        position: Position,
        scrutinee: ExprId,
        arms: &[ast::MatchArm],
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        self.take_argument(scrutinee)?;
        let position = self.branch_position(expr, position)?;
        for arm in arms.iter().rev() {
            self.budget.work(1)?;
            pending.push(|| Step::Pattern(arm.pat))?;
            pending.push(|| Step::Expr(arm.body, position))?;
            pending.push(|| Step::Abandon(Site::Pat(arm.pat)))?;
            if let Some(guard) = arm.guard {
                pending.push_value(guard)?;
            }
        }
        pending.push_value(scrutinee)
    }

    fn schedule_block(
        &mut self,
        expr: ExprId,
        position: Position,
        block: &'budget ast::Block,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        if let Some(tail) = block.tail {
            self.effects.unknown |= self.ast.cut_short_in(self.budget, tail)?;
            let position = self.branch_position(expr, position)?;
            pending.push(|| Step::Expr(tail, position))?;
        }
        for (index, statement) in block.statements.iter().enumerate().rev() {
            if let ast::StmtKind::Expr(value) = statement.kind {
                self.effects.unknown |= self.ast.cut_short_in(self.budget, value)?;
            }
            let index = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
            pending.push(|| Step::Stmt(Site::Stmt(expr, index), statement))?;
        }
        Ok(())
    }

    fn schedule_unknown(
        &mut self,
        expr: ExprId,
        position: Position,
        kind: &ExprKind,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        if let ExprKind::Missing(children) = kind {
            pending.extend(
                children
                    .iter()
                    .rev()
                    .map(|&child| Step::Expr(child, Position::Value)),
            )?;
        }
        self.effects.unknown = true;
        self.budget.lookup(4)?;
        if matches!(self.tables.expr_tys.get(&expr), Some(Ty::Fn(..))) {
            let mut found = FnEffects::new_in(self.budget)?;
            found.unknown = true;
            self.place_fn_value(expr, position, found)?;
        }
        Ok(())
    }

    fn schedule_try(
        &mut self,
        expr: ExprId,
        position: Position,
        inner: ExprId,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        if let Some(conversion) = self.tables.call_resolutions.get(&expr) {
            let target = conversion.target;
            pending.push(|| Step::CallTarget(expr, None, Some(target)))?;
        }
        pending.push(|| Step::Structural(expr, position))?;
        pending.push_value(inner)
    }

    fn schedule_scope(
        &mut self,
        expr: ExprId,
        position: Position,
        body: ExprId,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        let position = self.branch_position(expr, position)?;
        let outer = self.waiting.replace(expr);
        pending.push(|| Step::LeaveScope(outer))?;
        pending.push(|| Step::Expr(body, position))
    }

    fn scope_end(&self) -> Option<u32> {
        let scope = self.waiting?;
        Some(self.ast.expr(scope).span.end.saturating_sub(1))
    }

    /// Starts `thunk`, whose end the function waits for at `until`.
    fn schedule_spawn(
        &mut self,
        thunk: ExprId,
        kind: SourceKind,
        until: Option<u32>,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        self.effects
            .facets
            .insert_in(self.budget, BehaviorFacet::Suspend)?;
        if let Some(until) = until {
            self.note_entering(Entering::Suspend, kind, until)?;
        }
        let ExprKind::Closure { body, .. } = self.ast.expr(thunk).kind else {
            unreachable!("a spawn thunk is a closure")
        };
        self.schedule_closure(thunk, body, None, pending)
    }

    fn schedule_map_entries(
        &self,
        entries: &[(ExprId, ExprId)],
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        for &(key, value) in entries.iter().rev() {
            self.budget.work(1)?;
            pending.push_value(value)?;
            pending.push_value(key)?;
        }
        Ok(())
    }

    fn schedule_holes(
        &self,
        parts: &[ast::StrPart],
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        for part in parts.iter().rev() {
            self.budget.work(1)?;
            if let ast::StrPart::Hole { expr, .. } = part {
                pending.push_value(*expr)?;
            }
        }
        Ok(())
    }

    fn schedule_assign_name(
        &mut self,
        target: ExprId,
        value: Option<ExprId>,
        pending: &mut Pending<'budget>,
    ) -> Result<(), CompilerError> {
        let Some(value) = value else {
            return self.lend_slot(target);
        };
        self.budget.lookup(4)?;
        let slot = match self.tables.name_resolutions.get(&target) {
            Some(NameRes::Local(slot)) => Some((self.scopes.len() - 1, *slot)),
            Some(NameRes::Capture(index)) => self.resolve_capture(self.scopes.len() - 1, *index)?,
            _ => None,
        };
        if let Some((scope, slot)) = slot {
            self.keep_slot_row(scope, slot)?;
            pending.push(|| Step::Expr(value, Position::Bind(scope, slot)))
        } else {
            pending.push_value(value)?;
            pending.push_value(target)
        }
    }

    fn apply_call_summary(
        &mut self,
        expr: ExprId,
        found: &FnEffects,
        name: SourceName,
    ) -> Result<(), CompilerError> {
        self.absorb_direct(found)?;
        let at = self.start(expr);
        let kind = match name {
            SourceName::Builtin(id) if self.world.builtin(id).written.wrapper_only => {
                SourceKind::Contract
            }
            _ => SourceKind::Call(name),
        };
        self.note(&found.ground, found.suspends(), kind, at)?;
        self.budget.lookup(4)?;
        if let Some(resolution) = self.tables.call_resolutions.get(&expr)
            && let CallTarget::Fn(id) = resolution.target
        {
            let info = self.world.fn_info(id);
            for (index, source) in resolution.args.iter().enumerate() {
                self.budget.work(1)?;
                if matches!(source, ArgSource::Default(_))
                    && found.default_builds & (1 << index.min(63)) != 0
                {
                    self.allocates()?;
                }
                if matches!(source, ArgSource::Default(_)) && info.params[index].read {
                    self.budget.lookup(4)?;
                    let args = self
                        .tables
                        .call_type_args
                        .get(&expr)
                        .map_or(&[][..], Vec::as_slice);
                    let ty = info.params[index].ty.instantiate_in(args, self.budget)?;
                    self.absorb_cleanup(&ty, CloseReason::Owned, at)?;
                    self.retire_ty(ty)?;
                }
            }
        }
        for &param in &found.cleanup_params {
            self.budget.work(1)?;
            self.budget.lookup(4)?;
            if let Some(args) = self.tables.call_type_args.get(&expr) {
                self.budget.work(1)?;
                if let Some(ty) = args.get(param as usize) {
                    self.absorb_cleanup(ty, CloseReason::Handoff(name), at)?;
                }
            }
        }
        Ok(())
    }

    /// Whether `module.name` names a function, a builtin or a constant, which reaches what naming it unqualified does.
    fn names_module_value(&self, expr: ExprId) -> Result<bool, CompilerError> {
        self.budget.lookup(4)?;
        Ok(matches!(
            self.tables.name_resolutions.get(&expr),
            Some(NameRes::Fn(_) | NameRes::Builtin(_) | NameRes::Const(_))
        ))
    }

    fn method_field_row(
        &self,
        expr: ExprId,
        target: Option<CallTarget>,
    ) -> Result<Option<Row>, CompilerError> {
        if target != Some(CallTarget::Value) {
            return Ok(None);
        }
        let ExprKind::MethodCall { base, optional, .. } = self.ast.expr(expr).kind else {
            return Ok(None);
        };
        self.budget.lookup(8)?;
        let (Some(&field), Some(receiver)) = (
            self.tables.field_resolutions.get(&expr),
            self.tables.expr_tys.get(&base),
        ) else {
            return Ok(None);
        };
        self.budget.work(1)?;
        let receiver = if optional {
            match receiver {
                Ty::Enum(id, args) if *id == self.world.option => match args.as_slice() {
                    [payload] => payload,
                    _ => return Ok(None),
                },
                _ => return Ok(None),
            }
        } else {
            receiver
        };
        let Ty::Struct(id, args) = receiver else {
            return Ok(None);
        };
        let Some((_, ty)) = self.world.struct_info(*id).fields.get(field as usize) else {
            return Ok(None);
        };
        let ty = ty.instantiate_in(args, self.budget)?;
        let row = match &ty {
            Ty::Fn(_, _, row) => Some(row.clone()),
            _ => None,
        };
        self.retire_ty(ty)?;
        Ok(row)
    }

    fn receiver_is_inout(&self, resolved: Option<&CallRes>) -> Result<bool, CompilerError> {
        let Some(resolution) = resolved else {
            return Ok(false);
        };
        for source in &resolution.inout_sources {
            self.budget.work(1)?;
            if matches!(
                resolution.args.get(source.param as usize),
                Some(ArgSource::Receiver)
            ) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn poly_args(
    budget: &dyn Budget,
    resolved: Option<&CallRes>,
    poly: Option<&[u32]>,
) -> Result<Vec<usize>, CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    Controlled(budget).prepay_retirement(1)?;
    let mut positions = Vec::new();
    let mut capacity = 0;
    budget.poll()?;
    if let (Some(resolved), Some(poly)) = (resolved, poly) {
        for &param in poly {
            budget.work(2)?;
            if let Some(ArgSource::Given(index)) = resolved.args.get(param as usize) {
                budget.work(1)?;
                budget.nodes(1)?;
                reserve_next(budget, &mut positions, &mut capacity)?;
                Controlled(budget).prepay_retirement(1)?;
                let index = *index as usize;
                budget.poll()?;
                positions.push(index);
            }
        }
    }
    budget.poll()?;
    Ok(positions)
}
