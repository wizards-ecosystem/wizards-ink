use crate::ast::{self, ExprKind};
use crate::check::transaction::TransferredVec;
use crate::check::transaction::retire::{self, Transferred};
use crate::check::{ModuleTables, StorageRoot};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{copy_text, reserve_next, reserve_vec, text_eq};
use crate::diagnostics::{Diagnostic, Severity};
use wizir::ids::ExprId;
use wizir::span::Span;

use super::CheckResult;

#[derive(Clone, PartialEq, Eq, Debug)]
enum Seg {
    Field(String),
    Index,
}

#[derive(Clone, Debug)]
pub(super) struct AccessPath {
    storage: StorageRoot,
    name: String,
    segments: Vec<Seg>,
}

enum Access {
    Expr(ExprId),
    Path(ExprId),
    Copied(ExprId),
}

pub(super) struct Exclusivity<'budget> {
    budget: &'budget dyn Budget,
    ast: &'budget ast::Module,
    tables: &'budget ModuleTables,
}

impl<'budget> Exclusivity<'budget> {
    pub(super) fn new(
        budget: &'budget dyn Budget,
        ast: &'budget ast::Module,
        tables: &'budget ModuleTables,
    ) -> Self {
        Self {
            budget,
            ast,
            tables,
        }
    }

    pub(super) fn path(&self, mut expr: ExprId) -> CheckResult<Option<AccessPath>> {
        let mut segments = Vec::new();
        let mut capacity = 0;
        loop {
            self.budget.work(1)?;
            match &self.ast.expr(expr).kind {
                ExprKind::Name(name) => {
                    self.budget.work(
                        u64::try_from(segments.len()).map_err(|_| self.budget.overflow_error())?,
                    )?;
                    segments.reverse();
                    self.budget.lookup(4)?;
                    let Some(storage) = self.tables.storage_roots.get(&expr).copied() else {
                        return Ok(None);
                    };
                    self.budget.nodes(1)?;
                    let path = AccessPath {
                        storage,
                        name: copy_text(self.budget, name)?,
                        segments,
                    };
                    self.budget.poll()?;
                    return Ok(Some(path));
                }
                ExprKind::Field { base, name, .. } => {
                    self.budget.nodes(1)?;
                    let segment = Seg::Field(copy_text(self.budget, &name.text)?);
                    self.push(&mut segments, &mut capacity, segment)?;
                    expr = *base;
                }
                ExprKind::Index { base, .. } => {
                    self.budget.nodes(1)?;
                    self.push(&mut segments, &mut capacity, Seg::Index)?;
                    expr = *base;
                }
                _ => return Ok(None),
            }
        }
    }

    pub(super) fn call(
        &self,
        args: &[ast::Arg],
        receiver: Option<ExprId>,
        span: Span,
    ) -> CheckResult<Transferred<Vec<Diagnostic>>> {
        let mut taken = Vec::new();
        let mut taken_capacity = 0;
        if let Some(receiver) = receiver {
            self.take_path(receiver, &mut taken, &mut taken_capacity)?;
        }
        for arg in args {
            self.budget.work(1)?;
            if arg.by_ref {
                self.take_path(arg.value, &mut taken, &mut taken_capacity)?;
            }
        }
        let mut held = Vec::new();
        reserve_vec(self.budget, &mut held, &mut 0, taken.len())?;
        for path in &taken {
            self.budget.work(1)?;
            held.push(path);
        }
        let mut reports = TransferredVec::new(self.budget)?;
        for (index, left) in held.iter().enumerate() {
            self.budget.work(1)?;
            for right in &held[index + 1..] {
                self.budget.work(1)?;
                if left.storage == right.storage
                    && !disjoint(self.budget, &left.segments, &right.segments)?
                {
                    let diagnostic = retire::diagnostic(
                        self.budget,
                        Severity::Error,
                        "exclusivity",
                        span,
                        format_args!(
                            "`{}` is passed inout twice with overlapping paths: two inout paths must be statically disjoint fields",
                            left.name
                        ),
                    )?;
                    reports.push(self.budget, diagnostic)?;
                }
            }
        }
        if held.is_empty() {
            return Ok(reports.finish());
        }
        for arg in args {
            self.budget.work(1)?;
            if !arg.by_ref {
                for closure in self.closures(arg.value)? {
                    let diagnostics = self.reads(closure, &held, span)?;
                    reports.extend(self.budget, diagnostics)?;
                }
            }
        }
        self.budget.poll()?;
        Ok(reports.finish())
    }

    fn push<T>(&self, values: &mut Vec<T>, capacity: &mut u64, value: T) -> CheckResult<()> {
        self.budget.work(1)?;
        reserve_next(self.budget, values, capacity)?;
        values.push(value);
        Ok(())
    }

    fn take_path(
        &self,
        place: ExprId,
        taken: &mut Vec<AccessPath>,
        capacity: &mut u64,
    ) -> CheckResult<()> {
        if let Some(path) = self.path(place)? {
            self.budget.nodes(1)?;
            self.push(taken, capacity, path)?;
        }
        Ok(())
    }

    /// Closures written in an ordinary argument, the only argument code that runs after exclusive access begins.
    fn closures(&self, expr: ExprId) -> CheckResult<Vec<ExprId>> {
        let mut found = Vec::new();
        let mut found_capacity = 0;
        let mut pending = Vec::new();
        let mut capacity = 0;
        self.budget.nodes(1)?;
        self.push(&mut pending, &mut capacity, expr)?;
        while let Some(expr) = pending.pop() {
            self.budget.work(1)?;
            if matches!(self.ast.expr(expr).kind, ExprKind::Closure { .. }) {
                self.budget.nodes(1)?;
                self.push(&mut found, &mut found_capacity, expr)?;
                continue;
            }
            for child in self
                .ast
                .expression_children_in(self.budget, expr)?
                .into_iter()
                .rev()
            {
                self.budget.nodes(1)?;
                self.push(&mut pending, &mut capacity, child)?;
            }
        }
        self.budget.poll()?;
        Ok(found)
    }

    fn reads(
        &self,
        expr: ExprId,
        held: &[&AccessPath],
        span: Span,
    ) -> CheckResult<Transferred<Vec<Diagnostic>>> {
        let mut hits: Vec<(StorageRoot, String, bool)> = Vec::new();
        let mut capacity = 0;
        self.accesses(expr, &mut |root, segments, copied| {
            let mut matching = None;
            for taken in held {
                self.budget.work(1)?;
                if taken.storage == root && !disjoint(self.budget, &taken.segments, segments)? {
                    matching = Some(taken);
                    break;
                }
            }
            if let Some(taken) = matching {
                for (seen, ..) in &hits {
                    self.budget.work(1)?;
                    if *seen == root {
                        return Ok(());
                    }
                }
                self.budget.nodes(1)?;
                let name = copy_text(self.budget, &taken.name)?;
                self.push(&mut hits, &mut capacity, (root, name, copied))?;
            }
            Ok(())
        })?;
        let mut reports = TransferredVec::new(self.budget)?;
        for (_, name, copied) in hits {
            self.budget.work(1)?;
            let verb = if copied { "copy" } else { "access" };
            let mut diagnostic = retire::diagnostic(
                self.budget,
                Severity::Error,
                "exclusivity",
                span,
                format_args!(
                    "`{name}` is passed inout in this call, so a closure in its arguments cannot {verb} it"
                ),
            )?;
            if copied {
                retire::push_lone_fixit(
                    self.budget,
                    &mut diagnostic,
                    format_args!(
                        "a closure that is kept copies the whole of `{name}`: bind the part it reads before the call, and use that binding in the closure"
                    ),
                )?;
            }
            reports.push(self.budget, diagnostic)?;
        }
        self.budget.poll()?;
        Ok(reports.finish())
    }

    fn accesses(
        &self,
        expr: ExprId,
        visit: &mut impl FnMut(StorageRoot, &[Seg], bool) -> CheckResult<()>,
    ) -> CheckResult<()> {
        let runs_during_call = !self.escapes(expr)?;
        let mut pending = Vec::new();
        let mut capacity = 0;
        self.step(&mut pending, &mut capacity, Access::Expr(expr))?;
        while let Some(step) = pending.pop() {
            self.budget.work(1)?;
            let expr = match step {
                Access::Copied(expr) => {
                    self.budget.lookup(4)?;
                    if let Some(root) = self.tables.storage_roots.get(&expr) {
                        visit(*root, &[], true)?;
                    }
                    self.children(expr, Access::Copied, &mut pending, &mut capacity)?;
                    continue;
                }
                Access::Expr(expr) => expr,
                Access::Path(expr) => {
                    match &self.ast.expr(expr).kind {
                        ExprKind::Field { base, .. } => {
                            self.step(&mut pending, &mut capacity, Access::Path(*base))?;
                        }
                        ExprKind::Index { base, index } => {
                            self.step(&mut pending, &mut capacity, Access::Expr(*index))?;
                            self.step(&mut pending, &mut capacity, Access::Path(*base))?;
                        }
                        _ => {}
                    }
                    continue;
                }
            };
            match &self.ast.expr(expr).kind {
                ExprKind::Closure { .. } if runs_during_call && self.escapes(expr)? => {
                    self.children(expr, Access::Copied, &mut pending, &mut capacity)?;
                }
                ExprKind::Name(_) => {
                    self.budget.lookup(4)?;
                    if let Some(root) = self.tables.storage_roots.get(&expr) {
                        visit(*root, &[], false)?;
                    }
                }
                ExprKind::Field { .. } | ExprKind::Index { .. } => {
                    if let Some(path) = self.path(expr)? {
                        visit(path.storage, &path.segments, false)?;
                        self.step(&mut pending, &mut capacity, Access::Path(expr))?;
                    } else {
                        self.children(expr, Access::Expr, &mut pending, &mut capacity)?;
                    }
                }
                _ => self.children(expr, Access::Expr, &mut pending, &mut capacity)?,
            }
        }
        self.budget.poll()
    }

    fn step(&self, pending: &mut Vec<Access>, capacity: &mut u64, step: Access) -> CheckResult<()> {
        self.budget.nodes(1)?;
        self.push(pending, capacity, step)
    }

    fn escapes(&self, closure: ExprId) -> CheckResult<bool> {
        self.budget.lookup(4)?;
        let made = self.tables.closures.get(&closure);
        Ok(made.is_some_and(|made| made.escaping))
    }

    fn children(
        &self,
        expr: ExprId,
        step: impl Fn(ExprId) -> Access,
        pending: &mut Vec<Access>,
        capacity: &mut u64,
    ) -> CheckResult<()> {
        for child in self
            .ast
            .expression_children_in(self.budget, expr)?
            .into_iter()
            .rev()
        {
            self.step(pending, capacity, step(child))?;
        }
        Ok(())
    }
}

fn disjoint(budget: &dyn Budget, left: &[Seg], right: &[Seg]) -> CheckResult<bool> {
    for (left, right) in left.iter().zip(right) {
        budget.work(1)?;
        let (Seg::Field(left), Seg::Field(right)) = (left, right) else {
            break;
        };
        if !text_eq(budget, left, right)? {
            return Ok(true);
        }
    }
    budget.poll()?;
    Ok(false)
}
