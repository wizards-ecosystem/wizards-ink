use NodeKind as N;
use TokenKind as T;

use crate::ast::{
    Arg, Block, ClosureParam, ExprKind, LoopKind, MatchArm, MatchSource, Param, PatKind,
    RejectedFunction, Stmt, StmtKind, StrPart, UnOp,
};
use crate::compiler_control::CompilerError;
use crate::db::phase::scan;
use crate::syntax::kind::NodeKind;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::{Child, NodeId};
use wizir::expr::BinOp;
use wizir::ids::{ExprId, PatId};
use wizir::span::Span;

use super::build::{collect, push};
use super::walk::{Built, Input, Role};
use super::{Lowerer, text};

struct StringForm {
    multiline: bool,
    raw: bool,
    indent: String,
    first_text: bool,
    at_line_start: bool,
}

impl Lowerer<'_, '_, '_> {
    pub(super) fn finish(
        &mut self,
        input: Input,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<Built, CompilerError> {
        let node = input.node.expect("a present node has a finish step");
        let span = self.span_within(node, input.span)?;
        self.meter.nodes(1)?;
        Ok(match input.role {
            Role::Expr => Built::Expr(self.finish_expr(node, span, children)?),
            Role::Pat => Built::Pat(self.finish_pattern(node, span, children)?),
            Role::Block => Built::Block(self.finish_block(children)?),
            Role::Stmt { cut_short } => {
                let statement =
                    if let Some(kind) = self.finish_statement(node, children, cut_short)? {
                        self.meter.nodes(1)?;
                        Some(Stmt { kind, span })
                    } else {
                        None
                    };
                Built::Stmt(statement)
            }
            Role::Args => Built::Args(collect(self.meter, children.map(Built::arg))?),
            Role::Arg => Built::Arg(self.finish_arg(node, children)?),
            Role::ClosureParams => {
                Built::ClosureParams(collect(self.meter, children.map(Built::closure_param))?)
            }
            Role::ClosureParam => {
                let pattern = children.next().expect("the parameter pattern").pat();
                let ty = children.next().map(Built::ty);
                self.meter.nodes(1)?;
                Built::ClosureParam(ClosureParam { pat: pattern, ty })
            }
            Role::FunctionParams => {
                Built::FunctionParams(collect(self.meter, children.map(Built::function_param))?)
            }
            Role::FunctionParam => {
                Built::FunctionParam(self.finish_function_param(node, children)?)
            }
            Role::StringParts => Built::Parts(self.finish_string_parts(node, children)?),
            Role::StringHole => Built::Part(self.finish_string_hole(node, children)?),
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

    pub(super) fn require_assign_target(
        &mut self,
        target: ExprId,
        compound: bool,
    ) -> Result<(), CompilerError> {
        let mut pending = Vec::new();
        let mut capacity = 0;
        self.meter.nodes(1)?;
        push(self.meter, &mut pending, &mut capacity, target)?;
        let mut tuple_allowed = !compound;
        while !pending.is_empty() {
            self.meter.work(1)?;
            let target = pending.pop().expect("an assignment target");
            self.meter.work(1)?;
            let expr = self.module.expr(target);
            match &expr.kind {
                ExprKind::Name(_) | ExprKind::Missing(_) => {}
                ExprKind::Field {
                    base,
                    optional: false,
                    ..
                }
                | ExprKind::Index { base, .. } => {
                    self.meter.nodes(1)?;
                    push(self.meter, &mut pending, &mut capacity, *base)?;
                }
                ExprKind::Tuple(elements) if tuple_allowed && !elements.is_empty() => {
                    for &element in elements.iter().rev() {
                        self.meter.work(1)?;
                        self.meter.nodes(1)?;
                        push(self.meter, &mut pending, &mut capacity, element)?;
                    }
                }
                _ => self.error(
                    "invalid-assign-target",
                    expr.span,
                    format_args!(
                        "only a variable, a field path, an index, or a tuple of those can be \
                         assigned"
                    ),
                )?,
            }
            tuple_allowed = true;
        }
        Ok(())
    }

    fn finish_expr(
        &mut self,
        node: NodeId,
        span: Span,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<ExprId, CompilerError> {
        let kind = match self.kind(node)? {
            N::NameExpr => self
                .first_ident(node)?
                .map_or(ExprKind::Missing(Vec::new()), |name| {
                    ExprKind::Name(name.text)
                }),
            N::LiteralExpr => self.literal(node)?,
            N::HoleExpr => ExprKind::Hole,
            N::StringExpr => ExprKind::Str(children.next().expect("string parts").parts()),
            N::RejectedStringExpr => ExprKind::Missing(
                self.retained_holes(children.next().expect("rejected string parts").parts())?,
            ),
            N::ParenExpr => {
                return Ok(children
                    .next()
                    .expect("the parenthesized expression")
                    .expr());
            }
            N::TupleExpr => {
                let elements = collect(self.meter, children.map(Built::expr))?;
                if elements.len() == 1 {
                    self.error(
                        "one-tuple",
                        span,
                        format_args!("a one-element tuple does not exist: remove the comma"),
                    )?;
                    return Ok(elements[0]);
                }
                ExprKind::Tuple(elements)
            }
            N::ListExpr => ExprKind::List(collect(self.meter, children.map(Built::expr))?),
            N::MapExpr => ExprKind::MapLit(self.map_entries(children)?),
            N::UnaryExpr => self.unary_kind(node, children)?,
            N::BinaryExpr if let Some(chain) = self.comparison_chain(node)? => ExprKind::Chain {
                operands: collect(self.meter, children.map(Built::expr))?,
                ops: chain.ops,
            },
            N::BinaryExpr => self.binary_kind(node, children)?,
            N::FieldExpr => self.field_kind(node, children)?,
            N::CallExpr => self.call_kind(node, children)?,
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
                self.if_let_kind(span, children)?
            }
            N::IfExpr => ExprKind::If {
                condition: children.next().expect("an if condition").expr(),
                then_branch: children.next().expect("a then branch").expr(),
                else_branch: children.next().map(Built::expr),
            },
            N::MatchExpr => {
                let scrutinee = children.next().expect("a match scrutinee").expr();
                let arms = collect(self.meter, children.map(Built::arm))?;
                ExprKind::Match {
                    scrutinee,
                    arms,
                    source: MatchSource::Match,
                }
            }
            N::SpawnExpr => {
                self.spawn_kind(span, children.next().expect("a spawn operand").expr())?
            }
            N::SuperviseExpr => {
                let first = children.next().expect("a supervise body").expr();
                let (policy, body) = match children.next() {
                    Some(body) => (Some(first), body.expr()),
                    None => (None, first),
                };
                self.supervise_kind(span, policy, body)?
            }
            N::ScopeExpr => ExprKind::Scope {
                body: children.next().expect("a scope body").expr(),
            },
            N::ClosureExpr => Self::closure_kind(children),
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

    fn finish_pattern(
        &mut self,
        node: NodeId,
        span: Span,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<PatId, CompilerError> {
        let node_kind = self.kind(node)?;
        let string = if node_kind == N::LiteralPat {
            self.string_child(node)?
        } else {
            None
        };
        let kind = if let Some(string) = string {
            self.string_pattern(string, children.next().expect("string parts").parts())?
        } else {
            let children = collect(self.meter, children.map(Built::pat))?;
            if node_kind == N::TuplePat
                && let [element] = children[..]
            {
                self.refuse_one_tuple(node, span, "pattern")?;
                return Ok(element);
            }
            self.pattern_kind(node, children)?
        };
        self.alloc_pat(kind, span)
    }

    fn finish_block(
        &mut self,
        children: std::vec::Drain<'_, Built>,
    ) -> Result<Block, CompilerError> {
        let mut statements = Vec::new();
        let mut capacity = 0;
        for child in children {
            self.meter.work(1)?;
            let Built::Stmt(statement) = child else {
                unreachable!("a block statement")
            };
            if let Some(statement) = statement {
                push(self.meter, &mut statements, &mut capacity, statement)?;
            }
        }
        let tail = match statements.last() {
            Some(Stmt {
                kind: StmtKind::Expr(expr),
                ..
            }) => {
                let expr = *expr;
                statements.pop();
                Some(expr)
            }
            _ => None,
        };
        self.meter.nodes(1)?;
        Ok(Block { statements, tail })
    }

    fn finish_statement(
        &mut self,
        node: NodeId,
        mut children: std::vec::Drain<'_, Built>,
        cut_short: bool,
    ) -> Result<Option<StmtKind>, CompilerError> {
        Ok(match self.kind(node)? {
            N::RejectedFunction => Some(self.rejected_function(node, children)?),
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
                let op = self.compound_op(node)?;
                self.require_assign_target(target, op.is_some())?;
                Some(StmtKind::Assign { target, value, op })
            }
            N::ExprStmt => {
                let expr = children.next().expect("an expression statement").expr();
                if cut_short {
                    self.module
                        .reserve_cut_short_metadata(self.meter, &mut self.capacity.cut_short)?;
                    self.meter.work(1)?;
                    self.meter.nodes(1)?;
                    self.module.mark_cut_short(expr);
                }
                let span = self.span(node)?;
                let wrapped = self.node_of(node, N::ParenExpr)?.is_some()
                    || self.node_of(node, N::TupleExpr)?.is_some();
                if wrapped && self.module.expr(expr).span != span {
                    self.module.record_parenthesized(
                        self.meter,
                        &mut self.capacity.parenthesized,
                        expr,
                        span,
                    )?;
                }
                Some(StmtKind::Expr(expr))
            }
            N::ForStmt => {
                let body = children.next().expect("a loop body").expr();
                let pat = children.next().expect("a loop pattern").pat();
                let iterable = children.next().expect("a loop iterable").expr();
                Some(StmtKind::Loop(LoopKind::Iter {
                    pat,
                    iterable,
                    body,
                }))
            }
            N::WhileStmt if let Some(condition) = self.node_of(node, N::LetCondition)? => {
                Some(self.while_let(node, condition, children)?)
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
                condition: children.next().expect("an assertion condition").expr(),
                message: children.next().map(Built::expr),
            }),
            _ => None,
        })
    }

    fn finish_arg(
        &mut self,
        node: NodeId,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<Arg, CompilerError> {
        let value = children.next().expect("the argument value").expr();
        let label = if self.has(node, T::Colon)? {
            self.first_ident(node)?
        } else {
            None
        };
        let by_ref = self.node_of(node, N::RefExpr)?.is_some();
        let base = self.has(node, T::DotDot)?;
        self.meter.nodes(1)?;
        Ok(Arg {
            label,
            value,
            by_ref,
            base,
        })
    }

    fn finish_function_param(
        &mut self,
        node: NodeId,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<Param, CompilerError> {
        let pattern = children.next().expect("the parameter pattern").pat();
        let ty = children.next().expect("the parameter type").ty();
        let default = children.next().map(Built::expr);
        let inout = self.has(node, T::Inout)?;
        let mode = self
            .token_of(node, T::Ident)?
            .map(|token| token.span.text(self.source));
        let read = mode == Some("read");
        let transfer = mode == Some("transfer");
        self.meter.nodes(1)?;
        Ok(Param {
            pat: pattern,
            inout,
            read,
            transfer,
            ty,
            default,
        })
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
        let mut form = StringForm {
            multiline,
            raw,
            indent,
            first_text: true,
            at_line_start: multiline,
        };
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
                    let value = self.string_text(content, &mut form)?;
                    form.first_text = false;
                    self.meter.nodes(1)?;
                    push(self.meter, &mut parts, &mut capacity, StrPart::Text(value))?;
                }
                Child::Node(hole)
                    if matches!(self.kind(hole)?, N::StringHole | N::RejectedStringHole) =>
                {
                    form.at_line_start = false;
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

    fn finish_string_hole(
        &mut self,
        node: NodeId,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<StrPart, CompilerError> {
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
        Ok(StrPart::Hole {
            expr,
            source_text,
            format,
        })
    }

    fn retained_holes(&mut self, parts: Vec<StrPart>) -> Result<Vec<ExprId>, CompilerError> {
        let mut retained = Vec::new();
        let mut capacity = 0;
        for part in parts {
            self.meter.work(1)?;
            if let StrPart::Hole { expr, .. } = part {
                push(self.meter, &mut retained, &mut capacity, expr)?;
            }
        }
        Ok(retained)
    }

    fn map_entries(
        &mut self,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<Vec<(ExprId, ExprId)>, CompilerError> {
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
        Ok(entries)
    }

    fn unary_kind(
        &mut self,
        node: NodeId,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<ExprKind, CompilerError> {
        let operand = children.next().expect("a unary operand").expr();
        Ok(match self.unary_op(node)? {
            Some(op) => ExprKind::Unary { op, operand },
            None => ExprKind::Missing(collect(self.meter, [operand])?),
        })
    }

    fn binary_kind(
        &mut self,
        node: NodeId,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<ExprKind, CompilerError> {
        let lhs = children.next().expect("a left operand").expr();
        let rhs = children.next().expect("a right operand").expr();
        Ok(match self.binary_op(node)? {
            Some(op) => ExprKind::Binary { op, lhs, rhs },
            None => ExprKind::Missing(collect(self.meter, [lhs, rhs])?),
        })
    }

    fn field_kind(
        &mut self,
        node: NodeId,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<ExprKind, CompilerError> {
        let base = children.next().expect("a field receiver").expr();
        let optional = self.has(node, T::QuestionDot)?;
        Ok(self
            .member_name(node)?
            .map_or(ExprKind::Missing(Vec::new()), |name| ExprKind::Field {
                base,
                name,
                optional,
            }))
    }

    fn call_kind(
        &mut self,
        node: NodeId,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<ExprKind, CompilerError> {
        let mut type_args = Vec::new();
        let mut capacity = 0;
        let mut args = loop {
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
        self.move_update_base_first(&mut args)?;
        self.refuse_empty_type_args(node)?;
        let callee_node = self.expr_children(node)?.first().copied();
        Ok(match callee_node {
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
                    .map_or(ExprKind::Missing(Vec::new()), |name| ExprKind::MethodCall {
                        base: target,
                        name,
                        type_args,
                        args,
                        optional,
                        access_span,
                        open_paren_span,
                    })
            }
            _ => ExprKind::Call {
                callee: target,
                type_args,
                args,
            },
        })
    }

    fn if_let_kind(
        &mut self,
        span: Span,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<ExprKind, CompilerError> {
        let pat = children.next().expect("an if let pattern").pat();
        let scrutinee = children.next().expect("an if let value").expr();
        let then_branch = children.next().expect("a then branch").expr();
        let otherwise = children.next().map(Built::expr);
        let with_else = otherwise.is_some();
        let otherwise = match otherwise {
            Some(otherwise) => otherwise,
            None => self.alloc_expr(
                ExprKind::Block(Block {
                    statements: Vec::new(),
                    tail: None,
                }),
                Span::new(span.end, span.end),
            )?,
        };
        let arms = self.conditional_arms(pat, then_branch, otherwise, span.start)?;
        Ok(ExprKind::Match {
            scrutinee,
            arms,
            source: MatchSource::IfLet { with_else },
        })
    }

    fn supervise_kind(
        &mut self,
        span: Span,
        policy: Option<ExprId>,
        body: ExprId,
    ) -> Result<ExprKind, CompilerError> {
        self.meter.nodes(1)?;
        let thunk = self.alloc_expr(
            ExprKind::Closure {
                params: Vec::new(),
                return_type: None,
                body,
            },
            span,
        )?;
        Ok(ExprKind::Supervise { policy, thunk })
    }

    fn spawn_kind(&mut self, span: Span, inner: ExprId) -> Result<ExprKind, CompilerError> {
        self.meter.nodes(1)?;
        let block = self.alloc_expr(
            ExprKind::Block(Block {
                statements: Vec::new(),
                tail: Some(inner),
            }),
            span,
        )?;
        let closure = self.alloc_expr(
            ExprKind::Closure {
                params: Vec::new(),
                return_type: None,
                body: block,
            },
            span,
        )?;
        Ok(ExprKind::Spawn(closure))
    }

    fn closure_kind(mut children: std::vec::Drain<'_, Built>) -> ExprKind {
        let params = children
            .next()
            .expect("closure parameters")
            .closure_params();
        let return_type =
            (children.len() == 2).then(|| children.next().expect("a closure return type").ty());
        let body = children.next().expect("a closure body").expr();
        ExprKind::Closure {
            params,
            return_type,
            body,
        }
    }

    fn string_pattern(
        &mut self,
        string: NodeId,
        parts: Vec<StrPart>,
    ) -> Result<PatKind, CompilerError> {
        let mut text = String::new();
        let mut capacity = 0;
        let mut retained = Vec::new();
        let mut retained_capacity = 0;
        let mut rejected = self.kind(string)? == N::RejectedStringExpr;
        for part in parts {
            self.meter.work(1)?;
            match part {
                StrPart::Text(part) => self.meter.append_text(&mut text, &mut capacity, &part)?,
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
        Ok(if rejected {
            PatKind::Missing(retained)
        } else {
            PatKind::LitStr(text)
        })
    }

    fn rejected_function(
        &mut self,
        node: NodeId,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<StmtKind, CompilerError> {
        let params = children
            .next()
            .expect("function parameters")
            .function_params();
        let return_node = self.type_child(node)?;
        let return_type = return_node.map(|_| children.next().expect("return type").ty());
        let body = children.next().expect("rejected function body").expr();
        let name = self.item_name(node)?;
        let generics = self.generics(node)?;
        let uses = self.uses_of(node)?;
        let signature_end = self.signature_end(node, return_node, &name)?;
        self.meter.nodes(1)?;
        Ok(StmtKind::RejectedFunction(RejectedFunction {
            name,
            generics,
            params,
            return_type,
            uses,
            signature_end,
            body,
            span: self.span(node)?,
        }))
    }

    fn compound_op(&self, node: NodeId) -> Result<Option<BinOp>, CompilerError> {
        Ok(self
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
                _ => unreachable!("a compound assignment operator"),
            }))
    }

    fn while_let(
        &mut self,
        node: NodeId,
        condition: NodeId,
        mut children: std::vec::Drain<'_, Built>,
    ) -> Result<StmtKind, CompilerError> {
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
                statements: Vec::new(),
                tail: Some(test),
            }),
            header,
        )?;
        Ok(StmtKind::Loop(LoopKind::Infinite { body }))
    }

    fn string_text(&self, content: &str, form: &mut StringForm) -> Result<String, CompilerError> {
        if form.multiline {
            let content = if form.first_text {
                text::without_first_line_ending(self.meter, content)?
            } else {
                content
            };
            let stripped = text::strip_multiline_indent(
                self.meter,
                content,
                &form.indent,
                &mut form.at_line_start,
            )?;
            if form.raw {
                Ok(stripped)
            } else {
                text::unescape(self.meter, &stripped)
            }
        } else if form.raw {
            self.meter.copy_text(content)
        } else {
            text::unescape(self.meter, content)
        }
    }

    fn unary_op(&self, node: NodeId) -> Result<Option<UnOp>, CompilerError> {
        Ok(if self.has(node, T::Bang)? {
            Some(UnOp::Not)
        } else if self.has(node, T::Tilde)? {
            Some(UnOp::BitNot)
        } else if self.has(node, T::Minus)? {
            Some(UnOp::Neg)
        } else {
            None
        })
    }

    fn move_update_base_first(&mut self, args: &mut Vec<Arg>) -> Result<(), CompilerError> {
        let mut misplaced = None;
        for (index, arg) in args.iter_mut().enumerate() {
            self.meter.work(1)?;
            if arg.base && index != 0 {
                misplaced.get_or_insert(index);
                let span = self.module.expr(arg.value).span;
                self.error(
                    "update-base",
                    span,
                    format_args!(
                        "the base of a struct update comes first, once: \
                         `Type(..base, field: value)`"
                    ),
                )?;
                arg.base = false;
            }
        }
        if !args.first().is_some_and(|arg| arg.base)
            && let Some(misplaced) = misplaced
        {
            self.meter
                .work(u64::try_from(args.len()).map_err(|_| self.meter.overflow_error())?)?;
            let mut base = args.remove(misplaced);
            base.base = true;
            args.insert(0, base);
        }
        Ok(())
    }

    /// `PAT => matched` and a `_ => otherwise` zero-width at the keyword's start, so no query lands on it; cleanup plans key by span, so each added node has its own.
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
}
