use crate::ast::{self, ExprKind, UnOp};
use crate::check::types::Ty;
use crate::check::{CallTarget, CaptureSource, IndexKind};
use wizir::code::{
    Callee, CaptureDecl, CaptureSrc, CaptureStorage, CleanupDrop, CleanupPlan, FailureProbePhase,
    FailureSiteKind, Mode as OperandMode, Numeric, Op, Operand, OwnershipClass, Proj, Reg, Root,
};
use wizir::expr::BinOp;
use wizir::ids::ModuleId;
use wizir::ids::{ExprId, Site};
use wizir::numeric::NumOp;

use super::values::Chain;
use super::{At, Compiler, LoopContext, moved_or_copied};

impl Compiler<'_> {
    pub(super) fn expr_inner(&mut self, expr: ExprId, dst: Reg) {
        let module = self.module();
        let diverging =
            crate::check::diverging_operands(self.tables(module), self.ast(module), expr);
        let ty = self.tables(module).expr_tys.get(&expr);
        self.declare_expr_ownership(module, ty, diverging.is_some(), dst);
        if let Some(operands) = diverging {
            return self.diverging_operands(expr, operands, dst);
        }
        let at = self.at_expr(expr);
        let kind = self.ast(module).expr(expr).kind.clone();
        match kind {
            ExprKind::Missing(_) => unreachable!("missing expressions never survive checking"),
            ExprKind::Int(value) => self.emit_int(dst, value, self.expr_ty(expr), at),
            ExprKind::Float(value) => self.emit_float(dst, value, self.expr_ty(expr), at),
            ExprKind::Bool(value) => {
                self.emit(Op::Bool(dst, value), at);
            }
            ExprKind::Str(parts) => self.string(parts, dst, at),
            ExprKind::Name(_) => self.resolved_name(expr, dst, at),
            ExprKind::Field { base, optional, .. } => {
                self.field_expr(expr, base, optional, dst, at);
            }
            ExprKind::MethodCall {
                base,
                args,
                optional,
                ..
            } => {
                self.method_call_expr(expr, base, args, optional, dst, at);
            }
            ExprKind::Call { callee, args, .. } => self.call_expr(expr, callee, args, dst, at),
            ExprKind::Index { base, index } => self.index_expr(expr, base, index, dst, at),
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => self.range_expr(start, end, inclusive, dst, at),
            ExprKind::Unary { op, operand } => self.unary_expr(op, operand, dst, at),
            ExprKind::Binary { op, lhs, rhs } => self.binary(op, lhs, rhs, dst, at),
            ExprKind::Chain { operands, ops } => self.chain_expr(operands, ops, dst, at),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => self.if_expr(condition, then_branch, else_branch, dst, at),
            ExprKind::Match {
                scrutinee, arms, ..
            } => {
                let mark = self.mark();
                self.after_temp(scrutinee, move |this, value| {
                    this.match_arms(arms.into_iter(), value, dst, at, Vec::new(), mark);
                });
            }
            ExprKind::Block(block) => self.block_expr(expr, block, dst, at),
            ExprKind::Closure { .. } => self.closure_expr(expr, dst, at),
            ExprKind::Hole => self.hole_expr(expr, at),
            ExprKind::Spawn(thunk) => self.spawn_expr(thunk, dst, at),
            ExprKind::Supervise { policy, thunk } => {
                self.supervise_expr(policy, thunk, dst, at);
            }
            ExprKind::Scope { body, .. } => self.scope_expr(expr, body, dst, at),
            ExprKind::Break => {
                let jump = self.leave_loop_scopes(Site::Expr(expr));
                self.frame_mut()
                    .loops
                    .last_mut()
                    .expect("a loop")
                    .breaks
                    .push(jump);
            }
            ExprKind::Continue => {
                let jump = self.leave_loop_scopes(Site::Expr(expr));
                self.frame_mut()
                    .loops
                    .last_mut()
                    .expect("a loop")
                    .continues
                    .push(jump);
            }
            ExprKind::Return(value) => self.return_expr(expr, value, at),
            ExprKind::Try(inner) => self.try_expr(expr, inner, dst, at),
            ExprKind::Tuple(elements) if elements.is_empty() => {
                self.emit(Op::Unit(dst), at);
            }
            ExprKind::List(elements) | ExprKind::Tuple(elements) => {
                self.sequence_expr(expr, elements, dst, at);
            }
            ExprKind::MapLit(entries) => self.map_literal(expr, entries, dst, at),
        }
    }

    fn diverging_operands(&mut self, expr: ExprId, operands: Vec<ExprId>, dst: Reg) {
        let at = self.at_expr(expr);
        self.end_diverging(dst, at, true);
        let mark = self.mark();
        self.defer(move |this| this.release(mark));
        let registers: Vec<Reg> = operands
            .iter()
            .map(|&operand| {
                self.frame_tables()
                    .linear_temp(operand)
                    .unwrap_or_else(|| self.temp())
            })
            .collect();
        for (operand, reg) in operands.into_iter().zip(registers).rev() {
            self.schedule_expr(operand, reg);
        }
    }

    fn declare_expr_ownership(
        &mut self,
        module: ModuleId,
        ty: Option<&Ty>,
        diverges: bool,
        dst: Reg,
    ) {
        // A diverging expression writes no value, so it keeps any class declared for `dst`.
        if diverges || matches!(ty, Some(Ty::Never)) {
            if self
                .frame_mut()
                .ownership
                .get(dst as usize)
                .copied()
                .flatten()
                .is_none()
            {
                self.note_ownership(dst, OwnershipClass::None);
            }
        } else {
            let ownership = ty.map_or(OwnershipClass::None, |ty| {
                self.ownership_class(module, ty, &self.frame().param_bounds)
            });
            self.note_ownership(dst, ownership);
        }
    }

    fn note_expr_field(&mut self, pc: usize, expr: ExprId) {
        let module = self.module();
        if let Some(ty) = self.tables(module).expr_tys.get(&expr) {
            self.note_field(pc, ty);
        }
    }

    fn field_expr(&mut self, expr: ExprId, base: ExprId, optional: bool, dst: Reg, at: At) {
        let module = self.module();
        if self.tables(module).name_resolutions.contains_key(&expr) {
            return self.resolved_name(expr, dst, at);
        }
        if !optional && self.binding_place(expr) {
            let mode = self.source_mode(expr);
            self.place_of(
                expr,
                Box::new(move |this, (root, path)| {
                    let load = this.emit(Op::Load(dst, Operand::at(root, path, mode)), at);
                    this.note_expr_field(load, expr);
                    this.complete_expr(expr, dst, Site::Expr(expr), false);
                }),
            );
            return;
        }
        let mark = self.mark();
        self.after_read(base, move |this, base_reg| {
            let index = this.tables(module).field_resolutions[&expr];
            if !optional {
                let load =
                    this.emit_field(dst, base_reg, OperandMode::Copy, Proj::Field(index), at);
                this.note_expr_field(load, expr);
                this.complete_expr(expr, dst, Site::Expr(expr), false);
                this.release(mark);
                return;
            }
            let to_none = this.jump_unless_some(base_reg, at);
            let payload = this.borrow_payload(base, base_reg, at);
            this.emit_field(dst, payload, OperandMode::Copy, Proj::Field(index), at);
            this.join_optional(expr, dst, to_none, at);
            this.complete_expr(expr, dst, Site::Expr(expr), false);
            this.release(mark);
        });
    }

    fn method_call_expr(
        &mut self,
        expr: ExprId,
        base: ExprId,
        args: Vec<ast::Arg>,
        optional: bool,
        dst: Reg,
        at: At,
    ) {
        let module = self.module();
        let target = self
            .tables(module)
            .call_resolutions
            .get(&expr)
            .map(|resolution| resolution.target);
        if matches!(target, Some(CallTarget::Value)) {
            self.call_field_value(expr, base, args, optional, dst, at);
        } else {
            self.call(expr, Some(base), args, optional, dst, at);
        }
    }

    fn call_expr(&mut self, expr: ExprId, callee: ExprId, args: Vec<ast::Arg>, dst: Reg, at: At) {
        let module = self.module();
        let target = self
            .tables(module)
            .call_resolutions
            .get(&expr)
            .map(|resolution| resolution.target);
        if let Some(CallTarget::Value) = target {
            return self.call_value(expr, callee, args, dst, at);
        }
        // `a.f(b)` parses as a call of a field expression; the checker says which is the receiver.
        let receiver = match &self.ast(module).expr(callee).kind {
            ExprKind::Field { base, .. }
                if !self.tables(module).name_resolutions.contains_key(&callee) =>
            {
                Some(*base)
            }
            _ => None,
        };
        self.call(expr, receiver, args, false, dst, at);
    }

    fn index_expr(&mut self, expr: ExprId, base: ExprId, index: ExprId, dst: Reg, at: At) {
        let module = self.module();
        let mark = self.mark();
        let kind = self.tables(module).index_kind[&expr];
        let hop = self.domain_hop(kind);
        let written = base;
        self.after_read(base, move |this, base| {
            this.after_temp(index, move |this, index| {
                let path = if let Some((prefix, link)) = hop {
                    let (guard, path) = this.slot_guard(expr, written, prefix, index, link);
                    this.emit_slot_guards(Root::Local(base), &[guard], at);
                    path
                } else {
                    vec![match kind {
                        IndexKind::ListIndex => Proj::Index(index),
                        IndexKind::MapKey => Proj::Key(index),
                        IndexKind::ListSlice => Proj::Slice(index),
                        IndexKind::Slot | IndexKind::Node | IndexKind::Link => {
                            unreachable!("a domain index is a hop")
                        }
                    }]
                };
                let path = this.intern_path(path);
                this.emit(
                    Op::ReadPath(dst, Operand::at(Root::Local(base), path, OperandMode::Copy)),
                    at,
                );
                this.complete_expr(expr, dst, Site::Expr(expr), false);
                this.release(mark);
            });
        });
    }

    fn range_expr(&mut self, start: ExprId, end: ExprId, inclusive: bool, dst: Reg, at: At) {
        let mark = self.mark();
        let fields = self.temps(3);
        self.after_expr(start, fields, move |this| {
            this.after_expr(end, fields + 1, move |this| {
                this.emit(Op::Bool(fields + 2, inclusive), at);
                this.emit(
                    Op::Call(dst, Callee::Struct(this.checked.world.range), fields, 3, 0),
                    at,
                );
                this.release(mark);
            });
        });
    }

    fn unary_expr(&mut self, op: UnOp, operand: ExprId, dst: Reg, at: At) {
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
            this.emit(op, at);
            this.release(mark);
        });
    }

    fn chain_expr(&mut self, operands: Vec<ExprId>, ops: Vec<BinOp>, dst: Reg, at: At) {
        let mark = self.mark();
        let chain = Chain {
            operands,
            ops,
            exits: Vec::new(),
            dst,
            mark,
            at,
        };
        self.chain(chain, None, 0);
    }

    fn if_expr(
        &mut self,
        condition: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
        dst: Reg,
        at: At,
    ) {
        let mark = self.mark();
        self.after_temp(condition, move |this, condition_reg| {
            this.release(mark);
            let jump_else = this.emit(Op::JumpIfFalse(condition_reg, 0), at);
            this.after_expr(then_branch, dst, move |this| {
                let jump_end = this.emit(Op::Jump(0), at);
                let else_at = this.here();
                this.patch(jump_else, else_at);
                this.defer(move |this| {
                    let end = this.here();
                    this.patch(jump_end, end);
                });
                match else_branch {
                    Some(other) => this.schedule_expr(other, dst),
                    None => {
                        this.emit(Op::Unit(dst), at);
                    }
                }
            });
        });
    }

    fn block_expr(&mut self, expr: ExprId, block: ast::Block, dst: Reg, at: At) {
        self.defer(move |this| this.complete_expr(expr, dst, Site::Expr(expr), false));
        match block.tail {
            Some(tail) => self.schedule_expr(tail, dst),
            None => self.defer(move |this| {
                this.emit(Op::Unit(dst), at);
            }),
        }
        for (index, statement) in block.statements.into_iter().enumerate().rev() {
            let site = Site::Stmt(expr, index as u32);
            self.defer(move |this| this.statement(site, statement));
        }
    }

    fn closure_expr(&mut self, expr: ExprId, dst: Reg, at: At) {
        let module = self.module();
        let body = self.closure_body(module, expr);
        let info = self.tables(module).closures.get(&expr);
        let escaping = info.is_some_and(|closure| closure.escaping);
        let capture_cells = info
            .map(|closure| closure.capture_cells.clone())
            .unwrap_or_default();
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
        // Each capture with the checker's index, which its cell and move facts are keyed by.
        let roots: Vec<(usize, Root)> = info
            .map(|closure| closure.captures.clone())
            .unwrap_or_default()
            .iter()
            .enumerate()
            .skip(self.dictionary_captures() as usize)
            .map(|(index, source)| {
                let root = match *source {
                    CaptureSource::Local(slot) => Root::Local(slot),
                    CaptureSource::Capture(outer) => self.capture_root(outer),
                };
                (index, root)
            })
            .collect();
        let declarations = roots
            .iter()
            .map(|&(index, root)| {
                let frame = self.frame();
                let (ownership, ty) = match root {
                    Root::Local(slot) => (
                        frame.slot_ownership[slot as usize],
                        frame.slot_types[slot as usize],
                    ),
                    Root::Capture(index) => {
                        let capture = frame.captures[index as usize];
                        (capture.ownership, capture.ty)
                    }
                };
                CaptureDecl {
                    storage: if !escaping || capture_cells.contains(&(index as u32)) {
                        CaptureStorage::Cell
                    } else {
                        CaptureStorage::Snapshot
                    },
                    ownership,
                    ty,
                }
            })
            .collect();
        self.program.bodies[body.0 as usize].captures = declarations;
        let sources: Vec<CaptureSrc> = roots
            .into_iter()
            .map(|(index, root)| {
                // An immutable guard binding is still a loan. Box its copy only if captured.
                let guard_view = match root {
                    Root::Local(slot) => self.guard_view(slot).map(Root::Local),
                    Root::Capture(_) => None,
                };
                let source = guard_view.unwrap_or(root);
                let boxed = capture_cells.contains(&(index as u32));
                if !escaping && guard_view.is_none() {
                    CaptureSrc::Shared(source)
                } else if !escaping || boxed {
                    CaptureSrc::Boxed(source)
                } else {
                    CaptureSrc::Snapshot(Operand::new(
                        source,
                        moved_or_copied(moved.contains(&(index as u32))),
                    ))
                }
            })
            .collect();
        let captures = self.program.push_captures(sources);
        self.emit(Op::Closure(dst, body, captures), at);
    }

    fn hole_expr(&mut self, expr: ExprId, at: At) {
        let module = self.module();
        let text = hole_message(self.checked.tables(module), expr);
        let pool = self.program.intern_string(&text);
        let reg = self.temp();
        self.emit(Op::Str(reg, pool), at);
        self.emit(Op::Panic(reg), at);
    }

    fn spawn_expr(&mut self, thunk: ExprId, dst: Reg, at: At) {
        let mark = self.mark();
        self.after_temp(thunk, move |this, closure| {
            this.emit_child(Op::Spawn(dst, closure), closure, at);
            this.release(mark);
        });
    }

    fn supervise_expr(&mut self, policy: Option<ExprId>, thunk: ExprId, dst: Reg, at: At) {
        let mark = self.mark();
        let run = move |this: &mut Self, closure: Reg, policy: Option<Reg>| {
            this.emit_child(Op::Supervise(dst, closure, policy), closure, at);
            this.release(mark);
        };
        match policy {
            None => self.after_temp(thunk, move |this, closure| run(this, closure, None)),
            Some(policy) => self.after_temp(policy, move |this, policy| {
                this.after_temp(thunk, move |this, closure| run(this, closure, Some(policy)));
            }),
        }
    }

    fn emit_child(&mut self, op: Op, closure: Reg, at: At) {
        if self
            .frame_mut()
            .ownership
            .get(closure as usize)
            .is_some_and(|class| class.is_some_and(OwnershipClass::is_linear))
        {
            // A refused child leaves what it took with the closure.
            let resume = self.scope_plan(at.site);
            let mut entries = vec![self.owner(closure)];
            entries.extend(self.program.cleanups[resume as usize].entries.clone());
            let plan = self.intern_plan(CleanupPlan::pending_call(entries, resume));
            self.emit_planned(op, at, plan);
        } else {
            self.emit(op, at);
        }
    }

    fn scope_expr(&mut self, expr: ExprId, body: ExprId, dst: Reg, at: At) {
        let entry = self
            .frame_tables()
            .pre_call_drops(expr)
            .into_iter()
            .flatten()
            .filter_map(|drop| self.owner_drop(drop).map(|drop| drop.slot))
            .collect();
        self.emit(Op::ScopeEnter, at);
        self.frame_mut().scopes.push(entry);
        self.after_expr(body, dst, move |this| {
            this.frame_mut().scopes.pop();
            this.emit(Op::ScopeExit, at);
        });
    }

    fn leave_loop_scopes(&mut self, site: Site) -> usize {
        let LoopContext { scopes, temps, .. } = *self.frame().loops.last().expect("a loop");
        self.leave_scopes(site, scopes, self.left_temps(temps));
        let at = self.at(site);
        self.emit(Op::Jump(0), at)
    }

    fn return_expr(&mut self, expr: ExprId, value: Option<ExprId>, at: At) {
        let finish = move |this: &mut Self, reg| {
            this.consume_temp(reg);
            this.leave_scopes(Site::Expr(expr), 0, this.left_temps(0));
            this.emit(Op::Return(reg), at);
        };
        if let Some(value) = value {
            self.after_temp(value, finish);
        } else {
            let reg = self.temp();
            self.emit(Op::Unit(reg), at);
            finish(self, reg);
        }
    }

    fn try_expr(&mut self, expr: ExprId, inner: ExprId, dst: Reg, at: At) {
        let module = self.module();
        let mark = self.mark();
        self.after_temp(inner, move |this, value| {
            this.consume_temp(value);
            let result = this.checked.world.result;
            let is_err = this.temp();
            this.emit(Op::IsVariant(is_err, value, result, 1), at);
            let skip = this.emit(Op::JumpIfFalse(is_err, 0), at);
            let site = this.failure_site(FailureSiteKind::TryPropagation, at.span);
            this.failure_probe(
                skip,
                site,
                FailureProbePhase::OutcomeBranch {
                    failure_when_taken: false,
                },
            );
            // An error passed on as it is returns the operand's own value only when that value is
            // already of the body's result type; otherwise its payload is wrapped again.
            let result_type = this.frame().result_type;
            let operand_ty = this.expr_ty(inner).cloned().unwrap_or(Ty::Error);
            let operand_type = this.type_of(&operand_ty);
            let returned = if this.tables(module).call_resolutions.contains_key(&expr) {
                this.convert_error(expr, inner, value, at)
            } else if operand_type == result_type {
                value
            } else {
                let closed = this.close(&operand_ty).into_owned();
                let Ty::Enum(_, parts) = &closed else {
                    unreachable!("a checked try operand is a Result")
                };
                let error_ty = parts[1].clone();
                let ownership = this.ownership_class(module, &error_ty, &this.frame().param_bounds);
                let window = this.temp();
                this.move_error_into_window(inner, value, window, &error_ty, at);
                this.wrap_converted_error(window, ownership, at)
            };
            if returned != value {
                let pc = this.frame().code.len() - 1;
                this.narrow(pc, result_type);
            }
            this.leave_scopes(Site::Expr(expr), 0, this.left_temps(0));
            let signal = this.emit(Op::Return(returned), at);
            this.failure_probe(signal, site, FailureProbePhase::Signal);
            let ok_at = this.here();
            this.patch(skip, ok_at);
            let moved = this.frame_tables().linear_expr(expr);
            this.emit_field(dst, value, moved_or_copied(moved), Proj::Payload(0, 0), at);
            if this.frame_tables().linear_expr(inner) && this.owns_residue(value) {
                let plan = this.intern_plan(CleanupPlan::scope(vec![CleanupDrop {
                    moved: if moved { vec![vec![0]] } else { Vec::new() },
                    ..this.owner(value)
                }]));
                let scratch = this.temp();
                this.emit(Op::Cleanup(scratch, plan), at);
            }
            this.release(mark);
        });
    }

    fn sequence_expr(&mut self, expr: ExprId, elements: Vec<ExprId>, dst: Reg, at: At) {
        let module = self.module();
        let mark = self.mark();
        let tuple = matches!(self.ast(module).expr(expr).kind, ExprKind::Tuple(_));
        let count = elements.len() as u32;
        self.expr_values(
            elements.into_iter(),
            Vec::new(),
            Box::new(move |this, values| {
                let start = this.temps(count);
                this.move_all_into(start, values, at);
                this.emit(
                    if tuple {
                        Op::Tuple(dst, start, count)
                    } else {
                        Op::List(dst, start, count)
                    },
                    at,
                );
                this.release(mark);
            }),
        );
    }

    fn map_literal(&mut self, expr: ExprId, entries: Vec<(ExprId, ExprId)>, dst: Reg, at: At) {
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
                this.move_all_into(start, values, at);
                let cleanup_displaced = this.frame_tables().linear_expr(expr);
                this.emit(Op::MapLit(dst, start, count, cleanup_displaced), at);
                this.release(mark);
            }),
        );
    }
}

/// What a hole says when a program reaches one: the type its warning named.
fn hole_message(tables: &crate::check::ModuleTables, expr: ExprId) -> String {
    let hole = tables
        .holes
        .iter()
        .find(|hole| hole.expr == expr)
        .expect("every checked hole is recorded");
    match &hole.expected {
        Some(text) => format!("reached a hole: `???` here has to be {text}"),
        None => "reached a hole".to_string(),
    }
}
