use super::driver::Traversal;
use super::*;

impl Checker<'_> {
    pub(super) fn enter_expr(&mut self, expr: ExprId, work: &mut Traversal) {
        let module = work.module;
        let node = self.ast(module).expr(expr).clone();
        work.finish_expr(expr);
        match node.kind {
            ExprKind::Missing | ExprKind::Hole => work.value = ChannelValue::unknown(),
            ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_) => work.value = ChannelValue::default(),
            ExprKind::Name(_) => work.value = self.name_value(module, expr, &work.env),
            ExprKind::Return(value) => {
                work.defer(|_, work| {
                    if let Some(found) = work.state.returns.last_mut() {
                        found.merge(&work.value);
                    }
                });
                if let Some(value) = value {
                    work.expr(value);
                } else {
                    work.unit();
                }
            }
            ExprKind::Str(parts) => {
                work.unit();
                for part in parts.into_iter().rev() {
                    if let ast::StrPart::Hole { expr, .. } = part {
                        work.expr(expr);
                    }
                }
            }
            ExprKind::Field { base, optional, .. } => {
                work.defer(move |checker, work| {
                    let base = std::mem::take(&mut work.value);
                    work.value = match checker.tables(module).field_res.get(&expr).copied() {
                        Some(field) if optional => base
                            .projected(&checker.option_variant("Some"))
                            .projected(&Projection::Field(0))
                            .projected(&Projection::Field(field))
                            .prefixed(Projection::Field(0))
                            .prefixed(checker.option_variant("Some")),
                        Some(field) => base.projected(&Projection::Field(field)),
                        None => checker.channel_result_or_default(module, expr),
                    };
                });
                work.expr(base);
            }
            ExprKind::Index { base, index } => {
                work.defer(move |_, work| {
                    let base = std::mem::take(&mut work.value);
                    work.defer(move |checker, work| {
                        let element = Projection::Element(checker.index_key(module, index));
                        work.value = match checker.tables(module).index_kind.get(&expr) {
                            Some(IndexKind::ListSlice) => base
                                .projected(&Projection::Element(IndexKey::Any))
                                .prefixed(Projection::Element(IndexKey::Any)),
                            Some(IndexKind::ListIndex | IndexKind::MapKey) => {
                                base.projected(&element)
                            }
                            None => checker.channel_result_or_default(module, expr),
                        };
                    });
                    work.expr(index);
                });
                work.expr(base);
            }
            ExprKind::Range { start, end, .. }
            | ExprKind::Binary {
                lhs: start,
                rhs: end,
                ..
            } => {
                work.unit();
                work.expr(end);
                work.expr(start);
            }
            ExprKind::Unary { operand, .. } => {
                work.unit();
                work.expr(operand);
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                work.defer(move |_, work| {
                    let original = work.env.clone();
                    work.defer(move |_, work| {
                        let value = std::mem::take(&mut work.value);
                        let mut then_env = std::mem::replace(&mut work.env, original);
                        work.defer(move |_, work| {
                            let mut value = value;
                            value.merge(&work.value);
                            then_env.merge(&work.env);
                            work.env = then_env;
                            work.value = value;
                        });
                        if let Some(other) = else_branch {
                            work.expr(other);
                        } else {
                            work.unit();
                        }
                    });
                    work.expr(then_branch);
                });
                work.expr(cond);
            }
            ExprKind::Match { scrutinee, arms } => {
                work.defer(move |checker, work| {
                    let scrutinee = std::mem::take(&mut work.value);
                    let original = work.env.clone();
                    checker.next_match_arm(
                        arms.into_iter(),
                        scrutinee,
                        original.clone(),
                        original,
                        ChannelValue::default(),
                        work,
                    );
                });
                work.expr(scrutinee);
            }
            ExprKind::Block(block) => {
                if let Some(tail) = block.tail {
                    work.expr(tail);
                } else {
                    work.unit();
                }
                for stmt in block.stmts.into_iter().rev() {
                    work.defer(move |checker, work| checker.enter_stmt(stmt, work));
                }
            }
            ExprKind::Closure { params, body, .. } => {
                work.unit();
                if work.state.discover_scopes {
                    let mut env = self.closure_env(module, expr, &work.env);
                    for param in params {
                        let site = Site::new(module, self.ast(module).pat(param.pattern).span);
                        let value = match self.tables(module).pat_tys.get(&param.pattern) {
                            Some(ty) => self.external_value(ty, site),
                            _ => ChannelValue::default(),
                        };
                        self.bind_pattern(
                            module,
                            param.pattern,
                            value,
                            &mut env,
                            work.state.suspensions,
                        );
                    }
                    let caller = work.enter(module, work.owner, env);
                    work.state.returns.push(ChannelValue::default());
                    work.defer(move |_, work| {
                        work.state.returns.pop().expect("closure return frame");
                        work.restore(caller);
                    });
                    work.expr(body);
                }
            }
            ExprKind::Try(inner) => {
                work.defer(|checker, work| {
                    let returned = work
                        .value
                        .projected(&checker.result_variant("Err"))
                        .projected(&Projection::Field(0))
                        .prefixed(Projection::Field(0))
                        .prefixed(checker.result_variant("Err"));
                    if let Some(found) = work.state.returns.last_mut() {
                        found.merge(&returned);
                    }
                    work.value = work
                        .value
                        .projected(&checker.result_variant("Ok"))
                        .projected(&Projection::Field(0));
                });
                work.expr(inner);
            }
            ExprKind::Spawn(thunk) => {
                let ExprKind::Closure { body, .. } = self.ast(module).expr(thunk).kind else {
                    unreachable!("lowering wraps every spawn operand in a closure");
                };
                let site = Site::new(module, node.span);
                let owner = match work.state.loops.last() {
                    Some(of) => Owner::SpawnMany { site, of: *of },
                    None => Owner::Spawn(site),
                };
                let env = self.closure_env(module, thunk, &work.env);
                let caller = work.enter(module, owner, env);
                work.state.returns.push(ChannelValue::default());
                work.defer(move |_, work| {
                    work.value
                        .merge(&work.state.returns.pop().expect("spawn return frame"));
                    work.value = std::mem::take(&mut work.value).prefixed(Projection::TaskResult);
                    work.restore(caller);
                });
                work.expr(body);
            }
            ExprKind::Scope {
                body,
                deterministic,
            } => {
                work.defer(|_, work| work.state.suspensions += 1);
                work.expr(body);
                if deterministic && work.state.discover_scopes {
                    let type_args = work.state.type_args.last().cloned().unwrap_or_default();
                    let state = WalkState::scope(ScopeFacts::new(module, node.span), type_args);
                    let original = std::mem::replace(&mut work.state, state);
                    let caller = work.enter(
                        module,
                        Owner::Scope(Site::new(module, node.span)),
                        work.env.clone(),
                    );
                    work.defer(move |checker, work| {
                        checker.report(work.state.facts.take().expect("scope facts"));
                        work.state = original;
                        work.restore(caller);
                    });
                    work.expr(body);
                }
            }
            ExprKind::List(elems) => self.next_element(
                elems.into_iter().enumerate(),
                false,
                ChannelValue::default(),
                work,
            ),
            ExprKind::Tuple(elems) => self.next_element(
                elems.into_iter().enumerate(),
                true,
                ChannelValue::default(),
                work,
            ),
            ExprKind::MapLit(entries) => self.start_map(entries, node.span, work),
            ExprKind::Call { callee, args, .. } => {
                self.enter_call(expr, Some(callee), None, args, false, work)
            }
            ExprKind::MethodCall {
                base,
                args,
                optional,
                ..
            } => self.enter_call(expr, None, Some(base), args, optional, work),
        }
    }

    fn next_match_arm(
        &mut self,
        mut arms: std::vec::IntoIter<ast::MatchArm>,
        scrutinee: ChannelValue,
        original: Env,
        mut merged: Env,
        mut value: ChannelValue,
        work: &mut Traversal,
    ) {
        let Some(arm) = arms.next() else {
            work.env = merged;
            work.value = value;
            return;
        };
        work.env = original.clone();
        self.bind_pattern(
            work.module,
            arm.pat,
            scrutinee.clone(),
            &mut work.env,
            work.state.suspensions,
        );
        work.defer(move |checker, work| {
            value.merge(&work.value);
            merged.merge(&work.env);
            checker.next_match_arm(arms, scrutinee, original, merged, value, work);
        });
        work.expr(arm.body);
        if let Some(guard) = arm.guard {
            work.expr(guard);
        }
    }

    fn next_element(
        &mut self,
        mut elems: std::iter::Enumerate<std::vec::IntoIter<ExprId>>,
        tuple: bool,
        mut value: ChannelValue,
        work: &mut Traversal,
    ) {
        let Some((index, expr)) = elems.next() else {
            work.value = value;
            return;
        };
        work.defer(move |checker, work| {
            let projection = if tuple {
                Projection::Field(index as u32)
            } else {
                Projection::Element(IndexKey::Int(index as i64))
            };
            value.merge(&std::mem::take(&mut work.value).prefixed(projection));
            checker.next_element(elems, tuple, value, work);
        });
        work.expr(expr);
    }
}
