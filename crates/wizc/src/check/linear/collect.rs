use super::*;

pub(super) fn allocate_body_temps(
    ast: &ast::Module,
    tables: &mut ModuleTables,
    info_key: ExprId,
    body: ExprId,
) {
    let mut bodies = vec![(info_key, body)];
    while let Some((info_key, body)) = bodies.pop() {
        let expressions = body_expressions(ast, body);
        for &expr in &expressions {
            let Some(ty) = tables.linear_exprs.get(&expr).cloned() else {
                continue;
            };
            if tables.linear_temps.contains_key(&expr) {
                continue;
            }
            let info = tables
                .bodies
                .get_mut(&info_key)
                .expect("the checker records every body before linear analysis");
            let slot = info.slots;
            info.slots += 1;
            info.slot_tys.push(ty);
            tables.linear_temps.insert(expr, slot);
        }
        bodies.extend(
            expressions
                .into_iter()
                .rev()
                .filter_map(|expr| match ast.expr(expr).kind {
                    ExprKind::Closure { body, .. } => Some((expr, body)),
                    _ => None,
                }),
        );
    }
}

fn body_expressions(ast: &ast::Module, root: ExprId) -> Vec<ExprId> {
    let mut found = Vec::new();
    let mut pending = vec![root];
    let mut children = Vec::new();
    while let Some(expr) = pending.pop() {
        found.push(expr);
        match &ast.expr(expr).kind {
            ExprKind::Missing
            | ExprKind::Hole
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Name(_)
            | ExprKind::Closure { .. } => {}
            ExprKind::Return(value) => children.extend(value),
            ExprKind::Str(parts) => children.extend(parts.iter().filter_map(|part| match part {
                ast::StrPart::Hole { expr, .. } => Some(*expr),
                _ => None,
            })),
            ExprKind::Field { base, .. }
            | ExprKind::Unary { operand: base, .. }
            | ExprKind::Try(base)
            | ExprKind::Spawn(base)
            | ExprKind::Scope { body: base, .. } => children.push(*base),
            ExprKind::MethodCall { base, args, .. }
            | ExprKind::Call {
                callee: base, args, ..
            } => {
                children.push(*base);
                children.extend(args.iter().map(|arg| arg.value));
            }
            ExprKind::Index { base, index }
            | ExprKind::Range {
                start: base,
                end: index,
                ..
            }
            | ExprKind::Binary {
                lhs: base,
                rhs: index,
                ..
            } => children.extend([*base, *index]),
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                children.extend([*cond, *then_branch]);
                children.extend(else_branch);
            }
            ExprKind::Match { scrutinee, arms } => {
                children.push(*scrutinee);
                for arm in arms {
                    children.extend(arm.guard);
                    children.push(arm.body);
                }
            }
            ExprKind::Block(block) => {
                for stmt in &block.stmts {
                    match &stmt.kind {
                        StmtKind::Let { value, .. }
                        | StmtKind::Assign { value, .. }
                        | StmtKind::Expr(value) => children.push(*value),
                        StmtKind::Loop(loop_) => match loop_ {
                            ast::LoopKind::Iter { iterable, body, .. } => {
                                children.extend([*iterable, *body])
                            }
                            ast::LoopKind::While { condition, body } => {
                                children.extend([*condition, *body])
                            }
                            ast::LoopKind::Infinite { body } => children.push(*body),
                        },
                        StmtKind::Assert { cond, message } => {
                            children.push(*cond);
                            children.extend(message);
                        }
                    }
                }
                children.extend(block.tail);
            }
            ExprKind::List(items) | ExprKind::Tuple(items) => children.extend(items),
            ExprKind::MapLit(entries) => {
                children.extend(entries.iter().flat_map(|(key, value)| [*key, *value]))
            }
        }
        pending.extend(children.drain(..).rev());
    }
    found
}

pub(super) fn pattern_nodes(ast: &ast::Module, root: ast::PatId) -> Vec<ast::PatId> {
    let mut found = Vec::new();
    let mut pending = vec![root];
    while let Some(pat) = pending.pop() {
        found.push(pat);
        match &ast.pat(pat).kind {
            ast::PatKind::Tuple(parts) | ast::PatKind::Or(parts) => {
                pending.extend(parts.iter().rev().copied())
            }
            ast::PatKind::Path {
                args: Some(args), ..
            } => pending.extend(args.args.iter().rev().map(|arg| arg.pat)),
            _ => {}
        }
    }
    found
}
