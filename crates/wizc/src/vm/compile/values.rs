use super::*;
use crate::vm::code::Mode as OperandMode;

/// An ordering chain being compiled: every comparison writes `dst`, and each
/// one but the last jumps to the end when it fails.
pub(super) struct Chain {
    pub(super) operands: Vec<ExprId>,
    pub(super) ops: Vec<BinOp>,
    pub(super) exits: Vec<usize>,
    pub(super) dst: Reg,
    pub(super) mark: u32,
    pub(super) span: Span,
}

impl<'a> Compiler<'a> {
    /// Reads the operand at `index`, compares it with `left` when there is
    /// one, and keeps its register for the comparison after it.
    pub(super) fn chain(&mut self, mut chain: Chain, left: Option<Reg>, index: usize) {
        let operand = chain.operands[index];
        self.after_read(operand, move |this, right| {
            if let Some(left) = left {
                let (dst, span) = (chain.dst, chain.span);
                let op = match chain.ops[index - 1] {
                    BinOp::Eq => Op::Eq(dst, left, right),
                    BinOp::Ne => Op::Ne(dst, left, right),
                    BinOp::Lt => Op::Lt(dst, left, right),
                    BinOp::Le => Op::Le(dst, left, right),
                    BinOp::Gt => Op::Gt(dst, left, right),
                    BinOp::Ge => Op::Ge(dst, left, right),
                    other => unreachable!("a chain joins comparisons, not `{}`", other.spelling()),
                };
                this.emit(op, span);
                if index + 1 == chain.operands.len() {
                    let end = this.here();
                    for exit in chain.exits {
                        this.patch(exit, end);
                    }
                    this.release(chain.mark);
                    return;
                }
                let exit = this.emit(Op::JumpIfFalse(dst, 0), span);
                chain.exits.push(exit);
            }
            this.chain(chain, Some(right), index + 1);
        });
    }

    pub(super) fn binary(&mut self, op: BinOp, lhs: ExprId, rhs: ExprId, dst: Reg, span: Span) {
        match op {
            BinOp::And | BinOp::Or => {
                self.after_expr(lhs, dst, move |this| {
                    let jump = match op {
                        BinOp::And => this.emit(Op::JumpIfFalse(dst, 0), span),
                        _ => this.emit(Op::JumpIfTrue(dst, 0), span),
                    };
                    this.after_expr(rhs, dst, move |this| {
                        let end = this.here();
                        this.patch(jump, end);
                    });
                });
            }
            BinOp::OrElse => {
                let option = self.checked.world.option;
                let mark = self.mark();
                let mode = self.source_mode(lhs);
                self.after_temp(lhs, move |this, left| {
                    let is_some = this.temp();
                    this.emit(Op::IsVariant(is_some, left, option, 0), span);
                    let to_default = this.emit(Op::JumpIfFalse(is_some, 0), span);
                    this.emit_field(dst, left, mode, 0, span);
                    if mode == OperandMode::Move {
                        this.dispose_residue(left, vec![vec![0]], span);
                    }
                    let jump_end = this.emit(Op::Jump(0), span);
                    let default_at = this.here();
                    this.patch(to_default, default_at);
                    this.after_expr(rhs, dst, move |this| {
                        if mode == OperandMode::Move {
                            this.dispose_residue(left, Vec::new(), span);
                        }
                        let end = this.here();
                        this.patch(jump_end, end);
                        this.release(mark);
                    });
                });
            }
            _ => {
                let mark = self.mark();
                self.after_read(lhs, move |this, a| {
                    if matches!(this.expr_ty(lhs), Some(Ty::Int))
                        && let ExprKind::Int(value) = this.ast(this.module()).expr(rhs).kind
                        && let Some(value) = value.as_i64()
                    {
                        let immediate = match op {
                            BinOp::Add => Some(Op::AddIntImm(dst, a, value)),
                            BinOp::Sub => Some(Op::SubIntImm(dst, a, value)),
                            BinOp::Mul => Some(Op::MulIntImm(dst, a, value)),
                            BinOp::Div => Some(Op::DivIntImm(dst, a, value)),
                            BinOp::Rem => Some(Op::RemIntImm(dst, a, value)),
                            _ => None,
                        };
                        if let Some(immediate) = immediate {
                            this.emit(immediate, span);
                            this.release(mark);
                            return;
                        }
                    }
                    this.after_read(rhs, move |this, b| {
                        let float = this.is_float(lhs);
                        let numeric = op.numeric().and_then(|numeric| {
                            Some(Numeric {
                                op: numeric,
                                kind: this.numeric_kind(lhs, numeric)?,
                            })
                        });
                        let op = match (op, float) {
                            _ if let Some(numeric) = numeric => Op::Numeric(dst, a, b, numeric),
                            (BinOp::Add, false) => Op::AddInt(dst, a, b),
                            (BinOp::Sub, false) => Op::SubInt(dst, a, b),
                            (BinOp::Mul, false) => Op::MulInt(dst, a, b),
                            (BinOp::Div, false) => Op::DivInt(dst, a, b),
                            (BinOp::Rem, false) => Op::RemInt(dst, a, b),
                            (BinOp::Add, true) => Op::AddFloat(dst, a, b),
                            (BinOp::Sub, true) => Op::SubFloat(dst, a, b),
                            (BinOp::Mul, true) => Op::MulFloat(dst, a, b),
                            (BinOp::Div, true) => Op::DivFloat(dst, a, b),
                            (BinOp::Rem, true) => Op::RemFloat(dst, a, b),
                            (BinOp::Eq, _) => Op::Eq(dst, a, b),
                            (BinOp::Ne, _) => Op::Ne(dst, a, b),
                            (BinOp::Lt, _) => Op::Lt(dst, a, b),
                            (BinOp::Le, _) => Op::Le(dst, a, b),
                            (BinOp::Gt, _) => Op::Gt(dst, a, b),
                            (BinOp::Ge, _) => Op::Ge(dst, a, b),
                            (BinOp::And | BinOp::Or | BinOp::OrElse, _) => {
                                unreachable!("handled above")
                            }
                            (
                                BinOp::BitAnd
                                | BinOp::BitOr
                                | BinOp::BitXor
                                | BinOp::Shl
                                | BinOp::Shr,
                                _,
                            ) => unreachable!("bit operators are numeric"),
                        };
                        this.emit(op, span);
                        this.release(mark);
                    });
                });
            }
        }
    }

    pub(super) fn string(&mut self, parts: Vec<StrPart>, dst: Reg, span: Span) {
        if parts.len() == 1
            && let StrPart::Text(text) = &parts[0]
        {
            let index = self.program.intern_string(text);
            self.emit(Op::Str(dst, index), span);
            return;
        }
        if parts.is_empty() {
            let index = self.program.intern_string("");
            self.emit(Op::Str(dst, index), span);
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
            this.emit(Op::Concat(dst, start, count), span);
            for owner in owners.into_iter().rev() {
                this.dispose_residue(owner, Vec::new(), span);
            }
            this.release(mark);
        });
        for (index, part) in parts.into_iter().enumerate().rev() {
            let reg = start + index as u32;
            self.defer(move |this| match part {
                StrPart::Text(text) => {
                    let pool = this.program.intern_string(&text);
                    this.emit(Op::Str(reg, pool), span);
                }
                StrPart::Hole { expr, format, .. } => {
                    if let Some(spec) = format
                        && this.source_mode(expr) == OperandMode::Move
                    {
                        let mark = this.mark();
                        this.after_temp(expr, move |this, value| {
                            let index = this.program.intern_spec(spec);
                            this.emit(Op::Format(reg, value, index), span);
                            this.dispose_residue(value, Vec::new(), span);
                            this.release(mark);
                        });
                        return;
                    }
                    this.after_expr(expr, reg, move |this| {
                        if let Some(spec) = format {
                            let index = this.program.intern_spec(spec);
                            this.emit(Op::Format(reg, reg, index), span);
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
        span: Span,
        mut ends: Vec<usize>,
        mark: u32,
    ) {
        let Some(arm) = arms.next() else {
            let message = self
                .program
                .intern_string("no matching arm survived exhaustive checking");
            let failure = self.temp();
            self.emit(Op::Str(failure, message), span);
            self.emit(Op::Panic(failure), span);
            let end = self.here();
            for jump in ends {
                self.patch(jump, end);
            }
            self.release(mark);
            return;
        };
        let mut fails = Vec::new();
        if arm.guard.is_some() {
            self.initialize_wildcards(arm.pat, span);
        }
        self.pattern(arm.pat, value, &mut fails, span, arm.guard.is_some());
        let body = move |this: &mut Self, fails: Vec<usize>| {
            this.bind(arm.pat, value, span);
            this.after_expr(arm.body, dst, move |this| {
                if !matches!(
                    this.ast(this.module()).expr(arm.body).kind,
                    ExprKind::Block(_)
                ) {
                    this.abandon(this.ast(this.module()).expr(arm.body).span);
                }
                ends.push(this.emit(Op::Jump(0), span));
                let next = this.here();
                for fail in fails {
                    this.patch(fail, next);
                }
                this.match_arms(arms, value, dst, span, ends, mark);
            });
        };
        if let Some(guard) = arm.guard {
            let guard_mark = self.mark();
            self.after_temp(guard, move |this, guard_reg| {
                this.release(guard_mark);
                fails.push(this.emit(Op::JumpIfFalse(guard_reg, 0), span));
                body(this, fails);
            });
        } else {
            body(self, fails);
        }
    }
}
