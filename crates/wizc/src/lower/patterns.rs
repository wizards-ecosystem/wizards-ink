use NodeKind as N;
use TokenKind as T;

use crate::ast::{ExprId, ExprKind, FloatLit, PatArg, PatArgs, PatId, PatKind};
use crate::compiler_control::CompilerError;
use crate::numeric::{Exact, LiteralFault};
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::token::Token;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::NodeId;

use super::build::{collect, push};
use super::{Lowerer, text};

impl Lowerer<'_, '_, '_> {
    pub(super) fn require_assign_target(
        &mut self,
        target: ExprId,
        compound: bool,
    ) -> Result<(), CompilerError> {
        let mut pending = Vec::new();
        let mut capacity = 0;
        self.meter.nodes(1)?;
        push(self.meter, &mut pending, &mut capacity, (target, compound))?;
        while !pending.is_empty() {
            self.meter.work(1)?;
            let (target, compound) = pending.pop().expect("an assignment target");
            self.meter.work(1)?;
            let expr = self.module.expr(target);
            match &expr.kind {
                ExprKind::Name(_) | ExprKind::Missing(_) => {}
                ExprKind::Field {base, optional: false, ..} | ExprKind::Index {base, ..} => {
                    self.meter.nodes(1)?;
                    push(self.meter, &mut pending, &mut capacity, (*base, false))?;
                }
                ExprKind::Tuple(elements) if !compound && !elements.is_empty() => {
                    for &element in elements.iter().rev() {
                        self.meter.work(1)?;
                        self.meter.nodes(1)?;
                        push(self.meter, &mut pending, &mut capacity, (element, false))?;
                    }
                }
                _ => self.error("invalid-assign-target", expr.span,
                    format_args!("only a variable, a field path, an index, or a tuple of those can be assigned"))?,
            }
        }
        Ok(())
    }

    pub(super) fn negated_int(&mut self, node: NodeId) -> Result<Option<ExprKind>, CompilerError> {
        let Some(token) = self.find_token(node, |_| true)? else {
            return Ok(None);
        };
        if token.kind != T::Int {
            return Ok(None);
        }
        Ok(Some(match self.exact_int(token)? {
            Some(value) => ExprKind::Int(value.negated()),
            None => ExprKind::Missing(Vec::new()),
        }))
    }

    pub(super) fn literal(&mut self, node: NodeId) -> Result<ExprKind, CompilerError> {
        let Some(token) = self.find_token(node, |_| true)? else {
            return Ok(ExprKind::Missing(Vec::new()));
        };
        Ok(match token.kind {
            T::Int => match self.exact_int(token)? {
                Some(value) => ExprKind::Int(value),
                None => ExprKind::Missing(Vec::new()),
            },
            T::Float => self.float_literal(token)?,
            T::True => ExprKind::Bool(true),
            T::False => ExprKind::Bool(false),
            _ => ExprKind::Missing(Vec::new()),
        })
    }

    pub(super) fn finish_pat(
        &mut self,
        node: NodeId,
        children: Vec<PatId>,
    ) -> Result<PatKind, CompilerError> {
        let span = self.span(node)?;
        Ok(match self.kind(node)? {
            N::PathPat => self.path_pat(node, span, children)?,
            N::TuplePat => PatKind::Tuple(children),
            N::LiteralPat => self.literal_pat(node)?,
            N::RangePat => match self.pattern_ints(node)? {
                None => PatKind::Missing(Vec::new()),
                Some(ints) => {
                    let inclusive = self.has(node, T::DotDotEq)?;
                    let lo = ints.first().copied().unwrap_or(Exact::new(false, 0));
                    let hi = ints.get(1).copied().unwrap_or(lo);
                    PatKind::Range { lo, hi, inclusive }
                }
            },
            N::OrPat => PatKind::Or(children),
            _ => PatKind::Missing(Vec::new()),
        })
    }

    /// An integer token's exact magnitude: the checker decides whether its domain holds it; only a magnitude past every domain stops here.
    fn exact_int(&mut self, token: Token) -> Result<Option<Exact>, CompilerError> {
        let source = token.span.text(self.source);
        self.meter.work(source.len() as u64)?;
        self.meter.work(1)?;
        match Exact::parse(source) {
            Ok(value) => return Ok(Some(value)),
            Err(LiteralFault::Malformed) => {}
            Err(LiteralFault::TooLarge) => self.error(
                "int-literal-range",
                token.span,
                format_args!(
                    "this integer literal is larger than every integer type: the widest, Uint128, holds at most 340282366920938463463374607431768211455"
                ),
            )?,
        }
        Ok(None)
    }

    fn float_literal(&mut self, token: Token) -> Result<ExprKind, CompilerError> {
        let source = token.span.text(self.source);
        let digits = text::digits(self.meter, source)?;
        self.meter.work(digits.len() as u64)?;
        self.meter.work(1)?;
        let nonzero = text::nonzero_mantissa(self.meter, &digits)?;
        Ok(match digits.parse::<f64>() {
            Ok(value) if value.is_finite() && !(value == 0.0 && nonzero) => {
                let single = digits
                    .parse::<f32>()
                    .ok()
                    .filter(|single| single.is_finite() && !(*single == 0.0 && nonzero));
                ExprKind::Float(FloatLit {
                    double: value,
                    single,
                })
            }
            _ => {
                self.error(
                    "float-literal-range",
                    token.span,
                    format_args!("this literal is outside what Float can hold (64-bit IEEE 754)"),
                )?;
                ExprKind::Missing(Vec::new())
            }
        })
    }

    fn path_pat(
        &mut self,
        node: NodeId,
        span: Span,
        children: Vec<PatId>,
    ) -> Result<PatKind, CompilerError> {
        let segments = self.idents(node)?;
        let args = self.pat_args(node, children)?;
        Ok(
            if segments.len() == 1 && self.spelled(&segments[0].text, "_")? {
                let refused = if let Some(args) = args {
                    self.error(
                        "wildcard-args",
                        span,
                        format_args!("`_` takes no arguments"),
                    )?;
                    collect(self.meter, args.args.into_iter().map(|arg| arg.pat))?
                } else {
                    Vec::new()
                };
                PatKind::Wildcard(refused)
            } else {
                PatKind::Path { segments, args }
            },
        )
    }

    fn literal_pat(&mut self, node: NodeId) -> Result<PatKind, CompilerError> {
        let Some(token) = self.find_token(node, |_| true)? else {
            return Ok(PatKind::Missing(Vec::new()));
        };
        Ok(match token.kind {
            T::Int | T::Minus => match self.pattern_ints(node)?.as_deref() {
                Some([value]) => PatKind::LitInt(*value),
                _ => PatKind::Missing(Vec::new()),
            },
            T::True => PatKind::LitBool(true),
            T::False => PatKind::LitBool(false),
            _ => PatKind::Missing(Vec::new()),
        })
    }

    fn pattern_ints(&mut self, node: NodeId) -> Result<Option<Vec<Exact>>, CompilerError> {
        let mut cursor = self.children(node)?;
        let mut tokens = Vec::new();
        let mut token_capacity = 0;
        while let Some(token) = cursor.next_token()? {
            self.meter.nodes(1)?;
            push(self.meter, &mut tokens, &mut token_capacity, token)?;
        }
        let mut output = Vec::new();
        let mut capacity = 0;
        let mut negative = false;
        let mut whole = true;
        for token in tokens {
            self.meter.work(1)?;
            match token.kind {
                T::Minus => negative = true,
                T::Int => {
                    match self.exact_int(token)? {
                        Some(value) => {
                            let value = if negative { value.negated() } else { value };
                            push(self.meter, &mut output, &mut capacity, value)?;
                        }
                        None => whole = false,
                    }
                    negative = false;
                }
                _ => {}
            }
        }
        Ok(whole.then_some(output))
    }

    fn pat_args(
        &mut self,
        node: NodeId,
        children: Vec<PatId>,
    ) -> Result<Option<PatArgs>, CompilerError> {
        let Some(list) = self.node_of(node, N::PatArgList)? else {
            return Ok(None);
        };
        let rest = self.node_of(list, N::RestPat)?.is_some();
        let mut args = Vec::new();
        let mut capacity = 0;
        let nodes = self.nodes(list, |kind| kind == N::PatArg)?;
        for (arg, pat) in nodes.into_iter().zip(children) {
            self.meter.work(1)?;
            let label = if self.has(arg, T::Colon)? {
                self.first_ident(arg)?
            } else {
                None
            };
            self.meter.nodes(1)?;
            push(self.meter, &mut args, &mut capacity, PatArg { label, pat })?;
        }
        self.meter.nodes(1)?;
        Ok(Some(PatArgs { args, rest }))
    }
}
