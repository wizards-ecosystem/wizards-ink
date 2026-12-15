use crate::ast::{self, ExprKind, StrPart};
use crate::check::types::Ty;
use wizir::code::{Mode as OperandMode, Numeric, Op, Proj, Reg};
use wizir::expr::BinOp;
use wizir::ids::{ExprId, Site};

use super::{At, Compiler};

/// An ordering chain: every comparison writes `dst`, and each but the last jumps to the end on failure.
pub(super) struct Chain {
    pub(super) operands: Vec<ExprId>,
    pub(super) ops: Vec<BinOp>,
    pub(super) exits: Vec<usize>,
    pub(super) dst: Reg,
    pub(super) mark: u32,
    pub(super) at: At,
}

impl Compiler<'_> {
    /// One chain step: operand `index`, compared with `left` when there is one, kept for the next.
    pub(super) fn chain(&mut self, mut chain: Chain, left: Option<Reg>, index: usize) {
        let operand = chain.operands[index];
        self.after_read(operand, move |this, right| {
            if let Some(left) = left {
                let (dst, at) = (chain.dst, chain.at);
                let op = match chain.ops[index - 1] {
                    BinOp::Eq => Op::Eq(dst, left, right),
                    BinOp::Ne => Op::Ne(dst, left, right),
                    BinOp::Lt => Op::Lt(dst, left, right),
                    BinOp::Le => Op::Le(dst, left, right),
                    BinOp::Gt => Op::Gt(dst, left, right),
                    BinOp::Ge => Op::Ge(dst, left, right),
                    other => unreachable!("a chain joins comparisons, not `{}`", other.spelling()),
                };
                this.emit(op, at);
                if index + 1 == chain.operands.len() {
                    let end = this.here();
                    for exit in chain.exits {
                        this.patch(exit, end);
                    }
                    this.release(chain.mark);
                    return;
                }
                let exit = this.emit(Op::JumpIfFalse(dst, 0), at);
                chain.exits.push(exit);
            }
            this.chain(chain, Some(right), index + 1);
        });
    }

    pub(super) fn binary(&mut self, op: BinOp, lhs: ExprId, rhs: ExprId, dst: Reg, at: At) {
        match op {
            BinOp::And | BinOp::Or => {
                self.after_expr(lhs, dst, move |this| {
                    let jump = match op {
                        BinOp::And => this.emit(Op::JumpIfFalse(dst, 0), at),
                        _ => this.emit(Op::JumpIfTrue(dst, 0), at),
                    };
                    this.after_expr(rhs, dst, move |this| {
                        let end = this.here();
                        this.patch(jump, end);
                    });
                });
            }
            BinOp::OrElse => self.or_else(lhs, rhs, dst, at),
            _ => self.arithmetic(op, lhs, rhs, dst, at),
        }
    }

    pub(super) fn string(&mut self, parts: Vec<StrPart>, dst: Reg, at: At) {
        if parts.len() == 1
            && let StrPart::Text(text) = &parts[0]
        {
            let index = self.program.intern_string(text);
            self.emit(Op::Str(dst, index), at);
            return;
        }
        if parts.is_empty() {
            let index = self.program.intern_string("");
            self.emit(Op::Str(dst, index), at);
            return;
        }
        let mark = self.mark();
        let start = self.temps(parts.len() as u32);
        let count = parts.len() as u32;
        let owners: Vec<_> = parts
            .iter()
            .enumerate()
            .filter_map(|(index, part)| match part {
                StrPart::Hole {
                    expr, format: None, ..
                } if self.source_mode(*expr) == OperandMode::Move => Some(start + index as u32),
                _ => None,
            })
            .collect();
        self.defer(move |this| {
            this.emit(Op::Concat(dst, start, count), at);
            for owner in owners.into_iter().rev() {
                this.dispose_residue(owner, Vec::new(), at);
            }
            this.release(mark);
        });
        for (index, part) in parts.into_iter().enumerate().rev() {
            let reg = start + index as u32;
            self.defer(move |this| match part {
                StrPart::Text(text) => {
                    let pool = this.program.intern_string(&text);
                    this.emit(Op::Str(reg, pool), at);
                }
                StrPart::Hole { expr, format, .. } => {
                    if let Some(spec) = format
                        && this.source_mode(expr) == OperandMode::Move
                    {
                        let mark = this.mark();
                        this.after_temp(expr, move |this, value| {
                            let index = this.program.intern_spec(spec);
                            this.emit(Op::Format(reg, value, index), at);
                            this.dispose_residue(value, Vec::new(), at);
                            this.release(mark);
                        });
                        return;
                    }
                    this.after_expr(expr, reg, move |this| {
                        if let Some(spec) = format {
                            let index = this.program.intern_spec(spec);
                            this.emit(Op::Format(reg, reg, index), at);
                        }
                    });
                }
            });
        }
    }

    pub(super) fn match_arms(
        &mut self,
        mut arms: std::vec::IntoIter<ast::MatchArm>,
        value: Reg,
        dst: Reg,
        at: At,
        mut ends: Vec<usize>,
        mark: u32,
    ) {
        let Some(arm) = arms.next() else {
            self.emit(Op::Unreachable, at);
            self.end_match(ends, mark);
            return;
        };
        let mut fails = Vec::new();
        let guard_cells = self.frame().guard_cells.len();
        self.pattern(arm.pat, value, &mut fails, at, arm.guard.is_some());
        let body = move |this: &mut Self, fails: Vec<usize>| {
            let span = this.ast(this.module()).pat(arm.pat).span;
            this.bind(arm.pat, value, At { span, ..at });
            this.after_expr(arm.body, dst, move |this| {
                if !matches!(
                    this.ast(this.module()).expr(arm.body).kind,
                    ExprKind::Block(_)
                ) {
                    this.abandon(Site::Expr(arm.body));
                }
                if arms.len() == 0 && fails.is_empty() {
                    this.end_match(ends, mark);
                    return;
                }
                ends.push(this.emit(Op::Jump(0), at));
                let next = this.here();
                for fail in fails {
                    this.patch(fail, next);
                }
                this.match_arms(arms, value, dst, at, ends, mark);
            });
        };
        if let Some(guard) = arm.guard {
            let guard_mark = self.mark();
            self.after_temp(guard, move |this, guard_reg| {
                this.frame_mut().guard_cells.truncate(guard_cells);
                this.release(guard_mark);
                fails.push(this.emit(Op::JumpIfFalse(guard_reg, 0), at));
                body(this, fails);
            });
        } else {
            body(self, fails);
        }
    }

    fn end_match(&mut self, ends: Vec<usize>, mark: u32) {
        let end = self.here();
        for jump in ends {
            self.patch(jump, end);
        }
        self.release(mark);
    }

    fn or_else(&mut self, lhs: ExprId, rhs: ExprId, dst: Reg, at: At) {
        let mark = self.mark();
        let mode = self.source_mode(lhs);
        self.after_temp(lhs, move |this, left| {
            let to_default = this.jump_unless_some(left, at);
            this.emit_field(dst, left, mode, Proj::Payload(0, 0), at);
            if mode == OperandMode::Move {
                this.dispose_residue(left, vec![vec![0]], at);
            }
            let jump_end = this.emit(Op::Jump(0), at);
            let default_at = this.here();
            this.patch(to_default, default_at);
            this.after_expr(rhs, dst, move |this| {
                if mode == OperandMode::Move {
                    this.dispose_residue(left, Vec::new(), at);
                }
                let end = this.here();
                this.patch(jump_end, end);
                this.release(mark);
            });
        });
    }

    fn arithmetic(&mut self, op: BinOp, lhs: ExprId, rhs: ExprId, dst: Reg, at: At) {
        let mark = self.mark();
        self.after_read(lhs, move |this, left| {
            if matches!(this.expr_ty(lhs), Some(Ty::Int))
                && let ExprKind::Int(value) = this.ast(this.module()).expr(rhs).kind
                && let Some(value) = value.as_i64()
            {
                let immediate = match op {
                    BinOp::Add => Some(Op::AddIntImm(dst, left, value)),
                    BinOp::Sub => Some(Op::SubIntImm(dst, left, value)),
                    BinOp::Mul => Some(Op::MulIntImm(dst, left, value)),
                    BinOp::Div => Some(Op::DivIntImm(dst, left, value)),
                    BinOp::Rem => Some(Op::RemIntImm(dst, left, value)),
                    _ => None,
                };
                if let Some(immediate) = immediate {
                    this.emit(immediate, at);
                    this.release(mark);
                    return;
                }
            }
            this.after_read(rhs, move |this, right| {
                let float = this.is_float(lhs);
                let numeric = op.numeric().and_then(|numeric| {
                    Some(Numeric {
                        op: numeric,
                        kind: this.numeric_kind(lhs, numeric)?,
                    })
                });
                this.emit(binary_op(op, float, numeric, dst, left, right), at);
                this.release(mark);
            });
        });
    }
}

fn binary_op(
    op: BinOp,
    float: bool,
    numeric: Option<Numeric>,
    dst: Reg,
    left: Reg,
    right: Reg,
) -> Op {
    match (op, float) {
        _ if let Some(numeric) = numeric => Op::Numeric(dst, left, right, numeric),
        (BinOp::Add, false) => Op::AddInt(dst, left, right),
        (BinOp::Sub, false) => Op::SubInt(dst, left, right),
        (BinOp::Mul, false) => Op::MulInt(dst, left, right),
        (BinOp::Div, false) => Op::DivInt(dst, left, right),
        (BinOp::Rem, false) => Op::RemInt(dst, left, right),
        (BinOp::Add, true) => Op::AddFloat(dst, left, right),
        (BinOp::Sub, true) => Op::SubFloat(dst, left, right),
        (BinOp::Mul, true) => Op::MulFloat(dst, left, right),
        (BinOp::Div, true) => Op::DivFloat(dst, left, right),
        (BinOp::Rem, true) => Op::RemFloat(dst, left, right),
        (BinOp::Eq, _) => Op::Eq(dst, left, right),
        (BinOp::Ne, _) => Op::Ne(dst, left, right),
        (BinOp::Lt, _) => Op::Lt(dst, left, right),
        (BinOp::Le, _) => Op::Le(dst, left, right),
        (BinOp::Gt, _) => Op::Gt(dst, left, right),
        (BinOp::Ge, _) => Op::Ge(dst, left, right),
        (BinOp::And | BinOp::Or | BinOp::OrElse, _) => {
            unreachable!("handled above")
        }
        (BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr, _) => {
            unreachable!("bit operators are numeric")
        }
    }
}
