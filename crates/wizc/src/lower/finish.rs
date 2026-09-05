use super::walk::*;
use super::*;

impl Lowerer<'_> {
    pub(super) fn finish(&mut self, input: Input, children: Vec<Built>) -> Built {
        let node = input.node.expect("a present node has a finish step");
        let span = self.span(node);
        match input.role {
            Role::Expr => Built::Expr(self.finish_expr(node, children)),
            Role::Pat => {
                let kind = if self.tree.kind(node) == N::LiteralPat
                    && self.tree.node_of(node, N::StringExpr).is_some()
                {
                    let string = self
                        .tree
                        .node_of(node, N::StringExpr)
                        .expect("the literal string");
                    let mut text = String::new();
                    for part in children.into_iter().next().expect("string parts").parts() {
                        match part {
                            StrPart::Text(part) => text.push_str(&part),
                            StrPart::Hole { .. } => self.error(
                                "pattern-string-hole",
                                self.span(string),
                                "string patterns are literal — no `{}` holes",
                            ),
                        }
                    }
                    PatKind::LitStr(text)
                } else {
                    self.finish_pat(node, children.into_iter().map(Built::pat).collect())
                };
                Built::Pat(self.alloc_pat(kind, span))
            }
            Role::Block => {
                let mut stmts: Vec<_> = children
                    .into_iter()
                    .filter_map(|child| {
                        let Built::Stmt(stmt) = child else {
                            unreachable!("a block statement")
                        };
                        stmt
                    })
                    .collect();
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
                Built::Block(Block { stmts, tail })
            }
            Role::Stmt { cut_short } => Built::Stmt(
                self.finish_stmt(node, children, cut_short)
                    .map(|kind| Stmt { kind, span }),
            ),
            Role::Args => Built::Args(
                children
                    .into_iter()
                    .map(|child| {
                        let Built::Arg(arg) = child else {
                            unreachable!("a call argument")
                        };
                        arg
                    })
                    .collect(),
            ),
            Role::Arg => {
                let value = children
                    .into_iter()
                    .next()
                    .expect("the argument value")
                    .expr();
                let label = self
                    .has(node, T::Colon)
                    .then(|| self.first_ident(node))
                    .flatten();
                let is_ref = self.tree.node_of(node, N::RefExpr).is_some();
                Built::Arg(Arg {
                    label,
                    value,
                    is_ref,
                })
            }
            Role::ClosureParams => Built::Params(
                children
                    .into_iter()
                    .map(|child| {
                        let Built::Param(param) = child else {
                            unreachable!("a closure parameter")
                        };
                        param
                    })
                    .collect(),
            ),
            Role::ClosureParam => {
                let mut children = children.into_iter();
                let pattern = children.next().expect("the parameter pattern").pat();
                let ty = children.next().map(Built::ty);
                Built::Param(ClosureParam { pattern, ty })
            }
            Role::StringParts => Built::Parts(self.finish_string_parts(node, children)),
            Role::StringHole => {
                let expr_node = self.expr_children(node).first().copied();
                let source_text = expr_node
                    .map(|node| self.span(node).text(self.source).to_string())
                    .unwrap_or_default();
                let expr = children
                    .into_iter()
                    .next()
                    .expect("the hole expression")
                    .expr();
                let format = self
                    .tree
                    .token_of(self.lexed, node, T::FormatSpec)
                    .and_then(|token| {
                        let text = token.span.text(self.source);
                        match parse_format_spec(&text[1..]) {
                            Ok(spec) => Some(spec),
                            Err(message) => {
                                self.error("bad-format-spec", token.span, message);
                                None
                            }
                        }
                    });
                Built::Part(StrPart::Hole {
                    expr,
                    source_text,
                    format,
                })
            }
            Role::MatchArm => {
                let mut children = children.into_iter();
                let pat = children.next().expect("the arm pattern").pat();
                let guard =
                    (children.len() == 2).then(|| children.next().expect("the arm guard").expr());
                let body = children.next().expect("the arm body").expr();
                Built::Arm(MatchArm { pat, guard, body })
            }
            Role::Type => unreachable!("type lowering finishes its own iterative walk"),
        }
    }

    fn finish_expr(&mut self, node: NodeId, children: Vec<Built>) -> ExprId {
        let span = self.span(node);
        let mut children = children.into_iter();
        let kind = match self.tree.kind(node) {
            N::NameExpr => self
                .first_ident(node)
                .map(|name| ExprKind::Name(name.text))
                .unwrap_or(ExprKind::Missing),
            N::LiteralExpr => self.literal(node),
            N::HoleExpr => ExprKind::Hole,
            N::StringExpr => ExprKind::Str(children.next().expect("string parts").parts()),
            N::ParenExpr => {
                return children
                    .next()
                    .expect("the parenthesized expression")
                    .expr();
            }
            N::TupleExpr => {
                let elems: Vec<_> = children.map(Built::expr).collect();
                if elems.len() == 1 {
                    self.error(
                        "one-tuple",
                        span,
                        "a one-element tuple does not exist — remove the comma",
                    );
                    return elems[0];
                }
                ExprKind::Tuple(elems)
            }
            N::ListExpr => ExprKind::List(children.map(Built::expr).collect()),
            N::MapExpr => {
                let mut entries = Vec::new();
                while let Some(key) = children.next() {
                    let value = children.next().expect("a map entry value");
                    entries.push((key.expr(), value.expr()));
                }
                ExprKind::MapLit(entries)
            }
            N::UnaryExpr => ExprKind::Unary {
                op: if self.has(node, T::Bang) {
                    UnOp::Not
                } else {
                    UnOp::Neg
                },
                operand: children.next().expect("a unary operand").expr(),
            },
            N::BinaryExpr => {
                let lhs = children.next().expect("a left operand").expr();
                let rhs = children.next().expect("a right operand").expr();
                self.tree
                    .tokens(self.lexed, node)
                    .find_map(|token| binop(token.kind))
                    .map(|op| ExprKind::Binary { op, lhs, rhs })
                    .unwrap_or(ExprKind::Missing)
            }
            N::FieldExpr => {
                let base = children.next().expect("a field receiver").expr();
                let optional = self.has(node, T::QuestionDot);
                self.member_name(node)
                    .map(|name| ExprKind::Field {
                        base,
                        name,
                        optional,
                    })
                    .unwrap_or(ExprKind::Missing)
            }
            N::CallExpr => {
                let mut type_args = Vec::new();
                let args = loop {
                    match children
                        .next()
                        .expect("call type arguments precede its value arguments")
                    {
                        Built::Type(ty) => type_args.push(ty),
                        Built::Args(args) => break args,
                        _ => unreachable!("a call argument list"),
                    }
                };
                let target = children.next().expect("the callee or its receiver").expr();
                let callee_node = self.expr_children(node).first().copied();
                match callee_node {
                    Some(callee) if self.tree.kind(callee) == N::FieldExpr => {
                        let optional = self.has(callee, T::QuestionDot);
                        let access_span = self
                            .tree
                            .token_of(
                                self.lexed,
                                callee,
                                if optional { T::QuestionDot } else { T::Dot },
                            )
                            .map(|token| token.span);
                        let open_paren_span = self
                            .tree
                            .node_of(node, N::ArgList)
                            .and_then(|list| self.tree.token_of(self.lexed, list, T::LParen))
                            .map(|token| token.span);
                        self.member_name(callee)
                            .map(|name| ExprKind::MethodCall {
                                base: target,
                                name,
                                type_args,
                                args,
                                optional,
                                access_span,
                                open_paren_span,
                            })
                            .unwrap_or(ExprKind::Missing)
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
                inclusive: self.has(node, T::DotDotEq),
            },
            N::IfExpr => ExprKind::If {
                cond: children.next().expect("an if condition").expr(),
                then_branch: children.next().expect("a then branch").expr(),
                else_branch: children.next().map(Built::expr),
            },
            N::MatchExpr => {
                let scrutinee = children.next().expect("a match scrutinee").expr();
                let arms = children
                    .map(|child| {
                        let Built::Arm(arm) = child else {
                            unreachable!("a match arm")
                        };
                        arm
                    })
                    .collect();
                ExprKind::Match { scrutinee, arms }
            }
            N::SpawnExpr => {
                let inner = children.next().expect("a spawn operand").expr();
                let block = self.alloc_expr(
                    ExprKind::Block(Block {
                        stmts: Vec::new(),
                        tail: Some(inner),
                    }),
                    span,
                );
                let closure = self.alloc_expr(
                    ExprKind::Closure {
                        params: Vec::new(),
                        ret: None,
                        body: block,
                    },
                    span,
                );
                ExprKind::Spawn(closure)
            }
            N::ScopeExpr => ExprKind::Scope {
                body: children.next().expect("a scope body").expr(),
                deterministic: self
                    .tree
                    .tokens(self.lexed, node)
                    .any(|token| token.span.text(self.source) == "deterministic"),
            },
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
            _ => ExprKind::Missing,
        };
        self.alloc_expr(kind, span)
    }

    fn finish_stmt(
        &mut self,
        node: NodeId,
        children: Vec<Built>,
        cut_short: bool,
    ) -> Option<StmtKind> {
        let mut children = children.into_iter();
        match self.tree.kind(node) {
            N::LetStmt => {
                let target = children.next().expect("a binding pattern").pat();
                let ty =
                    (children.len() == 2).then(|| children.next().expect("a binding type").ty());
                let value = children.next().expect("a binding value").expr();
                Some(StmtKind::Let {
                    mutable: self.has(node, T::Var),
                    target,
                    ty,
                    value,
                })
            }
            N::AssignStmt => {
                let target = children.next().expect("an assignment target").expr();
                let value = children.next().expect("an assignment value").expr();
                let op = self
                    .tree
                    .tokens(self.lexed, node)
                    .find_map(|token| match token.kind {
                        T::PlusEq => Some(BinOp::Add),
                        T::MinusEq => Some(BinOp::Sub),
                        T::StarEq => Some(BinOp::Mul),
                        T::SlashEq => Some(BinOp::Div),
                        T::PercentEq => Some(BinOp::Rem),
                        _ => None,
                    });
                self.require_assign_target(target, op.is_some());
                Some(StmtKind::Assign { target, op, value })
            }
            N::ExprStmt => {
                let expr = children.next().expect("an expression statement").expr();
                if cut_short {
                    self.module.mark_cut_short(expr);
                }
                Some(StmtKind::Expr(expr))
            }
            N::ForStmt => {
                let body = children.next().expect("a loop body").expr();
                let pat = children.next().expect("a loop pattern").pat();
                let iterable = children.next().expect("a loop iterable").expr();
                Some(StmtKind::Loop(LoopKind::Iter {
                    inout: self.has(node, T::Inout),
                    pat,
                    iterable,
                    body,
                }))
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
        }
    }

    fn finish_string_parts(&self, node: NodeId, holes: Vec<Built>) -> Vec<StrPart> {
        let mut holes = holes.into_iter();
        let mut parts = Vec::new();
        let open = self
            .tree
            .token_of(self.lexed, node, T::StringOpen)
            .map(|token| token.span.text(self.source));
        let multiline = open.is_some_and(|text| text.ends_with("\"\"\""));
        let raw = open.is_some_and(|text| text.starts_with("raw"));
        let indent = multiline
            .then(|| self.multiline_string_indent(node))
            .flatten()
            .unwrap_or_default();
        let mut first_text = true;
        let mut at_line_start = multiline;
        for child in &self.tree.node(node).children {
            match *child {
                Child::Token(index) => {
                    let token = self.lexed.tokens[index as usize];
                    if token.kind != T::StringText {
                        continue;
                    }
                    let content = token.span.text(self.source);
                    let text = if multiline {
                        let content = if first_text {
                            strip_first_line_ending(content)
                        } else {
                            content
                        };
                        let stripped = strip_multiline_indent(content, &indent, &mut at_line_start);
                        if raw { stripped } else { unescape(&stripped) }
                    } else if raw {
                        content.to_string()
                    } else {
                        unescape(content)
                    };
                    first_text = false;
                    parts.push(StrPart::Text(text));
                }
                Child::Node(hole) if self.tree.kind(hole) == N::StringHole => {
                    at_line_start = false;
                    let Built::Part(part) = holes.next().expect("a string hole") else {
                        unreachable!("a string hole")
                    };
                    parts.push(part);
                }
                Child::Node(_) => {}
            }
        }
        parts
    }
}
