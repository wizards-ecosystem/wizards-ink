use super::*;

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
                ExprKind::Name(_) | ExprKind::Missing => {}
                ExprKind::Field {base, optional: false, ..} | ExprKind::Index {base, ..} => {
                    self.meter.nodes(1)?;
                    push(self.meter, &mut pending, &mut capacity, (*base, false))?;
                }
                ExprKind::Tuple(elems) if !compound && !elems.is_empty() => {
                    for &elem in elems.iter().rev() {
                        self.meter.work(1)?;
                        self.meter.nodes(1)?;
                        push(self.meter, &mut pending, &mut capacity, (elem, false))?;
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
        let digits = text::digits(self.meter, token.span.text(self.source), true)?;
        self.meter.work(digits.len() as u64)?;
        self.meter.work(1)?;
        Ok(Some(match digits.parse::<i64>() {
            Ok(value) => ExprKind::Int(value),
            Err(_) => {
                self.error(
                    "int-literal-range",
                    token.span,
                    format_args!("integer literal does not fit in Int (64-bit signed)"),
                )?;
                ExprKind::Missing
            }
        }))
    }

    pub(super) fn literal(&mut self, node: NodeId) -> Result<ExprKind, CompilerError> {
        let Some(token) = self.find_token(node, |_| true)? else {
            return Ok(ExprKind::Missing);
        };
        let source = token.span.text(self.source);
        Ok(match token.kind {
            T::Int => {
                let digits = text::digits(self.meter, source, false)?;
                self.meter.work(digits.len() as u64)?;
                self.meter.work(1)?;
                match digits.parse::<i64>() {
                    Ok(value) => ExprKind::Int(value),
                    Err(_) => {
                        self.error(
                            "int-literal-range",
                            token.span,
                            format_args!("integer literal does not fit in Int (64-bit signed)"),
                        )?;
                        ExprKind::Missing
                    }
                }
            }
            T::Float => {
                let digits = text::digits(self.meter, source, false)?;
                self.meter.work(digits.len() as u64)?;
                self.meter.work(1)?;
                match digits.parse::<f64>() {
                    Ok(value)
                        if value.is_finite()
                            && !(value == 0.0 && text::nonzero_mantissa(self.meter, &digits)?) =>
                    {
                        ExprKind::Float(value)
                    }
                    _ => {
                        self.error(
                            "float-literal-range",
                            token.span,
                            format_args!(
                                "this literal is outside what Float can hold (64-bit IEEE 754)"
                            ),
                        )?;
                        ExprKind::Missing
                    }
                }
            }
            T::True => ExprKind::Bool(true),
            T::False => ExprKind::Bool(false),
            _ => ExprKind::Missing,
        })
    }

    pub(super) fn finish_pat(
        &mut self,
        node: NodeId,
        children: Vec<PatId>,
    ) -> Result<PatKind, CompilerError> {
        let span = self.span(node)?;
        Ok(match self.kind(node)? {
            N::PathPat => {
                let segments = self.idents(node)?;
                let args = if let Some(list) = self.node_of(node, N::PatArgList)? {
                    let has_rest = self.node_of(list, N::RestPat)?.is_some();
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
                    Some(PatArgs { args, has_rest })
                } else {
                    None
                };
                if segments.len() == 1
                    && segments[0].text.len() == 1
                    && scan::starts_with(self.meter, &segments[0].text, "_")?
                {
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
                }
            }
            N::TuplePat => PatKind::Tuple(children),
            N::LiteralPat => self.literal_pat(node)?,
            N::RangePat => match self.pattern_ints(node)? {
                None => PatKind::Missing,
                Some(ints) => {
                    let inclusive = self.has(node, T::DotDotEq)?;
                    let lo = ints.first().copied().unwrap_or(0);
                    let hi = ints.get(1).copied().unwrap_or(lo);
                    self.meter.work(1)?;
                    let empty = if inclusive { lo > hi } else { lo >= hi };
                    if empty {
                        self.error(
                            "empty-range-pattern",
                            span,
                            format_args!("this range matches nothing"),
                        )?;
                    }
                    PatKind::Range { lo, hi, inclusive }
                }
            },
            N::OrPat => PatKind::Or(children),
            _ => PatKind::Missing,
        })
    }

    fn pattern_ints(&mut self, node: NodeId) -> Result<Option<Vec<i64>>, CompilerError> {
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
                    let digits = text::digits(self.meter, token.span.text(self.source), negative)?;
                    self.meter.work(digits.len() as u64)?;
                    self.meter.work(1)?;
                    match digits.parse::<i64>() {
                        Ok(value) => push(self.meter, &mut output, &mut capacity, value)?,
                        Err(_) => {
                            self.error(
                                "int-literal-range",
                                token.span,
                                format_args!("integer literal does not fit in Int (64-bit signed)"),
                            )?;
                            whole = false;
                        }
                    }
                    negative = false;
                }
                _ => {}
            }
        }
        Ok(whole.then_some(output))
    }

    fn literal_pat(&mut self, node: NodeId) -> Result<PatKind, CompilerError> {
        let Some(token) = self.find_token(node, |_| true)? else {
            return Ok(PatKind::Missing);
        };
        Ok(match token.kind {
            T::Int | T::Minus => match self.pattern_ints(node)?.as_deref() {
                Some([value]) => PatKind::LitInt(*value),
                _ => PatKind::Missing,
            },
            T::True => PatKind::LitBool(true),
            T::False => PatKind::LitBool(false),
            _ => PatKind::Missing,
        })
    }
}
