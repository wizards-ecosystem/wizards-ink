mod bindings;

pub(super) use bindings::Bindings;

use std::collections::HashSet;

use crate::ast::{self, ExprId, ExprKind, PatId};
use crate::check::types::ModuleId;
use crate::check::world::World;
use crate::compiler_control::materialize::{Budget, copy_text, reserve_next, reserve_set};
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

    fn input_expr(
        &mut self,
        expr: ExprId,
        bindings: &mut Bindings,
        uses: &mut HashSet<Span>,
        uses_capacity: &mut u64,
    ) -> CheckResult<bool> {
        let ast = self.ast;
        let budget = self.budget;
        let mut frontier = Frontier {
            pending: Vec::new(),
            capacity: 0,
            missing: 0,
        };
        frontier.push(budget, Step::Expr(expr))?;
        while !frontier.pending.is_empty() {
            budget.work(1)?;
            let step = frontier.pending.pop().expect("a pending inference step");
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
                    frontier.mark(budget, self.recovery_pattern_missing(pat)?)?;
                    self.bind_recovery_pattern(pat, role, bindings)?;
                    for child in self.rejected_pattern_inputs(pat)?.into_iter().rev() {
                        frontier.push(budget, Step::Expr(child))?;
                    }
                    continue;
                }
                Step::MethodArgs(expr, args) => {
                    frontier.push(budget, Step::RecordMethod(expr, frontier.missing))?;
                    for arg in args.iter().rev() {
                        frontier.push(budget, Step::Expr(arg.value))?;
                    }
                    continue;
                }
                Step::RecordMethod(expr, before) => {
                    push(
                        budget,
                        &mut self.inputs,
                        &mut self.input_capacity,
                        (expr, frontier.missing > before),
                    )?;
                    continue;
                }
                Step::Stmt(statement) => {
                    self.statement_steps(statement, bindings, &mut frontier)?;
                    continue;
                }
            };
            frontier.mark(budget, ast.cut_short_in(budget, expr)?)?;
            self.expr_steps(expr, bindings, uses, uses_capacity, &mut frontier)?;
        }
        budget.poll()?;
        Ok(frontier.missing != 0)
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

    fn statement_steps<'statement>(
        &self,
        statement: &'statement ast::Stmt,
        bindings: &mut Bindings,
        frontier: &mut Frontier<'statement>,
    ) -> CheckResult<()> {
        let budget = self.budget;
        match &statement.kind {
            ast::StmtKind::RejectedFunction(function) => {
                frontier.mark(budget, true)?;
                let mut declarations = Vec::new();
                push(budget, &mut declarations, &mut 0, function.name.span)?;
                bindings.bind(
                    budget,
                    copy_text(budget, &function.name.text)?,
                    declarations,
                )?;
                bindings.push_scope(budget)?;
                frontier.push(budget, Step::ExitScope)?;
                frontier.push(budget, Step::Expr(function.body))?;
                for param in function.params.iter().rev() {
                    if let Some(default) = param.default {
                        frontier.push(budget, Step::Expr(default))?;
                    }
                    frontier.push(budget, Step::Bind(param.pattern, PatternRole::Let))?;
                }
            }
            ast::StmtKind::Let {
                target, ty, value, ..
            } => {
                if let Some(ty) = ty {
                    frontier.mark(budget, self.recovery_type_missing(*ty)?)?;
                }
                frontier.push(budget, Step::Bind(*target, PatternRole::Let))?;
                frontier.push(budget, Step::Expr(*value))?;
            }
            ast::StmtKind::Loop(ast::LoopKind::Iter {
                pat,
                iterable,
                body,
                ..
            }) => {
                frontier.push(budget, Step::ExitScope)?;
                frontier.push(budget, Step::Expr(*body))?;
                frontier.push(budget, Step::Bind(*pat, PatternRole::Let))?;
                frontier.push(budget, Step::Scope)?;
                frontier.push(budget, Step::Expr(*iterable))?;
            }
            _ => {
                for child in statement.expression_children_in(budget)?.into_iter().rev() {
                    frontier.push(budget, Step::Expr(child))?;
                }
            }
        }

        Ok(())
    }

    fn expr_steps(
        &self,
        expr: ExprId,
        bindings: &mut Bindings,
        uses: &mut HashSet<Span>,
        uses_capacity: &mut u64,
        frontier: &mut Frontier<'budget>,
    ) -> CheckResult<()> {
        let ast = self.ast;
        let budget = self.budget;
        match &ast.expr(expr).kind {
            ExprKind::Missing(children) => {
                frontier.mark(budget, true)?;
                for &child in children.iter().rev() {
                    budget.work(1)?;
                    frontier.push(budget, Step::Expr(child))?;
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
                    frontier.mark(budget, self.recovery_type_missing(ty)?)?;
                }
                frontier.push(budget, Step::MethodArgs(expr, args))?;
                frontier.push(budget, Step::Expr(*base))?;
            }
            ExprKind::Call { type_args, .. } => {
                for &ty in type_args {
                    budget.work(1)?;
                    frontier.mark(budget, self.recovery_type_missing(ty)?)?;
                }
                for child in ast.expression_children_in(budget, expr)?.into_iter().rev() {
                    frontier.push(budget, Step::Expr(child))?;
                }
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => {
                for arm in arms.iter().rev() {
                    budget.work(1)?;
                    frontier.push(budget, Step::ExitScope)?;
                    frontier.push(budget, Step::Expr(arm.body))?;
                    if let Some(guard) = arm.guard {
                        frontier.push(budget, Step::Expr(guard))?;
                    }
                    frontier.push(budget, Step::Bind(arm.pat, PatternRole::Match))?;
                    frontier.push(budget, Step::Scope)?;
                }
                frontier.push(budget, Step::Expr(*scrutinee))?;
            }
            ExprKind::Block(block) => {
                bindings.push_scope(budget)?;
                frontier.push(budget, Step::ExitScope)?;
                if let Some(tail) = block.tail {
                    frontier.push(budget, Step::Expr(tail))?;
                }
                for statement in block.statements.iter().rev() {
                    frontier.push(budget, Step::Stmt(statement))?;
                }
            }
            ExprKind::Closure {
                params,
                return_type,
                body,
            } => {
                if let Some(return_type) = return_type {
                    frontier.mark(budget, self.recovery_type_missing(*return_type)?)?;
                }
                bindings.push_scope(budget)?;
                for param in params {
                    budget.work(1)?;
                    if let Some(ty) = param.ty {
                        frontier.mark(budget, self.recovery_type_missing(ty)?)?;
                    }
                    self.bind_recovery_pattern(param.pattern, PatternRole::Let, bindings)?;
                }
                frontier.push(budget, Step::ExitScope)?;
                frontier.push(budget, Step::Expr(*body))?;
            }
            _ => {
                for child in ast.expression_children_in(budget, expr)?.into_iter().rev() {
                    frontier.push(budget, Step::Expr(child))?;
                }
            }
        }

        Ok(())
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
                ast::TypeRefKind::Fn {
                    params,
                    return_type,
                    ..
                } => {
                    if let Some(return_type) = return_type {
                        push(budget, &mut pending, &mut capacity, *return_type)?;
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

enum Step<'statement> {
    Expr(ExprId),
    Stmt(&'statement ast::Stmt),
    Scope,
    ExitScope,
    Bind(PatId, PatternRole),
    MethodArgs(ExprId, &'statement [ast::Arg]),
    RecordMethod(ExprId, usize),
}

struct Frontier<'statement> {
    pending: Vec<Step<'statement>>,
    capacity: u64,
    missing: usize,
}

impl<'statement> Frontier<'statement> {
    fn push(&mut self, budget: &dyn Budget, step: Step<'statement>) -> CheckResult<()> {
        push(budget, &mut self.pending, &mut self.capacity, step)
    }

    fn mark(&mut self, budget: &dyn Budget, missing: bool) -> CheckResult<()> {
        mark(budget, &mut self.missing, missing)
    }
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
                    for statement in &block.statements {
                        budget.work(1)?;
                        if matches!(statement.kind, ast::StmtKind::RejectedFunction(_)) {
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
    reserve_next(budget, values, capacity)?;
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
