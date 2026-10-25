use super::driver::{BlockState, ClosureState, Frame, Use, Work};
use super::storage::{Result, State};
use super::*;

impl<'a> Walk<'a> {
    pub(super) fn start_expr(
        &mut self,
        expr: ExprId,
        usage: Use,
        work: &mut Work<'a>,
    ) -> Result<()> {
        let span = self.expr_span(expr)?;
        let as_place = matches!(usage, Use::Place);
        if let Some((slot, path)) = self.linear_place(expr)? {
            if matches!(usage, Use::Value) {
                self.take_path(slot, path, span, self.has_resource_ancestor(expr)?)?;
            } else {
                if !as_place {
                    self.read_path(slot, path.as_slice(), span)?;
                }
                path.finish(self.budget)?;
            }
            self.record_unwind(span)?;
            if matches!(usage, Use::Value) {
                self.own_result(expr, Flow::Normal)?;
            }
            work.flow = Flow::Normal;
            return Ok(());
        }
        work.push(|| Frame::AfterExpr(expr, !matches!(usage, Use::Walk)))?;
        match self.expr_kind(expr)? {
            ExprKind::Missing(children) => {
                work.flow = Flow::Normal;
                if !children.is_empty() {
                    work.push(|| Frame::Flow(Flow::Normal))?;
                }
                for &child in children.iter().rev() {
                    self.budget.work(1)?;
                    work.push(|| Frame::Expr(child, Use::Walk))?;
                }
            }
            ExprKind::Hole
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Name(_) => work.flow = Flow::Normal,
            ExprKind::Str(parts) => {
                work.push(|| Frame::Flow(Flow::Normal))?;
                for part in parts.iter().rev() {
                    self.budget.work(1)?;
                    if let ast::StrPart::Hole { expr, .. } = part {
                        work.push(|| Frame::Consume(*expr))?;
                        work.push(|| Frame::Expr(*expr, Use::Value))?;
                    }
                }
            }
            ExprKind::Field { base, .. } => {
                let place = self.place(expr)?;
                let linear = self.linear_ty(expr)?.is_some();
                work.push(|| Frame::Flow(Flow::Normal))?;
                work.push(|| Frame::Discard(*base, span))?;
                match place {
                    Some((PlaceRoot::Local(slot), path)) => {
                        if !as_place {
                            self.read_path(slot, path.as_slice(), span)?;
                        }
                        path.finish(self.budget)?;
                    }
                    Some((PlaceRoot::Capture, path)) => {
                        path.finish(self.budget)?;
                        work.push(|| {
                            Frame::Expr(*base, if as_place { Use::Place } else { Use::Borrow })
                        })?;
                    }
                    None => {
                        if linear {
                            self.report_fixit(
                                "linear-element-copy",
                                span,
                                "this field access cannot transfer its linear result out of the containing value",
                                "bind the containing value, then move a direct field, or decompose it with a pattern",
                            )?;
                        }
                        work.push(|| {
                            Frame::Expr(*base, if as_place { Use::Place } else { Use::Borrow })
                        })?;
                    }
                }
            }
            ExprKind::MethodCall {
                base,
                args,
                optional,
                ..
            } => {
                self.lint_send(expr)?;
                work.push(|| Frame::Method {
                    expr,
                    base: *base,
                    args,
                    optional: *optional,
                })?;
                let usage = if self.receiver_borrows(expr)? {
                    if self.receiver_mutates(expr)? {
                        self.check_comparison_mutation(*base)?;
                    }
                    Use::Place
                } else if self.receiver_reads(expr)? {
                    if self.read_loan(*base)? {
                        work.push(|| Frame::ReadLoan(*base))?;
                    }
                    Use::Borrow
                } else {
                    Use::Value
                };
                work.push(|| Frame::Expr(*base, usage))?;
            }
            ExprKind::Call { callee, args, .. } => {
                self.lint_send(expr)?;
                work.push(|| Frame::Flow(Flow::Normal))?;
                work.push(|| Frame::Writebacks(expr))?;
                work.push(|| Frame::Discard(*callee, span))?;
                work.push(|| Frame::Arguments(expr, args))?;
                work.push(|| Frame::Expr(*callee, Use::Borrow))?;
            }
            ExprKind::Index { base, index } => {
                let linear = self.linear_ty(expr)?.is_some();
                self.budget.lookup(4)?;
                let consuming = linear
                    && matches!(
                        self.tables.index_kind.get(&expr),
                        Some(crate::check::IndexKind::ListSlice)
                    );
                if linear && !consuming {
                    self.report_fixit(
                        "linear-element-copy",
                        span,
                        "indexing would copy a linear element",
                        "consume it with `pop`, `remove`, or linear iteration",
                    )?;
                }
                work.push(|| Frame::Flow(Flow::Normal))?;
                if !consuming {
                    work.push(|| Frame::Discard(*base, span))?;
                }
                work.push(|| Frame::Consume(*index))?;
                work.push(|| Frame::Expr(*index, Use::Value))?;
                let base_use = match (consuming, as_place) {
                    (true, _) => Use::Value,
                    (false, true) => Use::Place,
                    (false, false) => Use::Borrow,
                };
                work.push(|| Frame::Expr(*base, base_use))?;
            }
            ExprKind::Range { start, end, .. } => work.aggregate(&[*start, *end])?,
            ExprKind::Unary { operand, .. } => {
                work.push(|| Frame::Consume(*operand))?;
                work.push(|| Frame::Expr(*operand, Use::Value))?;
            }
            ExprKind::Binary { op, lhs, rhs } => {
                if op.is_comparison() {
                    work.push(|| Frame::Flow(Flow::Normal))?;
                    work.push(|| Frame::Discard(*rhs, span))?;
                    work.push(|| Frame::Discard(*lhs, span))?;
                    work.push(|| Frame::EndComparisonLoan)?;
                    work.push(|| Frame::Expr(*rhs, Use::Borrow))?;
                    work.push(|| Frame::ComparisonLoan(*lhs))?;
                    work.push(|| Frame::Expr(*lhs, Use::Borrow))?;
                } else {
                    work.push(|| Frame::Flow(Flow::Normal))?;
                    work.push(|| Frame::Consume(*rhs))?;
                    work.push(|| Frame::Consume(*lhs))?;
                    if matches!(op, ast::BinOp::And | ast::BinOp::Or | ast::BinOp::OrElse) {
                        work.push(|| Frame::Maybe(*rhs, Use::Value))?;
                    } else {
                        work.push(|| Frame::Expr(*rhs, Use::Value))?;
                    }
                    work.push(|| Frame::Expr(*lhs, Use::Value))?;
                }
            }
            ExprKind::Chain { operands, .. } => {
                work.push(|| Frame::Flow(Flow::Normal))?;
                for operand in operands.iter().rev() {
                    self.budget.work(1)?;
                    work.push(|| Frame::Discard(*operand, span))?;
                }
                for (index, operand) in operands.iter().enumerate().skip(1).rev() {
                    self.budget.work(1)?;
                    work.push(|| Frame::EndComparisonLoan)?;
                    if index == 1 {
                        work.push(|| Frame::Expr(*operand, Use::Borrow))?;
                    } else {
                        work.push(|| Frame::Maybe(*operand, Use::Borrow))?;
                    }
                    work.push(|| Frame::ComparisonLoan(operands[index - 1]))?;
                }
                work.push(|| Frame::Expr(operands[0], Use::Borrow))?;
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                work.push(|| Frame::IfThen {
                    then_branch: *then_branch,
                    else_branch: *else_branch,
                })?;
                work.push(|| Frame::Expr(*cond, Use::Value))?;
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => {
                self.destructuring =
                    self.destructures_close_argument(*scrutinee, arms.iter().map(|arm| arm.pat))?;
                work.push(|| Frame::Match(arms))?;
                work.push(|| Frame::Consume(*scrutinee))?;
                work.push(|| Frame::Expr(*scrutinee, Use::Value))?;
            }
            ExprKind::Block(block) => {
                self.open_block()?;
                work.flow = Flow::Normal;
                work.push(|| {
                    Frame::BlockNext(BlockState {
                        span,
                        stmts: &block.stmts,
                        next: 0,
                        tail: block.tail,
                    })
                })?;
            }
            ExprKind::Closure { params, body, .. } => {
                if !published_closure_body(self.budget, self.tables, expr)? {
                    work.flow = Flow::Normal;
                    return Ok(());
                }
                let spawned = std::mem::replace(&mut self.in_spawn, false);
                self.budget.lookup(4)?;
                let captures = &self.tables.closures[&expr].captures;
                self.budget.lookup(4)?;
                let base = self
                    .tables
                    .bodies
                    .get(&expr)
                    .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?
                    .slots;
                for (index, source) in captures.iter().enumerate() {
                    self.budget.work(1)?;
                    let slot = match *source {
                        crate::check::CaptureSource::Local(slot) => Some(slot),
                        crate::check::CaptureSource::Capture(outer) => {
                            self.entry_slot(outer)?.map(|(slot, _)| slot)
                        }
                    };
                    let Some(slot) = slot else {
                        continue;
                    };
                    if !self.state.contains(self.budget, slot)? {
                        continue;
                    }
                    if !spawned {
                        self.report_fixit(
                            "resource-captured",
                            span,
                            "a closure cannot capture a linear value",
                            "pass it in as an argument instead, so the move is written down",
                        )?;
                        continue;
                    }
                    let capture = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
                    let Some((_, ty)) =
                        self.temps.entry_capture(self.budget, expr, base, capture)?
                    else {
                        return Err(self.budget.stop_error(CompilerError::Invalidated));
                    };
                    if crate::check::traits::holds_from_in(
                        self.budget,
                        self.world,
                        self.module,
                        ty,
                        crate::check::traits::Trait::Transfer,
                        &self.tables.bodies[&expr].param_bounds,
                    )? {
                        self.take_path(slot, Path::new(self.budget)?, span, false)?;
                    } else {
                        self.report_task_bound(expr, span, ty)?;
                    }
                }
                let state = State::new(self.budget)?;
                let block_starts = owned_vec(self.budget)?;
                let block_slots = owned_vec(self.budget)?;
                let loop_floors = owned_vec(self.budget)?;
                let break_states = owned_vec(self.budget)?;
                let comparison_loans = owned_vec(self.budget)?;
                let read_loans = owned_vec(self.budget)?;
                let outer = ClosureState {
                    comparison_loans: std::mem::replace(
                        &mut self.comparison_loans,
                        comparison_loans,
                    ),
                    comparison_loan_capacity: std::mem::replace(
                        &mut self.comparison_loan_capacity,
                        0,
                    ),
                    read_loans: std::mem::replace(&mut self.read_loans, read_loans),
                    read_loan_capacity: std::mem::replace(&mut self.read_loan_capacity, 0),
                    state: std::mem::replace(&mut self.state, state),
                    block_starts: std::mem::replace(&mut self.block_starts, block_starts),
                    block_start_capacity: std::mem::replace(&mut self.block_start_capacity, 0),
                    block_slots: std::mem::replace(&mut self.block_slots, block_slots),
                    block_slot_capacity: std::mem::replace(&mut self.block_slot_capacity, 0),
                    loop_floors: std::mem::replace(&mut self.loop_floors, loop_floors),
                    loop_floor_capacity: std::mem::replace(&mut self.loop_floor_capacity, 0),
                    break_states: std::mem::replace(&mut self.break_states, break_states),
                    break_state_capacity: std::mem::replace(&mut self.break_state_capacity, 0),
                    closing: self.closing.take(),
                    spawned: std::mem::replace(&mut self.spawned, spawned.then_some((expr, base))),
                    body: std::mem::replace(&mut self.body, self.ast.expr(*body).span),
                };
                self.open_block()?;
                for param in params {
                    self.budget.work(1)?;
                    self.bind_pattern(param.pattern)?;
                    self.discard_pattern(param.pattern, self.ast.pat(param.pattern).span)?;
                }
                if spawned {
                    for (index, _) in captures.iter().enumerate() {
                        self.budget.work(1)?;
                        let capture =
                            u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
                        if let Some((slot, ty)) = self.entry_slot(capture)? {
                            self.declare(slot, span, ty)?;
                        }
                    }
                }
                work.push(|| Frame::Closure { body: *body, outer })?;
                work.push(|| Frame::Expr(*body, Use::Value))?;
            }
            kind @ (ExprKind::Break | ExprKind::Continue) => {
                let floors = self.loop_floors.last().copied().unwrap_or((0, 0));
                if matches!(kind, ExprKind::Break) {
                    self.record_drops(span, floors.0)?;
                    let state = self.state.copy_in(self.budget)?;
                    if let Some(states) = self.break_states.last_mut() {
                        states.push(self.budget, state)?;
                    }
                    work.flow = Flow::Break;
                } else {
                    self.record_drops(span, floors.1)?;
                    work.flow = Flow::Continue;
                }
            }
            ExprKind::Return(value) => {
                work.push(|| Frame::Flow(Flow::Return))?;
                work.push(|| Frame::Drops(span))?;
                if let Some(value) = value {
                    work.push(|| Frame::Consume(*value))?;
                    work.push(|| Frame::Expr(*value, Use::Value))?;
                }
            }
            ExprKind::Try(inner) => {
                work.push(|| Frame::Flow(Flow::Normal))?;
                work.push(|| Frame::Drops(span))?;
                work.push(|| Frame::Consume(*inner))?;
                work.push(|| Frame::Expr(*inner, Use::Value))?;
            }
            ExprKind::Spawn(thunk) => {
                let outer = std::mem::replace(&mut self.in_spawn, true);
                work.push(|| Frame::Spawn(outer))?;
                work.push(|| Frame::Expr(*thunk, Use::Walk))?;
            }
            ExprKind::Scope { body, .. } => {
                let drops = self.live_drops(&[])?;
                self.pre_call_drops.set(self.budget, expr, drops)?;
                work.push(|| Frame::Consume(*body))?;
                work.push(|| Frame::Expr(*body, Use::Value))?;
            }
            ExprKind::List(items) | ExprKind::Tuple(items) => work.aggregate(items)?,
            ExprKind::MapLit(pairs) => {
                work.push(|| Frame::Flow(Flow::Normal))?;
                for (key, value) in pairs.iter().rev() {
                    self.budget.work(1)?;
                    work.push(|| Frame::Consume(*value))?;
                    work.push(|| Frame::Consume(*key))?;
                }
                for (key, value) in pairs.iter().rev() {
                    self.budget.work(1)?;
                    work.push(|| Frame::Expr(*value, Use::Value))?;
                    work.push(|| Frame::Expr(*key, Use::Value))?;
                }
            }
        }
        Ok(())
    }
}
