use crate::ast::{self, ExprKind};
use crate::check::CallTarget;
use crate::check::types::Ty;
use crate::check::world::CleanupHold;
use wizir::code::{Callee, Mode as OperandMode, Op, Operand, OwnershipClass, Proj, Reg, Shape};
use wizir::ids::FnId;
use wizir::ids::{ExprId, PatId, Site};

use super::{At, Compiler, LoopContext, LoopLimit};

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
    /// The loop owns its iterable until it ends: a linear one by consuming it, a copyable one
    /// that may reach a channel by holding it ([ADR-0209]).
    owned: bool,
    site: Site,
}

impl Compiler<'_> {
    pub(super) fn loop_statement(&mut self, loop_kind: &ast::LoopKind, site: Site) {
        let at = self.at(site);
        match *loop_kind {
            ast::LoopKind::Iter {
                pat,
                iterable,
                body,
            } => self.for_loop(pat, iterable, body, site),
            ast::LoopKind::While { condition, body } => self.while_loop(condition, body, at),
            ast::LoopKind::Infinite { body } => self.infinite_loop(body, at),
        }
    }

    fn for_loop(&mut self, pat: PatId, iterable: ExprId, body: ExprId, site: Site) {
        let at = self.at(site);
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
        let domain = match (
            self.tables(module).expr_tys.get(&iterable),
            self.checked.world.domains,
        ) {
            (Some(Ty::Struct(id, _)), Some(domains)) if *id == domains.arena => {
                Some(domains.entries)
            }
            _ => None,
        };
        // Only tombstoned containers have positions the cursor steps past ([ADR-0095], [ADR-0097]).
        let tombstoned = matches!(
            self.tables(module).expr_tys.get(&iterable),
            Some(Ty::Map(_, _) | Ty::Set(_))
        );
        let index = self.temp();
        let limit = self.temp();
        let item = self.temp();
        let collection = self.tables(module).iter_slots[&iterable];
        let linear = self.owns_result(iterable);
        let owned = linear
            || self
                .tables(module)
                .expr_tys
                .get(&iterable)
                .is_some_and(|ty| {
                    self.copy_hold(self.module(), ty, &self.frame().param_bounds)
                        != CleanupHold::None
                });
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
            owned,
            site,
        };
        if let Some(window) = self.literal_reversed_range(iterable) {
            self.for_literal_descent(window, for_loop);
        } else if stride {
            self.for_stride_value(iterable, for_loop);
        } else if let Some(entries) = domain {
            self.for_domain(iterable, entries, for_loop);
        } else if !range {
            self.after_expr(iterable, collection, move |this| {
                this.emit(Op::Int(index, 0), at);
                this.emit(Op::IterLen(limit, collection), at);
                this.enter_for_body(for_loop, LoopLimit::Exclusive, Vec::new());
            });
        } else if literal_range {
            self.for_literal_range(iterable, for_loop);
        } else {
            self.for_range_value(iterable, for_loop);
        }
    }

    fn while_loop(&mut self, condition: ExprId, body: ExprId, at: At) {
        let top = self.here();
        let mark = self.mark();
        self.after_temp(condition, move |this, test| {
            this.release(mark);
            let exit = this.emit(Op::JumpIfFalse(test, 0), at);
            this.enter_loop();
            let scratch = this.temp();
            this.after_expr(body, scratch, move |this| {
                let context = this.leave_loop_body(body);
                let latch = this.emit(Op::BackEdge(top), at) as u32;
                let end = this.here();
                this.patch(exit, end);
                this.patch_loop_jumps(context, end, latch);
            });
        });
    }

    fn infinite_loop(&mut self, body: ExprId, at: At) {
        let top = self.here();
        self.enter_loop();
        let scratch = self.temp();
        self.after_expr(body, scratch, move |this| {
            let context = this.leave_loop_body(body);
            let latch = this.emit(Op::BackEdge(top), at) as u32;
            let end = this.here();
            this.patch_loop_jumps(context, end, latch);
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
            site,
            ..
        } = for_loop;
        let at = self.at(site);
        let module = self.module();
        let top = self.here();
        let test = self.temp();
        // Stepping past a trailing tombstone is what ends the loop, so the cursor moves first.
        if tombstoned {
            self.emit(Op::IterAdvance(index, collection), at);
        }
        match limit_kind {
            LoopLimit::Exclusive => {
                exits.push(self.emit(Op::JumpIfIntGe(index, limit, 0), at));
            }
            LoopLimit::Inclusive | LoopLimit::Dynamic(_) => {
                self.emit(Op::Lt(test, index, limit), at);
                let before_limit = self.emit(Op::JumpIfTrue(test, 0), at);
                self.emit(Op::Eq(test, index, limit), at);
                exits.push(self.emit(Op::JumpIfFalse(test, 0), at));
                if let LoopLimit::Dynamic(inclusive) = limit_kind {
                    exits.push(self.emit(Op::JumpIfFalse(inclusive, 0), at));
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
                at,
            );
        } else if linear {
            self.emit(
                Op::IterElem(item, Operand::local(collection, OperandMode::Move), index),
                at,
            );
        } else {
            self.emit(
                Op::IterElem(item, Operand::local(collection, OperandMode::Copy), index),
                at,
            );
        }
        let span = self.ast(module).expr(body).span;
        self.bind(pat, item, At { span, ..at });
        self.enter_loop();
        let scratch = self.temp();
        self.after_expr(body, scratch, move |this| {
            this.close_for_loop(for_loop, limit_kind, top, exits);
        });
    }

    fn for_literal_range(&mut self, iterable: ExprId, for_loop: ForLoop) {
        let ForLoop {
            index, limit, site, ..
        } = for_loop;
        let at = self.at(site);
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
                    at,
                );
                this.emit(
                    Op::Assign(limit, Operand::local(end, OperandMode::Copy)),
                    at,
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
            site,
            ..
        } = for_loop;
        let at = self.at(site);
        let inclusive = self.temp();
        self.after_expr(iterable, collection, move |this| {
            this.read_range(collection, [index, limit, inclusive], at);
            this.enter_for_body(for_loop, LoopLimit::Dynamic(inclusive), Vec::new());
        });
    }

    fn read_range(&mut self, range: Reg, fields: [Reg; 3], at: At) {
        for (field, (dst, rep)) in fields
            .into_iter()
            .zip([Shape::Int, Shape::Int, Shape::Bool])
            .enumerate()
        {
            self.note_ownership(dst, OwnershipClass::None);
            let pc = self.emit_field(dst, range, OperandMode::Copy, Proj::Field(field as u32), at);
            let ty = self.program.types.intern(rep);
            self.narrow(pc, ty);
        }
    }

    fn literal_reversed_range(&self, iterable: ExprId) -> Option<ExprId> {
        let module = self.module();
        let receiver = match &self.ast(module).expr(iterable).kind {
            ExprKind::MethodCall {
                base,
                args,
                optional: false,
                ..
            } if args.is_empty() => *base,
            ExprKind::Call { callee, args, .. } if args.is_empty() => {
                match &self.ast(module).expr(*callee).kind {
                    ExprKind::Field { base, .. }
                        if !self.tables(module).name_resolutions.contains_key(callee) =>
                    {
                        *base
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        let resolution = self.tables(module).call_resolutions.get(&iterable)?;
        let CallTarget::Fn(function) = resolution.target else {
            return None;
        };
        (self.checked.world.is_range_reversal(function)
            && matches!(self.ast(module).expr(receiver).kind, ExprKind::Range { .. }))
        .then_some(receiver)
    }

    fn for_literal_descent(&mut self, window: ExprId, for_loop: ForLoop) {
        let ForLoop { limit, site, .. } = for_loop;
        let at = self.at(site);
        let ExprKind::Range {
            start,
            end,
            inclusive,
        } = self.ast(self.module()).expr(window).kind
        else {
            unreachable!("a literal Range expression")
        };
        self.after_temp(start, move |this, start| {
            this.after_temp(end, move |this, end| {
                this.emit(
                    Op::Assign(limit, Operand::local(start, OperandMode::Copy)),
                    at,
                );
                let exit = if inclusive {
                    this.descend_inclusive(for_loop, end)
                } else {
                    this.descend_exclusive(for_loop, end)
                };
                this.enter_for_body(for_loop, LoopLimit::Descending, vec![exit]);
            });
        });
    }

    /// A domain's loop walks its live entries, which `entries` moves out of it into the loop's slot.
    fn for_domain(&mut self, iterable: ExprId, entries: FnId, for_loop: ForLoop) {
        let ForLoop {
            index,
            limit,
            collection,
            site,
            ..
        } = for_loop;
        let at = self.at(site);
        let entries = self.helper_at(iterable, entries, false);
        self.after_temp(iterable, move |this, domain| {
            this.emit_pending(
                Op::Call(collection, Callee::Fn(entries), domain, 1, 0),
                at,
                &[],
            );
            this.emit(Op::Int(index, 0), at);
            this.emit(Op::IterLen(limit, collection), at);
            this.enter_for_body(for_loop, LoopLimit::Exclusive, Vec::new());
        });
    }

    fn for_stride_value(&mut self, iterable: ExprId, for_loop: ForLoop) {
        let ForLoop {
            index,
            limit,
            collection,
            site,
            ..
        } = for_loop;
        let at = self.at(site);
        let window = self.temp();
        let end = self.temp();
        let inclusive = self.temp();
        self.after_expr(iterable, collection, move |this| {
            let module = this.module();
            this.note_ownership(window, OwnershipClass::Counted);
            this.declare_value(index, module, &Ty::Int);
            let pc = this.emit_field(window, collection, OperandMode::Copy, Proj::Field(0), at);
            let range = this
                .program
                .types
                .intern(Shape::Struct(this.checked.world.range, Vec::new()));
            this.narrow(pc, range);
            this.read_range(window, [limit, end, inclusive], at);
            this.enter_descent(for_loop, end, inclusive);
        });
    }

    fn enter_descent(&mut self, for_loop: ForLoop, end: Reg, inclusive: Reg) {
        let at = self.at(for_loop.site);
        let closed = self.emit(Op::JumpIfTrue(inclusive, 0), at);
        let mut exits = vec![self.descend_exclusive(for_loop, end)];
        let begin = self.emit(Op::Jump(0), at);
        let at_end = self.here();
        self.patch(closed, at_end);
        exits.push(self.descend_inclusive(for_loop, end));
        let top = self.here();
        self.patch(begin, top);
        self.enter_for_body(for_loop, LoopLimit::Descending, exits);
    }

    // An exclusive walk that ends at its start is empty, and stepping below `end` there would overflow.
    fn descend_exclusive(&mut self, for_loop: ForLoop, end: Reg) -> usize {
        let ForLoop {
            index, limit, site, ..
        } = for_loop;
        let at = self.at(site);
        let exit = self.emit(Op::JumpIfIntGe(limit, end, 0), at);
        self.emit(Op::SubIntImm(index, end, 1), at);
        exit
    }

    fn descend_inclusive(&mut self, for_loop: ForLoop, end: Reg) -> usize {
        let ForLoop {
            index, limit, site, ..
        } = for_loop;
        let at = self.at(site);
        let below = self.temp();
        self.emit(
            Op::Assign(index, Operand::local(end, OperandMode::Copy)),
            at,
        );
        self.emit(Op::Lt(below, index, limit), at);
        self.emit(Op::JumpIfTrue(below, 0), at)
    }

    fn enter_loop(&mut self) {
        let scopes = self.frame_mut().scopes.len() as u32;
        let temps = self.mark();
        self.frame_mut().loops.push(LoopContext {
            scopes,
            temps,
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
            owned,
            site,
            ..
        } = for_loop;
        let at = self.at(site);
        let context = self.leave_loop_body(body);
        let step = self.here();
        // The step past an inclusive range's end at `Int.MAX` would overflow, so the loop leaves first.
        let done = match limit_kind {
            LoopLimit::Exclusive => None,
            LoopLimit::Inclusive | LoopLimit::Descending => {
                let reached = self.temp();
                self.emit(Op::Eq(reached, index, limit), at);
                Some(self.emit(Op::JumpIfTrue(reached, 0), at))
            }
            LoopLimit::Dynamic(inclusive) => {
                let exclusive = self.emit(Op::JumpIfFalse(inclusive, 0), at);
                let reached = self.temp();
                self.emit(Op::Eq(reached, index, limit), at);
                let done = self.emit(Op::JumpIfTrue(reached, 0), at);
                let increment = self.here();
                self.patch(exclusive, increment);
                Some(done)
            }
        };
        match limit_kind {
            LoopLimit::Exclusive => {
                self.emit(Op::IncrementInt(index, top), at);
            }
            LoopLimit::Descending => {
                self.emit(Op::SubIntImm(index, index, 1), at);
                self.emit(Op::BackEdge(top), at);
            }
            LoopLimit::Inclusive | LoopLimit::Dynamic(_) => {
                let one = self.temp();
                self.emit(Op::Int(one, 1), at);
                self.emit(Op::AddInt(index, index, one), at);
                self.emit(Op::BackEdge(top), at);
            }
        }
        // The last value's iteration leaves past its step, and its body value still consumes the loop's unit.
        let last = done.map(|jump| (jump, self.emit(Op::BackEdge(0), at)));
        let exhausted = self.here();
        for exit in exits {
            self.patch(exit, exhausted);
        }
        if let Some((jump, charge)) = last {
            self.patch(jump, charge as u32);
            self.patch(charge, exhausted);
        }
        if owned {
            self.abandon(site);
        }
        let end = self.here();
        self.patch_loop_jumps(context, end, step);
    }
}
