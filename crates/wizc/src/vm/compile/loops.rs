use crate::ast::{self, ExprId, ExprKind, PatId};
use crate::check::types::Ty;
use crate::span::Span;
use crate::vm::code::{Mode as OperandMode, Op, Operand, OwnershipClass, Reg};

use super::{Compiler, LoopContext, LoopLimit};

#[derive(Clone, Copy)]
struct ForLoop {
    pat: PatId,
    body: ExprId,
    index: Reg,
    limit: Reg,
    item: Reg,
    collection: Reg,
    range: bool,
    tombstoned: bool,
    linear: bool,
    span: Span,
}

impl Compiler<'_> {
    pub(super) fn loop_statement(&mut self, loop_kind: &ast::LoopKind, span: Span) {
        match *loop_kind {
            ast::LoopKind::Iter {
                pat,
                iterable,
                body,
            } => self.for_loop(pat, iterable, body, span),
            ast::LoopKind::While { condition, body } => self.while_loop(condition, body, span),
            ast::LoopKind::Infinite { body } => self.infinite_loop(body, span),
        }
    }

    fn for_loop(&mut self, pat: PatId, iterable: ExprId, body: ExprId, span: Span) {
        let module = self.module();
        let literal_range = matches!(self.ast(module).expr(iterable).kind, ExprKind::Range { .. });
        let range = matches!(
            self.tables(module).expr_tys.get(&iterable),
            Some(Ty::Struct(id, _)) if *id == self.checked.world.range
        );
        let stride = matches!(
            self.tables(module).expr_tys.get(&iterable),
            Some(Ty::Struct(id, _)) if Some(*id) == self.checked.world.stride()
        );
        // Only tombstoned containers have positions the cursor steps past ([ADR-0095], [ADR-0097]).
        let tombstoned = matches!(
            self.tables(module).expr_tys.get(&iterable),
            Some(Ty::Map(_, _) | Ty::Set(_))
        );
        let index = self.temp();
        let limit = self.temp();
        let item = self.temp();
        let collection = self.tables(module).iter_slots[&iterable];
        let linear = self.frame_tables().linear_expr(iterable);
        let for_loop = ForLoop {
            pat,
            body,
            index,
            limit,
            item,
            collection,
            range: range || stride,
            tombstoned,
            linear,
            span,
        };
        if stride {
            self.for_stride_value(iterable, for_loop);
        } else if !range {
            self.after_expr(iterable, collection, move |this| {
                this.emit(Op::Int(index, 0), span);
                this.emit(Op::IterLen(limit, collection), span);
                this.enter_for_body(for_loop, LoopLimit::Exclusive, Vec::new());
            });
        } else if literal_range {
            self.for_literal_range(iterable, for_loop);
        } else {
            self.for_range_value(iterable, for_loop);
        }
    }

    fn while_loop(&mut self, condition: ExprId, body: ExprId, span: Span) {
        let top = self.here();
        let mark = self.mark();
        self.after_temp(condition, move |this, test| {
            this.release(mark);
            let exit = this.emit(Op::JumpIfFalse(test, 0), span);
            this.enter_loop();
            let scratch = this.temp();
            this.after_expr(body, scratch, move |this| {
                let context = this.leave_loop_body(body);
                this.emit(Op::Jump(top), span);
                let end = this.here();
                this.patch(exit, end);
                this.patch_loop_jumps(context, end, top);
            });
        });
    }

    fn infinite_loop(&mut self, body: ExprId, span: Span) {
        let top = self.here();
        self.enter_loop();
        let scratch = self.temp();
        self.after_expr(body, scratch, move |this| {
            let context = this.leave_loop_body(body);
            this.emit(Op::Jump(top), span);
            let end = this.here();
            this.patch_loop_jumps(context, end, top);
        });
    }

    fn enter_for_body(&mut self, for_loop: ForLoop, limit_kind: LoopLimit, mut exits: Vec<usize>) {
        let ForLoop {
            pat,
            body,
            index,
            limit,
            item,
            collection,
            range,
            tombstoned,
            linear,
            span,
        } = for_loop;
        let module = self.module();
        let top = self.here();
        let test = self.temp();
        // Stepping past a trailing tombstone is what ends the loop, so the cursor moves first.
        if tombstoned {
            self.emit(Op::IterAdvance(index, collection), span);
        }
        match limit_kind {
            LoopLimit::Exclusive => {
                exits.push(self.emit(Op::JumpIfIntGe(index, limit, 0), span));
            }
            LoopLimit::Inclusive | LoopLimit::Dynamic(_) => {
                self.emit(Op::Lt(test, index, limit), span);
                let before_limit = self.emit(Op::JumpIfTrue(test, 0), span);
                self.emit(Op::Eq(test, index, limit), span);
                exits.push(self.emit(Op::JumpIfFalse(test, 0), span));
                if let LoopLimit::Dynamic(inclusive) = limit_kind {
                    exits.push(self.emit(Op::JumpIfFalse(inclusive, 0), span));
                }
                let enter = self.here();
                self.patch(before_limit, enter);
            }
            LoopLimit::Descending => {}
        }
        let ty = &self.tables(module).pat_tys[&pat];
        self.declare_value(item, module, ty);
        if range {
            self.emit(
                Op::Assign(item, Operand::local(index, OperandMode::Copy)),
                span,
            );
        } else if linear {
            self.emit(
                Op::IterElem(item, Operand::local(collection, OperandMode::Move), index),
                span,
            );
        } else {
            self.emit(
                Op::IterElem(item, Operand::local(collection, OperandMode::Copy), index),
                span,
            );
        }
        self.bind(pat, item, span);
        self.enter_loop();
        let scratch = self.temp();
        self.after_expr(body, scratch, move |this| {
            this.close_for_loop(for_loop, limit_kind, top, exits);
        });
    }

    fn for_literal_range(&mut self, iterable: ExprId, for_loop: ForLoop) {
        let ForLoop {
            index, limit, span, ..
        } = for_loop;
        let ExprKind::Range {
            start,
            end,
            inclusive,
        } = self.ast(self.module()).expr(iterable).kind
        else {
            unreachable!("a literal Range expression")
        };
        let limit_kind = if inclusive {
            LoopLimit::Inclusive
        } else {
            LoopLimit::Exclusive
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
                this.enter_for_body(for_loop, limit_kind, Vec::new());
            });
        });
    }

    fn for_range_value(&mut self, iterable: ExprId, for_loop: ForLoop) {
        let ForLoop {
            index,
            limit,
            collection,
            span,
            ..
        } = for_loop;
        let inclusive = self.temp();
        self.after_expr(iterable, collection, move |this| {
            for bound in [index, limit, inclusive] {
                this.note_ownership(bound, OwnershipClass::Counted);
            }
            this.emit_field(index, collection, OperandMode::Copy, 0, span);
            this.emit_field(limit, collection, OperandMode::Copy, 1, span);
            this.emit_field(inclusive, collection, OperandMode::Copy, 2, span);
            this.enter_for_body(for_loop, LoopLimit::Dynamic(inclusive), Vec::new());
        });
    }

    fn for_stride_value(&mut self, iterable: ExprId, for_loop: ForLoop) {
        let ForLoop {
            index,
            limit,
            collection,
            span,
            ..
        } = for_loop;
        let window = self.temp();
        let end = self.temp();
        let inclusive = self.temp();
        self.after_expr(iterable, collection, move |this| {
            for bound in [window, index, limit, end, inclusive] {
                this.note_ownership(bound, OwnershipClass::Counted);
            }
            this.emit_field(window, collection, OperandMode::Copy, 0, span);
            this.emit_field(limit, window, OperandMode::Copy, 0, span);
            this.emit_field(end, window, OperandMode::Copy, 1, span);
            this.emit_field(inclusive, window, OperandMode::Copy, 2, span);
            // A walk is empty when `end` is below `start`, or equal to it and exclusive.
            let test = this.temp();
            let mut exits = Vec::new();
            this.emit(Op::Lt(test, end, limit), span);
            exits.push(this.emit(Op::JumpIfTrue(test, 0), span));
            this.emit(Op::Eq(test, end, limit), span);
            let ordered = this.emit(Op::JumpIfFalse(test, 0), span);
            exits.push(this.emit(Op::JumpIfFalse(inclusive, 0), span));
            let first = this.here();
            this.patch(ordered, first);
            let closed = this.emit(Op::JumpIfTrue(inclusive, 0), span);
            this.emit(Op::SubIntImm(index, end, 1), span);
            let begin = this.emit(Op::Jump(0), span);
            let at_end = this.here();
            this.patch(closed, at_end);
            this.emit(Op::AddIntImm(index, end, 0), span);
            let top = this.here();
            this.patch(begin, top);
            this.enter_for_body(for_loop, LoopLimit::Descending, exits);
        });
    }

    fn enter_loop(&mut self) {
        let scopes = self.frame_mut().scopes.len() as u32;
        self.frame_mut().loops.push(LoopContext {
            scopes,
            breaks: Vec::new(),
            continues: Vec::new(),
        });
    }

    fn leave_loop_body(&mut self, body: ExprId) -> LoopContext {
        self.abandon_unless_block(body);
        self.frame_mut().loops.pop().expect("loop")
    }

    fn patch_loop_jumps(&mut self, context: LoopContext, breaks_to: u32, continues_to: u32) {
        for jump in context.breaks {
            self.patch(jump, breaks_to);
        }
        for jump in context.continues {
            self.patch(jump, continues_to);
        }
    }

    fn close_for_loop(
        &mut self,
        for_loop: ForLoop,
        limit_kind: LoopLimit,
        top: u32,
        exits: Vec<usize>,
    ) {
        let ForLoop {
            body,
            index,
            limit,
            linear,
            span,
            ..
        } = for_loop;
        let context = self.leave_loop_body(body);
        let step = self.here();
        // The step past an inclusive range's end at `Int.MAX` would overflow, so the loop leaves first.
        let done = match limit_kind {
            LoopLimit::Exclusive => None,
            LoopLimit::Inclusive | LoopLimit::Descending => {
                let reached = self.temp();
                self.emit(Op::Eq(reached, index, limit), span);
                Some(self.emit(Op::JumpIfTrue(reached, 0), span))
            }
            LoopLimit::Dynamic(inclusive) => {
                let exclusive = self.emit(Op::JumpIfFalse(inclusive, 0), span);
                let reached = self.temp();
                self.emit(Op::Eq(reached, index, limit), span);
                let done = self.emit(Op::JumpIfTrue(reached, 0), span);
                let increment = self.here();
                self.patch(exclusive, increment);
                Some(done)
            }
        };
        match limit_kind {
            LoopLimit::Exclusive => {
                self.emit(Op::IncrementInt(index, top), span);
            }
            LoopLimit::Descending => {
                self.emit(Op::SubIntImm(index, index, 1), span);
                self.emit(Op::Jump(top), span);
            }
            LoopLimit::Inclusive | LoopLimit::Dynamic(_) => {
                let one = self.temp();
                self.emit(Op::Int(one, 1), span);
                self.emit(Op::AddInt(index, index, one), span);
                self.emit(Op::Jump(top), span);
            }
        }
        let exhausted = self.here();
        for exit in exits {
            self.patch(exit, exhausted);
        }
        if let Some(jump) = done {
            self.patch(jump, exhausted);
        }
        if linear {
            self.abandon(span);
        }
        let end = self.here();
        self.patch_loop_jumps(context, end, step);
    }
}
