use super::driver::Traversal;
use super::*;

impl Checker<'_> {
    pub(super) fn enter_stmt(&mut self, stmt: ast::Stmt, work: &mut Traversal) {
        let module = work.module;
        work.defer(move |checker, work| checker.enter_cleanup(stmt.span, work));
        match stmt.kind {
            StmtKind::Let { target, value, .. } => {
                work.defer(move |checker, work| {
                    let callable = checker.callable_value(module, value, &work.env);
                    let value = std::mem::take(&mut work.value);
                    checker.bind_pattern(
                        module,
                        target,
                        value,
                        &mut work.env,
                        work.state.suspensions,
                    );
                    checker.bind_callable_pattern(module, target, callable, &mut work.env);
                });
                work.expr(value);
            }
            StmtKind::Assign { target, value, .. } => {
                work.defer(move |checker, work| {
                    let callable = checker.callable_value(module, value, &work.env);
                    let value = std::mem::take(&mut work.value);
                    match checker.tables(module).name_res.get(&target) {
                        Some(NameRes::Local(slot)) => {
                            work.env.locals.insert(*slot, value);
                            if checker.expr_is_callable(module, target) {
                                work.env.callables.insert(*slot, callable);
                            }
                        }
                        Some(NameRes::Capture(index)) => {
                            if let Some(capture) = work.env.captures.get_mut(*index as usize) {
                                *capture = value;
                            }
                            if checker.expr_is_callable(module, target)
                                && let Some(capture) =
                                    work.env.capture_callables.get_mut(*index as usize)
                            {
                                *capture = callable;
                            }
                        }
                        _ => {
                            if checker.assign_place(module, target, value, &mut work.env) {
                                let mut place = target;
                                loop {
                                    match checker.ast(module).expr(place).kind {
                                        ExprKind::Field { base, .. } => place = base,
                                        ExprKind::Index { base, index } => {
                                            work.expr(index);
                                            place = base;
                                        }
                                        _ => break,
                                    }
                                }
                            } else {
                                work.expr(target);
                            }
                        }
                    }
                });
                work.expr(value);
            }
            StmtKind::Expr(expr) => work.expr(expr),
            StmtKind::Loop(kind) => {
                work.state.loops.push(Site::new(module, stmt.span));
                work.defer(|_, work| {
                    work.state.loops.pop();
                });
                match kind {
                    ast::LoopKind::Iter {
                        inout,
                        pat,
                        iterable,
                        body,
                    } => {
                        work.defer(move |checker, work| {
                            let iterable_value = std::mem::take(&mut work.value);
                            let before = work.env.clone();
                            checker.bind_pattern(module, pat, iterable_value.projected(&Projection::Element(IndexKey::Any)), &mut work.env, work.state.suspensions);
                            work.defer(move |checker, work| {
                                if inout {
                                    let Some(PatRes::Binding(binder)) = checker.tables(module).pat_res.get(&pat) else {
                                        unreachable!("a mutating iteration binder survived checking without one slot");
                                    };
                                    let value = work.env.locals.get(binder).cloned().unwrap_or_default();
                                    let mut updated = iterable_value;
                                    updated.replace(&[Projection::Element(IndexKey::Any)], value);
                                    let assigned = checker.assign_place(module, iterable, updated, &mut work.env);
                                    debug_assert!(assigned, "mutating iteration has a checked place");
                                }
                                work.env.merge(&before);
                            });
                            work.expr(body);
                        });
                        work.expr(iterable);
                    }
                    ast::LoopKind::While { condition, body } => {
                        work.defer(move |_, work| {
                            let before = work.env.clone();
                            work.defer(move |_, work| work.env.merge(&before));
                            work.expr(body);
                        });
                        work.expr(condition);
                    }
                    ast::LoopKind::Infinite { body } => work.expr(body),
                }
            }
            StmtKind::Assert { cond, message } => {
                if let Some(message) = message {
                    work.expr(message);
                }
                work.expr(cond);
            }
        }
    }
}
