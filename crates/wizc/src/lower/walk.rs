use NodeKind as N;
use TokenKind as T;

use crate::ast::{
    Arg, Block, ClosureParam, MatchArm, Param, PatKind, Stmt, StrPart, TypeId, TypeRefKind,
};
use crate::compiler_control::CompilerError;
use crate::db::phase::PhaseMeter;
use crate::syntax::kind::NodeKind;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::NodeId;
use wizir::expr::BinOp;
use wizir::ids::{ExprId, PatId};
use wizir::span::Span;

use super::build::push;
use super::{Lowerer, is_expr_kind, is_pat_kind, is_type_kind};

#[derive(Clone, Copy)]
pub(super) enum Role {
    Expr,
    Pat,
    Type,
    Block,
    Stmt { cut_short: bool },
    Args,
    Arg,
    ClosureParams,
    ClosureParam,
    FunctionParams,
    FunctionParam,
    StringParts,
    StringHole,
    MatchArm,
}

#[derive(Clone, Copy)]
pub(super) struct Input {
    pub(super) role: Role,
    pub(super) node: Option<NodeId>,
    pub(super) span: Span,
}

impl Input {
    pub(super) fn new(
        meter: &PhaseMeter<'_>,
        role: Role,
        node: Option<NodeId>,
        span: Span,
    ) -> Result<Self, CompilerError> {
        meter.nodes(1)?;
        Ok(Self { role, node, span })
    }
}

pub(super) struct ComparisonChain {
    operands: Vec<NodeId>,
    pub(super) ops: Vec<BinOp>,
}

pub(super) enum Step {
    Enter(Input),
    Finish(Input, usize),
}

pub(super) enum Built {
    Expr(ExprId),
    Pat(PatId),
    Type(TypeId),
    Block(Block),
    Stmt(Option<Stmt>),
    Args(Vec<Arg>),
    Arg(Arg),
    ClosureParams(Vec<ClosureParam>),
    ClosureParam(ClosureParam),
    FunctionParams(Vec<Param>),
    FunctionParam(Param),
    Parts(Vec<StrPart>),
    Part(StrPart),
    Arm(MatchArm),
}

impl Built {
    pub(super) fn expr(self) -> ExprId {
        let Self::Expr(value) = self else {
            unreachable!("an expression result")
        };
        value
    }
    pub(super) fn pat(self) -> PatId {
        let Self::Pat(value) = self else {
            unreachable!("a pattern result")
        };
        value
    }
    pub(super) fn ty(self) -> TypeId {
        let Self::Type(value) = self else {
            unreachable!("a type result")
        };
        value
    }
    pub(super) fn parts(self) -> Vec<StrPart> {
        let Self::Parts(value) = self else {
            unreachable!("string parts")
        };
        value
    }
    pub(super) fn arg(self) -> Arg {
        let Self::Arg(value) = self else {
            unreachable!("a call argument")
        };
        value
    }
    pub(super) fn closure_params(self) -> Vec<ClosureParam> {
        let Self::ClosureParams(value) = self else {
            unreachable!("closure parameters")
        };
        value
    }
    pub(super) fn closure_param(self) -> ClosureParam {
        let Self::ClosureParam(value) = self else {
            unreachable!("a closure parameter")
        };
        value
    }
    pub(super) fn function_params(self) -> Vec<Param> {
        let Self::FunctionParams(value) = self else {
            unreachable!("function parameters")
        };
        value
    }
    pub(super) fn function_param(self) -> Param {
        let Self::FunctionParam(value) = self else {
            unreachable!("a function parameter")
        };
        value
    }
    pub(super) fn arm(self) -> MatchArm {
        let Self::Arm(value) = self else {
            unreachable!("a match arm")
        };
        value
    }
}

struct Dependencies<'meter, 'db> {
    meter: &'meter PhaseMeter<'db>,
    values: Vec<Input>,
    capacity: u64,
    span: Span,
}

impl<'meter, 'db> Dependencies<'meter, 'db> {
    fn new(meter: &'meter PhaseMeter<'db>, span: Span) -> Self {
        Self {
            meter,
            values: Vec::new(),
            capacity: 0,
            span,
        }
    }

    fn add_at(
        &mut self,
        role: Role,
        node: Option<NodeId>,
        span: Span,
    ) -> Result<(), CompilerError> {
        let input = Input::new(self.meter, role, node, span)?;
        push(self.meter, &mut self.values, &mut self.capacity, input)
    }

    fn add(&mut self, role: Role, node: Option<NodeId>) -> Result<(), CompilerError> {
        self.add_at(role, node, self.span)
    }

    /// A block that was not written is where it was due, after the rest.
    fn add_body(&mut self, node: Option<NodeId>) -> Result<(), CompilerError> {
        self.add_at(Role::Expr, node, Span::new(self.span.end, self.span.end))
    }

    fn add_present(&mut self, role: Role, node: Option<NodeId>) -> Result<(), CompilerError> {
        match node {
            Some(_) => self.add(role, node),
            None => Ok(()),
        }
    }

    fn add_each(&mut self, role: Role, nodes: Vec<NodeId>) -> Result<(), CompilerError> {
        for node in nodes {
            self.meter.work(1)?;
            self.add(role, Some(node))?;
        }
        Ok(())
    }
}

impl Lowerer<'_, '_, '_> {
    /// A node's span, or `around` for a node that holds no token: what could not be read there is still found inside what holds it.
    pub(super) fn span_within(&self, node: NodeId, around: Span) -> Result<Span, CompilerError> {
        let span = self.span(node)?;
        Ok(if span.is_empty() { around } else { span })
    }

    pub(super) fn walk_node(
        &mut self,
        role: Role,
        node: NodeId,
        around: Span,
    ) -> Result<Built, CompilerError> {
        let span = self.span_within(node, around)?;
        self.walk(Input::new(self.meter, role, Some(node), span)?)
    }

    pub(super) fn finish_completed(
        &mut self,
        input: Input,
        start: usize,
    ) -> Result<Built, CompilerError> {
        let count = self
            .completed
            .len()
            .checked_sub(start)
            .ok_or_else(|| self.meter.stop_error(CompilerError::Invalidated))?;
        self.meter.poll()?;
        self.meter.work(count as u64)?;
        let mut completed = std::mem::take(&mut self.completed);
        let finished = self.finish(input, completed.drain(start..));
        self.completed = completed;
        finished
    }

    /// The comparisons chained at `node`, left to right, when it joins three or more operands; the parser has refused every chain that does not run one way.
    pub(super) fn comparison_chain(
        &self,
        node: NodeId,
    ) -> Result<Option<ComparisonChain>, CompilerError> {
        let mut operands = Vec::new();
        let mut ops = Vec::new();
        let mut operands_capacity = 0;
        let mut ops_capacity = 0;
        let mut link = node;
        while self.kind(link)? == N::BinaryExpr {
            self.meter.work(1)?;
            let Some(op) = self.binary_op(link)?.filter(|op| op.is_comparison()) else {
                break;
            };
            let children = self.expr_children(link)?;
            if children.len() != 2 {
                break;
            }
            push(
                self.meter,
                &mut operands,
                &mut operands_capacity,
                children[1],
            )?;
            push(self.meter, &mut ops, &mut ops_capacity, op)?;
            link = children[0];
        }
        if ops.len() < 2 {
            return Ok(None);
        }
        push(self.meter, &mut operands, &mut operands_capacity, link)?;
        operands.reverse();
        ops.reverse();
        Ok(Some(ComparisonChain { operands, ops }))
    }

    fn walk(&mut self, input: Input) -> Result<Built, CompilerError> {
        let boundary = self.pending.len();
        let results = self.completed.len();
        self.meter.nodes(1)?;
        self.pend(Step::Enter(input))?;
        while self.pending.len() > boundary {
            self.meter.work(1)?;
            match self.pending.pop().expect("a lowering continuation") {
                Step::Enter(input) => self.enter(input)?,
                Step::Finish(input, start) => {
                    let value = self.finish_completed(input, start)?;
                    self.complete(value)?;
                }
            }
        }
        debug_assert_eq!(self.completed.len(), results + 1);
        Ok(self.completed.pop().expect("the lowered root"))
    }

    fn pend(&mut self, step: Step) -> Result<(), CompilerError> {
        push(
            self.meter,
            &mut self.pending,
            &mut self.capacity.pending,
            step,
        )
    }

    fn enter(&mut self, input: Input) -> Result<(), CompilerError> {
        let Some(node) = input.node else {
            self.meter.nodes(1)?;
            let value = match input.role {
                Role::Expr => Built::Expr(self.missing_expr(input.span)?),
                Role::Pat => Built::Pat(self.alloc_pat(PatKind::Missing(Vec::new()), input.span)?),
                Role::Type => Built::Type(self.alloc_type(TypeRefKind::Missing, input.span)?),
                Role::Args => Built::Args(Vec::new()),
                Role::ClosureParams => Built::ClosureParams(Vec::new()),
                Role::FunctionParams => Built::FunctionParams(Vec::new()),
                _ => unreachable!("only optional children may be absent"),
            };
            return self.complete(value);
        };
        if matches!(input.role, Role::Type) {
            let ty = if self.span(node)?.is_empty() {
                self.alloc_type(TypeRefKind::Missing, input.span)?
            } else {
                self.lower_type(node)?
            };
            self.meter.nodes(1)?;
            return self.complete(Built::Type(ty));
        }
        if matches!(input.role, Role::Expr)
            && self.kind(node)? == N::UnaryExpr
            && self.has(node, T::Minus)?
            && let Some(child) = self.expr_children(node)?.first().copied()
            && self.kind(child)? == N::LiteralExpr
            && let Some(kind) = self.negated_int(child)?
        {
            let expr = self.alloc_expr(kind, self.span(node)?)?;
            self.meter.nodes(1)?;
            return self.complete(Built::Expr(expr));
        }
        let children = self.dependencies(input, node)?;
        self.meter.nodes(1)?;
        self.pend(Step::Finish(input, self.completed.len()))?;
        for child in children.into_iter().rev() {
            self.meter.work(1)?;
            self.meter.nodes(1)?;
            self.pend(Step::Enter(child))?;
        }
        Ok(())
    }

    fn complete(&mut self, value: Built) -> Result<(), CompilerError> {
        push(
            self.meter,
            &mut self.completed,
            &mut self.capacity.completed,
            value,
        )
    }

    fn dependencies(&self, input: Input, node: NodeId) -> Result<Vec<Input>, CompilerError> {
        let mut inputs = Dependencies::new(self.meter, self.span_within(node, input.span)?);
        match input.role {
            Role::Expr => return self.expr_dependencies(node, inputs.span),
            Role::Pat => match self.kind(node)? {
                N::PathPat => {
                    if let Some(list) = self.node_of(node, N::PatArgList)? {
                        let around = self.span_within(list, inputs.span)?;
                        for arg in self.nodes(list, |kind| kind == N::PatArg)? {
                            self.meter.work(1)?;
                            let span = self.span_within(arg, around)?;
                            inputs.add_at(Role::Pat, self.pat_child(arg)?, span)?;
                        }
                    }
                }
                N::TuplePat | N::OrPat => {
                    inputs.add_each(Role::Pat, self.nodes(node, is_pat_kind)?)?;
                }
                N::LiteralPat => {
                    inputs.add_present(Role::StringParts, self.string_child(node)?)?;
                }
                _ => {}
            },
            Role::Block => {
                let nodes = self.nodes(node, |_| true)?;
                for (index, &child) in nodes.iter().enumerate() {
                    self.meter.work(1)?;
                    let cut_short = match nodes.get(index + 1) {
                        Some(&next) => self.kind(next)? == N::ErrorTree,
                        None => false,
                    };
                    let span = self.span_within(child, inputs.span)?;
                    inputs.add_at(Role::Stmt { cut_short }, Some(child), span)?;
                }
            }
            Role::Stmt { .. } => return self.statement_dependencies(node, inputs.span),
            Role::Args => {
                inputs.add_each(Role::Arg, self.nodes(node, |kind| kind == N::Arg)?)?;
            }
            Role::Arg => {
                let target = self.node_of(node, N::RefExpr)?.unwrap_or(node);
                inputs.add_at(
                    Role::Expr,
                    self.expr_children(target)?.first().copied(),
                    self.span_within(target, inputs.span)?,
                )?;
            }
            Role::ClosureParams => {
                inputs.add_each(
                    Role::ClosureParam,
                    self.nodes(node, |kind| kind == N::Param)?,
                )?;
            }
            Role::ClosureParam => {
                inputs.add(Role::Pat, self.pat_child(node)?)?;
                inputs.add_present(Role::Type, self.type_child(node)?)?;
            }
            Role::FunctionParams => {
                inputs.add_each(
                    Role::FunctionParam,
                    self.nodes(node, |kind| kind == N::Param)?,
                )?;
            }
            Role::FunctionParam => {
                inputs.add(Role::Pat, self.pat_child(node)?)?;
                inputs.add(Role::Type, self.type_child(node)?)?;
                if self.has(node, T::Eq)? {
                    inputs.add_present(Role::Expr, self.expr_after(node, T::Eq)?)?;
                }
            }
            Role::StringParts => {
                inputs.add_each(
                    Role::StringHole,
                    self.nodes(node, |kind| {
                        matches!(kind, N::StringHole | N::RejectedStringHole)
                    })?,
                )?;
            }
            Role::StringHole => {
                inputs.add(Role::Expr, self.expr_children(node)?.first().copied())?;
            }
            Role::MatchArm => {
                inputs.add(Role::Pat, self.pat_child(node)?)?;
                if let Some(guard) = self.node_of(node, N::MatchGuard)?
                    && let Some(expr) = self.expr_children(guard)?.first().copied()
                {
                    inputs.add(Role::Expr, Some(expr))?;
                }
                inputs.add(Role::Expr, self.expr_after(node, T::FatArrow)?)?;
            }
            Role::Type => unreachable!("type lowering has its own iterative arena walk"),
        }
        Ok(inputs.values)
    }

    fn expr_dependencies(&self, node: NodeId, span: Span) -> Result<Vec<Input>, CompilerError> {
        let mut inputs = Dependencies::new(self.meter, span);
        match self.kind(node)? {
            N::StringExpr | N::RejectedStringExpr => {
                inputs.add(Role::StringParts, Some(node))?;
            }
            N::ParenExpr
            | N::UnaryExpr
            | N::FieldExpr
            | N::TryExpr
            | N::SpawnExpr
            | N::ScopeExpr => {
                let expressions = self.expr_children(node)?;
                inputs.add(Role::Expr, expressions.first().copied())?;
            }
            N::TupleExpr | N::ListExpr | N::SuperviseExpr => {
                let expressions = self.expr_children(node)?;
                inputs.add_each(Role::Expr, expressions)?;
            }
            N::MapExpr => {
                for entry in self.nodes(node, |kind| kind == N::MapEntry)? {
                    self.meter.work(1)?;
                    let nodes = self.expr_children(entry)?;
                    let span = self.span_within(entry, inputs.span)?;
                    inputs.add_at(Role::Expr, nodes.first().copied(), span)?;
                    inputs.add_at(Role::Expr, nodes.get(1).copied(), span)?;
                }
            }
            N::BinaryExpr if let Some(chain) = self.comparison_chain(node)? => {
                inputs.add_each(Role::Expr, chain.operands)?;
            }
            N::BinaryExpr | N::IndexExpr | N::RangeExpr => {
                let expressions = self.expr_children(node)?;
                inputs.add(Role::Expr, expressions.first().copied())?;
                inputs.add(Role::Expr, expressions.get(1).copied())?;
            }
            N::CallExpr => {
                let expressions = self.expr_children(node)?;
                if let Some(args) = self.node_of(node, N::TypeArgList)? {
                    inputs.add_each(Role::Type, self.nodes(args, is_type_kind)?)?;
                }
                inputs.add(Role::Args, self.node_of(node, N::ArgList)?)?;
                let target = match expressions.first().copied() {
                    Some(callee) if self.kind(callee)? == N::FieldExpr => {
                        self.expr_children(callee)?.first().copied()
                    }
                    other => other,
                };
                inputs.add(Role::Expr, target)?;
            }
            N::IfExpr => {
                let expressions = self.expr_children(node)?;
                let branches = if let Some(condition) = self.node_of(node, N::LetCondition)? {
                    inputs.add(Role::Pat, self.pat_child(condition)?)?;
                    inputs.add(Role::Expr, self.expr_children(condition)?.first().copied())?;
                    &expressions[..]
                } else {
                    inputs.add(Role::Expr, expressions.first().copied())?;
                    expressions.get(1..).unwrap_or_default()
                };
                inputs.add_body(branches.first().copied())?;
                inputs.add_present(Role::Expr, branches.get(1).copied())?;
            }
            N::MatchExpr => {
                let expressions = self.expr_children(node)?;
                inputs.add(Role::Expr, expressions.first().copied())?;
                inputs.add_each(
                    Role::MatchArm,
                    self.nodes(node, |kind| kind == N::MatchArm)?,
                )?;
            }
            N::ClosureExpr => {
                inputs.add(Role::ClosureParams, self.node_of(node, N::ParamList)?)?;
                inputs.add_present(Role::Type, self.type_child(node)?)?;
                inputs.add(Role::Expr, self.node_of(node, N::Block)?)?;
            }
            N::ReturnStmt => {
                let expressions = self.expr_children(node)?;
                inputs.add_present(Role::Expr, expressions.first().copied())?;
            }
            N::Block => {
                inputs.add(Role::Block, Some(node))?;
            }
            _ => {}
        }
        Ok(inputs.values)
    }

    fn statement_dependencies(
        &self,
        node: NodeId,
        span: Span,
    ) -> Result<Vec<Input>, CompilerError> {
        let mut inputs = Dependencies::new(self.meter, span);
        match self.kind(node)? {
            N::LetStmt => {
                inputs.add(Role::Pat, self.pat_child(node)?)?;
                if self.has(node, T::Colon)? {
                    inputs.add_present(Role::Type, self.type_child(node)?)?;
                }
                inputs.add(Role::Expr, self.expr_after(node, T::Eq)?)?;
            }
            N::RejectedFunction => {
                inputs.add(Role::FunctionParams, self.node_of(node, N::ParamList)?)?;
                inputs.add_present(Role::Type, self.type_child(node)?)?;
                inputs.add(Role::Expr, self.node_of(node, N::Block)?)?;
            }
            N::AssignStmt => {
                let expressions = self.expr_children(node)?;
                inputs.add(Role::Expr, expressions.first().copied())?;
                inputs.add(Role::Expr, expressions.get(1).copied())?;
            }
            N::ExprStmt => {
                let expressions = self.expr_children(node)?;
                inputs.add(Role::Expr, expressions.first().copied())?;
            }
            N::ForStmt => {
                let blocks = self.nodes(node, |kind| kind == N::Block)?;
                inputs.add_body(blocks.last().copied())?;
                inputs.add(Role::Pat, self.pat_child(node)?)?;
                // Without its `in`, what was read last before the body is what it walks, not an unread pattern.
                let iterable = if self.has(node, T::In)? {
                    self.expr_after(node, T::In)?
                } else {
                    self.nodes(node, |kind| kind != N::Block && is_expr_kind(kind))?
                        .last()
                        .copied()
                };
                inputs.add(Role::Expr, iterable)?;
            }
            N::WhileStmt if let Some(condition) = self.node_of(node, N::LetCondition)? => {
                inputs.add_body(self.node_of(node, N::Block)?)?;
                inputs.add(Role::Pat, self.pat_child(condition)?)?;
                inputs.add(Role::Expr, self.expr_children(condition)?.first().copied())?;
            }
            N::WhileStmt => {
                let mut nodes = self.children(node)?;
                let mut condition = None;
                while let Some(child) = nodes.next_node()? {
                    if is_expr_kind(self.kind(child)?) && self.kind(child)? != N::Block {
                        condition = Some(child);
                        break;
                    }
                }
                inputs.add_body(self.node_of(node, N::Block)?)?;
                inputs.add(Role::Expr, condition)?;
            }
            N::LoopStmt => {
                inputs.add(Role::Expr, self.node_of(node, N::Block)?)?;
            }
            N::BreakStmt | N::ContinueStmt | N::ReturnStmt => {
                inputs.add(Role::Expr, Some(node))?;
            }
            N::AssertStmt => {
                let expressions = self.expr_children(node)?;
                inputs.add(Role::Expr, expressions.first().copied())?;
                inputs.add_present(Role::Expr, expressions.get(1).copied())?;
            }
            _ => {}
        }
        Ok(inputs.values)
    }
}
