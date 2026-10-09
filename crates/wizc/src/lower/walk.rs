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

    fn enter(&mut self, input: Input) -> Result<(), CompilerError> {
        let Some(node) = input.node else {
            self.meter.nodes(1)?;
            let value = match input.role {
                Role::Expr => Built::Expr(self.missing_expr(input.span)?),
                Role::Pat => Built::Pat(self.alloc_pat(PatKind::Missing, input.span)?),
                Role::Type => Built::Type(self.alloc_type(TypeRefKind::Missing, input.span)?),
                Role::Args => Built::Args(Vec::new()),
                Role::ClosureParams => Built::Params(Vec::new()),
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
            && !self.has(node, T::Bang)?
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
                    if let Some(string) = self.node_of(node, N::StringExpr)? {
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
            Role::StringParts => {
                for hole in self.nodes(node, |kind| kind == N::StringHole)? {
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

    fn expr_dependencies(&self, node: NodeId) -> Result<Vec<Input>, CompilerError> {
        let span = self.span(node)?;
        let expressions = self.expr_children(node)?;
        let mut children = Vec::new();
        let mut capacity = 0;
        macro_rules! add {
            ($role:expr, $node:expr) => {
                self.dependency(&mut children, &mut capacity, $role, $node, span)?
            };
        }
        match self.kind(node)? {
            N::StringExpr => {
                add!(Role::StringParts, Some(node));
            }
            N::ParenExpr
            | N::UnaryExpr
            | N::FieldExpr
            | N::TryExpr
            | N::SpawnExpr
            | N::ScopeExpr => {
                add!(Role::Expr, expressions.first().copied());
            }
            N::TupleExpr | N::ListExpr => {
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
            N::BinaryExpr | N::IndexExpr | N::RangeExpr => {
                add!(Role::Expr, expressions.first().copied());
                add!(Role::Expr, expressions.get(1).copied());
            }
            N::CallExpr => {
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
                add!(Role::Expr, expressions.first().copied());
                add!(Role::Expr, expressions.get(1).copied());
                if let Some(&other) = expressions.get(2) {
                    add!(Role::Expr, Some(other));
                }
            }
            N::MatchExpr => {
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
        let expressions = self.expr_children(node)?;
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
            N::AssignStmt => {
                add!(Role::Expr, expressions.first().copied());
                add!(Role::Expr, expressions.get(1).copied());
            }
            N::ExprStmt => {
                add!(Role::Expr, expressions.first().copied());
            }
            N::ForStmt => {
                add!(Role::Expr, self.node_of(node, N::Block)?);
                add!(Role::Pat, self.pat_child(node)?);
                add!(Role::Expr, self.expr_after(node, T::In)?);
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
