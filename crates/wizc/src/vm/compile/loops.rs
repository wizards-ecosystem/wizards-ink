use crate::ast::{self, ExprId, ExprKind, PatId};
use crate::check::PatRes;
use crate::check::types::Ty;
use crate::span::Span;
use crate::vm::code::{
    Mode as OperandMode, Op, Operand, OwnershipClass, Place, Proj, Reg, Root, ScalarType,
};

use super::{Compiler, InoutCommit, LoopContext, LoopLimit, scalar_type};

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

#[derive(Clone, Copy)]
struct InoutFor {
    pat: PatId,
    body: ExprId,
    element_scalar: Option<ScalarType>,
    collection_ownership: OwnershipClass,
    mark: u32,
    place_span: Span,
    span: Span,
}

impl Compiler<'_> {
    pub(super) fn loop_statement(&mut self, loop_kind: &ast::LoopKind, span: Span) {
        match *loop_kind {
            ast::LoopKind::Iter {
                inout: true,
                pat,
                iterable,
                body,
            } => self.inout_for(pat, iterable, body, span),
            ast::LoopKind::Iter {
                pat,
                iterable,
                body,
                ..
            } => self.for_loop(pat, iterable, body, span),
            ast::LoopKind::While { condition, body } => self.while_loop(condition, body, span),
            ast::LoopKind::Infinite { body } => self.infinite_loop(body, span),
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
            &self.frame().param_bounds,
        );
        let for_loop = InoutFor {
            pat,
            body,
            element_scalar,
            collection_ownership,
            mark,
            place_span: self.ast(module).expr(iterable).span,
            span,
        };
        self.place_of(
            iterable,
            Box::new(move |this, (root, collection_path)| {
                this.inout_loop(for_loop, root, collection_path);
            }),
        );
    }

    fn for_loop(&mut self, pat: PatId, iterable: ExprId, body: ExprId, span: Span) {
        let module = self.module();
        let literal_range = matches!(self.ast(module).expr(iterable).kind, ExprKind::Range { .. });
        let range = matches!(
            self.tables(module).expr_tys.get(&iterable),
            Some(Ty::Struct(id, _)) if *id == self.checked.world.range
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
        let linear = self.ownership().linear_expr(iterable);
        let for_loop = ForLoop {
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
        };
        if !range {
            self.after_expr(iterable, collection, move |this| {
                this.emit(Op::Int(index, 0), span);
                this.emit(Op::IterLen(limit, collection), span);
                this.enter_for_body(for_loop, LoopLimit::Exclusive);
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
            this.enter_loop(None);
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
        self.enter_loop(None);
        let scratch = self.temp();
        self.after_expr(body, scratch, move |this| {
            let context = this.leave_loop_body(body);
            this.emit(Op::Jump(top), span);
            let end = this.here();
            this.patch_loop_jumps(context, end, top);
        });
    }

    fn inout_loop(&mut self, for_loop: InoutFor, root: Root, collection_path: u32) {
        let InoutFor {
            pat,
            body,
            element_scalar,
            collection_ownership,
            mark,
            place_span,
            span,
        } = for_loop;
        let module = self.module();
        let index = self.temp();
        let limit = self.temp();
        let collection = self.temp();
        self.emit(Op::Int(index, 0), span);
        self.note_ownership(collection, collection_ownership);
        self.emit(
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
            place_span,
        );
        self.emit(Op::IterLen(limit, collection), span);
        self.emit(Op::Release(collection), span);

        let mut element_path = self.program.paths[collection_path as usize].clone();
        element_path.push(Proj::Index(index));
        let element_path = self.intern_path(element_path);
        let Some(PatRes::Binding(binder)) = self.tables(module).pattern_resolutions.get(&pat)
        else {
            unreachable!("a mutating iteration binder survived checking without one slot")
        };
        let binder = *binder;
        let commit = InoutCommit {
            root,
            path: element_path,
            binder,
        };

        let top = self.here();
        let exit = self.emit(Op::JumpIfIntGe(index, limit, 0), span);
        let ownership = self.frame().slot_ownership[binder as usize];
        self.note_ownership(binder, ownership);
        self.set_scalar_hint(binder, element_scalar);
        let acquisition = self.here() as usize;
        self.emit(
            Op::Load(binder, Operand::at(root, element_path, OperandMode::Move)),
            span,
        );

        self.frame_mut()
            .acquisitions
            .push(crate::vm::memory::Acquisition {
                pc: acquisition,
                reg: binder,
                binding: true,
            });
        self.enter_loop(Some(commit));
        let scratch = self.temp();
        self.after_expr(body, scratch, move |this| {
            let context = this.leave_loop_body(body);
            let step = this.here();
            this.emit_inout_commit(commit, span);
            this.emit(Op::IncrementInt(index, top), span);

            let break_step = this.here();
            this.emit_inout_commit(commit, span);
            let break_exit = this.emit(Op::Jump(0), span);

            let end = this.here();
            this.patch(exit, end);
            this.patch(break_exit, end);
            this.patch_loop_jumps(context, break_step, step);
            this.release(mark);
        });
    }

    fn enter_for_body(&mut self, for_loop: ForLoop, limit_kind: LoopLimit) {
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
        let mut exits = Vec::new();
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
        self.enter_loop(None);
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
                this.enter_for_body(for_loop, limit_kind);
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
            this.enter_for_body(for_loop, LoopLimit::Dynamic(inclusive));
        });
    }

    fn enter_loop(&mut self, inout: Option<InoutCommit>) {
        let scopes = self.frame_mut().scopes.len() as u32;
        self.frame_mut().loops.push(LoopContext {
            scopes,
            breaks: Vec::new(),
            continues: Vec::new(),
            inout,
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
            LoopLimit::Inclusive => {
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
