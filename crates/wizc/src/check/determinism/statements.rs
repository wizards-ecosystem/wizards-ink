use crate::ast::{self, ExprId, ExprKind, PatId, StmtKind};
use crate::check::types::ModuleId;
use crate::check::{NameRes, PatRes};
use crate::compiler_control::CompilerError;

use super::driver::{Frame, IterLoop, LoopTurn, Traversal};
use super::storage::{CallableValueId, EnvId, LoopElement, Projection, Stack, ValueId};
use super::{Checker, LOOP_TURNS, Site};

impl<'budget> Checker<'budget, '_> {
    pub(super) fn enter_statement(
        &mut self,
        block: ExprId,
        index: usize,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let ExprKind::Block(body) = &self.ast(module).expr(block).kind else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        let Some(statement) = body.statements.get(index) else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        let span = statement.span;
        work.defer(self.budget, Frame::Cleanup(span))?;
        match &statement.kind {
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
                self.defer_lone_target(target, work)?;
            }
            StmtKind::Expr(expr) => work.expr(self.budget, *expr)?,
            StmtKind::Loop(kind) => self.enter_loop(kind, Site::new(module, span), work)?,
            StmtKind::Assert { condition, message } => {
                if let Some(message) = message {
                    work.defer(self.budget, Frame::Maybe(*message))?;
                }
                work.expr(self.budget, *condition)?;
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
        self.bind_frame_pattern(target, work.value, work)?;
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
        if matches!(self.ast(module).expr(target).kind, ExprKind::Tuple(_)) {
            return self.defer_tuple_targets(target, value, work);
        }
        let callable = self.callable_value(module, value, work.env)?;
        let callable = self.expr_is_callable(module, target)?.then_some(callable);
        self.write_target(target, work.value, callable, work)?;
        Ok(())
    }

    /// The parts of a lone assignment target, which run before its value.
    fn defer_lone_target(
        &mut self,
        target: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        if matches!(
            self.ast(module).expr(target).kind,
            ExprKind::Tuple(_) | ExprKind::Name(_)
        ) {
            return Ok(());
        }
        if self.place_in_env(module, target)? {
            self.defer_place_indexes(module, target, work)
        } else {
            work.expr(self.budget, target)
        }
    }

    /// Whether `target` is a field and index path from a binding the environment holds.
    fn place_in_env(&mut self, module: ModuleId, target: ExprId) -> Result<bool, CompilerError> {
        let mut place = target;
        loop {
            self.budget.work(1)?;
            match self.ast(module).expr(place).kind {
                ExprKind::Field {
                    base,
                    optional: false,
                    ..
                }
                | ExprKind::Index { base, .. } => place = base,
                ExprKind::Name(_) => {
                    self.budget.lookup(4)?;
                    return Ok(matches!(
                        self.tables(module).name_resolutions.get(&place),
                        Some(NameRes::Local(_) | NameRes::Capture(_))
                    ));
                }
                _ => return Ok(false),
            }
        }
    }

    pub(super) fn assign_target(
        &mut self,
        target: ExprId,
        value: ValueId,
        callable: Option<CallableValueId>,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let written = self.write_target(target, value, callable, work)?;
        if !written {
            work.expr(self.budget, target)?;
        } else if !matches!(self.ast(module).expr(target).kind, ExprKind::Name(_)) {
            self.defer_place_indexes(module, target, work)?;
        }
        Ok(())
    }

    /// Whether `target` is a place the environment holds, now given `value`.
    fn write_target(
        &mut self,
        target: ExprId,
        value: ValueId,
        callable: Option<CallableValueId>,
        work: &mut Traversal<'budget>,
    ) -> Result<bool, CompilerError> {
        let module = work.module;
        self.budget.lookup(4)?;
        match self.tables(module).name_resolutions.get(&target) {
            Some(NameRes::Local(slot)) => {
                work.env = self.workspace.env_set_local_value_and_callable(
                    self.budget,
                    work.env,
                    *slot,
                    value,
                    callable,
                )?;
            }
            Some(NameRes::Capture(index)) => {
                work.env = self.workspace.env_set_capture_value_and_callable(
                    self.budget,
                    work.env,
                    *index,
                    value,
                    callable,
                )?;
            }
            _ => return self.assign_place(module, target, value, &mut work.env),
        }
        Ok(true)
    }

    pub(super) fn finish_loop(
        &mut self,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.state.loops = self.workspace.site_stack_pop(work.state.loops);
        self.budget.poll()
    }

    pub(super) fn finish_iter_value(
        &mut self,
        iter: IterLoop,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let iterable_value = work.value;
        self.push_loop(iter.site, work)?;
        if iter.inout {
            self.workspace.loop_set_element(
                work.state.loops,
                LoopElement {
                    pat: iter.pat,
                    iterable: iter.iterable,
                    value: iterable_value,
                },
            );
        }
        self.iter_turn(iter, iterable_value, 0, work)
    }

    pub(super) fn finish_iter_body(
        &mut self,
        iter: IterLoop,
        iterable_value: ValueId,
        turn: LoopTurn,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let mut breaks = self.workspace.loop_breaks(work.state.loops);
        let continues = self.workspace.loop_continues(work.state.loops);
        let reached = !std::mem::replace(&mut work.diverged, turn.entry_diverged);
        work.env = if reached {
            self.workspace.env_merge(self.budget, work.env, continues)?
        } else {
            continues
        };
        if iter.inout {
            let element = LoopElement {
                pat: iter.pat,
                iterable: iter.iterable,
                value: iterable_value,
            };
            if reached || continues.is_some() {
                work.env = self.write_back_element(element, work.env, work.module)?;
            }
            if breaks.is_some() {
                breaks = self.write_back_element(element, breaks, work.module)?;
            }
        }
        work.env = self
            .workspace
            .env_merge(self.budget, work.env, turn.entry)?;
        if self.loop_settled(turn, work.env, work)? {
            self.note_carried(work.env, work)?;
            return self.join_breaks(breaks, work);
        }
        let number = turn.number + 1;
        self.iter_turn(iter, iterable_value, number, work)
    }

    pub(super) fn finish_while_condition(
        &mut self,
        condition: ExprId,
        body: ExprId,
        turn: LoopTurn,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        self.workspace.loop_set_header(work.state.loops, false);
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
        let breaks = self.workspace.loop_breaks(work.state.loops);
        let reached = !std::mem::replace(&mut work.diverged, turn.entry_diverged);
        let head = self.loop_head(reached, turn, work)?;
        if self.loop_settled(turn, head, work)? {
            self.note_carried(head, work)?;
            work.env = if reached {
                self.workspace
                    .env_merge(self.budget, work.env, after_condition)?
            } else {
                after_condition
            };
            return self.join_breaks(breaks, work);
        }
        self.while_turn(condition, body, turn.number + 1, work)
    }

    pub(super) fn finish_loop_body(
        &mut self,
        body: ExprId,
        turn: LoopTurn,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let breaks = self.workspace.loop_breaks(work.state.loops);
        let reached = !std::mem::replace(&mut work.diverged, turn.entry_diverged);
        let head = self.loop_head(reached, turn, work)?;
        if self.loop_settled(turn, head, work)? {
            self.note_carried(head, work)?;
            if self.workspace.loop_broke(work.state.loops) {
                work.env = breaks;
            } else {
                work.diverged = true;
            }
            return Ok(());
        }
        let turn = self.loop_turn(turn.number + 1, work);
        work.defer(self.budget, Frame::LoopBodyDone { body, turn })?;
        work.expr(self.budget, body)
    }

    /// Whether `head` adds nothing to the entry of `turn`; if it does, the turn is discarded.
    pub(super) fn loop_settled(
        &mut self,
        turn: LoopTurn,
        head: EnvId,
        work: &mut Traversal<'budget>,
    ) -> Result<bool, CompilerError> {
        if self.workspace.env_covers(self.budget, turn.entry, head)? {
            return Ok(true);
        }
        self.discard_turn(turn, work)?;
        work.env = if turn.number + 1 >= LOOP_TURNS {
            self.workspace.env_widen(self.budget, turn.entry, head)?
        } else {
            head
        };
        Ok(false)
    }

    pub(super) fn discard_turn(
        &mut self,
        turn: LoopTurn,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if let (Some(mut facts), Some(mark)) = (work.state.facts, turn.facts) {
            self.workspace.facts_rewind(self.budget, &mut facts, mark)?;
            work.state.facts = Some(facts);
        }
        self.workspace.finished_rewind(self.budget, turn.finished)?;
        self.discard_diagnostics(turn.diagnostics)
    }

    pub(super) fn flow_mark(&self, number: u32, work: &Traversal<'budget>) -> LoopTurn {
        LoopTurn {
            finished: self.workspace.finished_mark(),
            entry: work.env,
            entry_diverged: work.diverged,
            number,
            facts: work.state.facts,
            diagnostics: self.workspace.diagnostic_log_len(),
        }
    }

    fn enter_loop(
        &mut self,
        kind: &ast::LoopKind,
        site: Site,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        match kind {
            ast::LoopKind::Iter {
                inout,
                pat,
                iterable,
                body,
            } => {
                work.defer(
                    self.budget,
                    Frame::IterValueDone(IterLoop {
                        // The iterable runs once, so only the body repeats.
                        site: Site::new(work.module, self.ast(work.module).expr(*body).span),
                        pat: *pat,
                        iterable: *iterable,
                        body: *body,
                        inout: *inout,
                    }),
                )?;
                work.expr(self.budget, *iterable)?;
            }
            ast::LoopKind::While { condition, body } => {
                self.push_loop(site, work)?;
                self.while_turn(*condition, *body, 0, work)?;
            }
            ast::LoopKind::Infinite { body } => {
                let body = *body;
                self.push_loop(site, work)?;
                let turn = self.loop_turn(0, work);
                work.defer(self.budget, Frame::LoopBodyDone { body, turn })?;
                work.expr(self.budget, body)?;
            }
        }
        Ok(())
    }

    /// Every element's value and callable is read before the first target is written.
    fn defer_tuple_targets(
        &mut self,
        target: ExprId,
        value: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let module = work.module;
        let mut pending = Stack::new(self.budget)?;
        let deferred = (|| {
            pending.push(self.budget, (target, Some(value), work.value))?;
            while let Some((target, source, value)) = pending.pop(self.budget)? {
                self.budget.work(1)?;
                let ExprKind::Tuple(targets) = &self.ast(module).expr(target).kind else {
                    let callable = if self.expr_is_callable(module, target)? {
                        Some(match source {
                            Some(source) => self.callable_value(module, source, work.env)?,
                            None => self.workspace.callable_unknown(self.budget)?,
                        })
                    } else {
                        None
                    };
                    work.defer(
                        self.budget,
                        Frame::AssignPlace {
                            target,
                            value,
                            callable,
                        },
                    )?;
                    continue;
                };
                let sources = source.and_then(|source| match &self.ast(module).expr(source).kind {
                    ExprKind::Tuple(sources) => Some(sources),
                    _ => None,
                });
                for (index, target) in targets.iter().enumerate() {
                    self.budget.work(1)?;
                    let field = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
                    let element = self.workspace.value_projected(
                        self.budget,
                        value,
                        Projection::Field(field),
                    )?;
                    let source = sources.and_then(|sources| sources.get(index)).copied();
                    pending.push(self.budget, (*target, source, element))?;
                }
            }
            Ok(())
        })();
        pending.finish(self.budget, deferred)
    }

    fn defer_place_indexes(
        &mut self,
        module: ModuleId,
        target: ExprId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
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
        Ok(())
    }

    fn push_loop(
        &mut self,
        site: Site,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        work.state.loops = self.workspace.site_stack_push(
            self.budget,
            work.state.loops,
            site,
            work.state.call_context,
            work.owner,
            work.env,
        )?;
        self.workspace
            .loop_set_returns(work.state.loops, work.state.returns);
        work.defer(self.budget, Frame::LoopPop)
    }

    fn iter_turn(
        &mut self,
        iter: IterLoop,
        iterable_value: ValueId,
        number: u32,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let turn = self.loop_turn(number, work);
        let element =
            self.workspace
                .value_projected(self.budget, iterable_value, Projection::ANY_ELEMENT)?;
        self.bind_frame_pattern(iter.pat, element, work)?;
        work.defer(
            self.budget,
            Frame::IterBodyDone {
                iter,
                iterable_value,
                turn,
            },
        )?;
        work.expr(self.budget, iter.body)?;
        let span = self.ast(work.module).pat(iter.pat).span;
        work.defer(self.budget, Frame::Cleanup(span))
    }

    /// The state a `return` or `try` leaves with: every `for inout` it exits has written back.
    pub(super) fn return_env(&mut self, work: &Traversal<'budget>) -> Result<EnvId, CompilerError> {
        let mut env = work.env;
        let mut loops = work.state.loops;
        while let Some(node) = self.workspace.loop_exit(loops) {
            self.budget.work(1)?;
            if node.returns != work.state.returns {
                break;
            }
            if let Some(element) = node.element {
                env = self.write_back_element(element, env, work.module)?;
            }
            loops = node.parent;
        }
        Ok(env)
    }

    fn write_back_element(
        &mut self,
        element: LoopElement,
        mut env: EnvId,
        module: ModuleId,
    ) -> Result<EnvId, CompilerError> {
        self.budget.lookup(4)?;
        let Some(PatRes::Binding(binder)) =
            self.tables(module).pattern_resolutions.get(&element.pat)
        else {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        };
        let value = self
            .workspace
            .env_local(self.budget, env, *binder)?
            .flatten();
        let path = self
            .workspace
            .path_prepend(self.budget, Projection::ANY_ELEMENT, None)?;
        let updated = self
            .workspace
            .value_replace(self.budget, element.value, path, value)?;
        if !self.assign_place(module, element.iterable, updated, &mut env)? {
            return Err(self.budget.stop_error(CompilerError::Invalidated));
        }
        Ok(env)
    }

    /// A channel still held from outside the loop at its head lives on into the next turn.
    fn note_carried(
        &mut self,
        head: EnvId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let (Some(mut facts), Some(of)) =
            (work.state.facts, self.workspace.loop_at(work.state.loops))
        else {
            return Ok(());
        };
        let entry = self.workspace.loop_entry(work.state.loops);
        let first_bound = self.workspace.loop_first_bound(work.state.loops);
        self.workspace
            .fact_carried(self.budget, &mut facts, entry, head, first_bound, of)?;
        work.state.facts = Some(facts);
        Ok(())
    }

    fn join_breaks(
        &mut self,
        breaks: EnvId,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        if breaks.is_some() {
            work.env = self.workspace.env_merge(self.budget, work.env, breaks)?;
        }
        Ok(())
    }

    fn loop_head(
        &mut self,
        reached: bool,
        turn: LoopTurn,
        work: &Traversal<'budget>,
    ) -> Result<EnvId, CompilerError> {
        let continues = self.workspace.loop_continues(work.state.loops);
        let head = if reached {
            self.workspace
                .env_merge(self.budget, work.env, turn.entry)?
        } else {
            turn.entry
        };
        self.workspace.env_merge(self.budget, head, continues)
    }

    fn while_turn(
        &mut self,
        condition: ExprId,
        body: ExprId,
        number: u32,
        work: &mut Traversal<'budget>,
    ) -> Result<(), CompilerError> {
        let turn = self.loop_turn(number, work);
        self.workspace.loop_set_header(work.state.loops, true);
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

    fn loop_turn(&mut self, number: u32, work: &Traversal<'budget>) -> LoopTurn {
        self.workspace.loop_clear_exits(work.state.loops);
        self.flow_mark(number, work)
    }
}
