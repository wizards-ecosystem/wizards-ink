use super::driver::{Frame, LoopTurn, Traversal};
use super::*;

impl<'budget> Checker<'budget, '_> {
    pub(super) fn enter_stmt(
        &mut self,
        block: ExprId,
        index: usize,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let ExprKind::Block(body) = &self.ast(module).expr(block).kind else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        let Some(stmt) = body.stmts.get(index) else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        let span = stmt.span;
        work.defer(self.budget, Frame::Cleanup(span))?;
        match &stmt.kind {
            StmtKind::RejectedFunction(_) => {
                work.value = self.workspace.value_unknown(self.budget)?;
            }
            StmtKind::Let { target, value, .. } => {
                let (target, value) = (*target, *value);
                work.defer(self.budget, Frame::LetDone { target, value })?;
                work.expr(self.budget, value)?;
            }
            StmtKind::Assign { target, value, .. } => {
                let (target, value) = (*target, *value);
                work.defer(self.budget, Frame::AssignDone { target, value })?;
                work.expr(self.budget, value)?;
            }
            StmtKind::Expr(expr) => work.expr(self.budget, *expr)?,
            StmtKind::Loop(kind) => {
                work.state.loops = self.workspace.site_stack_push(
                    self.budget,
                    work.state.loops,
                    Site::new(module, span),
                )?;
                work.defer(self.budget, Frame::LoopPop)?;
                match kind {
                    ast::LoopKind::Iter {
                        inout,
                        pat,
                        iterable,
                        body,
                    } => {
                        let (inout, pat, iterable, body) = (*inout, *pat, *iterable, *body);
                        work.defer(
                            self.budget,
                            Frame::IterValueDone {
                                pat,
                                iterable,
                                body,
                                inout,
                            },
                        )?;
                        work.expr(self.budget, iterable)?;
                    }
                    ast::LoopKind::While { condition, body } => {
                        let (condition, body) = (*condition, *body);
                        let turn = self.loop_turn(0, work);
                        work.defer(
                            self.budget,
                            Frame::WhileConditionDone {
                                condition,
                                body,
                                turn,
                            },
                        )?;
                        work.expr(self.budget, condition)?;
                    }
                    ast::LoopKind::Infinite { body } => {
                        let body = *body;
                        let turn = self.loop_turn(0, work);
                        work.defer(self.budget, Frame::LoopBodyDone { body, turn })?;
                        work.expr(self.budget, body)?;
                    }
                }
            }
            StmtKind::Assert { cond, message } => {
                if let Some(message) = message {
                    work.expr(self.budget, *message)?;
                }
                work.expr(self.budget, *cond)?;
            }
        }
        Ok(())
    }

    pub(super) fn finish_let(
        &mut self,
        target: PatId,
        value: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let callable = self.callable_value(work.module, value, work.env)?;
        work.env = self.bind_pattern(
            work.module,
            target,
            work.value,
            work.env,
            work.state.suspensions,
        )?;
        work.env = self.bind_callable_pattern(work.module, target, callable, work.env)?;
        Ok(())
    }

    pub(super) fn finish_assign(
        &mut self,
        target: ExprId,
        value: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let callable = self.callable_value(module, value, work.env)?;
        let callable = self.expr_is_callable(module, target)?.then_some(callable);
        self.budget.lookup(4)?;
        match self.tables(module).name_res.get(&target) {
            Some(NameRes::Local(slot)) => {
                work.env = self.workspace.env_set_local_value_and_callable(
                    self.budget,
                    work.env,
                    *slot,
                    work.value,
                    callable,
                )?;
            }
            Some(NameRes::Capture(index)) => {
                work.env = self.workspace.env_set_capture_value_and_callable(
                    self.budget,
                    work.env,
                    *index,
                    work.value,
                    callable,
                )?;
            }
            _ => {
                if self.assign_place(module, target, work.value, &mut work.env)? {
                    let mut place = target;
                    loop {
                        self.budget.work(1)?;
                        match self.ast(module).expr(place).kind {
                            ExprKind::Field { base, .. } => place = base,
                            ExprKind::Index { base, index } => {
                                work.expr(self.budget, index)?;
                                place = base;
                            }
                            _ => break,
                        }
                    }
                } else {
                    work.expr(self.budget, target)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn finish_loop(
        &mut self,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.state.loops = self.workspace.site_stack_pop(work.state.loops);
        self.budget.poll()
    }

    fn loop_turn(&self, number: u32, work: &Traversal<'budget>) -> LoopTurn {
        LoopTurn {
            entry: work.env,
            number,
            facts: work.state.facts,
            diagnostics: self.workspace.diagnostic_log_len(),
        }
    }

    /// Whether the loop head after `turn` adds nothing to its entry. When it
    /// does, the turn is discarded and `work.env` becomes the next entry,
    /// widened to unknown once the turns run out.
    fn loop_settled(
        &mut self,
        turn: LoopTurn,
        head: EnvId,
        work: &mut Traversal<'budget>,
    ) -> Result<bool, CompilerError> {
        if self.workspace.env_covers(self.budget, turn.entry, head)? {
            return Ok(true);
        }
        if let (Some(mut facts), Some(mark)) = (work.state.facts, turn.facts) {
            self.workspace.facts_rewind(self.budget, &mut facts, mark)?;
            work.state.facts = Some(facts);
        }
        self.discard_diagnostics(turn.diagnostics)?;
        work.env = if turn.number + 1 >= LOOP_TURNS {
            self.workspace.env_widen(self.budget, turn.entry, head)?
        } else {
            head
        };
        Ok(false)
    }

    pub(super) fn finish_iter_value(
        &mut self,
        pat: PatId,
        iterable: ExprId,
        body: ExprId,
        inout: bool,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let iterable_value = work.value;
        self.iter_turn(pat, iterable, body, inout, iterable_value, 0, work)
    }

    #[expect(clippy::too_many_arguments)]
    fn iter_turn(
        &mut self,
        pat: PatId,
        iterable: ExprId,
        body: ExprId,
        inout: bool,
        iterable_value: ValueId,
        number: u32,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let turn = self.loop_turn(number, work);
        let element = self.workspace.value_projected(
            self.budget,
            iterable_value,
            Projection::Element(IndexKey::Any),
        )?;
        work.env =
            self.bind_pattern(work.module, pat, element, work.env, work.state.suspensions)?;
        work.defer(
            self.budget,
            Frame::IterBodyDone {
                pat,
                iterable,
                body,
                inout,
                iterable_value,
                turn,
            },
        )?;
        work.expr(self.budget, body)?;
        let span = self.ast(work.module).pat(pat).span;
        work.defer(self.budget, Frame::Cleanup(span))
    }

    #[expect(clippy::too_many_arguments)]
    pub(super) fn finish_iter_body(
        &mut self,
        pat: PatId,
        iterable: ExprId,
        body: ExprId,
        inout: bool,
        iterable_value: ValueId,
        turn: LoopTurn,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if inout {
            self.budget.lookup(4)?;
            let Some(PatRes::Binding(binder)) = self.tables(work.module).pat_res.get(&pat) else {
                return Err(self.budget.stop_error(CompilerError::Invalidated));
            };
            let value = self
                .workspace
                .env_local(self.budget, work.env, *binder)?
                .flatten();
            let path = self.workspace.path_prepend(
                self.budget,
                Projection::Element(IndexKey::Any),
                None,
            )?;
            let updated = self
                .workspace
                .value_replace(self.budget, iterable_value, path, value)?;
            if !self.assign_place(work.module, iterable, updated, &mut work.env)? {
                return Err(self.budget.stop_error(CompilerError::Invalidated));
            }
        }
        work.env = self
            .workspace
            .env_merge(self.budget, work.env, turn.entry)?;
        if self.loop_settled(turn, work.env, work)? {
            return Ok(());
        }
        let number = turn.number + 1;
        self.iter_turn(pat, iterable, body, inout, iterable_value, number, work)
    }

    pub(super) fn finish_while_condition(
        &mut self,
        condition: ExprId,
        body: ExprId,
        turn: LoopTurn,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let after_condition = work.env;
        work.defer(
            self.budget,
            Frame::WhileBodyDone {
                condition,
                body,
                turn,
                after_condition,
            },
        )?;
        work.expr(self.budget, body)
    }

    pub(super) fn finish_while_body(
        &mut self,
        condition: ExprId,
        body: ExprId,
        turn: LoopTurn,
        after_condition: EnvId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let head = self
            .workspace
            .env_merge(self.budget, work.env, turn.entry)?;
        if self.loop_settled(turn, head, work)? {
            work.env = self
                .workspace
                .env_merge(self.budget, work.env, after_condition)?;
            return Ok(());
        }
        let turn = self.loop_turn(turn.number + 1, work);
        work.defer(
            self.budget,
            Frame::WhileConditionDone {
                condition,
                body,
                turn,
            },
        )?;
        work.expr(self.budget, condition)
    }

    pub(super) fn finish_loop_body(
        &mut self,
        body: ExprId,
        turn: LoopTurn,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let head = self
            .workspace
            .env_merge(self.budget, work.env, turn.entry)?;
        if self.loop_settled(turn, head, work)? {
            return Ok(());
        }
        let turn = self.loop_turn(turn.number + 1, work);
        work.defer(self.budget, Frame::LoopBodyDone { body, turn })?;
        work.expr(self.budget, body)
    }
}
