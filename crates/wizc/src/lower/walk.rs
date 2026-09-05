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
    pub(super) fn new(role: Role, node: Option<NodeId>, span: Span) -> Self {
        Self { role, node, span }
    }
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

impl Lowerer<'_> {
    pub(super) fn walk(&mut self, input: Input) -> Built {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("lower.walk");
        let boundary = self.pending.len();
        let results = self.completed.len();
        self.pending.push(Step::Enter(input));
        while self.pending.len() > boundary {
            match self.pending.pop().expect("a lowering continuation") {
                Step::Enter(input) => self.enter(input),
                Step::Finish(input, start) => {
                    let children = self.completed.split_off(start);
                    let value = self.finish(input, children);
                    self.completed.push(value);
                }
            }
        }
        debug_assert_eq!(self.completed.len(), results + 1);
        self.completed.pop().expect("the lowered root")
    }

    fn enter(&mut self, input: Input) {
        let Some(node) = input.node else {
            let value = match input.role {
                Role::Expr => Built::Expr(self.missing_expr(input.span)),
                Role::Pat => Built::Pat(self.alloc_pat(PatKind::Missing, input.span)),
                Role::Type => Built::Type(self.alloc_type(TypeRefKind::Missing, input.span)),
                Role::Args => Built::Args(Vec::new()),
                Role::ClosureParams => Built::Params(Vec::new()),
                _ => unreachable!("only optional children may be absent"),
            };
            self.completed.push(value);
            return;
        };
        if matches!(input.role, Role::Type) {
            let ty = self.lower_type(node);
            self.completed.push(Built::Type(ty));
            return;
        }
        if matches!(input.role, Role::Expr)
            && self.tree.kind(node) == N::UnaryExpr
            && !self.has(node, T::Bang)
            && let Some(child) = self.expr_children(node).first().copied()
            && self.tree.kind(child) == N::LiteralExpr
            && let Some(kind) = self.negated_int(child)
        {
            let expr = self.alloc_expr(kind, self.span(node));
            self.completed.push(Built::Expr(expr));
            return;
        }
        let children = self.dependencies(input, node);
        self.pending.push(Step::Finish(input, self.completed.len()));
        self.pending
            .extend(children.into_iter().rev().map(Step::Enter));
    }

    fn dependencies(&self, input: Input, node: NodeId) -> Vec<Input> {
        let span = self.span(node);
        let required = |role, node| Input::new(role, node, span);
        let expr = |node| required(Role::Expr, node);
        match input.role {
            Role::Expr => self.expr_dependencies(node),
            Role::Pat => match self.tree.kind(node) {
                N::PathPat => self
                    .tree
                    .node_of(node, N::PatArgList)
                    .into_iter()
                    .flat_map(|list| self.tree.nodes_of(list, N::PatArg))
                    .map(|arg| Input::new(Role::Pat, self.pat_child(arg), self.span(arg)))
                    .collect(),
                N::TuplePat | N::OrPat => self
                    .tree
                    .child_nodes(node)
                    .filter(|&child| is_pat_kind(self.tree.kind(child)))
                    .map(|child| required(Role::Pat, Some(child)))
                    .collect(),
                N::LiteralPat => self
                    .tree
                    .node_of(node, N::StringExpr)
                    .into_iter()
                    .map(|string| required(Role::StringParts, Some(string)))
                    .collect(),
                _ => Vec::new(),
            },
            Role::Block => {
                let children: Vec<_> = self.tree.child_nodes(node).collect();
                children
                    .iter()
                    .enumerate()
                    .map(|(index, &child)| {
                        let cut_short = children
                            .get(index + 1)
                            .is_some_and(|&next| self.tree.kind(next) == N::ErrorTree);
                        Input::new(Role::Stmt { cut_short }, Some(child), self.span(child))
                    })
                    .collect()
            }
            Role::Stmt { .. } => self.stmt_dependencies(node),
            Role::Args => self
                .tree
                .nodes_of(node, N::Arg)
                .map(|arg| required(Role::Arg, Some(arg)))
                .collect(),
            Role::Arg => {
                let target = self.tree.node_of(node, N::RefExpr).unwrap_or(node);
                vec![Input::new(
                    Role::Expr,
                    self.expr_children(target).first().copied(),
                    self.span(target),
                )]
            }
            Role::ClosureParams => self
                .tree
                .nodes_of(node, N::Param)
                .map(|param| required(Role::ClosureParam, Some(param)))
                .collect(),
            Role::ClosureParam => {
                let mut children = vec![required(Role::Pat, self.pat_child(node))];
                if let Some(ty) = self.type_child(node) {
                    children.push(required(Role::Type, Some(ty)));
                }
                children
            }
            Role::StringParts => self
                .tree
                .nodes_of(node, N::StringHole)
                .map(|hole| required(Role::StringHole, Some(hole)))
                .collect(),
            Role::StringHole => vec![expr(self.expr_children(node).first().copied())],
            Role::MatchArm => {
                let mut children = vec![required(Role::Pat, self.pat_child(node))];
                if let Some(guard) = self
                    .tree
                    .node_of(node, N::MatchGuard)
                    .and_then(|guard| self.expr_children(guard).first().copied())
                {
                    children.push(expr(Some(guard)));
                }
                children.push(expr(self.expr_after(node, T::FatArrow)));
                children
            }
            Role::Type => unreachable!("type lowering has its own iterative arena walk"),
        }
    }

    fn expr_dependencies(&self, node: NodeId) -> Vec<Input> {
        let span = self.span(node);
        let required = |role, node| Input::new(role, node, span);
        let expr = |node| required(Role::Expr, node);
        let expressions = self.expr_children(node);
        match self.tree.kind(node) {
            N::StringExpr => vec![required(Role::StringParts, Some(node))],
            N::ParenExpr
            | N::UnaryExpr
            | N::FieldExpr
            | N::TryExpr
            | N::SpawnExpr
            | N::ScopeExpr => vec![expr(expressions.first().copied())],
            N::TupleExpr | N::ListExpr => expressions
                .into_iter()
                .map(|node| expr(Some(node)))
                .collect(),
            N::MapExpr => self
                .tree
                .nodes_of(node, N::MapEntry)
                .flat_map(|entry| {
                    let nodes = self.expr_children(entry);
                    [
                        Input::new(Role::Expr, nodes.first().copied(), self.span(entry)),
                        Input::new(Role::Expr, nodes.get(1).copied(), self.span(entry)),
                    ]
                })
                .collect(),
            N::BinaryExpr | N::IndexExpr | N::RangeExpr => vec![
                expr(expressions.first().copied()),
                expr(expressions.get(1).copied()),
            ],
            N::CallExpr => {
                let mut children: Vec<_> = self
                    .tree
                    .node_of(node, N::TypeArgList)
                    .into_iter()
                    .flat_map(|args| self.tree.child_nodes(args))
                    .filter(|child| is_type_kind(self.tree.kind(*child)))
                    .map(|ty| required(Role::Type, Some(ty)))
                    .collect();
                children.push(required(Role::Args, self.tree.node_of(node, N::ArgList)));
                let callee = expressions.first().copied();
                let target = match callee {
                    Some(callee) if self.tree.kind(callee) == N::FieldExpr => {
                        self.expr_children(callee).first().copied()
                    }
                    other => other,
                };
                children.push(expr(target));
                children
            }
            N::IfExpr => {
                let mut children = vec![
                    expr(expressions.first().copied()),
                    expr(expressions.get(1).copied()),
                ];
                if let Some(other) = expressions.get(2) {
                    children.push(expr(Some(*other)));
                }
                children
            }
            N::MatchExpr => {
                let mut children = vec![expr(expressions.first().copied())];
                children.extend(
                    self.tree
                        .nodes_of(node, N::MatchArm)
                        .map(|arm| required(Role::MatchArm, Some(arm))),
                );
                children
            }
            N::ClosureExpr => {
                let mut children = vec![required(
                    Role::ClosureParams,
                    self.tree.node_of(node, N::ParamList),
                )];
                if let Some(ty) = self.type_child(node) {
                    children.push(required(Role::Type, Some(ty)));
                }
                children.push(expr(self.tree.node_of(node, N::Block)));
                children
            }
            N::ReturnStmt => expressions
                .first()
                .into_iter()
                .map(|&node| expr(Some(node)))
                .collect(),
            N::Block => vec![required(Role::Block, Some(node))],
            _ => Vec::new(),
        }
    }

    fn stmt_dependencies(&self, node: NodeId) -> Vec<Input> {
        let span = self.span(node);
        let required = |role, node| Input::new(role, node, span);
        let expr = |node| required(Role::Expr, node);
        let expressions = self.expr_children(node);
        match self.tree.kind(node) {
            N::LetStmt => {
                let mut children = vec![required(Role::Pat, self.pat_child(node))];
                if let Some(ty) = self.type_child(node) {
                    children.push(required(Role::Type, Some(ty)));
                }
                children.push(expr(self.expr_after(node, T::Eq)));
                children
            }
            N::AssignStmt => vec![
                expr(expressions.first().copied()),
                expr(expressions.get(1).copied()),
            ],
            N::ExprStmt => vec![expr(expressions.first().copied())],
            N::ForStmt => vec![
                expr(self.tree.node_of(node, N::Block)),
                required(Role::Pat, self.pat_child(node)),
                expr(self.expr_after(node, T::In)),
            ],
            N::WhileStmt => {
                let condition = self.tree.child_nodes(node).find(|child| {
                    is_expr_kind(self.tree.kind(*child)) && self.tree.kind(*child) != N::Block
                });
                vec![expr(self.tree.node_of(node, N::Block)), expr(condition)]
            }
            N::LoopStmt => vec![expr(self.tree.node_of(node, N::Block))],
            N::BreakStmt | N::ContinueStmt | N::ReturnStmt => vec![expr(Some(node))],
            N::AssertStmt => {
                let mut children = vec![expr(expressions.first().copied())];
                if let Some(message) = expressions.get(1) {
                    children.push(expr(Some(*message)));
                }
                children
            }
            _ => Vec::new(),
        }
    }
}
