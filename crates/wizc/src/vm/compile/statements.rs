use crate::ast::{self, BinOp, ExprId, ExprKind};
use crate::check::types::Ty;
use crate::span::Span;
use crate::vm::code::{
    FailureProbePhase, FailureSiteKind, Mode as OperandMode, Numeric, Op, Operand, OwnershipClass,
    Place, Proj, Reg, Root,
};

use super::Compiler;

impl Compiler<'_> {
    pub(super) fn statement(&mut self, statement: ast::Stmt) {
        let span = statement.span;
        let mark = self.mark();
        self.defer(move |this| this.release(mark));
        match statement.kind {
            ast::StmtKind::RejectedFunction(_) => {
                unreachable!("rejected declaration survived checking")
            }
            ast::StmtKind::Let { target, value, .. } => self.after_temp(value, move |this, reg| {
                this.bind(target, reg, span);
                this.abandon(span);
            }),
            ast::StmtKind::Assign { target, op, value } => self.assign(target, op, value, span),
            ast::StmtKind::Expr(expr) => {
                self.after_temp(expr, move |this, result| {
                    this.complete_expr(expr, result, span, true);
                });
            }
            ast::StmtKind::Loop(loop_kind) => self.loop_statement(&loop_kind, span),
            ast::StmtKind::Assert { condition, message } => {
                self.assertion(condition, message, span);
            }
        }
    }

    fn assign(&mut self, target: ExprId, op: Option<BinOp>, value: ExprId, span: Span) {
        let module = self.module();
        let source_mode = self.source_mode(value);
        if let ExprKind::Tuple(targets) = self.ast(module).expr(target).kind.clone() {
            self.after_temp(value, move |this, source| {
                let targets = this.flatten_tuple_targets(&targets);
                this.tuple_assign(targets.into_iter(), source, value, span);
            });
            return;
        }
        self.place_of(
            target,
            Box::new(move |this, (root, path)| {
                let direct = this.program.paths[path as usize].is_empty();
                let finish = move |this: &mut Self, new| {
                    this.abandon_residue(target, root, path);
                    let source = Operand::local(new, source_mode);
                    let write = if direct {
                        Op::Store(Place { root, path: 0 }, source)
                    } else {
                        Op::WritePath(Place { root, path }, source)
                    };
                    this.emit(write, span);
                };
                let Some(op) = op else {
                    this.after_temp(value, finish);
                    return;
                };
                let current = this.temp();
                this.note_ownership(current, OwnershipClass::Counted);
                let read_path = if direct { 0 } else { path };
                this.emit(
                    Op::Load(current, Operand::at(root, read_path, OperandMode::Copy)),
                    span,
                );
                this.after_temp(value, move |this, rhs| {
                    let dst = this.temp();
                    let compound = this.compound_op(op, value, dst, current, rhs);
                    this.emit(compound, span);
                    finish(this, dst);
                });
            }),
        );
    }

    fn assertion(&mut self, condition: ExprId, message: Option<ExprId>, span: Span) {
        let compared = match &self.ast(self.module()).expr(condition).kind {
            ExprKind::Binary { op, lhs, rhs } if message.is_none() && op.is_comparison() => {
                Some((*op, *lhs, *rhs))
            }
            _ => None,
        };
        if let Some((op, lhs, rhs)) = compared {
            let start = self.temps(4);
            let lead = self.program.intern_string("assertion failed: ");
            self.emit(Op::Str(start, lead), span);
            self.after_read_expr(lhs, start + 1, move |this| {
                let middle = this.program.intern_string(&format!(" {} ", op.spelling()));
                this.emit(Op::Str(start + 2, middle), span);
                this.after_read_expr(rhs, start + 3, move |this| {
                    let reg = this.temp();
                    let compare = match op {
                        BinOp::Eq => Op::Eq(reg, start + 1, start + 3),
                        BinOp::Ne => Op::Ne(reg, start + 1, start + 3),
                        BinOp::Lt => Op::Lt(reg, start + 1, start + 3),
                        BinOp::Le => Op::Le(reg, start + 1, start + 3),
                        BinOp::Gt => Op::Gt(reg, start + 1, start + 3),
                        _ => Op::Ge(reg, start + 1, start + 3),
                    };
                    this.emit(compare, span);
                    this.assert_test(reg, Some(start), message, span);
                });
            });
        } else {
            self.after_temp(condition, move |this, reg| {
                this.assert_test(reg, None, message, span);
            });
        }
    }

    fn tuple_assign(
        &mut self,
        mut targets: std::vec::IntoIter<(ExprId, Vec<Proj>)>,
        source: Reg,
        value: ExprId,
        completion: Span,
    ) {
        if let Some((target, source_path)) = targets.next() {
            self.place_of(
                target,
                Box::new(move |this, (root, path)| {
                    let mut ty = &this.tables(this.module()).expr_tys[&value];
                    for projection in &source_path {
                        let (Ty::Tuple(parts), Proj::Field(field)) = (ty, projection) else {
                            unreachable!("checked tuple assignment source path")
                        };
                        ty = &parts[*field as usize];
                    }
                    let ownership =
                        this.ownership_class(this.module(), ty, &this.frame().param_bounds);
                    let source_path = this.intern_path(source_path);
                    let span = this.ast(this.module()).expr(target).span;
                    this.abandon_residue(target, root, path);
                    this.emit(
                        Op::TupleWrite(root, path, source, source_path, ownership),
                        span,
                    );
                    this.tuple_assign(targets, source, value, completion);
                }),
            );
        } else {
            self.abandon(completion);
        }
    }

    /// A replacement of a value whose linear parts all moved abandons what is left of it first.
    fn abandon_residue(&mut self, target: ExprId, root: Root, path: u32) {
        let span = self.expr_span(target);
        let Root::Local(slot) = root else {
            return;
        };
        let Some(residue) = self
            .frame_tables()
            .drops(self.frame().body, span)
            .and_then(|drops| drops.iter().find(|drop| drop.slot == slot))
        else {
            return;
        };
        let prefix: Vec<u32> = self.program.paths[path as usize]
            .iter()
            .map(|projection| match projection {
                Proj::Field(field) => *field,
                _ => unreachable!("a checked replacement place is a field path"),
            })
            .collect();
        let class = if residue.holds_resource {
            OwnershipClass::Resource
        } else {
            OwnershipClass::Linear
        };
        let moved = residue
            .moved
            .iter()
            .filter(|moved| moved.len() > prefix.len() && moved.starts_with(&prefix))
            .map(|moved| moved[prefix.len()..].to_vec())
            .collect();
        if prefix.is_empty() {
            self.dispose_residue(slot, moved, span);
            return;
        }
        let mark = self.mark();
        let part = self.temp();
        self.note_ownership(part, class);
        self.emit(
            Op::Load(part, Operand::at(root, path, OperandMode::Move)),
            span,
        );
        self.dispose_residue(part, moved, span);
        self.release(mark);
    }

    fn compound_op(&self, op: BinOp, value: ExprId, dst: Reg, current: Reg, rhs: Reg) -> Op {
        let float = self.is_float(value);
        let numeric = op.numeric().and_then(|numeric| {
            Some(Numeric {
                op: numeric,
                kind: self.numeric_kind(value, numeric)?,
            })
        });
        match (op, float) {
            _ if let Some(numeric) = numeric => Op::Numeric(dst, current, rhs, numeric),
            (BinOp::Add, false) => Op::AddInt(dst, current, rhs),
            (BinOp::Sub, false) => Op::SubInt(dst, current, rhs),
            (BinOp::Mul, false) => Op::MulInt(dst, current, rhs),
            (BinOp::Div, false) => Op::DivInt(dst, current, rhs),
            (BinOp::Rem, false) => Op::RemInt(dst, current, rhs),
            (BinOp::Add, true) => Op::AddFloat(dst, current, rhs),
            (BinOp::Sub, true) => Op::SubFloat(dst, current, rhs),
            (BinOp::Mul, true) => Op::MulFloat(dst, current, rhs),
            (BinOp::Div, true) => Op::DivFloat(dst, current, rhs),
            (BinOp::Rem, true) => Op::RemFloat(dst, current, rhs),
            _ => unreachable!("compound assignment is arithmetic"),
        }
    }

    fn assert_test(
        &mut self,
        condition: Reg,
        sides: Option<Reg>,
        message: Option<ExprId>,
        span: Span,
    ) {
        let pass = self.emit(Op::JumpIfTrue(condition, 0), span);
        let site = self.failure_site(FailureSiteKind::Assertion, span);
        self.failure_probe(
            pass,
            site,
            FailureProbePhase::OutcomeBranch {
                failure_when_taken: false,
            },
        );
        let finish = move |this: &mut Self, message| {
            let signal = this.emit(Op::Panic(message), span);
            this.failure_probe(signal, site, FailureProbePhase::Signal);
            let after = this.here();
            this.patch(pass, after);
        };
        match (message, sides) {
            (Some(message), _) => self.after_temp(message, finish),
            (None, Some(start)) => {
                let reg = self.temp();
                self.emit(Op::Concat(reg, start, 4), span);
                finish(self, reg);
            }
            (None, None) => {
                let pool = self.program.intern_string("assertion failed");
                let reg = self.temp();
                self.emit(Op::Str(reg, pool), span);
                finish(self, reg);
            }
        }
    }
}
