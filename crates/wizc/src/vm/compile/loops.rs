use crate::vm::code::{Mode as OperandMode, Operand, Place};

use super::*;

impl Compiler<'_> {
    pub(super) fn loop_stmt(&mut self, loop_kind: ast::LoopKind, span: Span) {
        match loop_kind {
            ast::LoopKind::Iter {
                inout,
                pat,
                iterable,
                body,
            } => {
                if inout {
                    self.inout_for(pat, iterable, body, span);
                    return;
                }
                let module = self.module();
                let literal_range =
                    matches!(self.ast(module).expr(iterable).kind, ExprKind::Range { .. });
                let is_range = matches!(
                    self.tables(module).expr_tys.get(&iterable),
                    Some(Ty::Struct(id, _)) if *id == self.checked.world.range
                );
                // Only the tombstoned containers have positions the cursor has
                // to step past ([ADR-0095], [ADR-0097]).
                let tombstoned = matches!(
                    self.tables(module).expr_tys.get(&iterable),
                    Some(Ty::Map(_, _) | Ty::Set(_))
                );
                let index = self.temp();
                let limit = self.temp();
                let item = self.temp();
                let collection = self.tables(module).iter_slots[&iterable];
                let linear = self.ownership().linear_expr(iterable);
                let prepared = move |this: &mut Self, limit_kind: LoopLimit| {
                    let top = this.here();
                    let test = this.temp();
                    let mut exits = Vec::new();
                    // The cursor moves before the limit is tested, because
                    // stepping past a trailing tombstone is what ends the loop.
                    if tombstoned {
                        this.emit(Op::IterAdvance(index, collection), span);
                    }
                    match limit_kind {
                        LoopLimit::Exclusive => {
                            exits.push(this.emit(Op::JumpIfIntGe(index, limit, 0), span));
                        }
                        LoopLimit::Inclusive => {
                            this.emit(Op::Lt(test, index, limit), span);
                            let before_limit = this.emit(Op::JumpIfTrue(test, 0), span);
                            this.emit(Op::Eq(test, index, limit), span);
                            exits.push(this.emit(Op::JumpIfFalse(test, 0), span));
                            let enter = this.here();
                            this.patch(before_limit, enter);
                        }
                        LoopLimit::Dynamic(inclusive) => {
                            this.emit(Op::Lt(test, index, limit), span);
                            let before_limit = this.emit(Op::JumpIfTrue(test, 0), span);
                            this.emit(Op::Eq(test, index, limit), span);
                            exits.push(this.emit(Op::JumpIfFalse(test, 0), span));
                            exits.push(this.emit(Op::JumpIfFalse(inclusive, 0), span));
                            let enter = this.here();
                            this.patch(before_limit, enter);
                        }
                    }
                    let ty = &this.tables(module).pat_tys[&pat];
                    let ownership = this.ownership_class(
                        module,
                        ty,
                        &this.frames.last().expect("loop body").param_bounds,
                    );
                    let scalar = scalar_type(ty);
                    this.note_ownership(item, ownership);
                    this.set_scalar_hint(item, scalar);
                    if is_range {
                        this.emit(
                            Op::Assign(item, Operand::local(index, OperandMode::Copy)),
                            span,
                        );
                    } else if linear {
                        this.emit(
                            Op::IterElem(
                                item,
                                Operand::local(collection, OperandMode::Move),
                                index,
                            ),
                            span,
                        );
                    } else {
                        this.emit(
                            Op::IterElem(
                                item,
                                Operand::local(collection, OperandMode::Copy),
                                index,
                            ),
                            span,
                        );
                    }
                    this.bind(pat, item, span);

                    let scopes = this.frame().scopes.len() as u32;
                    this.frame().loops.push(LoopContext {
                        scopes,
                        breaks: Vec::new(),
                        continues: Vec::new(),
                        inout: None,
                    });
                    let scratch = this.temp();
                    this.after_expr(body, scratch, move |this| {
                        if !matches!(this.ast(module).expr(body).kind, ExprKind::Block(_)) {
                            this.abandon(this.ast(module).expr(body).span);
                        }
                        let ctx = this.frame().loops.pop().expect("loop");

                        let step = this.here();
                        // The step past the last element of an inclusive range ending
                        // at `Int.MAX` is the one that would overflow, and it is also
                        // the one after which there is nothing left to do.
                        let done = match limit_kind {
                            LoopLimit::Exclusive => None,
                            LoopLimit::Inclusive => {
                                let reached = this.temp();
                                this.emit(Op::Eq(reached, index, limit), span);
                                Some(this.emit(Op::JumpIfTrue(reached, 0), span))
                            }
                            LoopLimit::Dynamic(inclusive) => {
                                let exclusive = this.emit(Op::JumpIfFalse(inclusive, 0), span);
                                let reached = this.temp();
                                this.emit(Op::Eq(reached, index, limit), span);
                                let done = this.emit(Op::JumpIfTrue(reached, 0), span);
                                let increment = this.here();
                                this.patch(exclusive, increment);
                                Some(done)
                            }
                        };
                        match limit_kind {
                            LoopLimit::Exclusive => {
                                this.emit(Op::IncrementInt(index, top), span);
                            }
                            LoopLimit::Inclusive | LoopLimit::Dynamic(_) => {
                                let one = this.temp();
                                this.emit(Op::Int(one, 1), span);
                                this.emit(Op::AddInt(index, index, one), span);
                                this.emit(Op::Jump(top), span);
                            }
                        }
                        let exhausted = this.here();
                        for exit in exits {
                            this.patch(exit, exhausted);
                        }
                        if let Some(jump) = done {
                            this.patch(jump, exhausted);
                        }
                        if linear {
                            this.abandon(span);
                        }
                        let end = this.here();
                        for jump in ctx.breaks {
                            this.patch(jump, end);
                        }
                        for jump in ctx.continues {
                            this.patch(jump, step);
                        }
                    });
                };
                if is_range {
                    if literal_range {
                        let ExprKind::Range {
                            start,
                            end,
                            inclusive,
                        } = self.ast(module).expr(iterable).kind
                        else {
                            unreachable!("a literal Range expression")
                        };
                        self.after_temp(start, move |this, start| {
                            this.after_temp(end, move |this, end| {
                                this.emit(
                                    Op::Assign(index, Operand::local(start, OperandMode::Copy)),
                                    span,
                                );
                                this.emit(
                                    Op::Assign(limit, Operand::local(end, OperandMode::Copy)),
                                    span,
                                );
                                prepared(
                                    this,
                                    if inclusive {
                                        LoopLimit::Inclusive
                                    } else {
                                        LoopLimit::Exclusive
                                    },
                                );
                            });
                        });
                    } else {
                        let inclusive = self.temp();
                        self.after_expr(iterable, collection, move |this| {
                            for bound in [index, limit, inclusive] {
                                this.note_ownership(bound, OwnershipClass::Counted);
                            }
                            this.emit_field(index, collection, OperandMode::Copy, 0, span);
                            this.emit_field(limit, collection, OperandMode::Copy, 1, span);
                            this.emit_field(inclusive, collection, OperandMode::Copy, 2, span);
                            prepared(this, LoopLimit::Dynamic(inclusive));
                        });
                    }
                } else {
                    self.after_expr(iterable, collection, move |this| {
                        this.emit(Op::Int(index, 0), span);
                        this.emit(Op::IterLen(limit, collection), span);
                        prepared(this, LoopLimit::Exclusive);
                    });
                }
            }
            ast::LoopKind::While {
                condition: cond,
                body,
            } => {
                let top = self.here();
                let mark = self.mark();
                self.after_temp(cond, move |this, test| {
                    this.release(mark);
                    let exit = this.emit(Op::JumpIfFalse(test, 0), span);
                    let scopes = this.frame().scopes.len() as u32;
                    this.frame().loops.push(LoopContext {
                        scopes,
                        breaks: Vec::new(),
                        continues: Vec::new(),
                        inout: None,
                    });
                    let scratch = this.temp();
                    this.after_expr(body, scratch, move |this| {
                        if !matches!(this.ast(this.module()).expr(body).kind, ExprKind::Block(_)) {
                            this.abandon(this.ast(this.module()).expr(body).span);
                        }
                        let ctx = this.frame().loops.pop().expect("loop");
                        this.emit(Op::Jump(top), span);
                        let end = this.here();
                        this.patch(exit, end);
                        for jump in ctx.breaks {
                            this.patch(jump, end);
                        }
                        for jump in ctx.continues {
                            this.patch(jump, top);
                        }
                    });
                });
            }
            ast::LoopKind::Infinite { body } => {
                let top = self.here();
                let scopes = self.frame().scopes.len() as u32;
                self.frame().loops.push(LoopContext {
                    scopes,
                    breaks: Vec::new(),
                    continues: Vec::new(),
                    inout: None,
                });
                let scratch = self.temp();
                self.after_expr(body, scratch, move |this| {
                    if !matches!(this.ast(this.module()).expr(body).kind, ExprKind::Block(_)) {
                        this.abandon(this.ast(this.module()).expr(body).span);
                    }
                    let ctx = this.frame().loops.pop().expect("loop");
                    this.emit(Op::Jump(top), span);
                    let end = this.here();
                    for jump in ctx.breaks {
                        this.patch(jump, end);
                    }
                    for jump in ctx.continues {
                        this.patch(jump, top);
                    }
                });
            }
        }
    }

    fn inout_for(&mut self, pat: PatId, iterable: ExprId, body: ExprId, span: Span) {
        let module = self.module();
        let mark = self.mark();
        let element_ty = self.tables(module).pat_tys[&pat].clone();
        let element_scalar = scalar_type(&element_ty);
        let collection_ownership = self.ownership_class(
            module,
            &Ty::List(Box::new(element_ty)),
            &self.frames.last().expect("an iteration body").param_bounds,
        );
        self.place_of(
            iterable,
            Box::new(move |this, (root, collection_path)| {
                let index = this.temp();
                let limit = this.temp();
                let collection = this.temp();
                this.emit(Op::Int(index, 0), span);
                this.note_ownership(collection, collection_ownership);
                this.emit(
                    Op::Load(
                        collection,
                        Operand {
                            place: Place {
                                root,
                                path: collection_path,
                            },
                            mode: if collection_ownership == OwnershipClass::Linear {
                                OperandMode::Borrow
                            } else {
                                OperandMode::Copy
                            },
                        },
                    ),
                    span,
                );
                this.emit(Op::IterLen(limit, collection), span);
                this.emit(Op::Release(collection), span);

                let mut element_path = this.program.paths[collection_path as usize].clone();
                element_path.push(Proj::Index(index));
                let element_path = this.intern_path(element_path);
                let Some(PatRes::Binding(binder)) = this.tables(module).pat_res.get(&pat) else {
                    unreachable!("a mutating iteration binder survived checking without one slot")
                };
                let binder = *binder;
                let commit = InoutCommit {
                    root,
                    path: element_path,
                    binder,
                };

                let top = this.here();
                let exit = this.emit(Op::JumpIfIntGe(index, limit, 0), span);
                let ownership = this
                    .frames
                    .last()
                    .expect("an iteration body")
                    .slot_ownership[binder as usize];
                this.note_ownership(binder, ownership);
                this.set_scalar_hint(binder, element_scalar);
                let acquisition = this.here() as usize;
                this.emit(
                    Op::Load(
                        binder,
                        Operand {
                            place: Place {
                                root,
                                path: element_path,
                            },
                            mode: OperandMode::Move,
                        },
                    ),
                    span,
                );

                this.frame()
                    .acquisitions
                    .push(super::super::memory::Acquisition {
                        pc: acquisition,
                        reg: binder,
                        binding: true,
                    });
                let scopes = this.frame().scopes.len() as u32;
                this.frame().loops.push(LoopContext {
                    scopes,
                    breaks: Vec::new(),
                    continues: Vec::new(),
                    inout: Some(commit),
                });
                let scratch = this.temp();
                this.after_expr(body, scratch, move |this| {
                    if !matches!(this.ast(module).expr(body).kind, ExprKind::Block(_)) {
                        this.abandon(this.ast(module).expr(body).span);
                    }
                    let ctx = this.frame().loops.pop().expect("loop");

                    let step = this.here();
                    this.emit_inout_commit(commit, span);
                    this.emit(Op::IncrementInt(index, top), span);

                    let break_step = this.here();
                    this.emit_inout_commit(commit, span);
                    let break_exit = this.emit(Op::Jump(0), span);

                    let end = this.here();
                    this.patch(exit, end);
                    this.patch(break_exit, end);
                    for jump in ctx.breaks {
                        this.patch(jump, break_step);
                    }
                    for jump in ctx.continues {
                        this.patch(jump, step);
                    }
                    this.release(mark);
                });
            }),
        );
    }
}
