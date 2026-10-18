use super::driver::{Frame, Traversal};
use super::*;
use crate::check::types::with_display_in;
use crate::check::{CallTarget, PatRes};

#[derive(Clone, Copy)]
enum Item<'x> {
    Stmt(&'x ast::Stmt),
    Tail(ExprId),
}

impl<'a> Checker<'a, '_> {
    /// A value left in a channel is closed by whichever task drops the
    /// channel's last handle, so a send whose payload cleanup exercises
    /// authority is a cleanup site no single task owns.
    pub(super) fn record_sent(
        &mut self,
        operation: Site,
        payload: Ty,
        channel: ValueId,
        work: &mut Traversal<'a>,
    ) -> Result<(), CompilerError> {
        let Some(mut facts) = work.state.facts else {
            return Ok(());
        };
        let leaves = self.cleanup_leaves(payload, &[])?;
        let mut effectful = None;
        for index in 0..leaves.len {
            self.budget.work(1)?;
            let leaf = self.workspace.cleanup_leaf(leaves, index);
            if leaf.imprecise {
                continue;
            }
            self.read_summary(leaf.close)?;
            if !self.effects.fns[leaf.close.0 as usize].is_authority_free_in(self.budget)? {
                effectful = Some(leaf.close);
                break;
            }
        }
        let Some(close) = effectful else {
            return Ok(());
        };
        let (direct, _) = self.workspace.value_direct(self.budget, channel)?;
        for index in 0..direct.len {
            self.budget.work(1)?;
            let fact = RetirementFact::Sent {
                channel: self.workspace.direct_channel(direct, index),
                close,
                operation,
            };
            self.workspace
                .fact_retirement(self.budget, &mut facts, fact)?;
        }
        work.state.facts = Some(facts);
        Ok(())
    }

    /// A task handle dropped unjoined leaves its result to whichever of the
    /// task and the dropper finishes last. Whether the result's cleanup uses
    /// authority; one that uses none is charged to the dropper as usual.
    pub(super) fn record_abandoned(
        &mut self,
        operation: Site,
        close: FnId,
        cancelled: bool,
        work: &mut Traversal<'a>,
    ) -> Result<bool, CompilerError> {
        self.read_summary(close)?;
        if self.effects.fns[close.0 as usize].is_authority_free_in(self.budget)? {
            return Ok(false);
        }
        if let Some(mut facts) = work.state.facts {
            self.workspace.fact_retirement(
                self.budget,
                &mut facts,
                RetirementFact::Abandoned {
                    close,
                    operation,
                    cancelled,
                },
            )?;
            work.state.facts = Some(facts);
        }
        Ok(true)
    }

    /// Defers the drain check of a `while let Some(v) = ch.receive()` loop
    /// the scope reaches on every normal completion.
    pub(super) fn enter_drain_loop(
        &mut self,
        expr: ExprId,
        work: &mut Traversal<'a>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let Some(facts) = work.state.facts else {
            return Ok(());
        };
        if facts.module != module {
            return Ok(());
        }
        let ExprKind::Match {
            scrutinee, arms, ..
        } = &self.ast(module).expr(expr).kind
        else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        let Some(first) = arms.first() else {
            return Ok(());
        };
        let (scrutinee, pat, body) = (*scrutinee, first.pat, first.body);
        let Some(receiver) = self.received_channel(module, scrutinee)? else {
            return Ok(());
        };
        if !self.binds_every_some(module, pat)? || self.leaves_early(module, body, false)? {
            return Ok(());
        }
        if self.reached_unconditionally(module, facts.body, expr)? {
            work.defer(self.budget, Frame::DrainDone { receiver })?;
        }
        Ok(())
    }

    /// The loop ended on `None`, so the channel it read is closed and empty,
    /// provided the name it read still holds exactly that channel.
    pub(super) fn finish_drain(
        &mut self,
        receiver: ExprId,
        work: &mut Traversal<'a>,
    ) -> Result<(), CompilerError> {
        let Some(mut facts) = work.state.facts else {
            return Ok(());
        };
        let value = self.name_value(work.module, receiver, work.env)?;
        let (direct, unknown) = self.workspace.value_direct(self.budget, value)?;
        if unknown || direct.len != 1 {
            return self.budget.poll();
        }
        let channel = self.workspace.direct_channel(direct, 0);
        self.workspace.fact_retirement(
            self.budget,
            &mut facts,
            RetirementFact::Drained(channel),
        )?;
        work.state.facts = Some(facts);
        Ok(())
    }

    fn received_channel(
        &self,
        module: ModuleId,
        call: ExprId,
    ) -> Result<Option<ExprId>, CompilerError> {
        self.budget.lookup(4)?;
        let Some(CallTarget::Builtin(id)) = self
            .tables(module)
            .call_res
            .get(&call)
            .map(|resolved| resolved.target)
        else {
            return Ok(None);
        };
        if self.world.builtin(id).kind != world::Builtin::ChanReceive {
            return Ok(None);
        }
        let receiver = self.call_ends(module, call).1;
        let Some(channel) = self.resolved_arg_expr(module, call, 0, receiver)? else {
            return Ok(None);
        };
        Ok(matches!(self.ast(module).expr(channel).kind, ExprKind::Name(_)).then_some(channel))
    }

    /// `Some(v)` or `Some(_)`: the arm every `Some` takes, so the loop ends
    /// only on `None`.
    fn binds_every_some(&self, module: ModuleId, pat: PatId) -> Result<bool, CompilerError> {
        self.budget.lookup(4)?;
        let Some(PatRes::Variant {
            enm,
            variant,
            fields,
        }) = self.tables(module).pat_res.get(&pat)
        else {
            return Ok(false);
        };
        let Projection::Variant(some) = self.option_variant("Some")? else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        if *enm != self.world.option || *variant != some {
            return Ok(false);
        }
        let [(_, inner)] = fields.as_slice() else {
            return Ok(false);
        };
        if matches!(self.ast(module).pat(*inner).kind, ast::PatKind::Wildcard(_)) {
            return Ok(true);
        }
        self.budget.lookup(4)?;
        Ok(matches!(
            self.tables(module).pat_res.get(inner),
            Some(PatRes::Binding(_))
        ))
    }

    /// Whether `expr` holds a `return`, `try` or `break`, or a `continue`
    /// when `continues` is set: a way out before the code after it.
    fn leaves_early(
        &self,
        module: ModuleId,
        expr: ExprId,
        continues: bool,
    ) -> Result<bool, CompilerError> {
        let mut pending = Stack::new(self.budget)?;
        let result = (|| {
            pending.push(self.budget, expr)?;
            while let Some(next) = pending.pop(self.budget)? {
                match self.ast(module).expr(next).kind {
                    ExprKind::Return(_) | ExprKind::Try(_) | ExprKind::Break => return Ok(true),
                    ExprKind::Continue if continues => return Ok(true),
                    _ => {}
                }
                for child in self.ast(module).expression_children_in(self.budget, next)? {
                    pending.push(self.budget, child)?;
                }
            }
            Ok(false)
        })();
        pending.finish(self.budget, result)
    }

    fn stmt_leaves_early(&self, module: ModuleId, stmt: &ast::Stmt) -> Result<bool, CompilerError> {
        for child in stmt.expression_children_in(self.budget)? {
            if self.leaves_early(module, child, true)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether the loop whose body is `target` is a statement of `body`, or
    /// of a block, scope or spawned block written as a statement there, with
    /// no way out before it.
    fn reached_unconditionally(
        &self,
        module: ModuleId,
        body: ExprId,
        target: ExprId,
    ) -> Result<bool, CompilerError> {
        let mut blocks = Stack::new(self.budget)?;
        let result = (|| {
            blocks.push(self.budget, (body, 0usize))?;
            let mut resumed = false;
            while let Some((block, index)) = blocks.pop(self.budget)? {
                self.budget.work(1)?;
                let ExprKind::Block(content) = &self.ast(module).expr(block).kind else {
                    return Ok(false);
                };
                let item = match content.stmts.get(index) {
                    Some(stmt) => Some(Item::Stmt(stmt)),
                    None if index == content.stmts.len() => content.tail.map(Item::Tail),
                    None => None,
                };
                let Some(item) = item else {
                    resumed = true;
                    continue;
                };
                if !std::mem::take(&mut resumed) {
                    if let Item::Stmt(stmt) = item
                        && self.is_loop_of(module, stmt, target)
                    {
                        return Ok(true);
                    }
                    if let Some(inner) = self.item_block(module, item) {
                        blocks.push(self.budget, (block, index))?;
                        blocks.push(self.budget, (inner, 0))?;
                        continue;
                    }
                }
                let early = match item {
                    Item::Stmt(stmt) => self.stmt_leaves_early(module, stmt)?,
                    Item::Tail(tail) => self.leaves_early(module, tail, true)?,
                };
                if early {
                    return Ok(false);
                }
                let next = index
                    .checked_add(1)
                    .ok_or_else(|| self.budget.overflow_error())?;
                blocks.push(self.budget, (block, next))?;
            }
            Ok(false)
        })();
        blocks.finish(self.budget, result)
    }

    fn is_loop_of(&self, module: ModuleId, stmt: &ast::Stmt, target: ExprId) -> bool {
        let StmtKind::Loop(ast::LoopKind::Infinite { body }) = &stmt.kind else {
            return false;
        };
        matches!(
            &self.ast(module).expr(*body).kind,
            ExprKind::Block(block) if block.stmts.is_empty() && block.tail == Some(target)
        )
    }

    fn item_block(&self, module: ModuleId, item: Item<'_>) -> Option<ExprId> {
        let expr = match item {
            Item::Stmt(stmt) => match &stmt.kind {
                StmtKind::Expr(expr) | StmtKind::Let { value: expr, .. } => *expr,
                _ => return None,
            },
            Item::Tail(expr) => expr,
        };
        let ast = self.ast(module);
        let inner = match &ast.expr(expr).kind {
            ExprKind::Block(_) => expr,
            ExprKind::Scope { body, .. } => *body,
            ExprKind::Spawn(thunk) => match &ast.expr(*thunk).kind {
                ExprKind::Closure { body, .. } => *body,
                _ => return None,
            },
            _ => return None,
        };
        matches!(ast.expr(inner).kind, ExprKind::Block(_)).then_some(inner)
    }

    pub(super) fn report_retirements(&mut self, facts: ScopeFacts) -> Result<(), CompilerError> {
        for index in 0..facts.retirements.len {
            self.budget.work(1)?;
            let (channel, close, operation) = match self.workspace.retirement_fact(facts, index) {
                RetirementFact::Sent {
                    channel,
                    close,
                    operation,
                } => (channel, close, operation),
                RetirementFact::Abandoned {
                    close,
                    operation,
                    cancelled,
                } => {
                    self.report_abandoned(facts, index, close, operation, cancelled)?;
                    continue;
                }
                RetirementFact::Drained(_) => continue,
            };
            let mut settled = false;
            for other in 0..facts.retirements.len {
                self.budget.work(1)?;
                settled = match self.workspace.retirement_fact(facts, other) {
                    RetirementFact::Drained(drained) => {
                        self.workspace.channel_cmp(self.budget, drained, channel)?
                            == Ordering::Equal
                    }
                    RetirementFact::Sent {
                        channel: earlier, ..
                    } => {
                        other < index
                            && self.workspace.channel_cmp(self.budget, earlier, channel)?
                                == Ordering::Equal
                    }
                    RetirementFact::Abandoned { .. } => false,
                };
                if settled {
                    break;
                }
            }
            if settled {
                continue;
            }
            let Some(param) = self.world.fn_info(close).params.first() else {
                return Err(self.budget.stop_error(CompilerError::Invalidated));
            };
            let channel_name = ChannelName {
                world: self.world,
                channel,
            };
            let diagnostic = with_display_in(&param.ty, self.world, self.budget, |payload| {
                retire::diagnostic(
                    self.budget,
                    Severity::Error,
                    "nondeterministic-scope",
                    facts.scope.span(),
                    format_args!(
                        "a `{payload}` left in {channel_name} is closed by whichever task drops \
                         the channel last"
                    ),
                )
            })?;
            let diagnostic = self.add_label(
                diagnostic,
                facts.module,
                operation,
                format_args!("sent here: drain the channel before the scope ends"),
            )?;
            self.push_diagnostic(facts.module, diagnostic)?;
        }
        self.budget.poll()
    }

    fn report_abandoned(
        &mut self,
        facts: ScopeFacts,
        index: usize,
        close: FnId,
        operation: Site,
        cancelled: bool,
    ) -> Result<(), CompilerError> {
        for other in 0..index {
            self.budget.work(1)?;
            if let RetirementFact::Abandoned {
                operation: earlier, ..
            } = self.workspace.retirement_fact(facts, other)
                && earlier == operation
            {
                return Ok(());
            }
        }
        let Some(param) = self.world.fn_info(close).params.first() else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        let diagnostic = with_display_in(&param.ty, self.world, self.budget, |payload| {
            retire::diagnostic(
                self.budget,
                Severity::Error,
                "nondeterministic-scope",
                facts.scope.span(),
                format_args!(
                    "a `{payload}` left in an unjoined task is closed by whichever of that task \
                     and the one dropping its handle finishes last"
                ),
            )
        })?;
        let label = if cancelled {
            "a cancellation here drops the task handle unjoined"
        } else {
            "the task handle is dropped here: join it before the scope ends"
        };
        let diagnostic =
            self.add_label(diagnostic, facts.module, operation, format_args!("{label}"))?;
        self.push_diagnostic(facts.module, diagnostic)
    }
}
