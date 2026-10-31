use super::*;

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
    pub(super) operands: Vec<NodeId>,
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
    Params(Vec<ClosureParam>),
    Param(ClosureParam),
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
}

#[cfg(test)]
pub(super) enum FinishFault {
    Cancel(crate::compiler_control::CancellationHandle),
    Panic,
}

impl Lowerer<'_, '_, '_> {
    pub(super) fn walk(&mut self, input: Input) -> Result<Built, CompilerError> {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("lower.walk");
        let boundary = self.pending.len();
        let results = self.completed.len();
        self.meter.nodes(1)?;
        push(
            self.meter,
            &mut self.pending,
            &mut self.capacity.pending,
            Step::Enter(input),
        )?;
        while self.pending.len() > boundary {
            self.meter.work(1)?;
            match self.pending.pop().expect("a lowering continuation") {
                Step::Enter(input) => self.enter(input)?,
                Step::Finish(input, start) => {
                    let value = self.finish_completed(input, start)?;
                    push(
                        self.meter,
                        &mut self.completed,
                        &mut self.capacity.completed,
                        value,
                    )?;
                }
            }
        }
        debug_assert_eq!(self.completed.len(), results + 1);
        Ok(self.completed.pop().expect("the lowered root"))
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
        #[cfg(test)]
        if let Some(storage) = self.copied_children_storage {
            let mut children = build::split(self.meter, &mut self.completed, start)?;
            self.copied_children_storage = Some(
                storage
                    + crate::compiler_control::logical_capacity_growth(0, count as u64).unwrap()
                        * 8,
            );
            return self.finish(input, children.drain(..));
        }
        self.meter.poll()?;
        self.meter.work(count as u64)?;
        let mut completed = std::mem::take(&mut self.completed);
        let result = self.finish(input, completed.drain(start..));
        self.completed = completed;
        result
    }

    /// The operands and operators of the comparisons chained at `node`, left
    /// to right, when it joins three or more operands. The parser has already
    /// refused every chain that does not run in one ordering direction.
    pub(super) fn comparison_chain(
        &self,
        node: NodeId,
    ) -> Result<Option<ComparisonChain>, CompilerError> {
        let mut operands = Vec::new();
        let mut ops = Vec::new();
        let mut capacity = [0, 0];
        let mut link = node;
        while self.kind(link)? == N::BinaryExpr {
            self.meter.work(1)?;
            let Some(op) = self
                .find_token(link, |token| binop(token.kind).is_some())?
                .and_then(|token| binop(token.kind))
                .filter(|op| op.is_comparison())
            else {
                break;
            };
            let children = self.expr_children(link)?;
            if children.len() != 2 {
                break;
            }
            push(self.meter, &mut operands, &mut capacity[0], children[1])?;
            push(self.meter, &mut ops, &mut capacity[1], op)?;
            link = children[0];
        }
        if ops.len() < 2 {
            return Ok(None);
        }
        push(self.meter, &mut operands, &mut capacity[0], link)?;
        operands.reverse();
        ops.reverse();
        Ok(Some(ComparisonChain { operands, ops }))
    }

    fn enter(&mut self, input: Input) -> Result<(), CompilerError> {
        let Some(node) = input.node else {
            self.meter.nodes(1)?;
            let value = match input.role {
                Role::Expr => Built::Expr(self.missing_expr(input.span)?),
                Role::Pat => Built::Pat(self.alloc_pat(PatKind::Missing(Vec::new()), input.span)?),
                Role::Type => Built::Type(self.alloc_type(TypeRefKind::Missing, input.span)?),
                Role::Args => Built::Args(Vec::new()),
                Role::ClosureParams => Built::Params(Vec::new()),
                Role::FunctionParams => Built::FunctionParams(Vec::new()),
                _ => unreachable!("only optional children may be absent"),
            };
            return push(
                self.meter,
                &mut self.completed,
                &mut self.capacity.completed,
                value,
            );
        };
        if matches!(input.role, Role::Type) {
            let ty = self.lower_type(node)?;
            self.meter.nodes(1)?;
            return push(
                self.meter,
                &mut self.completed,
                &mut self.capacity.completed,
                Built::Type(ty),
            );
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
            return push(
                self.meter,
                &mut self.completed,
                &mut self.capacity.completed,
                Built::Expr(expr),
            );
        }
        let children = self.dependencies(input, node)?;
        self.meter.nodes(1)?;
        push(
            self.meter,
            &mut self.pending,
            &mut self.capacity.pending,
            Step::Finish(input, self.completed.len()),
        )?;
        for child in children.into_iter().rev() {
            self.meter.work(1)?;
            self.meter.nodes(1)?;
            push(
                self.meter,
                &mut self.pending,
                &mut self.capacity.pending,
                Step::Enter(child),
            )?;
        }
        Ok(())
    }

    fn dependencies(&self, input: Input, node: NodeId) -> Result<Vec<Input>, CompilerError> {
        let span = self.span(node)?;
        let mut children = Vec::new();
        let mut capacity = 0;
        macro_rules! add {
            ($role:expr, $node:expr) => {
                self.dependency(&mut children, &mut capacity, $role, $node, span)?
            };
        }
        match input.role {
            Role::Expr => return self.expr_dependencies(node),
            Role::Pat => match self.kind(node)? {
                N::PathPat => {
                    if let Some(list) = self.node_of(node, N::PatArgList)? {
                        for arg in self.nodes(list, |kind| kind == N::PatArg)? {
                            self.meter.work(1)?;
                            self.dependency(
                                &mut children,
                                &mut capacity,
                                Role::Pat,
                                self.pat_child(arg)?,
                                self.span(arg)?,
                            )?;
                        }
                    }
                }
                N::TuplePat | N::OrPat => {
                    for pat in self.nodes(node, is_pat_kind)? {
                        self.meter.work(1)?;
                        add!(Role::Pat, Some(pat));
                    }
                }
                N::LiteralPat => {
                    if let Some(string) = self
                        .nodes(node, |kind| {
                            matches!(kind, N::StringExpr | N::RejectedStringExpr)
                        })?
                        .first()
                        .copied()
                    {
                        add!(Role::StringParts, Some(string));
                    }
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
                    self.dependency(
                        &mut children,
                        &mut capacity,
                        Role::Stmt { cut_short },
                        Some(child),
                        self.span(child)?,
                    )?;
                }
            }
            Role::Stmt { .. } => return self.stmt_dependencies(node),
            Role::Args => {
                for arg in self.nodes(node, |kind| kind == N::Arg)? {
                    self.meter.work(1)?;
                    add!(Role::Arg, Some(arg));
                }
            }
            Role::Arg => {
                let target = self.node_of(node, N::RefExpr)?.unwrap_or(node);
                self.dependency(
                    &mut children,
                    &mut capacity,
                    Role::Expr,
                    self.expr_children(target)?.first().copied(),
                    self.span(target)?,
                )?;
            }
            Role::ClosureParams => {
                for param in self.nodes(node, |kind| kind == N::Param)? {
                    self.meter.work(1)?;
                    add!(Role::ClosureParam, Some(param));
                }
            }
            Role::ClosureParam => {
                add!(Role::Pat, self.pat_child(node)?);
                if let Some(ty) = self.type_child(node)? {
                    add!(Role::Type, Some(ty));
                }
            }
            Role::FunctionParams => {
                for param in self.nodes(node, |kind| kind == N::Param)? {
                    self.meter.work(1)?;
                    add!(Role::FunctionParam, Some(param));
                }
            }
            Role::FunctionParam => {
                add!(Role::Pat, self.pat_child(node)?);
                add!(Role::Type, self.type_child(node)?);
                if let Some(&default) = self.expr_children(node)?.first() {
                    add!(Role::Expr, Some(default));
                }
            }
            Role::StringParts => {
                for hole in self.nodes(node, |kind| {
                    matches!(kind, N::StringHole | N::RejectedStringHole)
                })? {
                    self.meter.work(1)?;
                    add!(Role::StringHole, Some(hole));
                }
            }
            Role::StringHole => {
                add!(Role::Expr, self.expr_children(node)?.first().copied());
            }
            Role::MatchArm => {
                add!(Role::Pat, self.pat_child(node)?);
                if let Some(guard) = self.node_of(node, N::MatchGuard)?
                    && let Some(expr) = self.expr_children(guard)?.first().copied()
                {
                    add!(Role::Expr, Some(expr));
                }
                add!(Role::Expr, self.expr_after(node, T::FatArrow)?);
            }
            Role::Type => unreachable!("type lowering has its own iterative arena walk"),
        }
        Ok(children)
    }

    fn dependency(
        &self,
        children: &mut Vec<Input>,
        capacity: &mut u64,
        role: Role,
        node: Option<NodeId>,
        span: Span,
    ) -> Result<(), CompilerError> {
        let input = Input::new(self.meter, role, node, span)?;
        push(self.meter, children, capacity, input)
    }

    fn expr_dependencies(&self, node: NodeId) -> Result<Vec<Input>, CompilerError> {
        let span = self.span(node)?;
        let mut children = Vec::new();
        let mut capacity = 0;
        macro_rules! add {
            ($role:expr, $node:expr) => {
                self.dependency(&mut children, &mut capacity, $role, $node, span)?
            };
        }
        match self.kind(node)? {
            N::StringExpr | N::RejectedStringExpr => {
                add!(Role::StringParts, Some(node));
            }
            N::ParenExpr
            | N::UnaryExpr
            | N::FieldExpr
            | N::TryExpr
            | N::SpawnExpr
            | N::ScopeExpr => {
                let expressions = self.expr_children(node)?;
                add!(Role::Expr, expressions.first().copied());
            }
            N::TupleExpr | N::ListExpr => {
                let expressions = self.expr_children(node)?;
                for expr in expressions {
                    self.meter.work(1)?;
                    add!(Role::Expr, Some(expr));
                }
            }
            N::MapExpr => {
                for entry in self.nodes(node, |kind| kind == N::MapEntry)? {
                    self.meter.work(1)?;
                    let nodes = self.expr_children(entry)?;
                    self.dependency(
                        &mut children,
                        &mut capacity,
                        Role::Expr,
                        nodes.first().copied(),
                        self.span(entry)?,
                    )?;
                    self.dependency(
                        &mut children,
                        &mut capacity,
                        Role::Expr,
                        nodes.get(1).copied(),
                        self.span(entry)?,
                    )?;
                }
            }
            N::BinaryExpr if let Some(chain) = self.comparison_chain(node)? => {
                for operand in chain.operands {
                    self.meter.work(1)?;
                    add!(Role::Expr, Some(operand));
                }
            }
            N::BinaryExpr | N::IndexExpr | N::RangeExpr => {
                let expressions = self.expr_children(node)?;
                add!(Role::Expr, expressions.first().copied());
                add!(Role::Expr, expressions.get(1).copied());
            }
            N::CallExpr => {
                let expressions = self.expr_children(node)?;
                if let Some(args) = self.node_of(node, N::TypeArgList)? {
                    for ty in self.nodes(args, is_type_kind)? {
                        self.meter.work(1)?;
                        add!(Role::Type, Some(ty));
                    }
                }
                add!(Role::Args, self.node_of(node, N::ArgList)?);
                let target = match expressions.first().copied() {
                    Some(callee) if self.kind(callee)? == N::FieldExpr => {
                        self.expr_children(callee)?.first().copied()
                    }
                    other => other,
                };
                add!(Role::Expr, target);
            }
            N::IfExpr => {
                let expressions = self.expr_children(node)?;
                let branches = match self.node_of(node, N::LetCondition)? {
                    Some(condition) => {
                        add!(Role::Pat, self.pat_child(condition)?);
                        add!(Role::Expr, self.expr_children(condition)?.first().copied());
                        &expressions[..]
                    }
                    None => {
                        add!(Role::Expr, expressions.first().copied());
                        expressions.get(1..).unwrap_or_default()
                    }
                };
                add!(Role::Expr, branches.first().copied());
                if let Some(&other) = branches.get(1) {
                    add!(Role::Expr, Some(other));
                }
            }
            N::MatchExpr => {
                let expressions = self.expr_children(node)?;
                add!(Role::Expr, expressions.first().copied());
                for arm in self.nodes(node, |kind| kind == N::MatchArm)? {
                    self.meter.work(1)?;
                    add!(Role::MatchArm, Some(arm));
                }
            }
            N::ClosureExpr => {
                add!(Role::ClosureParams, self.node_of(node, N::ParamList)?);
                if let Some(ty) = self.type_child(node)? {
                    add!(Role::Type, Some(ty));
                }
                add!(Role::Expr, self.node_of(node, N::Block)?);
            }
            N::ReturnStmt => {
                let expressions = self.expr_children(node)?;
                if let Some(&expr) = expressions.first() {
                    add!(Role::Expr, Some(expr));
                }
            }
            N::Block => {
                add!(Role::Block, Some(node));
            }
            _ => {}
        }
        Ok(children)
    }

    fn stmt_dependencies(&self, node: NodeId) -> Result<Vec<Input>, CompilerError> {
        let span = self.span(node)?;
        let mut children = Vec::new();
        let mut capacity = 0;
        macro_rules! add {
            ($role:expr, $node:expr) => {
                self.dependency(&mut children, &mut capacity, $role, $node, span)?
            };
        }
        match self.kind(node)? {
            N::LetStmt => {
                add!(Role::Pat, self.pat_child(node)?);
                if let Some(ty) = self.type_child(node)? {
                    add!(Role::Type, Some(ty));
                }
                add!(Role::Expr, self.expr_after(node, T::Eq)?);
            }
            N::RejectedFunction => {
                add!(Role::FunctionParams, self.node_of(node, N::ParamList)?);
                if let Some(ty) = self.type_child(node)? {
                    add!(Role::Type, Some(ty));
                }
                add!(Role::Expr, self.node_of(node, N::Block)?);
            }
            N::AssignStmt => {
                let expressions = self.expr_children(node)?;
                add!(Role::Expr, expressions.first().copied());
                add!(Role::Expr, expressions.get(1).copied());
            }
            N::ExprStmt => {
                let expressions = self.expr_children(node)?;
                add!(Role::Expr, expressions.first().copied());
            }
            N::ForStmt => {
                add!(Role::Expr, self.node_of(node, N::Block)?);
                add!(Role::Pat, self.pat_child(node)?);
                add!(Role::Expr, self.expr_after(node, T::In)?);
            }
            N::WhileStmt if let Some(condition) = self.node_of(node, N::LetCondition)? => {
                add!(Role::Expr, self.node_of(node, N::Block)?);
                add!(Role::Pat, self.pat_child(condition)?);
                add!(Role::Expr, self.expr_children(condition)?.first().copied());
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
                add!(Role::Expr, self.node_of(node, N::Block)?);
                add!(Role::Expr, condition);
            }
            N::LoopStmt => {
                add!(Role::Expr, self.node_of(node, N::Block)?);
            }
            N::BreakStmt | N::ContinueStmt | N::ReturnStmt => {
                add!(Role::Expr, Some(node));
            }
            N::AssertStmt => {
                let expressions = self.expr_children(node)?;
                add!(Role::Expr, expressions.first().copied());
                if let Some(&message) = expressions.get(1) {
                    add!(Role::Expr, Some(message));
                }
            }
            _ => {}
        }
        Ok(children)
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    use crate::compiler_control::CompilerLimits;
    use crate::db::phase::with_test_meter;
    use crate::syntax::tree::Node;

    fn role(role: Role) -> &'static str {
        match role {
            Role::Expr => "expr",
            Role::Pat => "pat",
            Role::Type => "type",
            Role::Block => "block",
            Role::Args => "args",
            Role::ClosureParams => "params",
            Role::StringParts => "parts",
            Role::MatchArm => "arm",
            _ => panic!("unexpected dependency role"),
        }
    }

    fn tree(kind: N, extra: bool) -> SyntaxTree {
        let kinds = [
            N::LiteralExpr,
            N::NameExpr,
            N::LiteralExpr,
            N::NameExpr,
            N::PathPat,
            N::PathType,
            N::ParamList,
            N::ArgList,
            N::Block,
            N::MapEntry,
            N::MatchArm,
            N::TypeArgList,
            N::MatchGuard,
            kind,
        ];
        let mut nodes: Vec<_> = kinds
            .into_iter()
            .enumerate()
            .map(|(index, kind)| Node {
                kind,
                span: Span::new(10 + index as u32, 11 + index as u32),
                children: Vec::new(),
            })
            .collect();
        nodes[9].children = vec![Child::Node(NodeId(1)), Child::Node(NodeId(0))];
        nodes[10].children = vec![
            Child::Node(NodeId(4)),
            Child::Node(NodeId(12)),
            Child::Token(4),
            Child::Node(NodeId(1)),
        ];
        nodes[11].children = vec![Child::Node(NodeId(5))];
        nodes[12].children = vec![Child::Node(NodeId(2))];
        let mut children = vec![
            Child::Node(NodeId(4)),
            Child::Token(0),
            Child::Token(2),
            Child::Node(NodeId(0)),
            Child::Node(NodeId(1)),
        ];
        if extra {
            children.extend([Child::Node(NodeId(2)), Child::Node(NodeId(3))]);
            nodes[9].children.push(Child::Node(NodeId(3)));
        }
        children.extend((5..12).map(|id| Child::Node(NodeId(id))));
        nodes[13].children = children;
        SyntaxTree {
            nodes,
            root: NodeId(13),
        }
    }

    #[test]
    fn dependency_selection_keeps_order_and_recovered_extra_children() {
        let source = "= in =>";
        let lexed = crate::syntax::lex(source).unwrap();
        for extra in [false, true] {
            let mut all = vec![("expr", 0), ("expr", 1)];
            if extra {
                all.extend([("expr", 2), ("expr", 3)]);
            }
            all.push(("expr", 8));
            let cases = [
                (N::LiteralExpr, false, vec![]),
                (N::NameExpr, false, vec![]),
                (N::HoleExpr, false, vec![]),
                (N::ErrorTree, false, vec![]),
                (N::BreakStmt, false, vec![]),
                (N::ContinueStmt, false, vec![]),
                (N::StringExpr, false, vec![("parts", 13)]),
                (N::MapExpr, false, vec![("expr", 1), ("expr", 0)]),
                (
                    N::ClosureExpr,
                    false,
                    vec![("params", 6), ("type", 5), ("expr", 8)],
                ),
                (N::Block, false, vec![("block", 13)]),
                (N::ParenExpr, false, vec![("expr", 0)]),
                (N::UnaryExpr, false, vec![("expr", 0)]),
                (N::FieldExpr, false, vec![("expr", 0)]),
                (N::TryExpr, false, vec![("expr", 0)]),
                (N::SpawnExpr, false, vec![("expr", 0)]),
                (N::ScopeExpr, false, vec![("expr", 0)]),
                (N::TupleExpr, false, all.clone()),
                (N::ListExpr, false, all),
                (N::BinaryExpr, false, vec![("expr", 0), ("expr", 1)]),
                (N::IndexExpr, false, vec![("expr", 0), ("expr", 1)]),
                (N::RangeExpr, false, vec![("expr", 0), ("expr", 1)]),
                (
                    N::CallExpr,
                    false,
                    vec![("type", 5), ("args", 7), ("expr", 0)],
                ),
                (
                    N::IfExpr,
                    false,
                    vec![
                        ("expr", 0),
                        ("expr", 1),
                        ("expr", if extra { 2 } else { 8 }),
                    ],
                ),
                (N::MatchExpr, false, vec![("expr", 0), ("arm", 10)]),
                (N::ReturnStmt, false, vec![("expr", 0)]),
                (N::LetStmt, true, vec![("pat", 4), ("type", 5), ("expr", 0)]),
                (N::AssignStmt, true, vec![("expr", 0), ("expr", 1)]),
                (N::ExprStmt, true, vec![("expr", 0)]),
                (N::ForStmt, true, vec![("expr", 8), ("pat", 4), ("expr", 0)]),
                (N::WhileStmt, true, vec![("expr", 8), ("expr", 0)]),
                (N::LoopStmt, true, vec![("expr", 8)]),
                (N::BreakStmt, true, vec![("expr", 13)]),
                (N::ContinueStmt, true, vec![("expr", 13)]),
                (N::ReturnStmt, true, vec![("expr", 13)]),
                (N::AssertStmt, true, vec![("expr", 0), ("expr", 1)]),
            ];
            for (kind, statement, expected) in cases {
                let tree = tree(kind, extra);
                let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
                    let lowerer = Lowerer::new(source, &lexed, &tree, meter)?;
                    if statement {
                        lowerer.stmt_dependencies(tree.root)
                    } else {
                        lowerer.expr_dependencies(tree.root)
                    }
                });
                let actual: Vec<_> = result
                    .unwrap()
                    .into_iter()
                    .map(|input| (role(input.role), input.node.unwrap().0, input.span))
                    .collect();
                let span = if kind == N::MapExpr {
                    tree.nodes[9].span
                } else {
                    tree.node(tree.root).span
                };
                let expected: Vec<_> = expected
                    .into_iter()
                    .map(|(role, id)| (role, id, span))
                    .collect();
                assert_eq!(actual, expected, "{kind:?}, extra={extra}");
            }
        }
    }

    #[test]
    fn missing_and_method_receivers_keep_their_dependency_positions() {
        let source = "= in =>";
        let lexed = crate::syntax::lex(source).unwrap();
        for (kind, expected) in [
            (N::UnaryExpr, vec!["expr"]),
            (N::BinaryExpr, vec!["expr", "expr"]),
            (N::CallExpr, vec!["args", "expr"]),
        ] {
            let mut tree = tree(kind, false);
            tree.nodes[13].children.clear();
            let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
                Lowerer::new(source, &lexed, &tree, meter)?.expr_dependencies(tree.root)
            });
            let actual: Vec<_> = result
                .unwrap()
                .into_iter()
                .map(|input| (role(input.role), input.node, input.span))
                .collect();
            assert_eq!(
                actual,
                expected
                    .into_iter()
                    .map(|role| (role, None, tree.node(tree.root).span))
                    .collect::<Vec<_>>()
            );
        }
        let mut tree = tree(N::CallExpr, true);
        tree.nodes[0].kind = N::FieldExpr;
        tree.nodes[0].children = vec![Child::Node(NodeId(1))];
        let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
            Lowerer::new(source, &lexed, &tree, meter)?.expr_dependencies(tree.root)
        });
        let actual: Vec<_> = result
            .unwrap()
            .into_iter()
            .map(|input| (role(input.role), input.node))
            .collect();
        assert_eq!(
            actual,
            [
                ("type", Some(NodeId(5))),
                ("args", Some(NodeId(7))),
                ("expr", Some(NodeId(1)))
            ]
        );
    }

    #[test]
    fn dependency_selection_refusal_and_cancellation_keep_completed_prefix() {
        let source = "= in =>";
        let lexed = crate::syntax::lex(source).unwrap();
        for (kind, statement) in [(N::LetStmt, true), (N::CallExpr, false)] {
            let tree = tree(kind, true);
            let run = |limits: CompilerLimits, cancel: bool| {
                with_test_meter(limits, source, |meter, control| {
                    let mut lowerer = Lowerer::new(source, &lexed, &tree, meter)?;
                    push(
                        meter,
                        &mut lowerer.completed,
                        &mut lowerer.capacity.completed,
                        Built::Expr(ExprId(91)),
                    )?;
                    let pointer = lowerer.completed.as_ptr();
                    if cancel {
                        assert!(control.cancel_handle().cancel());
                    }
                    let result = if statement {
                        lowerer.stmt_dependencies(tree.root)
                    } else {
                        lowerer.expr_dependencies(tree.root)
                    };
                    assert_eq!(lowerer.completed.len(), 1);
                    assert!(matches!(lowerer.completed[0], Built::Expr(ExprId(91))));
                    assert_eq!(lowerer.completed.as_ptr(), pointer);
                    assert!(lowerer.diagnostics.is_empty());
                    result
                })
            };
            let (result, usage) = run(CompilerLimits::V1, false);
            result.unwrap();
            for work in 0..usage.work {
                let limits = CompilerLimits {
                    work,
                    ..CompilerLimits::V1
                };
                assert!(matches!(
                    run(limits, false).0,
                    Err(CompilerError::BudgetExceeded { .. })
                ));
            }
            for storage in 0..usage.storage {
                let limits = CompilerLimits {
                    storage,
                    ..CompilerLimits::V1
                };
                assert!(matches!(
                    run(limits, false).0,
                    Err(CompilerError::BudgetExceeded { .. })
                ));
            }
            assert_eq!(
                run(CompilerLimits::V1, true).0.err(),
                Some(CompilerError::Cancelled)
            );
        }
    }
}
