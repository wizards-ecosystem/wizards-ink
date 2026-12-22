use NodeKind as N;
use TokenKind as T;

use crate::ast::{PatArg, PatArgs, PatKind};
use crate::compiler_control::CompilerError;
use crate::syntax::kind::NodeKind;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::NodeId;
use wizir::ids::PatId;
use wizir::numeric::Exact;
use wizir::span::Span;

use super::Lowerer;
use super::build::{collect, push};

impl Lowerer<'_, '_, '_> {
    pub(super) fn pattern_kind(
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
                    // A range whose end is still to be written is no empty range.
                    let inclusive = ints.len() < 2 || self.has(node, T::DotDotEq)?;
                    let lo = ints.first().copied().unwrap_or(Exact::new(false, 0));
                    let hi = ints.get(1).copied().unwrap_or(lo);
                    PatKind::Range { lo, hi, inclusive }
                }
            },
            N::OrPat => PatKind::Or(children),
            _ => PatKind::Missing(Vec::new()),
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
        let mut ints = Vec::new();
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
                            push(self.meter, &mut ints, &mut capacity, value)?;
                        }
                        None => whole = false,
                    }
                    negative = false;
                }
                _ => {}
            }
        }
        Ok(whole.then_some(ints))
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
