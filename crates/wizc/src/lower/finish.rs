use super::walk::*;
use super::*;

impl Lowerer<'_, '_, '_> {
    pub(super) fn finish(
        &mut self,
        input: Input,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<Built, CompilerError> {
        #[cfg(test)]
        if let Some(fault) = self.finish_fault.take() {
            match fault {
                FinishFault::Cancel(cancel) => {
                    assert!(cancel.cancel());
                }
                FinishFault::Panic => panic!("finish boundary"),
            }
        }
        let node = input.node.expect("a present node has a finish step");
        let span = self.span(node)?;
        self.meter.nodes(1)?;
        Ok(match input.role {
            Role::Expr => Built::Expr(self.finish_expr(node, children)?),
            Role::Pat => {
                let string = if self.kind(node)? == N::LiteralPat {
                    self.nodes(node, |kind| {
                        matches!(kind, N::StringExpr | N::RejectedStringExpr)
                    })?
                    .first()
                    .copied()
                } else {
                    None
                };
                let kind = if let Some(string) = string {
                    let mut text = String::new();
                    let mut capacity = 0;
                    let mut retained = Vec::new();
                    let mut retained_capacity = 0;
                    let mut rejected = self.kind(string)? == N::RejectedStringExpr;
                    for part in children.next().expect("string parts").parts() {
                        self.meter.work(1)?;
                        match part {
                            StrPart::Text(part) => {
                                self.meter.append_text(&mut text, &mut capacity, &part)?
                            }
                            StrPart::Hole { expr, .. } => {
                                self.error(
                                    "pattern-string-hole",
                                    self.span(string)?,
                                    format_args!("string patterns are literal: no `{{}}` holes"),
                                )?;
                                rejected = true;
                                push(self.meter, &mut retained, &mut retained_capacity, expr)?;
                            }
                        }
                    }
                    if rejected {
                        PatKind::Missing(retained)
                    } else {
                        PatKind::LitStr(text)
                    }
                } else {
                    let children = collect(self.meter, children.map(Built::pat))?;
                    self.finish_pat(node, children)?
                };
                Built::Pat(self.alloc_pat(kind, span)?)
            }
            Role::Block => {
                let mut stmts = Vec::new();
                let mut capacity = 0;
                for child in children {
                    self.meter.work(1)?;
                    let Built::Stmt(stmt) = child else {
                        unreachable!("a block statement")
                    };
                    if let Some(stmt) = stmt {
                        push(self.meter, &mut stmts, &mut capacity, stmt)?;
                    }
                }
                let tail = match stmts.last() {
                    Some(Stmt {
                        kind: StmtKind::Expr(expr),
                        ..
                    }) => {
                        let expr = *expr;
                        stmts.pop();
                        Some(expr)
                    }
                    _ => None,
                };
                self.meter.nodes(1)?;
                Built::Block(Block { stmts, tail })
            }
            Role::Stmt { cut_short } => {
                let stmt = if let Some(kind) = self.finish_stmt(node, children, cut_short)? {
                    self.meter.nodes(1)?;
                    Some(Stmt { kind, span })
                } else {
                    None
                };
                Built::Stmt(stmt)
            }
            Role::Args => Built::Args(collect(
                self.meter,
                children.map(|child| {
                    let Built::Arg(arg) = child else {
                        unreachable!("a call argument")
                    };
                    arg
                }),
            )?),
            Role::Arg => {
                let value = children.next().expect("the argument value").expr();
                let label = if self.has(node, T::Colon)? {
                    self.first_ident(node)?
                } else {
                    None
                };
                let is_ref = self.node_of(node, N::RefExpr)?.is_some();
                let is_base = self.has(node, T::DotDot)?;
                self.meter.nodes(1)?;
                Built::Arg(Arg {
                    label,
                    value,
                    is_ref,
                    is_base,
                })
            }
            Role::ClosureParams => Built::Params(collect(
                self.meter,
                children.map(|child| {
                    let Built::Param(param) = child else {
                        unreachable!("a closure parameter")
                    };
                    param
                }),
            )?),
            Role::ClosureParam => {
                let pattern = children.next().expect("the parameter pattern").pat();
                let ty = children.next().map(Built::ty);
                self.meter.nodes(1)?;
                Built::Param(ClosureParam { pattern, ty })
            }
            Role::FunctionParams => Built::FunctionParams(collect(
                self.meter,
                children.map(|child| {
                    let Built::FunctionParam(param) = child else {
                        unreachable!("a function parameter")
                    };
                    param
                }),
            )?),
            Role::FunctionParam => {
                let pattern = children.next().expect("the parameter pattern").pat();
                let ty = children.next().expect("the parameter type").ty();
                let default = children.next().map(Built::expr);
                let inout = self.has(node, T::Inout)?;
                let read = self.has(node, T::Ident)?;
                self.meter.nodes(1)?;
                Built::FunctionParam(Param {
                    pattern,
                    inout,
                    read,
                    ty,
                    default,
                })
            }
            Role::StringParts => Built::Parts(self.finish_string_parts(node, children)?),
            Role::StringHole => {
                let expr_node = self.expr_children(node)?.first().copied();
                let source_text = match expr_node {
                    Some(node) => self.meter.copy_text(self.span(node)?.text(self.source))?,
                    None => String::new(),
                };
                let expr = children.next().expect("the hole expression").expr();
                let format = if self.kind(node)? != N::RejectedStringHole
                    && let Some(token) = self.token_of(node, T::FormatSpec)?
                {
                    let text = token.span.text(self.source);
                    match text::parse_format_spec(self.meter, &text[1..])? {
                        Ok(spec) => Some(spec),
                        Err(message) => {
                            self.error("bad-format-spec", token.span, format_args!("{message}"))?;
                            None
                        }
                    }
                } else {
                    None
                };
                self.meter.nodes(1)?;
                Built::Part(StrPart::Hole {
                    expr,
                    source_text,
                    format,
                })
            }
            Role::MatchArm => {
                let pat = children.next().expect("the arm pattern").pat();
                let guard =
                    (children.len() == 2).then(|| children.next().expect("the arm guard").expr());
                let body = children.next().expect("the arm body").expr();
                self.meter.nodes(1)?;
                Built::Arm(MatchArm { pat, guard, body })
            }
            Role::Type => unreachable!("type lowering finishes its own iterative walk"),
        })
    }

    fn finish_expr(
        &mut self,
        node: NodeId,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<ExprId, CompilerError> {
        let span = self.span(node)?;
        let kind = match self.kind(node)? {
            N::NameExpr => self
                .first_ident(node)?
                .map(|name| ExprKind::Name(name.text))
                .unwrap_or(ExprKind::Missing(Vec::new())),
            N::LiteralExpr => self.literal(node)?,
            N::HoleExpr => ExprKind::Hole,
            N::StringExpr => ExprKind::Str(children.next().expect("string parts").parts()),
            N::RejectedStringExpr => {
                let mut retained = Vec::new();
                let mut capacity = 0;
                for part in children.next().expect("rejected string parts").parts() {
                    self.meter.work(1)?;
                    if let StrPart::Hole { expr, .. } = part {
                        push(self.meter, &mut retained, &mut capacity, expr)?;
                    }
                }
                ExprKind::Missing(retained)
            }
            N::ParenExpr => {
                return Ok(children
                    .next()
                    .expect("the parenthesized expression")
                    .expr());
            }
            N::TupleExpr => {
                let elems = collect(self.meter, children.map(Built::expr))?;
                if elems.len() == 1 {
                    self.error(
                        "one-tuple",
                        span,
                        format_args!("a one-element tuple does not exist: remove the comma"),
                    )?;
                    return Ok(elems[0]);
                }
                ExprKind::Tuple(elems)
            }
            N::ListExpr => ExprKind::List(collect(self.meter, children.map(Built::expr))?),
            N::MapExpr => {
                let mut entries = Vec::new();
                let mut capacity = 0;
                while let Some(key) = children.next() {
                    self.meter.work(1)?;
                    let value = children.next().expect("a map entry value");
                    self.meter.nodes(1)?;
                    push(
                        self.meter,
                        &mut entries,
                        &mut capacity,
                        (key.expr(), value.expr()),
                    )?;
                }
                ExprKind::MapLit(entries)
            }
            N::UnaryExpr => {
                let operand = children.next().expect("a unary operand").expr();
                let op = if self.has(node, T::Bang)? {
                    Some(UnOp::Not)
                } else if self.has(node, T::Tilde)? {
                    Some(UnOp::BitNot)
                } else if self.has(node, T::Minus)? {
                    Some(UnOp::Neg)
                } else {
                    None
                };
                match op {
                    Some(op) => ExprKind::Unary { op, operand },
                    None => ExprKind::Missing(collect(self.meter, [operand])?),
                }
            }
            N::BinaryExpr if let Some(chain) = self.comparison_chain(node)? => ExprKind::Chain {
                operands: collect(self.meter, children.map(Built::expr))?,
                ops: chain.ops,
            },
            N::BinaryExpr => {
                let lhs = children.next().expect("a left operand").expr();
                let rhs = children.next().expect("a right operand").expr();
                match self.binary_op(node)? {
                    Some(op) => ExprKind::Binary { op, lhs, rhs },
                    None => ExprKind::Missing(collect(self.meter, [lhs, rhs])?),
                }
            }
            N::FieldExpr => {
                let base = children.next().expect("a field receiver").expr();
                let optional = self.has(node, T::QuestionDot)?;
                self.member_name(node)?
                    .map(|name| ExprKind::Field {
                        base,
                        name,
                        optional,
                    })
                    .unwrap_or(ExprKind::Missing(Vec::new()))
            }
            N::CallExpr => {
                let mut type_args = Vec::new();
                let mut capacity = 0;
                let args = loop {
                    self.meter.work(1)?;
                    match children
                        .next()
                        .expect("call type arguments precede its value arguments")
                    {
                        Built::Type(ty) => push(self.meter, &mut type_args, &mut capacity, ty)?,
                        Built::Args(args) => break args,
                        _ => unreachable!("a call argument list"),
                    }
                };
                let target = children.next().expect("the callee or its receiver").expr();
                let mut args = args;
                let mut misplaced = None;
                for (index, arg) in args.iter_mut().enumerate() {
                    self.meter.work(1)?;
                    if arg.is_base && index != 0 {
                        misplaced.get_or_insert(index);
                        let span = self.module.expr(arg.value).span;
                        self.error(
                            "update-base",
                            span,
                            format_args!(
                                "the base of a struct update comes first, once: `Type(..base, field: value)`"
                            ),
                        )?;
                        arg.is_base = false;
                    }
                }
                if !args.first().is_some_and(|arg| arg.is_base)
                    && let Some(misplaced) = misplaced
                {
                    self.meter.work(
                        u64::try_from(args.len()).map_err(|_| self.meter.overflow_error())?,
                    )?;
                    let mut base = args.remove(misplaced);
                    base.is_base = true;
                    args.insert(0, base);
                }
                let callee_node = self.expr_children(node)?.first().copied();
                match callee_node {
                    Some(callee) if self.kind(callee)? == N::FieldExpr => {
                        let optional = self.has(callee, T::QuestionDot)?;
                        let access_span = self
                            .token_of(callee, if optional { T::QuestionDot } else { T::Dot })?
                            .map(|token| token.span);
                        let open_paren_span = match self.node_of(node, N::ArgList)? {
                            Some(list) => self.token_of(list, T::LParen)?.map(|token| token.span),
                            None => None,
                        };
                        self.member_name(callee)?
                            .map(|name| ExprKind::MethodCall {
                                base: target,
                                name,
                                type_args,
                                args,
                                optional,
                                access_span,
                                open_paren_span,
                            })
                            .unwrap_or(ExprKind::Missing(Vec::new()))
                    }
                    _ => ExprKind::Call {
                        callee: target,
                        type_args,
                        args,
                    },
                }
            }
            N::IndexExpr => ExprKind::Index {
                base: children.next().expect("an index receiver").expr(),
                index: children.next().expect("an index").expr(),
            },
            N::RangeExpr => ExprKind::Range {
                start: children.next().expect("a range start").expr(),
                end: children.next().expect("a range end").expr(),
                inclusive: self.has(node, T::DotDotEq)?,
            },
            N::IfExpr if self.node_of(node, N::LetCondition)?.is_some() => {
                let pat = children.next().expect("an if let pattern").pat();
                let scrutinee = children.next().expect("an if let value").expr();
                let then_branch = children.next().expect("a then branch").expr();
                let otherwise = children.next().map(Built::expr);
                let has_else = otherwise.is_some();
                let otherwise = match otherwise {
                    Some(otherwise) => otherwise,
                    None => self.alloc_expr(
                        ExprKind::Block(Block {
                            stmts: Vec::new(),
                            tail: None,
                        }),
                        Span::new(span.end, span.end),
                    )?,
                };
                let arms = self.conditional_arms(pat, then_branch, otherwise, span.start)?;
                ExprKind::Match {
                    scrutinee,
                    arms,
                    source: MatchSource::IfLet { has_else },
                }
            }
            N::IfExpr => ExprKind::If {
                cond: children.next().expect("an if condition").expr(),
                then_branch: children.next().expect("a then branch").expr(),
                else_branch: children.next().map(Built::expr),
            },
            N::MatchExpr => {
                let scrutinee = children.next().expect("a match scrutinee").expr();
                let arms = collect(
                    self.meter,
                    children.map(|child| {
                        let Built::Arm(arm) = child else {
                            unreachable!("a match arm")
                        };
                        arm
                    }),
                )?;
                ExprKind::Match {
                    scrutinee,
                    arms,
                    source: MatchSource::Match,
                }
            }
            N::SpawnExpr => {
                let inner = children.next().expect("a spawn operand").expr();
                self.meter.nodes(1)?;
                let block = self.alloc_expr(
                    ExprKind::Block(Block {
                        stmts: Vec::new(),
                        tail: Some(inner),
                    }),
                    span,
                )?;
                let closure = self.alloc_expr(
                    ExprKind::Closure {
                        params: Vec::new(),
                        ret: None,
                        body: block,
                    },
                    span,
                )?;
                ExprKind::Spawn(closure)
            }
            N::ScopeExpr => {
                let body = children.next().expect("a scope body").expr();
                let mut tokens = self.children(node)?;
                let mut deterministic = false;
                while let Some(token) = tokens.next_token()? {
                    let text = token.span.text(self.source);
                    if text.len() == "deterministic".len()
                        && scan::starts_with(self.meter, text, "deterministic")?
                    {
                        deterministic = true;
                        break;
                    }
                }
                ExprKind::Scope {
                    body,
                    deterministic,
                }
            }
            N::ClosureExpr => {
                let Built::Params(params) = children.next().expect("closure parameters") else {
                    unreachable!("closure parameters")
                };
                let ret = (children.len() == 2)
                    .then(|| children.next().expect("a closure return type").ty());
                let body = children.next().expect("a closure body").expr();
                ExprKind::Closure { params, ret, body }
            }
            N::TryExpr => ExprKind::Try(children.next().expect("a try operand").expr()),
            N::BreakStmt => ExprKind::Break,
            N::ContinueStmt => ExprKind::Continue,
            N::ReturnStmt => ExprKind::Return(children.next().map(Built::expr)),
            N::Block => {
                let Built::Block(block) = children.next().expect("block statements") else {
                    unreachable!("block statements")
                };
                ExprKind::Block(block)
            }
            _ => ExprKind::Missing(Vec::new()),
        };
        self.alloc_expr(kind, span)
    }

    fn finish_stmt(
        &mut self,
        node: NodeId,
        mut children: std::vec::Drain<'_, Built>,
        cut_short: bool,
    ) -> Result<Option<StmtKind>, CompilerError> {
        Ok(match self.kind(node)? {
            N::RejectedFunction => {
                let Built::FunctionParams(params) = children.next().expect("function parameters")
                else {
                    unreachable!("function parameters")
                };
                let ret_node = self.type_child(node)?;
                let ret = ret_node.map(|_| children.next().expect("return type").ty());
                let body = children.next().expect("rejected function body").expr();
                let name = self.item_name(node)?;
                let generics = self.generics(node)?;
                let uses = self
                    .node_of(node, N::UsesClause)?
                    .map(|clause| self.uses_clause(clause))
                    .transpose()?;
                let sig_end = if let Some(ret) = ret_node {
                    self.span(ret)?.end
                } else if let Some(params) = self.node_of(node, N::ParamList)? {
                    self.span(params)?.end
                } else {
                    name.span.end
                };
                self.meter.nodes(1)?;
                Some(StmtKind::RejectedFunction(RejectedFunction {
                    name,
                    generics,
                    params,
                    ret,
                    uses,
                    sig_end,
                    body,
                    span: self.span(node)?,
                }))
            }
            N::LetStmt => {
                let target = children.next().expect("a binding pattern").pat();
                let ty =
                    (children.len() == 2).then(|| children.next().expect("a binding type").ty());
                let value = children.next().expect("a binding value").expr();
                Some(StmtKind::Let {
                    mutable: self.has(node, T::Var)?,
                    target,
                    ty,
                    value,
                })
            }
            N::AssignStmt => {
                let target = children.next().expect("an assignment target").expr();
                let value = children.next().expect("an assignment value").expr();
                let op = self
                    .find_token(node, |token| {
                        matches!(
                            token.kind,
                            T::PlusEq | T::MinusEq | T::StarEq | T::SlashEq | T::PercentEq
                        )
                    })?
                    .map(|token| match token.kind {
                        T::PlusEq => BinOp::Add,
                        T::MinusEq => BinOp::Sub,
                        T::StarEq => BinOp::Mul,
                        T::SlashEq => BinOp::Div,
                        T::PercentEq => BinOp::Rem,
                        _ => unreachable!(),
                    });
                self.require_assign_target(target, op.is_some())?;
                Some(StmtKind::Assign { target, value, op })
            }
            N::ExprStmt => {
                let expr = children.next().expect("an expression statement").expr();
                if cut_short {
                    self.module
                        .reserve_cut_short_metadata(self.meter, &mut self.capacity.truncated)?;
                    self.meter.work(1)?;
                    self.meter.nodes(1)?;
                    self.module.mark_cut_short(expr);
                }
                Some(StmtKind::Expr(expr))
            }
            N::ForStmt => {
                let body = children.next().expect("a loop body").expr();
                let pat = children.next().expect("a loop pattern").pat();
                let iterable = children.next().expect("a loop iterable").expr();
                Some(StmtKind::Loop(LoopKind::Iter {
                    inout: self.has(node, T::Inout)?,
                    pat,
                    iterable,
                    body,
                }))
            }
            N::WhileStmt if let Some(condition) = self.node_of(node, N::LetCondition)? => {
                let span = self.span(node)?;
                let header = self.span(condition)?;
                let body = children.next().expect("a loop body").expr();
                let pat = children.next().expect("a while let pattern").pat();
                let scrutinee = children.next().expect("a while let value").expr();
                let exit = self.alloc_expr(ExprKind::Break, Span::new(span.end, span.end))?;
                let arms = self.conditional_arms(pat, body, exit, span.start)?;
                let test = self.alloc_expr(
                    ExprKind::Match {
                        scrutinee,
                        arms,
                        source: MatchSource::WhileLet,
                    },
                    Span::new(header.start, span.end),
                )?;
                let body = self.alloc_expr(
                    ExprKind::Block(Block {
                        stmts: Vec::new(),
                        tail: Some(test),
                    }),
                    header,
                )?;
                Some(StmtKind::Loop(LoopKind::Infinite { body }))
            }
            N::WhileStmt => {
                let body = children.next().expect("a loop body").expr();
                let condition = children.next().expect("a loop condition").expr();
                Some(StmtKind::Loop(LoopKind::While { condition, body }))
            }
            N::LoopStmt => Some(StmtKind::Loop(LoopKind::Infinite {
                body: children.next().expect("a loop body").expr(),
            })),
            N::BreakStmt | N::ContinueStmt | N::ReturnStmt => Some(StmtKind::Expr(
                children.next().expect("a jump expression").expr(),
            )),
            N::AssertStmt => Some(StmtKind::Assert {
                cond: children.next().expect("an assertion condition").expr(),
                message: children.next().map(Built::expr),
            }),
            _ => None,
        })
    }

    /// `PAT => matched` and the compiler's `_ => otherwise`. The `_` is
    /// zero-width at the keyword's start, so no query lands on a pattern
    /// nobody wrote. Every node the compiler adds has a span of its own,
    /// because cleanup plans are keyed by span.
    fn conditional_arms(
        &mut self,
        pat: PatId,
        matched: ExprId,
        otherwise: ExprId,
        at: u32,
    ) -> Result<Vec<MatchArm>, CompilerError> {
        let wildcard = self.alloc_pat(PatKind::Wildcard(Vec::new()), Span::new(at, at))?;
        collect(
            self.meter,
            [
                MatchArm {
                    pat,
                    guard: None,
                    body: matched,
                },
                MatchArm {
                    pat: wildcard,
                    guard: None,
                    body: otherwise,
                },
            ],
        )
    }

    fn finish_string_parts(
        &self,
        node: NodeId,
        mut holes: std::vec::Drain<'_, Built>,
    ) -> Result<Vec<StrPart>, CompilerError> {
        let mut parts = Vec::new();
        let mut capacity = 0;
        let open = self
            .token_of(node, T::StringOpen)?
            .map(|token| token.span.text(self.source));
        let multiline = match open {
            Some(text) if text.len() >= 3 => {
                scan::starts_with(self.meter, &text[text.len() - 3..], "\"\"\"")?
            }
            _ => false,
        };
        let raw = match open {
            Some(text) => scan::starts_with(self.meter, text, "raw")?,
            None => false,
        };
        let indent = if multiline {
            self.multiline_string_indent(node)?.unwrap_or_default()
        } else {
            String::new()
        };
        let mut first_text = true;
        let mut at_line_start = multiline;
        self.meter.work(1)?;
        for child in &self.tree.node(node).children {
            self.meter.work(1)?;
            match *child {
                Child::Token(index) => {
                    self.meter.work(1)?;
                    let token = self.lexed.tokens[index as usize];
                    if token.kind != T::StringText {
                        continue;
                    }
                    let content = token.span.text(self.source);
                    let value = if multiline {
                        let content = if first_text {
                            text::first_line_ending(self.meter, content)?
                        } else {
                            content
                        };
                        let stripped = text::strip_multiline_indent(
                            self.meter,
                            content,
                            &indent,
                            &mut at_line_start,
                        )?;
                        if raw {
                            stripped
                        } else {
                            text::unescape(self.meter, &stripped)?
                        }
                    } else if raw {
                        self.meter.copy_text(content)?
                    } else {
                        text::unescape(self.meter, content)?
                    };
                    first_text = false;
                    self.meter.nodes(1)?;
                    push(self.meter, &mut parts, &mut capacity, StrPart::Text(value))?;
                }
                Child::Node(hole)
                    if matches!(self.kind(hole)?, N::StringHole | N::RejectedStringHole) =>
                {
                    at_line_start = false;
                    let Built::Part(part) = holes.next().expect("a string hole") else {
                        unreachable!("a string hole")
                    };
                    push(self.meter, &mut parts, &mut capacity, part)?;
                }
                Child::Node(_) => {}
            }
        }
        Ok(parts)
    }
}
