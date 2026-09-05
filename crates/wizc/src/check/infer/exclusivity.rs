use crate::ast::{self, ExprId, ExprKind};
use crate::check::{ModuleTables, StorageRoot};
use crate::diagnostics::Diagnostic;
use crate::span::Span;

#[cfg(test)]
mod tests;

#[derive(PartialEq, Clone, Debug)]
pub enum Seg {
    Field(String),
    Index,
}

#[derive(Clone, Debug)]
pub(super) struct AccessPath {
    storage: StorageRoot,
    name: String,
    segs: Vec<Seg>,
}

enum Context {
    Call,
    Loop,
}

enum Access {
    Expr(ExprId),
    Path(ExprId),
}

pub(super) struct Exclusivity<'a> {
    ast: &'a ast::Module,
    tables: &'a ModuleTables,
}

impl<'a> Exclusivity<'a> {
    pub(super) fn new(ast: &'a ast::Module, tables: &'a ModuleTables) -> Self {
        Self { ast, tables }
    }

    pub(super) fn path(&self, mut expr: ExprId) -> Option<AccessPath> {
        let mut segs = Vec::new();
        loop {
            match &self.ast.expr(expr).kind {
                ExprKind::Name(name) => {
                    segs.reverse();
                    return Some(AccessPath {
                        storage: *self.tables.storage_roots.get(&expr)?,
                        name: name.clone(),
                        segs,
                    });
                }
                ExprKind::Field { base, name, .. } => {
                    segs.push(Seg::Field(name.text.clone()));
                    expr = *base;
                }
                ExprKind::Index { base, .. } => {
                    segs.push(Seg::Index);
                    expr = *base;
                }
                _ => return None,
            }
        }
    }

    pub(super) fn call(
        &self,
        args: &[ast::Arg],
        receiver: Option<ExprId>,
        span: Span,
    ) -> Vec<Diagnostic> {
        let taken: Vec<_> = receiver
            .into_iter()
            .chain(args.iter().filter(|arg| arg.is_ref).map(|arg| arg.value))
            .filter_map(|place| self.path(place).map(|path| (place, path)))
            .collect();
        let held: Vec<_> = taken.iter().map(|(_, path)| path).collect();
        let mut diagnostics = Vec::new();
        for (i, left) in held.iter().enumerate() {
            for right in &held[i + 1..] {
                if left.storage == right.storage && !disjoint(&left.segs, &right.segs) {
                    diagnostics.push(Diagnostic::error(
                        "exclusivity",
                        span,
                        format!(
                            "`{}` is passed inout twice with overlapping paths — \
                             two inout paths must be statically disjoint fields",
                            left.name
                        ),
                    ));
                }
            }
        }
        if held.is_empty() {
            return diagnostics;
        }
        for arg in args.iter().filter(|arg| !arg.is_ref) {
            diagnostics.extend(self.reads(arg.value, &held, None, span, Context::Call));
        }
        for (place, own) in &taken {
            diagnostics.extend(self.reads(*place, &held, Some(own), span, Context::Call));
        }
        diagnostics
    }

    pub(super) fn iteration(&self, body: ExprId, held: &AccessPath) -> Vec<Diagnostic> {
        self.reads(body, &[held], None, self.ast.expr(body).span, Context::Loop)
    }

    fn reads(
        &self,
        expr: ExprId,
        held: &[&AccessPath],
        own: Option<&AccessPath>,
        span: Span,
        context: Context,
    ) -> Vec<Diagnostic> {
        let mut hits: Vec<(StorageRoot, String)> = Vec::new();
        self.accesses(expr, &mut |root, _name, segs| {
            if let Some(taken) = held
                .iter()
                .filter(|taken| {
                    !own.is_some_and(|mine| {
                        mine.storage == taken.storage && mine.segs == taken.segs
                    })
                })
                .find(|taken| taken.storage == root && !disjoint(&taken.segs, segs))
                && !hits.iter().any(|(seen, _)| *seen == root)
            {
                hits.push((root, taken.name.clone()));
            }
        });
        hits.into_iter()
            .map(|(_, name)| {
                let message = match context {
                    Context::Call => {
                        format!("`{name}` is passed inout in this call, so it cannot also be read here")
                    }
                    Context::Loop => format!(
                        "`{name}` is held for mutating iteration, so its collection cannot be accessed inside the loop body"
                    ),
                };
                Diagnostic::error("exclusivity", span, message)
            })
            .collect()
    }

    fn accesses(&self, expr: ExprId, f: &mut impl FnMut(StorageRoot, &str, &[Seg])) {
        let mut pending = vec![Access::Expr(expr)];
        while let Some(step) = pending.pop() {
            let expr = match step {
                Access::Expr(expr) => expr,
                Access::Path(expr) => {
                    match &self.ast.expr(expr).kind {
                        ExprKind::Field { base, .. } => pending.push(Access::Path(*base)),
                        ExprKind::Index { base, index } => {
                            pending.push(Access::Expr(*index));
                            pending.push(Access::Path(*base));
                        }
                        _ => {}
                    }
                    continue;
                }
            };
            match &self.ast.expr(expr).kind {
                ExprKind::Name(name) => {
                    if let Some(root) = self.tables.storage_roots.get(&expr) {
                        f(*root, name, &[]);
                    }
                }
                ExprKind::Field { .. } | ExprKind::Index { .. } => {
                    if let Some(path) = self.path(expr) {
                        f(path.storage, &path.name, &path.segs);
                        pending.push(Access::Path(expr));
                    } else {
                        self.children(expr, &mut pending);
                    }
                }
                _ => self.children(expr, &mut pending),
            }
        }
    }

    fn children(&self, expr: ExprId, pending: &mut Vec<Access>) {
        pending.extend(
            self.ast
                .expression_children(expr)
                .into_iter()
                .rev()
                .map(Access::Expr),
        );
    }
}

fn disjoint(a: &[Seg], b: &[Seg]) -> bool {
    a.iter()
        .zip(b)
        .any(|(a, b)| matches!((a, b), (Seg::Field(x), Seg::Field(y)) if x != y))
}
