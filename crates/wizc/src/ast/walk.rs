use super::*;

impl Stmt {
    pub(crate) fn expression_children(&self) -> Vec<ExprId> {
        use super::{LoopKind as L, StmtKind as S};
        match &self.kind {
            S::Expr(expr) | S::Let { value: expr, .. } => vec![*expr],
            S::Assert { cond, message } => std::iter::once(*cond).chain(*message).collect(),
            S::Assign { target, value, .. } => vec![*target, *value],
            S::Loop(loop_) => match loop_ {
                L::Iter { iterable, body, .. } => vec![*iterable, *body],
                L::While { condition, body } => vec![*condition, *body],
                L::Infinite { body } => vec![*body],
            },
        }
    }
}

impl Module {
    pub(crate) fn expression_children(&self, expr: ExprId) -> Vec<ExprId> {
        match &self.expr(expr).kind {
            ExprKind::Field { base, .. }
            | ExprKind::Unary { operand: base, .. }
            | ExprKind::Closure { body: base, .. }
            | ExprKind::Scope { body: base, .. }
            | ExprKind::Try(base)
            | ExprKind::Spawn(base) => vec![*base],
            ExprKind::MethodCall { base, args, .. }
            | ExprKind::Call {
                callee: base, args, ..
            } => std::iter::once(*base)
                .chain(args.iter().map(|arg| arg.value))
                .collect(),
            ExprKind::Index {
                base: lhs,
                index: rhs,
            }
            | ExprKind::Range {
                start: lhs,
                end: rhs,
                ..
            }
            | ExprKind::Binary { lhs, rhs, .. } => vec![*lhs, *rhs],
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => [*cond, *then_branch]
                .into_iter()
                .chain(*else_branch)
                .collect(),
            ExprKind::Match { scrutinee, arms } => std::iter::once(*scrutinee)
                .chain(
                    arms.iter()
                        .flat_map(|arm| arm.guard.into_iter().chain(std::iter::once(arm.body))),
                )
                .collect(),
            ExprKind::Block(block) => block
                .stmts
                .iter()
                .flat_map(Stmt::expression_children)
                .chain(block.tail)
                .collect(),
            ExprKind::Str(parts) => parts
                .iter()
                .filter_map(|part| match part {
                    StrPart::Hole { expr, .. } => Some(*expr),
                    StrPart::Text(_) => None,
                })
                .collect(),
            ExprKind::List(items) | ExprKind::Tuple(items) => items.clone(),
            ExprKind::MapLit(entries) => entries
                .iter()
                .flat_map(|(key, value)| [*key, *value])
                .collect(),
            ExprKind::Return(value) => value.iter().copied().collect(),
            ExprKind::Missing
            | ExprKind::Hole
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Name(_) => Vec::new(),
        }
    }
}
