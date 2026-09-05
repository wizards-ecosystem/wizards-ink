use std::collections::{HashMap, HashSet};

use crate::ast::{self, ExprId, ExprKind, PatId};
use crate::check::types::ModuleId;
use crate::check::world::World;
use crate::span::Span;

#[cfg(test)]
mod tests;

pub(super) struct Recovered {
    pub(super) missing: bool,
    pub(super) inputs: Vec<(ExprId, bool)>,
    pub(super) uses: HashSet<Span>,
}

pub(super) struct Recovery<'a> {
    world: &'a World,
    ast: &'a ast::Module,
    module_id: ModuleId,
    inputs: Vec<(ExprId, bool)>,
}

impl<'a> Recovery<'a> {
    pub(super) fn new(world: &'a World, module_id: ModuleId, ast: &'a ast::Module) -> Self {
        Self {
            world,
            ast,
            module_id,
            inputs: Vec::new(),
        }
    }

    pub(super) fn call(
        mut self,
        expr: ExprId,
        args: &[ast::Arg],
        mut bindings: Bindings,
    ) -> Recovered {
        let mut uses = HashSet::new();
        let mut missing = false;
        for arg in args {
            missing |= self.input_expr(arg.value, &mut bindings, &mut uses);
        }
        self.inputs.push((expr, missing));
        Recovered {
            missing,
            inputs: self.inputs,
            uses,
        }
    }
}

#[derive(Default)]
pub(super) struct Bindings {
    active: HashMap<String, Vec<Vec<Span>>>,
    scopes: Vec<Vec<String>>,
}

impl Bindings {
    pub(super) fn push_scope(&mut self) {
        self.scopes.push(Vec::new());
    }

    fn pop_scope(&mut self) {
        for name in self
            .scopes
            .pop()
            .expect("a recovery scope")
            .into_iter()
            .rev()
        {
            let entries = self.active.get_mut(&name).expect("a recovery binding");
            entries.pop();
            if entries.is_empty() {
                self.active.remove(&name);
            }
        }
    }

    pub(super) fn bind(&mut self, name: String, mut declarations: Vec<Span>) {
        declarations.sort_unstable_by_key(|span| (span.start, span.end));
        declarations.dedup();
        self.active
            .entry(name.clone())
            .or_default()
            .push(declarations);
        self.scopes.last_mut().expect("a recovery scope").push(name);
    }

    fn resolve(&self, name: &str) -> Option<&[Span]> {
        self.active
            .get(name)
            .and_then(|entries| entries.last())
            .map(Vec::as_slice)
    }
}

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

impl Recovery<'_> {
    fn input_expr(
        &mut self,
        expr: ExprId,
        bindings: &mut Bindings,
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
                    self.inputs.push((expr, missing > before));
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
                        _ => pending
                            .extend(stmt.expression_children().into_iter().rev().map(Step::Expr)),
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
                        ast.expression_children(expr)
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
                    ast.expression_children(expr)
                        .into_iter()
                        .rev()
                        .map(Step::Expr),
                ),
            }
        }
        missing != 0
    }

    fn bind_recovery_pattern(&self, pat: PatId, role: PatternRole, bindings: &mut Bindings) {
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

pub(super) fn collect_recovery_marks(
    ast: &ast::Module,
    expr: ExprId,
    holes: &mut Vec<ExprId>,
    missing: &mut bool,
) {
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        match &ast.expr(expr).kind {
            ExprKind::Hole => holes.push(expr),
            ExprKind::Missing => *missing = true,
            _ => pending.extend(ast.expression_children(expr).into_iter().rev()),
        }
    }
}
