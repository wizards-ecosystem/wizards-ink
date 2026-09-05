use super::driver::{BlockState, ClosureState, Frame, Use, Work};
use super::*;

impl Walk<'_> {
    pub(super) fn start_expr(&mut self, expr: ExprId, usage: Use, work: &mut Work) {
        let span = self.ast.expr(expr).span;
        if !matches!(usage, Use::Walk)
            && let Some((slot, path)) = self.linear_place(expr)
        {
            if matches!(usage, Use::Value) {
                self.take_path(slot, path, span);
            } else {
                self.read_path(slot, &path, span);
            }
            self.record_unwind(span);
            if matches!(usage, Use::Value) {
                self.own_result(expr, Flow::Normal);
            }
            work.flow = Flow::Normal;
            return;
        }
        work.push(Frame::AfterExpr(expr, !matches!(usage, Use::Walk)));
        match self.ast.expr(expr).kind.clone() {
            ExprKind::Missing
            | ExprKind::Hole
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Name(_) => work.flow = Flow::Normal,
            ExprKind::Str(parts) => {
                work.push(Frame::Flow(Flow::Normal));
                for part in parts.into_iter().rev() {
                    if let ast::StrPart::Hole { expr, .. } = part {
                        work.schedule([Frame::Expr(expr, Use::Value), Frame::Consume(expr)]);
                    }
                }
            }
            ExprKind::Field { base, .. } => {
                let place = self.place(expr);
                work.schedule([Frame::Discard(base, span), Frame::Flow(Flow::Normal)]);
                if self.tables.linear_exprs.contains_key(&expr) && place.is_none() {
                    self.diagnostics.push(Diagnostic::error(
                        "linear-element-copy", span,
                        "this field access cannot transfer its linear result out of the containing value",
                    ).with_fixit(
                        "bind the containing value, then move a direct field, or decompose it with a pattern",
                        Vec::new(), crate::diagnostics::Applicability::MaybeIncorrect,
                    ));
                    work.push(Frame::Expr(base, Use::Borrow));
                } else if let Some((PlaceRoot::Local(slot), path)) = place {
                    self.read_path(slot, &path, span);
                } else {
                    work.push(Frame::Expr(base, Use::Borrow));
                }
            }
            ExprKind::MethodCall {
                base,
                args,
                optional,
                ..
            } => work.schedule([
                Frame::Expr(
                    base,
                    if self.receiver_borrows(expr) {
                        Use::Borrow
                    } else {
                        Use::Value
                    },
                ),
                Frame::Method {
                    expr,
                    base,
                    args,
                    optional,
                },
            ]),
            ExprKind::Call { callee, args, .. } => work.schedule([
                Frame::Expr(callee, Use::Borrow),
                Frame::Arguments(args),
                Frame::Discard(callee, span),
                Frame::Flow(Flow::Normal),
            ]),
            ExprKind::Index { base, index } => {
                let linear = self.tables.linear_exprs.contains_key(&expr);
                let consuming = linear
                    && matches!(
                        self.tables.index_kind.get(&expr),
                        Some(crate::check::IndexKind::ListSlice)
                    );
                if linear && !consuming {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "linear-element-copy",
                            span,
                            "indexing would copy a linear element",
                        )
                        .with_fixit(
                            "consume it with `pop`, `remove`, or linear iteration",
                            Vec::new(),
                            crate::diagnostics::Applicability::MaybeIncorrect,
                        ),
                    );
                }
                work.schedule([
                    Frame::Expr(base, if consuming { Use::Value } else { Use::Borrow }),
                    Frame::Expr(index, Use::Value),
                    Frame::Consume(index),
                    if consuming {
                        Frame::Consume(base)
                    } else {
                        Frame::Discard(base, span)
                    },
                    Frame::Flow(Flow::Normal),
                ]);
            }
            ExprKind::Range { start, end, .. } => work.aggregate(&[start, end]),
            ExprKind::Unary { operand, .. } => {
                work.schedule([Frame::Expr(operand, Use::Value), Frame::Consume(operand)])
            }
            ExprKind::Binary { op, lhs, rhs } => {
                if op.is_comparison() {
                    work.schedule([
                        Frame::Expr(lhs, Use::Borrow),
                        Frame::Expr(rhs, Use::Borrow),
                        Frame::Discard(lhs, span),
                        Frame::Discard(rhs, span),
                        Frame::Flow(Flow::Normal),
                    ]);
                } else {
                    let right =
                        if matches!(op, ast::BinOp::And | ast::BinOp::Or | ast::BinOp::OrElse) {
                            Frame::Maybe(rhs)
                        } else {
                            Frame::Expr(rhs, Use::Value)
                        };
                    work.schedule([
                        Frame::Expr(lhs, Use::Value),
                        right,
                        Frame::Consume(lhs),
                        Frame::Consume(rhs),
                        Frame::Flow(Flow::Normal),
                    ]);
                }
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => work.schedule([
                Frame::Expr(cond, Use::Value),
                Frame::IfThen {
                    then_branch,
                    else_branch,
                },
            ]),
            ExprKind::Match { scrutinee, arms } => work.schedule([
                Frame::Expr(scrutinee, Use::Value),
                Frame::Consume(scrutinee),
                Frame::Match(arms),
            ]),
            ExprKind::Block(block) => {
                self.open_block();
                work.flow = Flow::Normal;
                work.push(Frame::BlockNext(Box::new(BlockState {
                    span,
                    stmts: block.stmts.into_iter(),
                    tail: block.tail,
                })));
            }
            ExprKind::Closure { params, body, .. } => {
                let outer = Box::new(ClosureState {
                    state: std::mem::take(&mut self.state),
                    blocks: std::mem::take(&mut self.blocks),
                    floors: std::mem::take(&mut self.loop_floors),
                    breaks: std::mem::take(&mut self.break_states),
                    closing: self.closing.take(),
                });
                self.open_block();
                for param in params {
                    self.bind_pattern(param.pattern);
                }
                work.schedule([
                    Frame::Expr(body, Use::Value),
                    Frame::Closure { body, outer },
                ]);
            }
            kind @ (ExprKind::Break | ExprKind::Continue) => {
                let floors = self.loop_floors.last().copied().unwrap_or((0, 0));
                if matches!(kind, ExprKind::Break) {
                    self.record_drops(span, floors.0);
                    if let Some(states) = self.break_states.last_mut() {
                        states.push(self.state.clone());
                    }
                    work.flow = Flow::Break;
                } else {
                    self.record_drops(span, floors.1);
                    work.flow = Flow::Continue;
                }
            }
            ExprKind::Return(value) => {
                work.schedule([Frame::Drops(span), Frame::Flow(Flow::Return)]);
                if let Some(value) = value {
                    work.schedule([Frame::Expr(value, Use::Value), Frame::Consume(value)]);
                }
            }
            ExprKind::Try(inner) => work.schedule([
                Frame::Expr(inner, Use::Value),
                Frame::Consume(inner),
                Frame::Drops(span),
                Frame::Flow(Flow::Normal),
            ]),
            ExprKind::Spawn(thunk) => {
                let outer = std::mem::replace(&mut self.in_spawn, true);
                work.schedule([Frame::Expr(thunk, Use::Walk), Frame::Spawn(outer)]);
            }
            ExprKind::Scope { body, .. } => {
                work.schedule([Frame::Expr(body, Use::Value), Frame::Consume(body)])
            }
            ExprKind::List(items) | ExprKind::Tuple(items) => work.aggregate(&items),
            ExprKind::MapLit(pairs) => {
                let values: Vec<_> = pairs
                    .into_iter()
                    .flat_map(|(key, value)| [key, value])
                    .collect();
                work.aggregate(&values);
            }
        }
    }
}
