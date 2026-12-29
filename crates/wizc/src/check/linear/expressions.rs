use crate::ast::{self, ExprKind};
use crate::check::NameRes;
use crate::compiler_control::CompilerError;
use wizir::ids::{ExprId, Site};
use wizir::span::Span;

use super::calls::ReceiverPassing;
use super::driver::{BlockState, ClosureState, Frame, Use, Work};
use super::storage::{Ownership, Path, Result, State};
use super::{Flow, PlaceRoot, Walk, is_published_closure_body, owned_vec};

impl<'budget> Walk<'budget> {
    pub(super) fn start_expr(
        &mut self,
        expr: ExprId,
        usage: Use,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        let span = self.expr_span(expr)?;
        let as_place = matches!(usage, Use::Place);
        if let Some((slot, path)) = self.linear_place(expr)? {
            return self.take_or_read_place(expr, usage, slot, path, span);
        }
        work.push(|| {
            Frame::AfterExpr(
                expr,
                matches!(usage, Use::Value | Use::Borrow | Use::Retire),
            )
        })?;
        match self.expr_kind(expr)? {
            ExprKind::Missing(children) => {
                for &child in children.iter().rev() {
                    self.budget.work(1)?;
                    work.push(|| Frame::Expr(child, Use::Walk))?;
                }
            }
            ExprKind::Hole
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Name(_) => {}
            ExprKind::Str(parts) => self.start_string(parts, work)?,
            ExprKind::Field { base, .. } => self.start_field(expr, *base, span, as_place, work)?,
            ExprKind::MethodCall {
                base,
                name,
                args,
                optional,
                ..
            } => self.start_method_call(expr, *base, name.span, args, *optional, work)?,
            ExprKind::Call { callee, args, .. } => {
                self.start_call(expr, *callee, args, work)?;
            }
            ExprKind::Index { base, index } => {
                self.start_index(expr, *base, *index, span, as_place, work)?;
            }
            ExprKind::Range { start, end, .. } => work.aggregate(&[*start, *end])?,
            ExprKind::Unary { operand, .. } => {
                work.consumed(*operand)?;
            }
            ExprKind::Binary { op, lhs, rhs } => start_binary(expr, *op, *lhs, *rhs, work)?,
            ExprKind::Chain { operands, .. } => self.start_chain(expr, operands, work)?,
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                work.push(|| Frame::IfThen {
                    then_branch: *then_branch,
                    else_branch: *else_branch,
                })?;
                work.push(|| Frame::Expr(*condition, Use::Value))?;
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => {
                let usage = self.destructuring_use(*scrutinee, arms.iter().map(|arm| arm.pat))?;
                if matches!(usage, Use::Retire) {
                    self.retiring = self.linear_temp(*scrutinee)?;
                }
                work.push(|| Frame::Match(*scrutinee, arms))?;
                work.push(|| Frame::Expr(*scrutinee, usage))?;
            }
            ExprKind::Block(block) => self.start_block(expr, block, work)?,
            ExprKind::Closure { params, body, .. } => {
                self.start_closure(expr, params, *body, span, work)?;
            }
            ExprKind::Break => self.start_loop_exit(expr, true, work)?,
            ExprKind::Continue => self.start_loop_exit(expr, false, work)?,
            ExprKind::Return(value) => start_return(expr, *value, work)?,
            ExprKind::Try(inner) => {
                work.push(|| Frame::Drops(Site::Expr(expr)))?;
                work.consumed(*inner)?;
            }
            ExprKind::Spawn(thunk) => {
                let outer = std::mem::replace(&mut self.in_spawn, true);
                let restarted = self.in_restart;
                work.push(|| Frame::Spawn(outer, restarted))?;
                work.push(|| Frame::Expr(*thunk, Use::Walk))?;
            }
            ExprKind::Supervise { policy, thunk } => {
                let drops = self.live_drops(&[])?;
                self.pre_call_drops.set(self.budget, expr, drops)?;
                work.push(|| Frame::SuperviseBody(*thunk, policy.is_some()))?;
                if let Some(policy) = policy {
                    work.consumed(*policy)?;
                }
            }
            ExprKind::Scope { body, .. } => {
                let drops = self.live_drops(&[])?;
                self.pre_call_drops.set(self.budget, expr, drops)?;
                work.consumed(*body)?;
            }
            ExprKind::List(items) | ExprKind::Tuple(items) => work.aggregate(items)?,
            ExprKind::MapLit(pairs) => self.start_map_literal(pairs, work)?,
        }
        Ok(())
    }

    fn take_or_read_place(
        &mut self,
        expr: ExprId,
        usage: Use,
        slot: u32,
        path: Path,
        span: Span,
    ) -> Result<()> {
        let as_place = matches!(usage, Use::Place);
        if matches!(usage, Use::Value | Use::Retire) {
            self.take_path(
                slot,
                path,
                span,
                self.has_resource_ancestor(expr)?,
                matches!(usage, Use::Retire),
            )?;
        } else {
            if !as_place {
                self.read_path(slot, path.as_slice(), span)?;
            }
            path.finish(self.budget)?;
        }
        self.record_unwind(Site::Expr(expr))?;
        if matches!(usage, Use::Value | Use::Retire) {
            self.own_result(expr, Flow::Normal)?;
        }
        Ok(())
    }

    fn start_string(&mut self, parts: &[ast::StrPart], work: &mut Work<'budget>) -> Result<()> {
        for part in parts.iter().rev() {
            self.budget.work(1)?;
            if let ast::StrPart::Hole { expr, .. } = part {
                work.consumed(*expr)?;
            }
        }
        Ok(())
    }

    fn start_field(
        &mut self,
        expr: ExprId,
        base: ExprId,
        span: Span,
        as_place: bool,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        let place = self.place(expr)?;
        let linear = self.linear_ty(expr)?.is_some();
        work.push(|| Frame::Discard(base, Site::Expr(expr)))?;
        match place {
            Some((PlaceRoot::Local(slot), path)) => {
                if !as_place {
                    self.read_path(slot, path.as_slice(), span)?;
                }
                return path.finish(self.budget);
            }
            Some((PlaceRoot::Capture, path)) => path.finish(self.budget)?,
            None if linear && !as_place => self.report_fixit(
                "linear-element-copy",
                span,
                "this field access cannot transfer its linear result out of the containing value",
                "bind the containing value, then move a direct field, or decompose it with a pattern",
            )?,
            None => {}
        }
        work.push(|| Frame::Expr(base, if as_place { Use::Place } else { Use::Borrow }))
    }

    fn start_method_call(
        &mut self,
        expr: ExprId,
        base: ExprId,
        name: Span,
        args: &'budget [ast::Arg],
        optional: bool,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        self.check_transfer_args(expr)?;
        self.lint_send(expr)?;
        work.push(|| Frame::Method {
            expr,
            base,
            args,
            optional,
        })?;
        let usage = match self.receiver_passing(expr)? {
            ReceiverPassing::CallableField => {
                work.push(|| Frame::CallableField {
                    expr,
                    base,
                    name,
                    optional,
                })?;
                self.callable_receiver_use(base)?
            }
            ReceiverPassing::Inout => {
                if self.receiver_mutates(expr)? {
                    self.check_mutation(base)?;
                }
                Use::Place
            }
            ReceiverPassing::Value if self.receiver_reads(expr)? => {
                if self.is_read_loan(base)? {
                    work.push(|| Frame::ReadLoan(base))?;
                }
                Use::Borrow
            }
            ReceiverPassing::Value => Use::Value,
        };
        work.push(|| Frame::Expr(base, usage))?;
        Ok(())
    }

    pub(super) fn read_callable_field(
        &mut self,
        expr: ExprId,
        base: ExprId,
        name: Span,
        optional: bool,
    ) -> Result<()> {
        let mut whole = optional;
        let mut target = base;
        let (root, mut path) = loop {
            if let Some(found) = self.place(target)? {
                break found;
            }
            target = match self.expr_kind(target)? {
                ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => *base,
                _ => return Ok(()),
            };
            whole = true;
        };
        if let PlaceRoot::Local(slot) = root {
            self.budget.lookup(4)?;
            if !whole && let Some(field) = self.tables.field_resolutions.get(&expr) {
                path.push(self.budget, *field)?;
            }
            let callee = Span::new(self.expr_span(expr)?.start, name.end);
            self.read_path(slot, path.as_slice(), callee)?;
        }
        path.finish(self.budget)
    }

    fn callable_receiver_use(&self, mut receiver: ExprId) -> Result<Use> {
        loop {
            match self.expr_kind(receiver)? {
                ExprKind::Field {
                    base,
                    optional: false,
                    ..
                }
                | ExprKind::Index { base, .. } => {
                    receiver = *base;
                }
                ExprKind::Name(_) => {
                    self.budget.lookup(4)?;
                    return Ok(match self.tables.name_resolutions.get(&receiver) {
                        Some(NameRes::Local(_) | NameRes::Capture(_)) => Use::Place,
                        _ => Use::Borrow,
                    });
                }
                _ => return Ok(Use::Borrow),
            }
        }
    }

    fn start_call(
        &mut self,
        expr: ExprId,
        callee: ExprId,
        args: &'budget [ast::Arg],
        work: &mut Work<'budget>,
    ) -> Result<()> {
        self.check_transfer_args(expr)?;
        self.lint_send(expr)?;
        work.push(|| Frame::Writebacks(expr))?;
        work.push(|| Frame::Discard(callee, Site::Expr(expr)))?;
        work.push(|| Frame::Arguments(expr, args))?;
        work.push(|| Frame::Expr(callee, Use::Borrow))
    }

    fn start_index(
        &mut self,
        expr: ExprId,
        base: ExprId,
        index: ExprId,
        span: Span,
        as_place: bool,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        let linear = self.linear_ty(expr)?.is_some();
        self.budget.lookup(4)?;
        let slice = matches!(
            self.tables.index_kind.get(&expr),
            Some(crate::check::IndexKind::ListSlice)
        );
        if linear && slice {
            self.report_fixit(
                "linear-slice",
                span,
                "a slice shares its list's storage, and these elements may be linear, so they cannot be shared",
                "take them with `pop` or `remove`, or iterate the list by value",
            )?;
        } else if linear && !as_place {
            self.report_fixit(
                "linear-element-copy",
                span,
                "indexing would copy a linear element",
                "consume it with `pop`, `remove`, or linear iteration",
            )?;
        }
        work.push(|| Frame::Discard(base, Site::Expr(expr)))?;
        work.consumed(index)?;
        let base_use = if as_place { Use::Place } else { Use::Borrow };
        work.push(|| Frame::Expr(base, base_use))?;
        Ok(())
    }

    fn start_chain(
        &mut self,
        expr: ExprId,
        operands: &[ExprId],
        work: &mut Work<'budget>,
    ) -> Result<()> {
        for operand in operands.iter().rev() {
            self.budget.work(1)?;
            work.push(|| Frame::Discard(*operand, Site::Expr(expr)))?;
        }
        for (index, operand) in operands.iter().enumerate().skip(1).rev() {
            self.budget.work(1)?;
            if index == 1 {
                work.push(|| Frame::Expr(*operand, Use::Borrow))?;
            } else {
                work.push(|| Frame::Maybe(*operand, Use::Borrow))?;
            }
        }
        work.push(|| Frame::Expr(operands[0], Use::Borrow))?;
        Ok(())
    }

    fn start_block(
        &mut self,
        expr: ExprId,
        block: &'budget ast::Block,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        self.open_block()?;
        work.push(|| {
            Frame::BlockNext(BlockState {
                block: expr,
                statements: &block.statements,
                next: 0,
                tail: block.tail,
            })
        })?;
        Ok(())
    }

    fn start_closure(
        &mut self,
        expr: ExprId,
        params: &'budget [ast::ClosureParam],
        body: ExprId,
        span: Span,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        if !is_published_closure_body(self.budget, self.tables, expr)? {
            return Ok(());
        }
        let spawned = std::mem::replace(&mut self.in_spawn, false);
        let restarted = std::mem::replace(&mut self.in_restart, false);
        self.budget.lookup(4)?;
        let captures = &self.tables.closures[&expr].captures;
        self.budget.lookup(4)?;
        let base = self
            .tables
            .bodies
            .get(&expr)
            .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?
            .slots;
        self.move_closure_captures(expr, captures, base, (spawned, restarted), span)?;
        if spawned {
            self.refuse_bare_capabilities(expr, self.supervised == Some(expr))?;
        }
        let outer = self.enter_closure_state(expr, base, spawned)?;
        self.open_block()?;
        for param in params {
            self.budget.work(1)?;
            self.bind_pattern(param.pat)?;
            self.discard_pattern(param.pat, Site::Pat(param.pat))?;
        }
        if spawned {
            for (index, _) in captures.iter().enumerate() {
                self.budget.work(1)?;
                let capture = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
                if let Some((slot, ty)) = self.entry_slot(capture)? {
                    self.declare_temp(slot, span, ty)?;
                }
            }
        }
        let flow = std::mem::replace(&mut work.flow, Flow::Normal);
        work.push(|| Frame::Closure {
            body,
            outer: Box::new(outer),
            flow,
        })?;
        work.push(|| Frame::Expr(body, Use::Value))?;
        Ok(())
    }

    fn start_loop_exit(
        &mut self,
        expr: ExprId,
        breaks: bool,
        work: &mut Work<'budget>,
    ) -> Result<()> {
        let floors = self.loop_floors.last().copied().unwrap_or((0, 0));
        self.record_drops(Site::Expr(expr), if breaks { floors.0 } else { floors.1 })?;
        if !self.loop_exits.is_empty() {
            let state = self.state.copy_in(self.budget)?;
            let exits = self.loop_exits.last_mut().expect("an enclosing loop");
            let states = if breaks {
                &mut exits.breaks
            } else {
                &mut exits.continues
            };
            states.push(self.budget, state)?;
        }
        work.flow = Flow::Diverged;
        Ok(())
    }

    fn start_map_literal(
        &mut self,
        pairs: &[(ExprId, ExprId)],
        work: &mut Work<'budget>,
    ) -> Result<()> {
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
        Ok(())
    }

    fn move_closure_captures(
        &mut self,
        expr: ExprId,
        captures: &[crate::check::CaptureSource],
        base: u32,
        (spawned, restarted): (bool, bool),
        span: Span,
    ) -> Result<()> {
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
            if self
                .state
                .get(self.budget, slot)?
                .is_none_or(|status| matches!(status.ownership, Ownership::Held))
            {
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
            if restarted {
                self.report_fixit(
                    "restart-needs-copy-captures",
                    span,
                    "a restarted body runs again, so it cannot take a linear value",
                    "drop the `restart` policy, or pass the value in on each run",
                )?;
                continue;
            }
            let capture = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
            let Some((_, ty)) = self.entry_capture(expr, base, capture)? else {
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
                self.take_path(slot, Path::new(self.budget)?, span, false, false)?;
            } else {
                self.report_task_bound(expr, span, ty)?;
            }
        }
        Ok(())
    }

    fn enter_closure_state(
        &mut self,
        expr: ExprId,
        base: u32,
        spawned: bool,
    ) -> Result<ClosureState<'budget>> {
        let state = State::new(self.budget)?;
        let block_starts = owned_vec(self.budget)?;
        let block_slots = owned_vec(self.budget)?;
        let loop_floors = owned_vec(self.budget)?;
        let loop_exits = owned_vec(self.budget)?;
        let restores = owned_vec(self.budget)?;
        let read_loans = owned_vec(self.budget)?;
        Ok(ClosureState {
            read_loans: std::mem::replace(&mut self.read_loans, read_loans),
            read_loan_capacity: std::mem::replace(&mut self.read_loan_capacity, 0),
            state: std::mem::replace(&mut self.state, state),
            block_starts: std::mem::replace(&mut self.block_starts, block_starts),
            block_start_capacity: std::mem::replace(&mut self.block_start_capacity, 0),
            block_slots: std::mem::replace(&mut self.block_slots, block_slots),
            block_slot_capacity: std::mem::replace(&mut self.block_slot_capacity, 0),
            loop_floors: std::mem::replace(&mut self.loop_floors, loop_floors),
            loop_floor_capacity: std::mem::replace(&mut self.loop_floor_capacity, 0),
            loop_exits: std::mem::replace(&mut self.loop_exits, loop_exits),
            loop_exit_capacity: std::mem::replace(&mut self.loop_exit_capacity, 0),
            open_loops: std::mem::replace(&mut self.open_loops, 0),
            restores: std::mem::replace(&mut self.restores, restores),
            restore_capacity: std::mem::replace(&mut self.restore_capacity, 0),
            closing: self.closing.take(),
            spawned: std::mem::replace(&mut self.spawned, spawned.then_some((expr, base))),
            owner: std::mem::replace(&mut self.owner, expr),
        })
    }
}

fn start_binary(
    expr: ExprId,
    op: wizir::expr::BinOp,
    lhs: ExprId,
    rhs: ExprId,
    work: &mut Work<'_>,
) -> Result<()> {
    if op.is_comparison() {
        work.push(|| Frame::Discard(rhs, Site::Expr(expr)))?;
        work.push(|| Frame::Discard(lhs, Site::Expr(expr)))?;
        work.push(|| Frame::Expr(rhs, Use::Borrow))?;
        work.push(|| Frame::Expr(lhs, Use::Borrow))?;
    } else if matches!(
        op,
        wizir::expr::BinOp::And | wizir::expr::BinOp::Or | wizir::expr::BinOp::OrElse
    ) {
        work.push(|| Frame::Consume(rhs))?;
        work.push(|| Frame::Maybe(rhs, Use::Value))?;
        work.push(|| Frame::Consume(lhs))?;
        work.push(|| Frame::Expr(lhs, Use::Value))?;
    } else {
        work.push(|| Frame::Consume(rhs))?;
        work.push(|| Frame::Consume(lhs))?;
        work.push(|| Frame::Expr(rhs, Use::Value))?;
        work.push(|| Frame::Expr(lhs, Use::Value))?;
    }
    Ok(())
}

fn start_return(expr: ExprId, value: Option<ExprId>, work: &mut Work<'_>) -> Result<()> {
    work.push(|| Frame::Flow(Flow::Diverged))?;
    work.push(|| Frame::Drops(Site::Expr(expr)))?;
    if let Some(value) = value {
        work.consumed(value)?;
    }
    Ok(())
}
