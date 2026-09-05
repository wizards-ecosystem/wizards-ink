use super::*;

#[derive(Clone, Copy)]
enum PatternRole {
    Let,
    Mark,
    Match,
}

enum Step<'a> {
    Expr(ExprId),
    Stmt(&'a ast::Stmt),
    Scope,
    ExitScope,
    Bind(PatId, PatternRole),
    MethodArgs(ExprId, &'a [ast::Arg]),
    RecordMethod(ExprId, usize),
}

impl Checker<'_> {
    pub(super) fn recover_input_expr(
        &mut self,
        expr: ExprId,
        bindings: &mut RecoveryBindings,
        uses: &mut HashSet<Span>,
    ) -> bool {
        let ast = self.ast;
        let mut pending = vec![Step::Expr(expr)];
        let mut missing = 0usize;
        while let Some(step) = pending.pop() {
            let expr = match step {
                Step::Expr(expr) => expr,
                Step::Scope => {
                    bindings.push_scope();
                    continue;
                }
                Step::ExitScope => {
                    bindings.pop_scope();
                    continue;
                }
                Step::Bind(pat, role) => {
                    missing += usize::from(self.recovery_pattern_missing(pat));
                    self.bind_recovery_pattern(pat, role, bindings);
                    continue;
                }
                Step::MethodArgs(expr, args) => {
                    pending.push(Step::RecordMethod(expr, missing));
                    pending.extend(args.iter().rev().map(|arg| Step::Expr(arg.value)));
                    continue;
                }
                Step::RecordMethod(expr, before) => {
                    self.recovered_inputs
                        .insert(|inputs| inputs, expr, missing > before);
                    continue;
                }
                Step::Stmt(stmt) => {
                    match &stmt.kind {
                        ast::StmtKind::Let {
                            target, ty, value, ..
                        } => {
                            missing +=
                                usize::from(ty.is_some_and(|ty| self.recovery_type_missing(ty)));
                            pending.push(Step::Bind(*target, PatternRole::Let));
                            pending.push(Step::Expr(*value));
                        }
                        ast::StmtKind::Loop(ast::LoopKind::Iter {
                            pat,
                            iterable,
                            body,
                            ..
                        }) => {
                            pending.push(Step::ExitScope);
                            pending.push(Step::Expr(*body));
                            pending.push(Step::Bind(*pat, PatternRole::Let));
                            pending.push(Step::Scope);
                            pending.push(Step::Expr(*iterable));
                        }
                        _ => pending.extend(
                            source::statement_children(stmt)
                                .into_iter()
                                .rev()
                                .map(Step::Expr),
                        ),
                    }
                    continue;
                }
            };
            missing += usize::from(ast.cut_short(expr));
            match &ast.expr(expr).kind {
                ExprKind::Missing => missing += 1,
                ExprKind::Name(name) => {
                    if let Some(declarations) = bindings.resolve(name) {
                        uses.extend(declarations.iter().copied());
                    }
                }
                ExprKind::MethodCall {
                    base,
                    type_args,
                    args,
                    ..
                } => {
                    for &ty in type_args {
                        missing += usize::from(self.recovery_type_missing(ty));
                    }
                    pending.push(Step::MethodArgs(expr, args));
                    pending.push(Step::Expr(*base));
                }
                ExprKind::Call { type_args, .. } => {
                    for &ty in type_args {
                        missing += usize::from(self.recovery_type_missing(ty));
                    }
                    pending.extend(
                        source::children(ast, expr)
                            .into_iter()
                            .rev()
                            .map(Step::Expr),
                    );
                }
                ExprKind::Match { scrutinee, arms } => {
                    for arm in arms.iter().rev() {
                        pending.push(Step::ExitScope);
                        pending.push(Step::Expr(arm.body));
                        if let Some(guard) = arm.guard {
                            pending.push(Step::Expr(guard));
                        }
                        pending.push(Step::Bind(arm.pat, PatternRole::Match));
                        pending.push(Step::Scope);
                    }
                    pending.push(Step::Expr(*scrutinee));
                }
                ExprKind::Block(block) => {
                    bindings.push_scope();
                    pending.push(Step::ExitScope);
                    if let Some(tail) = block.tail {
                        pending.push(Step::Expr(tail));
                    }
                    pending.extend(block.stmts.iter().rev().map(Step::Stmt));
                }
                ExprKind::Closure { params, ret, body } => {
                    missing += usize::from(ret.is_some_and(|ty| self.recovery_type_missing(ty)));
                    bindings.push_scope();
                    for param in params {
                        missing +=
                            usize::from(param.ty.is_some_and(|ty| self.recovery_type_missing(ty)));
                        self.bind_recovery_pattern(param.pattern, PatternRole::Let, bindings);
                    }
                    pending.push(Step::ExitScope);
                    pending.push(Step::Expr(*body));
                }
                _ => pending.extend(
                    source::children(ast, expr)
                        .into_iter()
                        .rev()
                        .map(Step::Expr),
                ),
            }
        }
        missing != 0
    }

    fn bind_recovery_pattern(
        &self,
        pat: PatId,
        role: PatternRole,
        bindings: &mut RecoveryBindings,
    ) {
        let mut pending = vec![(pat, role)];
        while let Some((pat, role)) = pending.pop() {
            match &self.ast.pat(pat).kind {
                ast::PatKind::Wildcard(parts) if !matches!(role, PatternRole::Mark) => {
                    pending.extend(parts.iter().rev().map(|&pat| (pat, PatternRole::Mark)));
                }
                ast::PatKind::Tuple(parts) => {
                    pending.extend(parts.iter().rev().map(|&pat| (pat, role)))
                }
                ast::PatKind::Or(parts) => match role {
                    PatternRole::Let => pending.extend(parts.iter().rev().map(|&pat| (pat, role))),
                    PatternRole::Match => pending.extend(parts.first().map(|&pat| (pat, role))),
                    PatternRole::Mark => {}
                },
                ast::PatKind::Path { segments, args } => match args {
                    Some(args) => pending.extend(args.args.iter().rev().map(|arg| (arg.pat, role))),
                    None if segments.len() == 1 => {
                        let name = segments[0].text.clone();
                        let mut declarations = vec![self.ast.pat(pat).span];
                        if matches!(role, PatternRole::Match)
                            && !self.world.bare_variants(self.module_id, &name).is_empty()
                            && let Some(outer) = bindings.resolve(&name)
                        {
                            declarations.extend_from_slice(outer);
                        }
                        bindings.bind(name, declarations);
                    }
                    None => {}
                },
                ast::PatKind::Wildcard(_)
                | ast::PatKind::Missing
                | ast::PatKind::LitInt(_)
                | ast::PatKind::LitBool(_)
                | ast::PatKind::LitStr(_)
                | ast::PatKind::Range { .. } => {}
            }
        }
    }

    fn recovery_pattern_missing(&self, pat: PatId) -> bool {
        let mut pending = vec![pat];
        while let Some(pat) = pending.pop() {
            match &self.ast.pat(pat).kind {
                ast::PatKind::Missing => return true,
                ast::PatKind::Wildcard(parts)
                | ast::PatKind::Tuple(parts)
                | ast::PatKind::Or(parts) => pending.extend(parts),
                ast::PatKind::Path { args, .. } => pending.extend(
                    args.iter()
                        .flat_map(|args| args.args.iter().map(|arg| arg.pat)),
                ),
                ast::PatKind::LitInt(_)
                | ast::PatKind::LitBool(_)
                | ast::PatKind::LitStr(_)
                | ast::PatKind::Range { .. } => {}
            }
        }
        false
    }

    fn recovery_type_missing(&self, ty: ast::TypeId) -> bool {
        let mut pending = vec![ty];
        while let Some(ty) = pending.pop() {
            match &self.ast.ty(ty).kind {
                ast::TypeRefKind::Missing => return true,
                ast::TypeRefKind::Path { args, .. } | ast::TypeRefKind::Tuple(args) => {
                    pending.extend(args)
                }
                ast::TypeRefKind::Optional(inner) => pending.push(*inner),
                ast::TypeRefKind::Fn { params, ret, .. } => {
                    pending.extend(ret);
                    pending.extend(params);
                }
            }
        }
        false
    }
}
