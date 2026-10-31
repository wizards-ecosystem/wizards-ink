mod bindings;

pub(super) use bindings::Bindings;

use std::collections::HashSet;

use crate::ast::{self, ExprId, ExprKind, PatId};
use crate::check::types::ModuleId;
use crate::check::world::World;
use crate::compiler_control::materialize::{Budget, copy_text, reserve_set, reserve_vec};
use crate::span::Span;

use super::CheckResult;

pub(super) struct Recovered {
    pub(super) missing: bool,
    pub(super) inputs: Vec<(ExprId, bool)>,
    pub(super) uses: HashSet<Span>,
}

pub(super) struct Recovery<'budget> {
    budget: &'budget dyn Budget,
    world: &'budget World,
    ast: &'budget ast::Module,
    module_id: ModuleId,
    inputs: Vec<(ExprId, bool)>,
    input_capacity: u64,
}

impl<'budget> Recovery<'budget> {
    pub(super) fn new(
        budget: &'budget dyn Budget,
        world: &'budget World,
        module_id: ModuleId,
        ast: &'budget ast::Module,
    ) -> Self {
        Self {
            budget,
            world,
            ast,
            module_id,
            inputs: Vec::new(),
            input_capacity: 0,
        }
    }

    pub(super) fn call(
        mut self,
        expr: ExprId,
        args: &[ast::Arg],
        mut bindings: Bindings,
    ) -> CheckResult<Recovered> {
        self.budget.work(1)?;
        let mut uses = HashSet::new();
        let mut uses_capacity = 0;
        let mut missing = false;
        for arg in args {
            self.budget.work(1)?;
            missing |= self.input_expr(arg.value, &mut bindings, &mut uses, &mut uses_capacity)?;
        }
        push(
            self.budget,
            &mut self.inputs,
            &mut self.input_capacity,
            (expr, missing),
        )?;
        self.budget.nodes(1)?;
        self.budget.poll()?;
        Ok(Recovered {
            missing,
            inputs: self.inputs,
            uses,
        })
    }
}

impl Recovery<'_> {
    fn input_expr(
        &mut self,
        expr: ExprId,
        bindings: &mut Bindings,
        uses: &mut HashSet<Span>,
        uses_capacity: &mut u64,
    ) -> CheckResult<bool> {
        let ast = self.ast;
        let budget = self.budget;
        let mut pending = Vec::new();
        let mut capacity = 0;
        push(budget, &mut pending, &mut capacity, Step::Expr(expr))?;
        let mut missing = 0usize;
        while !pending.is_empty() {
            budget.work(1)?;
            let step = pending.pop().expect("a pending inference step");
            let expr = match step {
                Step::Expr(expr) => expr,
                Step::Scope => {
                    bindings.push_scope(budget)?;
                    continue;
                }
                Step::ExitScope => {
                    bindings.pop_scope(budget)?;
                    continue;
                }
                Step::Bind(pat, role) => {
                    mark(budget, &mut missing, self.recovery_pattern_missing(pat)?)?;
                    self.bind_recovery_pattern(pat, role, bindings)?;
                    for child in self.rejected_pattern_inputs(pat)?.into_iter().rev() {
                        push(budget, &mut pending, &mut capacity, Step::Expr(child))?;
                    }
                    continue;
                }
                Step::MethodArgs(expr, args) => {
                    push(
                        budget,
                        &mut pending,
                        &mut capacity,
                        Step::RecordMethod(expr, missing),
                    )?;
                    for arg in args.iter().rev() {
                        push(budget, &mut pending, &mut capacity, Step::Expr(arg.value))?;
                    }
                    continue;
                }
                Step::RecordMethod(expr, before) => {
                    push(
                        budget,
                        &mut self.inputs,
                        &mut self.input_capacity,
                        (expr, missing > before),
                    )?;
                    continue;
                }
                Step::Stmt(stmt) => {
                    match &stmt.kind {
                        ast::StmtKind::RejectedFunction(function) => {
                            mark(budget, &mut missing, true)?;
                            let mut declarations = Vec::new();
                            push(budget, &mut declarations, &mut 0, function.name.span)?;
                            bindings.bind(
                                budget,
                                copy_text(budget, &function.name.text)?,
                                declarations,
                            )?;
                            bindings.push_scope(budget)?;
                            push(budget, &mut pending, &mut capacity, Step::ExitScope)?;
                            push(
                                budget,
                                &mut pending,
                                &mut capacity,
                                Step::Expr(function.body),
                            )?;
                            for param in function.params.iter().rev() {
                                if let Some(default) = param.default {
                                    push(budget, &mut pending, &mut capacity, Step::Expr(default))?;
                                }
                                push(
                                    budget,
                                    &mut pending,
                                    &mut capacity,
                                    Step::Bind(param.pattern, PatternRole::Let),
                                )?;
                            }
                        }
                        ast::StmtKind::Let {
                            target, ty, value, ..
                        } => {
                            if let Some(ty) = ty {
                                mark(budget, &mut missing, self.recovery_type_missing(*ty)?)?;
                            }
                            push(
                                budget,
                                &mut pending,
                                &mut capacity,
                                Step::Bind(*target, PatternRole::Let),
                            )?;
                            push(budget, &mut pending, &mut capacity, Step::Expr(*value))?;
                        }
                        ast::StmtKind::Loop(ast::LoopKind::Iter {
                            pat,
                            iterable,
                            body,
                            ..
                        }) => {
                            push(budget, &mut pending, &mut capacity, Step::ExitScope)?;
                            push(budget, &mut pending, &mut capacity, Step::Expr(*body))?;
                            push(
                                budget,
                                &mut pending,
                                &mut capacity,
                                Step::Bind(*pat, PatternRole::Let),
                            )?;
                            push(budget, &mut pending, &mut capacity, Step::Scope)?;
                            push(budget, &mut pending, &mut capacity, Step::Expr(*iterable))?;
                        }
                        _ => {
                            for child in stmt.expression_children_in(budget)?.into_iter().rev() {
                                push(budget, &mut pending, &mut capacity, Step::Expr(child))?;
                            }
                        }
                    }
                    continue;
                }
            };
            mark(budget, &mut missing, ast.cut_short_in(budget, expr)?)?;
            match &ast.expr(expr).kind {
                ExprKind::Missing(children) => {
                    mark(budget, &mut missing, true)?;
                    for &child in children.iter().rev() {
                        budget.work(1)?;
                        push(budget, &mut pending, &mut capacity, Step::Expr(child))?;
                    }
                }
                ExprKind::Name(name) => {
                    if let Some(declarations) = bindings.resolve(budget, name)? {
                        for declaration in declarations {
                            budget.work(1)?;
                            budget.lookup(8)?;
                            if !uses.contains(declaration) {
                                budget.nodes(1)?;
                                let required = uses
                                    .len()
                                    .checked_add(1)
                                    .ok_or_else(|| budget.overflow_error())?;
                                reserve_set(budget, uses, uses_capacity, required)?;
                                budget.lookup(8)?;
                                uses.insert(*declaration);
                            }
                        }
                    }
                }
                ExprKind::MethodCall {
                    base,
                    type_args,
                    args,
                    ..
                } => {
                    for &ty in type_args {
                        budget.work(1)?;
                        mark(budget, &mut missing, self.recovery_type_missing(ty)?)?;
                    }
                    push(
                        budget,
                        &mut pending,
                        &mut capacity,
                        Step::MethodArgs(expr, args),
                    )?;
                    push(budget, &mut pending, &mut capacity, Step::Expr(*base))?;
                }
                ExprKind::Call { type_args, .. } => {
                    for &ty in type_args {
                        budget.work(1)?;
                        mark(budget, &mut missing, self.recovery_type_missing(ty)?)?;
                    }
                    for child in ast.expression_children_in(budget, expr)?.into_iter().rev() {
                        push(budget, &mut pending, &mut capacity, Step::Expr(child))?;
                    }
                }
                ExprKind::Match {
                    scrutinee, arms, ..
                } => {
                    for arm in arms.iter().rev() {
                        budget.work(1)?;
                        push(budget, &mut pending, &mut capacity, Step::ExitScope)?;
                        push(budget, &mut pending, &mut capacity, Step::Expr(arm.body))?;
                        if let Some(guard) = arm.guard {
                            push(budget, &mut pending, &mut capacity, Step::Expr(guard))?;
                        }
                        push(
                            budget,
                            &mut pending,
                            &mut capacity,
                            Step::Bind(arm.pat, PatternRole::Match),
                        )?;
                        push(budget, &mut pending, &mut capacity, Step::Scope)?;
                    }
                    push(budget, &mut pending, &mut capacity, Step::Expr(*scrutinee))?;
                }
                ExprKind::Block(block) => {
                    bindings.push_scope(budget)?;
                    push(budget, &mut pending, &mut capacity, Step::ExitScope)?;
                    if let Some(tail) = block.tail {
                        push(budget, &mut pending, &mut capacity, Step::Expr(tail))?;
                    }
                    for stmt in block.stmts.iter().rev() {
                        push(budget, &mut pending, &mut capacity, Step::Stmt(stmt))?;
                    }
                }
                ExprKind::Closure { params, ret, body } => {
                    if let Some(ret) = ret {
                        mark(budget, &mut missing, self.recovery_type_missing(*ret)?)?;
                    }
                    bindings.push_scope(budget)?;
                    for param in params {
                        budget.work(1)?;
                        if let Some(ty) = param.ty {
                            mark(budget, &mut missing, self.recovery_type_missing(ty)?)?;
                        }
                        self.bind_recovery_pattern(param.pattern, PatternRole::Let, bindings)?;
                    }
                    push(budget, &mut pending, &mut capacity, Step::ExitScope)?;
                    push(budget, &mut pending, &mut capacity, Step::Expr(*body))?;
                }
                _ => {
                    for child in ast.expression_children_in(budget, expr)?.into_iter().rev() {
                        push(budget, &mut pending, &mut capacity, Step::Expr(child))?;
                    }
                }
            }
        }
        budget.poll()?;
        Ok(missing != 0)
    }

    fn recovery_pattern_missing(&self, pat: PatId) -> CheckResult<bool> {
        let budget = self.budget;
        let mut pending = Vec::new();
        let mut capacity = 0;
        push(budget, &mut pending, &mut capacity, pat)?;
        while !pending.is_empty() {
            budget.work(1)?;
            let pat = pending.pop().expect("a pending inference step");
            match &self.ast.pat(pat).kind {
                ast::PatKind::Missing(_) => return Ok(true),
                ast::PatKind::Wildcard(parts)
                | ast::PatKind::Tuple(parts)
                | ast::PatKind::Or(parts) => {
                    for &pat in parts {
                        push(budget, &mut pending, &mut capacity, pat)?;
                    }
                }
                ast::PatKind::Path { args, .. } => {
                    if let Some(args) = args {
                        for arg in &args.args {
                            push(budget, &mut pending, &mut capacity, arg.pat)?;
                        }
                    }
                }
                ast::PatKind::LitInt(_)
                | ast::PatKind::LitBool(_)
                | ast::PatKind::LitStr(_)
                | ast::PatKind::Range { .. } => (),
            }
        }
        budget.poll()?;
        Ok(false)
    }

    fn bind_recovery_pattern(
        &self,
        pat: PatId,
        role: PatternRole,
        bindings: &mut Bindings,
    ) -> CheckResult<()> {
        let budget = self.budget;
        let mut pending = Vec::new();
        let mut capacity = 0;
        push(budget, &mut pending, &mut capacity, (pat, role))?;
        while !pending.is_empty() {
            budget.work(1)?;
            let (pat, role) = pending.pop().expect("a pending inference step");
            match &self.ast.pat(pat).kind {
                ast::PatKind::Wildcard(parts) if !matches!(role, PatternRole::Mark) => {
                    for &pat in parts.iter().rev() {
                        push(
                            budget,
                            &mut pending,
                            &mut capacity,
                            (pat, PatternRole::Mark),
                        )?;
                    }
                }
                ast::PatKind::Tuple(parts) => {
                    for &pat in parts.iter().rev() {
                        push(budget, &mut pending, &mut capacity, (pat, role))?;
                    }
                }
                ast::PatKind::Or(parts) => match role {
                    PatternRole::Let => {
                        for &pat in parts.iter().rev() {
                            push(budget, &mut pending, &mut capacity, (pat, role))?;
                        }
                    }
                    PatternRole::Match => {
                        if let Some(&pat) = parts.first() {
                            push(budget, &mut pending, &mut capacity, (pat, role))?;
                        }
                    }
                    PatternRole::Mark => (),
                },
                ast::PatKind::Path { segments, args } => match args {
                    Some(args) => {
                        for arg in args.args.iter().rev() {
                            push(budget, &mut pending, &mut capacity, (arg.pat, role))?;
                        }
                    }
                    None if segments.len() == 1 => {
                        let name = copy_text(budget, &segments[0].text)?;
                        let mut declarations = Vec::new();
                        let mut declaration_capacity = 0;
                        push(
                            budget,
                            &mut declarations,
                            &mut declaration_capacity,
                            self.ast.pat(pat).span,
                        )?;
                        if matches!(role, PatternRole::Match)
                            && !self.world.bare_variants(self.module_id, &name).is_empty()
                            && let Some(outer) = bindings.resolve(budget, &name)?
                        {
                            for declaration in outer {
                                push(
                                    budget,
                                    &mut declarations,
                                    &mut declaration_capacity,
                                    *declaration,
                                )?;
                            }
                        }
                        bindings.bind(budget, name, declarations)?;
                    }
                    None => (),
                },
                ast::PatKind::Wildcard(_)
                | ast::PatKind::Missing(_)
                | ast::PatKind::LitInt(_)
                | ast::PatKind::LitBool(_)
                | ast::PatKind::LitStr(_)
                | ast::PatKind::Range { .. } => (),
            }
        }
        budget.poll()
    }

    fn rejected_pattern_inputs(&self, pat: PatId) -> CheckResult<Vec<ExprId>> {
        let mut pending = Vec::new();
        let mut capacity = 0;
        let mut inputs = Vec::new();
        let mut input_capacity = 0;
        push(self.budget, &mut pending, &mut capacity, pat)?;
        while let Some(pat) = pending.pop() {
            self.budget.work(1)?;
            match &self.ast.pat(pat).kind {
                ast::PatKind::Missing(children) => {
                    for child in children {
                        push(self.budget, &mut inputs, &mut input_capacity, *child)?;
                    }
                }
                ast::PatKind::Wildcard(parts)
                | ast::PatKind::Tuple(parts)
                | ast::PatKind::Or(parts) => {
                    for part in parts.iter().rev() {
                        push(self.budget, &mut pending, &mut capacity, *part)?;
                    }
                }
                ast::PatKind::Path {
                    args: Some(args), ..
                } => {
                    for arg in args.args.iter().rev() {
                        push(self.budget, &mut pending, &mut capacity, arg.pat)?;
                    }
                }
                _ => {}
            }
        }
        Ok(inputs)
    }

    fn recovery_type_missing(&self, ty: ast::TypeId) -> CheckResult<bool> {
        let budget = self.budget;
        let mut pending = Vec::new();
        let mut capacity = 0;
        push(budget, &mut pending, &mut capacity, ty)?;
        while !pending.is_empty() {
            budget.work(1)?;
            let ty = pending.pop().expect("a pending inference step");
            match &self.ast.ty(ty).kind {
                ast::TypeRefKind::Missing => return Ok(true),
                ast::TypeRefKind::Path { args, .. } | ast::TypeRefKind::Tuple(args) => {
                    for &ty in args {
                        push(budget, &mut pending, &mut capacity, ty)?;
                    }
                }
                ast::TypeRefKind::Optional(inner) => {
                    push(budget, &mut pending, &mut capacity, *inner)?
                }
                ast::TypeRefKind::Fn { params, ret, .. } => {
                    if let Some(ret) = ret {
                        push(budget, &mut pending, &mut capacity, *ret)?;
                    }
                    for &ty in params {
                        push(budget, &mut pending, &mut capacity, ty)?;
                    }
                }
            }
        }
        budget.poll()?;
        Ok(false)
    }
}

#[derive(Clone, Copy)]
enum PatternRole {
    Let,
    Mark,
    Match,
}

enum Step<'stmt> {
    Expr(ExprId),
    Stmt(&'stmt ast::Stmt),
    Scope,
    ExitScope,
    Bind(PatId, PatternRole),
    MethodArgs(ExprId, &'stmt [ast::Arg]),
    RecordMethod(ExprId, usize),
}

pub(super) fn collect_recovery_marks(
    budget: &dyn Budget,
    ast: &ast::Module,
    expr: ExprId,
    holes: &mut Vec<ExprId>,
    hole_capacity: &mut u64,
    missing: &mut bool,
) -> CheckResult<()> {
    let mut pending = Vec::new();
    let mut capacity = 0;
    push(budget, &mut pending, &mut capacity, expr)?;
    while !pending.is_empty() {
        budget.work(1)?;
        let expr = pending.pop().expect("a pending inference step");
        match &ast.expr(expr).kind {
            ExprKind::Hole => push(budget, holes, hole_capacity, expr)?,
            ExprKind::Missing(children) => {
                *missing = true;
                for &child in children.iter().rev() {
                    budget.work(1)?;
                    push(budget, &mut pending, &mut capacity, child)?;
                }
            }
            _ => {
                if let ExprKind::Block(block) = &ast.expr(expr).kind {
                    for stmt in &block.stmts {
                        budget.work(1)?;
                        if matches!(stmt.kind, ast::StmtKind::RejectedFunction(_)) {
                            *missing = true;
                        }
                    }
                }
                for child in ast.expression_children_in(budget, expr)?.into_iter().rev() {
                    push(budget, &mut pending, &mut capacity, child)?;
                }
            }
        }
    }
    budget.poll()
}

fn push<T>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> CheckResult<()> {
    budget.work(1)?;
    budget.nodes(1)?;
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    reserve_vec(budget, values, capacity, required)?;
    values.push(value);
    Ok(())
}

fn mark(budget: &dyn Budget, count: &mut usize, missing: bool) -> CheckResult<()> {
    *count = count
        .checked_add(usize::from(missing))
        .ok_or_else(|| budget.overflow_error())?;
    Ok(())
}

#[cfg(test)]
mod tests;
