use TokenKind as T;

use crate::ast::{ExprKind, FloatLit};
use crate::compiler_control::CompilerError;
use crate::syntax::token::{Token, TokenKind};
use crate::syntax::tree::NodeId;
use wizir::numeric::{Exact, LiteralError};

use super::{Lowerer, text};

impl Lowerer<'_, '_, '_> {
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

    /// An integer token's exact magnitude: the checker decides whether its domain holds it; only a magnitude past every domain stops here.
    pub(super) fn exact_int(&mut self, token: Token) -> Result<Option<Exact>, CompilerError> {
        let source = token.span.text(self.source);
        self.meter.work(source.len() as u64)?;
        self.meter.work(1)?;
        match Exact::parse(source) {
            Ok(value) => return Ok(Some(value)),
            Err(LiteralError::Malformed) => {}
            Err(LiteralError::TooLarge) => self.error(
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
}
