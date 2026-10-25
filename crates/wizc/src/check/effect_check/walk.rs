use super::walker::{Position, Walker};
use super::*;
use crate::ast::{ExprId, ExprKind, StmtKind};
use crate::check::types::materialize::{Controlled, Producer};
use crate::check::{CallRes, CallTarget, NameRes, PatRes};
use crate::compiler_control::{
    CompilerError,
    materialize::{Budget, reserve_vec},
};
use crate::span::Span;

enum Step<'a> {
    Expr(ExprId, Position),
    Stmt(&'a ast::Stmt),
    Pattern(ast::PatId),
    Abandon(Span),
    Structural(ExprId, Position),
    FnValue(ExprId),
    CallTarget(ExprId, Option<ExprId>, Option<CallTarget>),
    Closure {
        expr: ExprId,
        position: Option<Position>,
        outer: FnEffects,
    },
    Deterministic {
        expr: ExprId,
        outer: FnEffects,
    },
}

struct Pending<'a> {
    budget: &'a dyn Budget,
    steps: Vec<Step<'a>>,
    capacity: u64,
}

impl<'a> Pending<'a> {
    fn new(budget: &'a dyn Budget) -> Result<Self, CompilerError> {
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

    fn push(&mut self, make: impl FnOnce() -> Step<'a>) -> Result<(), CompilerError> {
        self.prepare_step()?;
        let step = make();
        self.budget.poll()?;
        self.steps.push(step);
        Ok(())
    }

    fn extend(
        &mut self,
        steps: impl ExactSizeIterator<Item = Step<'a>>,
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

    fn next(&mut self) -> Result<Option<Step<'a>>, CompilerError> {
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

fn poly_args(
    budget: &dyn Budget,
    resolved: Option<&CallRes>,
    poly: Option<&[u32]>,
) -> Result<Vec<usize>, CompilerError> {
    budget.work(1)?;
    budget.nodes(1)?;
    Controlled(budget).prepay_retirement(1)?;
    let mut result = Vec::new();
    let mut capacity = 0;
    budget.poll()?;
    if let (Some(resolved), Some(poly)) = (resolved, poly) {
        for &param in poly {
            budget.work(2)?;
            if let Some(crate::check::ArgSource::Given(index)) = resolved.args.get(param as usize) {
                budget.work(1)?;
                budget.nodes(1)?;
                let required = result
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
                reserve_vec(budget, &mut result, &mut capacity, required)?;
                Controlled(budget).prepay_retirement(1)?;
                let index = *index as usize;
                budget.poll()?;
                result.push(index);
            }
        }
    }
    budget.poll()?;
    Ok(result)
}

impl<'a> Walker<'a> {
    pub(super) fn expr(&mut self, expr: ExprId, position: Position) -> Result<(), CompilerError> {
        let mut pending = Pending::new(self.budget)?;
        pending.push(|| Step::Expr(expr, position))?;
        loop {
            let step = pending.next()?;
            self.budget.work(1)?;
            self.budget.poll()?;
            let Some(step) = step else { break };
            match step {
                Step::Expr(expr, position) => self.schedule_expr(expr, position, &mut pending)?,
                Step::Stmt(stmt) => self.schedule_stmt(stmt, &mut pending)?,
                Step::Pattern(pat) => self.schedule_pattern(pat, &mut pending)?,
                Step::Abandon(span) => self.abandon(span)?,
                Step::Structural(expr, position) => self.place_structural_fn(expr, position)?,
                Step::FnValue(expr) => {
                    self.budget.work(1)?;
                    match &self.ast().expr(expr).kind {
                        ExprKind::Closure { body, .. } => {
                            self.schedule_closure(expr, *body, None, &mut pending)?
                        }
                        ExprKind::Name(_) => {
                            let found = self.name_effects(expr)?;
                            self.effects.absorb_in(self.budget, &found)?;
                            self.retire_effects(found)?;
                        }
                        _ => {
                            self.budget.lookup(4)?;
                            if let Some(crate::check::types::Ty::Fn(_, _, row)) =
                                self.tables.expr_tys.get(&expr)
                            {
                                let found = self.row_summary(&row.clone())?;
                                self.effects.absorb_in(self.budget, &found)?;
                                self.retire_effects(found)?;
                            }
                        }
                    }
                }
                Step::CallTarget(expr, callee, target) => {
                    self.call_target(expr, callee, target, &mut pending)?
                }
                Step::Closure {
                    expr,
                    position,
                    outer,
                } => {
                    self.pop_scope()?;
                    let found = std::mem::replace(&mut self.effects, outer);
                    match position {
                        Some(position) => self.place_fn_value(expr, position, found)?,
                        None => {
                            self.effects.absorb_in(self.budget, &found)?;
                            self.retire_effects(found)?;
                        }
                    }
                }
                Step::Deterministic { expr, outer } => {
                    let found = std::mem::replace(&mut self.effects, outer);
                    self.check_deterministic_scope(expr, &found)?;
                    self.effects.absorb_in(self.budget, &found)?;
                    self.retire_effects(found)?;
                }
            }
        }
        pending.finish()?;
        self.budget.poll()
    }

    fn schedule_closure(
        &mut self,
        expr: ExprId,
        body: ExprId,
        position: Option<Position>,
        pending: &mut Pending<'a>,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        let captures = self
            .tables
            .closures
            .get(&expr)
            .map(|info| info.captures.as_slice())
            .unwrap_or(&[]);
        let inner = FnEffects::new_in(self.budget)?;
        self.push_scope(Some(expr), captures, None)?;
        let outer = std::mem::replace(&mut self.effects, inner);
        pending.push(|| Step::Closure {
            expr,
            position,
            outer,
        })?;
        pending.push(|| Step::Expr(body, Position::Value))?;
        if let ExprKind::Closure { params, .. } = &self.ast().expr(expr).kind {
            for param in params {
                self.budget.work(1)?;
                let span = self.ast().pat(param.pattern).span;
                pending.push(|| Step::Abandon(span))?;
            }
        }
        Ok(())
    }

    fn schedule_expr(
        &mut self,
        expr: ExprId,
        position: Position,
        pending: &mut Pending<'a>,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        let expression = self.ast().expr(expr);
        pending.push(|| Step::Abandon(expression.span))?;
        match &expression.kind {
            ExprKind::Closure { body, .. } => {
                self.schedule_closure(expr, *body, Some(position), pending)?
            }
            ExprKind::Name(_) if position == Position::Inout => self.lend_slot(expr)?,
            ExprKind::Name(_) => {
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
                pending.push(|| Step::Expr(*base, Position::Value))?;
            }
            ExprKind::Index { base, index } => {
                pending.push(|| Step::Structural(expr, position))?;
                pending.push(|| Step::Expr(*index, Position::Value))?;
                pending.push(|| Step::Expr(*base, Position::Value))?;
            }
            ExprKind::Range { start, end, .. } => {
                pending.push(|| Step::Expr(*end, Position::Value))?;
                pending.push(|| Step::Expr(*start, Position::Value))?;
            }
            ExprKind::Unary { operand, .. } => {
                pending.push(|| Step::Expr(*operand, Position::Value))?
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                pending.push(|| Step::Expr(*rhs, Position::Value))?;
                pending.push(|| Step::Expr(*lhs, Position::Value))?;
            }
            ExprKind::Chain { operands, .. } => {
                for operand in operands.iter().rev() {
                    self.budget.work(1)?;
                    pending.push(|| Step::Expr(*operand, Position::Value))?;
                }
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let position = self.branch_position(expr, position)?;
                if let Some(other) = else_branch {
                    pending.push(|| Step::Expr(*other, position))?;
                }
                pending.push(|| Step::Expr(*then_branch, position))?;
                pending.push(|| Step::Expr(*cond, Position::Value))?;
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => {
                let position = self.branch_position(expr, position)?;
                for arm in arms.iter().rev() {
                    self.budget.work(1)?;
                    pending.push(|| Step::Pattern(arm.pat))?;
                    pending.push(|| Step::Expr(arm.body, position))?;
                    let span = self.ast().pat(arm.pat).span;
                    pending.push(|| Step::Abandon(span))?;
                    if let Some(guard) = arm.guard {
                        pending.push(|| Step::Expr(guard, Position::Value))?;
                    }
                }
                pending.push(|| Step::Expr(*scrutinee, Position::Value))?;
            }
            ExprKind::Block(block) => {
                if let Some(tail) = block.tail {
                    let position = self.branch_position(expr, position)?;
                    pending.push(|| Step::Expr(tail, position))?;
                }
                pending.extend(block.stmts.iter().rev().map(Step::Stmt))?;
            }
            ExprKind::Hole | ExprKind::Missing(_) => {
                if let ExprKind::Missing(children) = &expression.kind {
                    pending.extend(
                        children
                            .iter()
                            .rev()
                            .map(|&child| Step::Expr(child, Position::Value)),
                    )?;
                }
                self.effects.unknown = true;
                self.budget.lookup(4)?;
                if matches!(
                    self.tables.expr_tys.get(&expr),
                    Some(crate::check::types::Ty::Fn(..))
                ) {
                    let mut found = FnEffects::new_in(self.budget)?;
                    found.unknown = true;
                    self.place_fn_value(expr, position, found)?;
                }
            }
            ExprKind::Break | ExprKind::Continue => {}
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    pending.push(|| Step::Expr(*value, Position::Value))?;
                }
            }
            ExprKind::Try(inner) => {
                self.budget.lookup(4)?;
                if let Some(conversion) = self.tables.call_res.get(&expr) {
                    let target = conversion.target;
                    pending.push(|| Step::CallTarget(expr, None, Some(target)))?;
                }
                pending.push(|| Step::Expr(*inner, position))?
            }
            ExprKind::Spawn(thunk) => {
                self.budget.work(1)?;
                // The enclosing scope's exit waits for this task.
                self.effects
                    .facets
                    .insert_in(self.budget, BehaviorFacet::Suspend)?;
                let ExprKind::Closure { body, .. } = self.ast().expr(*thunk).kind else {
                    unreachable!("a spawn thunk is a closure")
                };
                self.schedule_closure(*thunk, body, None, pending)?;
            }
            ExprKind::Scope {
                body,
                deterministic,
            } => {
                if *deterministic {
                    let inner = FnEffects::new_in(self.budget)?;
                    let outer = std::mem::replace(&mut self.effects, inner);
                    pending.push(|| Step::Deterministic { expr, outer })?;
                }
                pending.push(|| Step::Expr(*body, Position::Value))?;
            }
            ExprKind::List(elems) | ExprKind::Tuple(elems) => {
                pending.extend(
                    elems
                        .iter()
                        .rev()
                        .map(|&elem| Step::Expr(elem, Position::Value)),
                )?;
            }
            ExprKind::MapLit(entries) => {
                for &(key, value) in entries.iter().rev() {
                    self.budget.work(1)?;
                    pending.push(|| Step::Expr(value, Position::Value))?;
                    pending.push(|| Step::Expr(key, Position::Value))?;
                }
            }
            ExprKind::Str(parts) => {
                for part in parts.iter().rev() {
                    self.budget.work(1)?;
                    if let ast::StrPart::Hole { expr, .. } = part {
                        pending.push(|| Step::Expr(*expr, Position::Value))?;
                    }
                }
            }
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) => {}
        }
        Ok(())
    }

    fn schedule_stmt(
        &mut self,
        stmt: &'a ast::Stmt,
        pending: &mut Pending<'a>,
    ) -> Result<(), CompilerError> {
        pending.push(|| Step::Abandon(stmt.span))?;
        match &stmt.kind {
            StmtKind::RejectedFunction(_) => self.effects.unknown = true,
            StmtKind::Let { target, value, .. } => {
                pending.push(|| Step::Pattern(*target))?;
                self.budget.lookup(4)?;
                let position = match self.tables.pat_res.get(target) {
                    Some(PatRes::Binding(slot)) => Position::Bind(self.scopes.len() - 1, *slot),
                    _ => Position::Value,
                };
                pending.push(|| Step::Expr(*value, position))?;
            }
            StmtKind::Assign { target, value, .. } => {
                self.budget.lookup(4)?;
                let slot = match self.tables.name_res.get(target) {
                    Some(NameRes::Local(slot)) => Some((self.scopes.len() - 1, *slot)),
                    Some(NameRes::Capture(index)) => {
                        self.resolve_capture(self.scopes.len() - 1, *index)?
                    }
                    _ => None,
                };
                match slot {
                    Some((scope, slot)) => {
                        pending.push(|| Step::Expr(*value, Position::Bind(scope, slot)))?
                    }
                    None => {
                        pending.push(|| Step::Expr(*value, Position::Value))?;
                        pending.push(|| Step::Expr(*target, Position::Value))?;
                    }
                }
            }
            StmtKind::Expr(expr) => pending.push(|| Step::Expr(*expr, Position::Value))?,
            StmtKind::Loop(kind) => match kind {
                ast::LoopKind::Iter {
                    pat,
                    iterable,
                    body,
                    ..
                } => {
                    pending.push(|| Step::Pattern(*pat))?;
                    pending.push(|| Step::Expr(*body, Position::Value))?;
                    let span = self.ast().pat(*pat).span;
                    pending.push(|| Step::Abandon(span))?;
                    pending.push(|| Step::Expr(*iterable, Position::Value))?;
                }
                ast::LoopKind::While { condition, body } => {
                    pending.push(|| Step::Expr(*body, Position::Value))?;
                    pending.push(|| Step::Expr(*condition, Position::Value))?;
                }
                ast::LoopKind::Infinite { body } => {
                    pending.push(|| Step::Expr(*body, Position::Value))?
                }
            },
            StmtKind::Assert { cond, message } => {
                if let Some(message) = message {
                    pending.push(|| Step::Expr(*message, Position::Value))?;
                }
                pending.push(|| Step::Expr(*cond, Position::Value))?;
            }
        }
        Ok(())
    }

    fn schedule_pattern(
        &mut self,
        pat: ast::PatId,
        pending: &mut Pending<'a>,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        match &self.ast().pat(pat).kind {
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

    fn schedule_call(
        &mut self,
        expr: ExprId,
        callee: Option<ExprId>,
        args: &[ast::Arg],
        receiver: Option<ExprId>,
        pending: &mut Pending<'a>,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        let resolved = self.tables.call_res.get(&expr);
        if resolved.is_none() {
            self.effects.unknown = true;
        }
        let poly: Option<&[u32]> = match resolved.map(|res| res.target) {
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
        pending.push(|| Step::CallTarget(expr, callee, resolved.map(|res| res.target)))?;
        if let (Some(res), Some(poly)) = (resolved, poly) {
            for &param in poly.iter().rev() {
                self.budget.work(2)?;
                if let Some(crate::check::ArgSource::Default(default)) =
                    res.args.get(param as usize)
                {
                    pending.push(|| Step::FnValue(*default))?;
                }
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
            let position = if arg.is_ref {
                Position::Inout
            } else if is_poly {
                Position::PolyArg
            } else {
                Position::Value
            };
            pending.push(|| Step::Expr(arg.value, position))?;
        }
        if let Some(base) = receiver {
            let mut is_poly = false;
            if let (Some(res), Some(poly)) = (resolved, poly) {
                for &param in poly.iter() {
                    self.budget.work(2)?;
                    if matches!(
                        res.args.get(param as usize),
                        Some(crate::check::ArgSource::Receiver)
                    ) {
                        is_poly = true;
                        break;
                    }
                }
            }
            let position = if self.receiver_is_inout(resolved)? {
                Position::Inout
            } else if is_poly {
                Position::PolyArg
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

    fn call_target(
        &mut self,
        expr: ExprId,
        callee: Option<ExprId>,
        target: Option<CallTarget>,
        pending: &mut Pending<'a>,
    ) -> Result<(), CompilerError> {
        match target {
            Some(CallTarget::Fn(id)) => {
                self.calls.insert_in(self.budget, id)?;
                self.budget.work(1)?;
                self.apply_call_summary(expr, &self.analysis.fns[id.0 as usize])?;
            }
            Some(CallTarget::Builtin(id)) => {
                self.budget.work(1)?;
                let found = self.primitive_summary(self.world.builtin(id).kind)?;
                self.apply_call_summary(expr, &found)?;
                self.retire_effects(found)?;
            }
            Some(CallTarget::Requirement {
                interface,
                requirement,
                ..
            }) => {
                self.budget.work(1)?;
                let found = self.requirement_summary(interface, requirement)?;
                self.apply_call_summary(expr, &found)?;
                self.retire_effects(found)?;
            }
            Some(CallTarget::Value) | None => {
                if let Some(callee) = callee {
                    pending.push(|| Step::Expr(callee, Position::Callee))?;
                } else if let Some(row) = self.method_field_row(expr, target)? {
                    let found = self.row_summary(&row)?;
                    self.effects.absorb_in(self.budget, &found)?;
                    self.retire_effects(found)?;
                } else {
                    self.effects.unknown = true;
                }
            }
            _ => {}
        }
        if !matches!(target, Some(CallTarget::Value) | None)
            && let Some(callee) = callee
        {
            self.budget.work(1)?;
            if let ExprKind::Field { base, .. } = self.ast().expr(callee).kind {
                pending.push(|| Step::Expr(base, Position::Value))?;
            }
        }
        Ok(())
    }

    /// Whether a call passes its receiver to an `inout` parameter.
    fn receiver_is_inout(&self, resolved: Option<&CallRes>) -> Result<bool, CompilerError> {
        let Some(res) = resolved else {
            return Ok(false);
        };
        for source in &res.inout_sources {
            self.budget.work(1)?;
            if matches!(
                res.args.get(source.param as usize),
                Some(crate::check::ArgSource::Receiver)
            ) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The row of the field a call by dot calls, `base.field(...)`.
    fn method_field_row(
        &self,
        expr: ExprId,
        target: Option<CallTarget>,
    ) -> Result<Option<crate::check::types::Row>, CompilerError> {
        if target != Some(CallTarget::Value) {
            return Ok(None);
        }
        let ExprKind::MethodCall { base, .. } = self.ast().expr(expr).kind else {
            return Ok(None);
        };
        self.budget.lookup(8)?;
        let (Some(&field), Some(crate::check::types::Ty::Struct(id, args))) = (
            self.tables.field_res.get(&expr),
            self.tables.expr_tys.get(&base),
        ) else {
            return Ok(None);
        };
        self.budget.work(1)?;
        let Some((_, ty)) = self.world.struct_info(*id).fields.get(field as usize) else {
            return Ok(None);
        };
        let ty = ty.instantiate_in(args, self.budget)?;
        let row = match &ty {
            crate::check::types::Ty::Fn(_, _, row) => Some(row.clone()),
            _ => None,
        };
        self.retire_ty(ty)?;
        Ok(row)
    }

    fn apply_call_summary(&mut self, expr: ExprId, found: &FnEffects) -> Result<(), CompilerError> {
        self.absorb_direct(found)?;
        self.budget.lookup(4)?;
        if let Some(res) = self.tables.call_res.get(&expr)
            && let CallTarget::Fn(id) = res.target
        {
            let info = self.world.fn_info(id);
            for (index, source) in res.args.iter().enumerate() {
                self.budget.work(1)?;
                if matches!(source, crate::check::ArgSource::Default(_)) && info.params[index].read
                {
                    self.budget.lookup(4)?;
                    let args = self
                        .tables
                        .call_type_args
                        .get(&expr)
                        .map_or(&[][..], Vec::as_slice);
                    let ty = info.params[index].ty.instantiate_in(args, self.budget)?;
                    self.absorb_cleanup(&ty)?;
                    self.retire_ty(ty)?;
                }
            }
        }
        for &param in found.cleanup_params.iter() {
            self.budget.work(1)?;
            self.budget.lookup(4)?;
            if let Some(args) = self.tables.call_type_args.get(&expr) {
                self.budget.work(1)?;
                if let Some(ty) = args.get(param as usize) {
                    self.absorb_cleanup(ty)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
