use super::*;
use crate::vm::code::{Mode as OperandMode, Operand, Root};

impl<'a> Compiler<'a> {
    pub(super) fn expr_inner(&mut self, expr: ExprId, dst: Reg) {
        let module = self.module();
        let diverging =
            crate::check::diverging_operands(self.tables(module), self.ast(module), expr);
        let ty = self.tables(module).expr_tys.get(&expr);
        // A diverging expression writes no value: it keeps the class an enclosing
        // expression declared for `dst`, or declares none.
        if diverging.is_some() || matches!(ty, Some(Ty::Never)) {
            if self
                .frame()
                .ownership
                .get(dst as usize)
                .copied()
                .flatten()
                .is_none()
            {
                self.note_ownership(dst, OwnershipClass::None);
            }
        } else {
            let ownership = ty
                .map(|ty| {
                    self.ownership_class(
                        module,
                        ty,
                        &self.frames.last().expect("an expression body").param_bounds,
                    )
                })
                .unwrap_or(OwnershipClass::None);
            self.note_ownership(dst, ownership);
        }
        if let Some(operands) = diverging {
            return self.diverging_operands(expr, operands, dst);
        }
        let span = self.ast(module).expr(expr).span;
        let kind = self.ast(module).expr(expr).kind.clone();
        match kind {
            ExprKind::Missing(_) => unreachable!("missing expressions never survive checking"),
            ExprKind::Int(value) => self.emit_int(dst, value, self.expr_ty(expr), span),
            ExprKind::Float(value) => self.emit_float(dst, value, self.expr_ty(expr), span),
            ExprKind::Bool(b) => {
                self.emit(Op::Bool(dst, b), span);
            }
            ExprKind::Str(parts) => self.string(parts, dst, span),
            ExprKind::Name(_) => self.resolved_name(expr, dst, span),
            ExprKind::Field { base, optional, .. } => {
                if self.tables(module).name_res.contains_key(&expr) {
                    return self.resolved_name(expr, dst, span);
                }
                if !optional && self.binding_place(expr) {
                    let mode = self.source_mode(expr);
                    self.place_of(
                        expr,
                        Box::new(move |this, (root, path)| {
                            this.emit(
                                Op::Load(
                                    dst,
                                    Operand {
                                        place: Place { root, path },
                                        mode,
                                    },
                                ),
                                span,
                            );
                            this.complete_expr(expr, dst, span, false);
                        }),
                    );
                    return;
                }
                let mark = self.mark();
                self.after_read(base, move |this, base_reg| {
                    let index = this.tables(module).field_res[&expr];
                    if !optional {
                        this.emit_field(dst, base_reg, OperandMode::Copy, index, span);
                        this.complete_expr(expr, dst, span, false);
                        this.release(mark);
                        return;
                    }
                    // `?.` short-circuits: the whole chain is `None`.
                    let option = this.checked.world.option;
                    let is_some = this.temp();
                    this.emit(Op::IsVariant(is_some, base_reg, option, 0), span);
                    let to_none = this.emit(Op::JumpIfFalse(is_some, 0), span);
                    let payload = this.temp();
                    this.copy_ownership(payload, base_reg);
                    this.emit_field(payload, base_reg, OperandMode::Borrow, 0, span);
                    this.emit_field(dst, payload, OperandMode::Copy, index, span);
                    this.rewrap_optional(expr, dst, span);
                    let to_end = this.emit(Op::Jump(0), span);
                    let none_at = this.here();
                    this.patch(to_none, none_at);
                    this.emit(Op::None(dst), span);
                    let end = this.here();
                    this.patch(to_end, end);
                    this.complete_expr(expr, dst, span, false);
                    this.release(mark);
                });
            }
            ExprKind::MethodCall {
                base,
                args,
                optional,
                ..
            } => {
                let target = self.tables(module).call_res.get(&expr).map(|r| r.target);
                if matches!(target, Some(CallTarget::Value)) {
                    self.call_field_value(expr, base, args, optional, dst, span);
                } else {
                    self.call(expr, Some(base), args, optional, dst, span);
                }
            }
            ExprKind::Call { callee, args, .. } => {
                let target = self.tables(module).call_res.get(&expr).map(|r| r.target);
                if let Some(CallTarget::Value) = target {
                    return self.call_value(expr, callee, args, dst, span);
                }
                // `a.f(b)` parses as a call of a field expression; the checker
                // says which is the receiver.
                let receiver = match &self.ast(module).expr(callee).kind {
                    ExprKind::Field { base, .. }
                        if !self.tables(module).name_res.contains_key(&callee) =>
                    {
                        Some(*base)
                    }
                    _ => None,
                };
                self.call(expr, receiver, args, false, dst, span);
            }
            ExprKind::Index { base, index } if self.ownership().linear_expr(expr) => {
                let mark = self.mark();
                self.after_temp(base, move |this, base| {
                    this.after_temp(index, move |this, index| {
                        let path = this.intern_path(vec![Proj::Slice(index)]);
                        this.emit(
                            Op::ReadPath(
                                dst,
                                Operand {
                                    place: Place {
                                        root: Root::Local(base),
                                        path,
                                    },
                                    mode: OperandMode::Move,
                                },
                            ),
                            span,
                        );
                        this.complete_expr(expr, dst, span, false);
                        this.release(mark);
                    });
                });
            }
            ExprKind::Index { base, index } => {
                let mark = self.mark();
                let kind = self.tables(module).index_kind[&expr];
                self.after_read(base, move |this, base| {
                    this.after_temp(index, move |this, index| {
                        let projection = match kind {
                            IndexKind::ListIndex => Proj::Index(index),
                            IndexKind::MapKey => Proj::Key(index),
                            IndexKind::ListSlice => Proj::Slice(index),
                        };
                        let path = this.intern_path(vec![projection]);
                        this.emit(
                            Op::ReadPath(
                                dst,
                                Operand {
                                    place: Place {
                                        root: Root::Local(base),
                                        path,
                                    },
                                    mode: OperandMode::Copy,
                                },
                            ),
                            span,
                        );
                        this.complete_expr(expr, dst, span, false);
                        this.release(mark);
                    });
                });
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let mark = self.mark();
                let fields = self.temps(3);
                self.after_expr(start, fields, move |this| {
                    this.after_expr(end, fields + 1, move |this| {
                        this.emit(Op::Bool(fields + 2, inclusive), span);
                        this.emit(
                            Op::Call(dst, Callee::Struct(this.checked.world.range), fields, 3, 0),
                            span,
                        );
                        this.release(mark);
                    });
                });
            }
            ExprKind::Unary { op, operand } => {
                let mark = self.mark();
                self.after_temp(operand, move |this, src| {
                    let numeric = match op {
                        UnOp::Neg => Some(NumOp::Neg),
                        UnOp::BitNot => Some(NumOp::BitNot),
                        UnOp::Not => None,
                    }
                    .and_then(|op| {
                        Some(Numeric {
                            op,
                            kind: this.numeric_kind(operand, op)?,
                        })
                    });
                    let op = match (op, this.is_float(operand)) {
                        _ if let Some(numeric) = numeric => Op::NumericUnary(dst, src, numeric),
                        (UnOp::Neg, true) => Op::NegFloat(dst, src),
                        (UnOp::Neg, false) => Op::NegInt(dst, src),
                        (UnOp::Not, _) => Op::Not(dst, src),
                        (UnOp::BitNot, _) => unreachable!("`~` is a numeric operator"),
                    };
                    this.emit(op, span);
                    this.release(mark);
                });
            }
            ExprKind::Binary { op, lhs, rhs } => self.binary(op, lhs, rhs, dst, span),
            ExprKind::Chain { operands, ops } => {
                let mark = self.mark();
                let chain = values::Chain {
                    operands,
                    ops,
                    exits: Vec::new(),
                    dst,
                    mark,
                    span,
                };
                self.chain(chain, None, 0);
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let mark = self.mark();
                self.after_temp(cond, move |this, cond_reg| {
                    this.release(mark);
                    let jump_else = this.emit(Op::JumpIfFalse(cond_reg, 0), span);
                    this.after_expr(then_branch, dst, move |this| {
                        let jump_end = this.emit(Op::Jump(0), span);
                        let else_at = this.here();
                        this.patch(jump_else, else_at);
                        this.defer(move |this| {
                            let end = this.here();
                            this.patch(jump_end, end);
                        });
                        match else_branch {
                            Some(other) => this.schedule_expr(other, dst),
                            None => {
                                this.emit(Op::Unit(dst), span);
                            }
                        }
                    });
                });
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => {
                let mark = self.mark();
                self.after_temp(scrutinee, move |this, value| {
                    this.match_arms(arms.into_iter(), value, dst, span, Vec::new(), mark);
                });
            }
            ExprKind::Block(block) => {
                self.defer(move |this| this.complete_expr(expr, dst, span, false));
                match block.tail {
                    Some(tail) => self.schedule_expr(tail, dst),
                    None => self.defer(move |this| {
                        this.emit(Op::Unit(dst), span);
                    }),
                }
                for stmt in block.stmts.into_iter().rev() {
                    self.defer(move |this| this.stmt(stmt));
                }
            }
            ExprKind::Closure { .. } => {
                let copy_variant = self.frames.last().expect("a closure body").copy_variant;
                let body = self.closure_body(module, expr, copy_variant);
                let info = self.tables(module).closures.get(&expr);
                let escaping = info.map(|c| c.escaping).unwrap_or(false);
                let capture_cells = info.map(|c| c.capture_cells.clone()).unwrap_or_default();
                let moved: Vec<u32> = self
                    .tables(module)
                    .bodies
                    .get(&expr)
                    .map(|body| {
                        body.entry_captures
                            .iter()
                            .map(|(capture, _)| *capture)
                            .collect()
                    })
                    .unwrap_or_default();
                let roots: Vec<Root> = info
                    .map(|c| c.captures.clone())
                    .unwrap_or_default()
                    .iter()
                    .map(|source| match *source {
                        crate::check::CaptureSource::Local(slot) => Root::Local(slot),
                        crate::check::CaptureSource::Capture(outer) => self.capture_root(outer),
                    })
                    .collect();
                let declarations = roots
                    .iter()
                    .enumerate()
                    .map(|(index, root)| {
                        let frame = self.frames.last().expect("closure in a frame");
                        let ownership = match *root {
                            Root::Local(slot) => frame.slot_ownership[slot as usize],
                            Root::Capture(index) => frame.captures[index as usize].ownership,
                        };
                        CaptureDecl {
                            storage: if !escaping || capture_cells.contains(&(index as u32)) {
                                CaptureStorage::Cell
                            } else {
                                CaptureStorage::Snapshot
                            },
                            ownership,
                        }
                    })
                    .collect();
                self.program.bodies[body.0 as usize].captures = declarations;
                let sources: Vec<CaptureSrc> = roots
                    .into_iter()
                    .enumerate()
                    .map(|(index, root)| {
                        // Exactly the tree-walker's rule: a non-escaping closure
                        // shares the frame's cell, an escaping one takes a copy:
                        // boxed only when it mutates what it captured.
                        let boxed = capture_cells.contains(&(index as u32));
                        match (escaping, boxed) {
                            (false, _) => CaptureSrc::Shared(root),
                            (true, true) => CaptureSrc::Boxed(root),
                            (true, false) => CaptureSrc::Snapshot(Operand::new(
                                root,
                                if moved.contains(&(index as u32)) {
                                    OperandMode::Move
                                } else {
                                    OperandMode::Copy
                                },
                            )),
                        }
                    })
                    .collect();
                let captures = self.program.intern_captures(sources);
                self.emit(Op::Closure(dst, body, captures), span);
            }
            ExprKind::Hole => {
                let expected = self.checked.tables(module).expr_tys.get(&expr).cloned();
                let text =
                    crate::interp::eval::hole_message(&self.checked.world, expected.as_ref());
                let pool = self.program.intern_string(&text);
                let reg = self.temp();
                self.emit(Op::Str(reg, pool), span);
                self.emit(Op::Panic(reg), span);
            }
            ExprKind::Spawn(thunk) => {
                let mark = self.mark();
                self.after_temp(thunk, move |this, f| {
                    if this.frame().ownership.get(f as usize) == Some(&Some(OwnershipClass::Linear))
                    {
                        // A refused child leaves what it took with the closure.
                        let resume = this.scope_plan(span);
                        let mut entries = vec![CleanupDrop {
                            slot: f,
                            moved: Vec::new(),
                        }];
                        entries.extend(this.program.cleanups[resume as usize].entries.clone());
                        let plan = this.intern_plan(CleanupPlan {
                            retiring: None,
                            vacancies: Vec::new(),
                            entries,
                            kind: PlanKind::PendingCall { resume },
                        });
                        this.emit_planned(Op::Spawn(dst, f), span, plan);
                    } else {
                        this.emit(Op::Spawn(dst, f), span);
                    }
                    this.release(mark);
                });
            }
            ExprKind::Scope { body, .. } => {
                let entry = self
                    .ownership()
                    .pre_call_drops(expr)
                    .into_iter()
                    .flatten()
                    .map(|drop| drop.slot)
                    .collect();
                self.emit(Op::ScopeEnter, span);
                self.frame().scopes.push(entry);
                self.after_expr(body, dst, move |this| {
                    this.frame().scopes.pop();
                    this.emit(Op::ScopeExit, span);
                });
            }
            ExprKind::Break | ExprKind::Continue => {
                let depth = self.frame().loops.last().expect("a loop").scopes;
                self.leave_scopes(span, depth);
                let at = self.emit(Op::Jump(0), span);
                let loop_ = self.frame().loops.last_mut().expect("a loop");
                if matches!(kind, ExprKind::Break) {
                    loop_.breaks.push(at);
                } else {
                    loop_.continues.push(at);
                }
            }
            ExprKind::Return(value) => {
                let finish = move |this: &mut Self, reg| {
                    this.commit_active_inout(span);
                    this.leave_scopes(span, 0);
                    this.emit(Op::Return(reg), span);
                };
                match value {
                    Some(value) => self.after_temp(value, finish),
                    None => {
                        let reg = self.temp();
                        self.emit(Op::Unit(reg), span);
                        finish(self, reg);
                    }
                }
            }
            ExprKind::Try(inner) => {
                let mark = self.mark();
                self.after_temp(inner, move |this, value| {
                    let result = this.checked.world.result;
                    let is_err = this.temp();
                    this.emit(Op::IsVariant(is_err, value, result, 1), span);
                    let skip = this.emit(Op::JumpIfFalse(is_err, 0), span);
                    let site = this.failure_site(FailureSiteKind::TryPropagation, span);
                    this.failure_probe(
                        skip,
                        site,
                        FailureProbePhase::OutcomeBranch {
                            failure_when_taken: false,
                        },
                    );
                    let returned = if this.tables(module).call_res.contains_key(&expr) {
                        this.convert_error(expr, inner, value, span)
                    } else {
                        value
                    };
                    this.commit_active_inout(span);
                    this.leave_scopes(span, 0);
                    let signal = this.emit(Op::Return(returned), span);
                    this.failure_probe(signal, site, FailureProbePhase::Signal);
                    let ok_at = this.here();
                    this.patch(skip, ok_at);
                    let moved = this.ownership().linear_expr(expr);
                    this.emit_field(
                        dst,
                        value,
                        if moved {
                            OperandMode::Move
                        } else {
                            OperandMode::Copy
                        },
                        0,
                        span,
                    );
                    if this.ownership().linear_expr(inner) {
                        let plan = this.intern_plan(CleanupPlan {
                            retiring: None,
                            vacancies: Vec::new(),
                            entries: vec![CleanupDrop {
                                slot: value,
                                moved: if moved { vec![vec![0]] } else { Vec::new() },
                            }],
                            kind: PlanKind::Scope,
                        });
                        let scratch = this.temp();
                        this.emit(Op::Cleanup(scratch, plan), span);
                    }
                    this.release(mark);
                });
            }
            ExprKind::Tuple(elems) if elems.is_empty() => {
                self.emit(Op::Unit(dst), span);
            }
            ExprKind::List(elems) | ExprKind::Tuple(elems) => {
                let mark = self.mark();
                let tuple = matches!(self.ast(module).expr(expr).kind, ExprKind::Tuple(_));
                let count = elems.len() as u32;
                self.expr_values(
                    elems.into_iter(),
                    Vec::new(),
                    Box::new(move |this, values| {
                        let start = this.temps(count);
                        for (index, value) in values.into_iter().enumerate() {
                            this.move_into(start + index as u32, value, span);
                        }
                        this.emit(
                            if tuple {
                                Op::Tuple(dst, start, count)
                            } else {
                                Op::List(dst, start, count)
                            },
                            span,
                        );
                        this.release(mark);
                    }),
                );
            }
            ExprKind::MapLit(entries) => {
                let mark = self.mark();
                let count = entries.len() as u32;
                let expressions: Vec<_> = entries
                    .into_iter()
                    .flat_map(|(key, value)| [key, value])
                    .collect();
                self.expr_values(
                    expressions.into_iter(),
                    Vec::new(),
                    Box::new(move |this, values| {
                        let start = this.temps(count * 2);
                        for (index, value) in values.into_iter().enumerate() {
                            this.move_into(start + index as u32, value, span);
                        }
                        let cleanup_displaced = this.ownership().linear_expr(expr);
                        this.emit(Op::MapLit(dst, start, count, cleanup_displaced), span);
                        this.release(mark);
                    }),
                );
            }
        }
    }

    /// Evaluates the operands up to the one that never yields a value and ends
    /// the path there: the operation needing their values never runs.
    fn diverging_operands(&mut self, expr: ExprId, operands: Vec<ExprId>, dst: Reg) {
        let span = self.ast(self.module()).expr(expr).span;
        self.end_diverging(dst, span, true);
        for operand in operands.into_iter().rev() {
            let reg = self.ownership().linear_temp(operand).unwrap_or(dst);
            self.schedule_expr(operand, reg);
        }
    }
}
