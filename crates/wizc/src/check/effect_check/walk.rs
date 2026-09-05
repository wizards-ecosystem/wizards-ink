use super::*;

enum Step<'a> {
    Expr(ExprId, Position),
    Stmt(&'a ast::Stmt),
    Abandon(Span),
    Structural(ExprId, Position),
    FnValue(ExprId),
    CallTarget(ExprId, Option<ExprId>, Option<CallTarget>),
    Closure {
        expr: ExprId,
        position: Option<Position>,
        outer: FnEffects,
    },
    Deterministic {
        expr: ExprId,
        outer: FnEffects,
    },
}

impl<'a> Walker<'a> {
    pub(super) fn expr(&mut self, expr: ExprId, position: Position) {
        let mut pending = vec![Step::Expr(expr, position)];
        while let Some(step) = pending.pop() {
            match step {
                Step::Expr(expr, position) => self.schedule_expr(expr, position, &mut pending),
                Step::Stmt(stmt) => self.schedule_stmt(stmt, &mut pending),
                Step::Abandon(span) => self.abandon(span),
                Step::Structural(expr, position) => self.place_structural_fn(expr, position),
                Step::FnValue(expr) => match &self.ast().expr(expr).kind {
                    ExprKind::Closure { body, .. } => {
                        self.schedule_closure(expr, *body, None, &mut pending);
                    }
                    ExprKind::Name(_) => {
                        let found = self.name_effects(expr);
                        self.effects.absorb(&found);
                    }
                    _ if matches!(
                        self.tables.expr_tys.get(&expr),
                        Some(crate::check::types::Ty::Fn(..))
                    ) =>
                    {
                        self.effects.unknown = true
                    }
                    _ => {}
                },
                Step::CallTarget(expr, callee, target) => {
                    self.call_target(expr, callee, target, &mut pending);
                }
                Step::Closure {
                    expr,
                    position,
                    outer,
                } => {
                    self.scopes.pop();
                    let found = std::mem::replace(&mut self.effects, outer);
                    match position {
                        Some(position) => self.place_fn_value(expr, position, found),
                        None => {
                            self.effects.absorb(&found);
                        }
                    }
                }
                Step::Deterministic { expr, outer } => {
                    let found = std::mem::replace(&mut self.effects, outer);
                    self.check_deterministic_scope(expr, &found);
                    self.effects.absorb(&found);
                }
            }
        }
    }

    fn schedule_closure(
        &mut self,
        expr: ExprId,
        body: ExprId,
        position: Option<Position>,
        pending: &mut Vec<Step<'a>>,
    ) {
        let captures = self
            .tables
            .closures
            .get(&expr)
            .map(|info| info.captures.clone())
            .unwrap_or_default();
        let outer = std::mem::take(&mut self.effects);
        self.scopes.push(Scope {
            body: Some(expr),
            captures,
            fn_id: None,
        });
        pending.push(Step::Closure {
            expr,
            position,
            outer,
        });
        pending.push(Step::Expr(body, Position::Value));
    }

    fn schedule_expr(&mut self, expr: ExprId, position: Position, pending: &mut Vec<Step<'a>>) {
        let expression = self.ast().expr(expr);
        pending.push(Step::Abandon(expression.span));
        match &expression.kind {
            ExprKind::Closure { body, .. } => {
                self.schedule_closure(expr, *body, Some(position), pending);
            }
            ExprKind::Name(_) => {
                let found = self.name_effects(expr);
                self.place_fn_value(expr, position, found);
            }
            ExprKind::Call { callee, args, .. } => {
                pending.push(Step::Structural(expr, position));
                self.schedule_call(expr, Some(*callee), args, None, pending);
            }
            ExprKind::MethodCall { base, args, .. } => {
                pending.push(Step::Structural(expr, position));
                self.schedule_call(expr, None, args, Some(*base), pending);
            }
            ExprKind::Field { base, .. } => {
                pending.push(Step::Structural(expr, position));
                pending.push(Step::Expr(*base, Position::Value));
            }
            ExprKind::Index { base, index } => {
                pending.push(Step::Structural(expr, position));
                pending.push(Step::Expr(*index, Position::Value));
                pending.push(Step::Expr(*base, Position::Value));
            }
            ExprKind::Range { start, end, .. } => {
                pending.push(Step::Expr(*end, Position::Value));
                pending.push(Step::Expr(*start, Position::Value));
            }
            ExprKind::Unary { operand, .. } => pending.push(Step::Expr(*operand, Position::Value)),
            ExprKind::Binary { lhs, rhs, .. } => {
                pending.push(Step::Expr(*rhs, Position::Value));
                pending.push(Step::Expr(*lhs, Position::Value));
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                if let Some(other) = else_branch {
                    pending.push(Step::Expr(*other, position));
                }
                pending.push(Step::Expr(*then_branch, position));
                pending.push(Step::Expr(*cond, Position::Value));
            }
            ExprKind::Match { scrutinee, arms } => {
                for arm in arms.iter().rev() {
                    pending.push(Step::Expr(arm.body, position));
                    if let Some(guard) = arm.guard {
                        pending.push(Step::Expr(guard, Position::Value));
                    }
                }
                pending.push(Step::Expr(*scrutinee, Position::Value));
            }
            ExprKind::Block(block) => {
                if let Some(tail) = block.tail {
                    pending.push(Step::Expr(tail, position));
                }
                pending.extend(block.stmts.iter().rev().map(Step::Stmt));
            }
            ExprKind::Hole | ExprKind::Missing => self.effects.unknown = true,
            ExprKind::Break | ExprKind::Continue => {}
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    pending.push(Step::Expr(*value, Position::Value));
                }
            }
            ExprKind::Try(inner) => pending.push(Step::Expr(*inner, position)),
            ExprKind::Spawn(thunk) => {
                let ExprKind::Closure { body, .. } = self.ast().expr(*thunk).kind else {
                    unreachable!("a spawn thunk is a closure")
                };
                self.schedule_closure(*thunk, body, None, pending);
            }
            ExprKind::Scope {
                body,
                deterministic,
            } => {
                if *deterministic {
                    let outer = std::mem::take(&mut self.effects);
                    pending.push(Step::Deterministic { expr, outer });
                }
                pending.push(Step::Expr(*body, Position::Value));
            }
            ExprKind::List(elems) | ExprKind::Tuple(elems) => {
                pending.extend(
                    elems
                        .iter()
                        .rev()
                        .map(|&elem| Step::Expr(elem, Position::Value)),
                );
            }
            ExprKind::MapLit(entries) => {
                for &(key, value) in entries.iter().rev() {
                    pending.push(Step::Expr(value, Position::Value));
                    pending.push(Step::Expr(key, Position::Value));
                }
            }
            ExprKind::Str(parts) => {
                for part in parts.iter().rev() {
                    if let ast::StrPart::Hole { expr, .. } = part {
                        pending.push(Step::Expr(*expr, Position::Value));
                    }
                }
            }
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) => {}
        }
    }

    fn schedule_stmt(&mut self, stmt: &'a ast::Stmt, pending: &mut Vec<Step<'a>>) {
        pending.push(Step::Abandon(stmt.span));
        match &stmt.kind {
            StmtKind::Let { target, value, .. } => {
                let position = match self.tables.pat_res.get(target) {
                    Some(PatRes::Binding(slot)) => Position::Bind(self.scopes.len() - 1, *slot),
                    _ => Position::Value,
                };
                pending.push(Step::Expr(*value, position));
            }
            StmtKind::Assign { target, value, .. } => {
                let slot = match self.tables.name_res.get(target) {
                    Some(NameRes::Local(slot)) => Some((self.scopes.len() - 1, *slot)),
                    Some(NameRes::Capture(index)) => {
                        self.resolve_capture(self.scopes.len() - 1, *index)
                    }
                    _ => None,
                };
                match slot {
                    Some((scope, slot)) => {
                        pending.push(Step::Expr(*value, Position::Bind(scope, slot)))
                    }
                    None => {
                        pending.push(Step::Expr(*value, Position::Value));
                        pending.push(Step::Expr(*target, Position::Value));
                    }
                }
            }
            StmtKind::Expr(expr) => pending.push(Step::Expr(*expr, Position::Value)),
            StmtKind::Loop(kind) => match kind {
                ast::LoopKind::Iter { iterable, body, .. } => {
                    pending.push(Step::Expr(*body, Position::Value));
                    pending.push(Step::Expr(*iterable, Position::Value));
                }
                ast::LoopKind::While { condition, body } => {
                    pending.push(Step::Expr(*body, Position::Value));
                    pending.push(Step::Expr(*condition, Position::Value));
                }
                ast::LoopKind::Infinite { body } => {
                    pending.push(Step::Expr(*body, Position::Value))
                }
            },
            StmtKind::Assert { cond, message } => {
                if let Some(message) = message {
                    pending.push(Step::Expr(*message, Position::Value));
                }
                pending.push(Step::Expr(*cond, Position::Value));
            }
        }
    }

    fn schedule_call(
        &mut self,
        expr: ExprId,
        callee: Option<ExprId>,
        args: &[ast::Arg],
        receiver: Option<ExprId>,
        pending: &mut Vec<Step<'a>>,
    ) {
        let resolved = self.tables.call_res.get(&expr);
        if resolved.is_none() {
            self.effects.unknown = true;
        }
        let poly = match resolved.map(|res| res.target) {
            Some(CallTarget::Fn(id)) => self.analysis.fns[id.0 as usize]
                .params
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        pending.push(Step::CallTarget(
            expr,
            callee,
            resolved.map(|res| res.target),
        ));
        if let Some(res) = resolved {
            for &param in poly.iter().rev() {
                if let Some(crate::check::ArgSource::Default(default)) =
                    res.args.get(param as usize)
                {
                    pending.push(Step::FnValue(*default));
                }
            }
        }
        let poly_args = resolved
            .into_iter()
            .flat_map(|res| {
                poly.iter()
                    .filter_map(|param| match res.args.get(*param as usize) {
                        Some(crate::check::ArgSource::Given(index)) => Some(*index as usize),
                        _ => None,
                    })
            })
            .collect::<Vec<_>>();
        for (index, arg) in args.iter().enumerate().rev() {
            let position = if poly_args.contains(&index) {
                Position::PolyArg
            } else {
                Position::Value
            };
            pending.push(Step::Expr(arg.value, position));
        }
        if let Some(base) = receiver {
            let is_poly = resolved.is_some_and(|res| {
                poly.iter().any(|param| {
                    matches!(
                        res.args.get(*param as usize),
                        Some(crate::check::ArgSource::Receiver)
                    )
                })
            });
            let position = if is_poly {
                Position::PolyArg
            } else {
                Position::Value
            };
            pending.push(Step::Expr(base, position));
        }
    }

    fn call_target(
        &mut self,
        expr: ExprId,
        callee: Option<ExprId>,
        target: Option<CallTarget>,
        pending: &mut Vec<Step<'a>>,
    ) {
        let found = match target {
            Some(CallTarget::Fn(id)) => {
                self.calls.insert(id);
                Some(self.analysis.fns[id.0 as usize].clone())
            }
            Some(CallTarget::Builtin(id)) => {
                Some(self.primitive_summary(self.world.builtin(id).kind))
            }
            Some(CallTarget::Value) | None => {
                if let Some(callee) = callee {
                    pending.push(Step::Expr(callee, Position::Callee));
                } else {
                    self.effects.unknown = true;
                }
                None
            }
            _ => None,
        };
        if let Some(found) = found {
            self.absorb_direct(&found);
            for param in found.cleanup_params {
                if let Some(ty) = self
                    .tables
                    .call_type_args
                    .get(&expr)
                    .and_then(|args| args.get(param as usize))
                {
                    self.absorb_cleanup(ty);
                }
            }
        }
        if !matches!(target, Some(CallTarget::Value) | None)
            && let Some(callee) = callee
            && let ExprKind::Field { base, .. } = self.ast().expr(callee).kind
        {
            pending.push(Step::Expr(base, Position::Value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::CallRes;
    use crate::check::types::BuiltinId;

    fn append(module: &mut ast::Module, kind: ExprKind) -> ExprId {
        let id = ExprId(module.exprs.len() as u32);
        module.exprs.push(ast::Expr {
            kind,
            span: Span::new(0, 0),
        });
        id
    }

    #[test]
    fn nested_closures_and_blocks_keep_effects_on_an_ordinary_stack() {
        std::thread::spawn(|| {
            let world = World::new();
            let print = BuiltinId(
                world
                    .builtins
                    .iter()
                    .position(|builtin| matches!(builtin.kind, world::Builtin::Print))
                    .expect("print builtin") as u32,
            );
            let mut module = ast::Module::default();
            let mut tables = ModuleTables::default();
            let callee = append(&mut module, ExprKind::Name("print".into()));
            let text = append(
                &mut module,
                ExprKind::Str(vec![ast::StrPart::Text("value".into())]),
            );
            let mut expr = append(
                &mut module,
                ExprKind::Call {
                    callee,
                    type_args: Vec::new(),
                    args: vec![ast::Arg {
                        label: None,
                        value: text,
                        is_ref: false,
                    }],
                },
            );
            tables.call_res.insert(
                expr,
                CallRes {
                    target: CallTarget::Builtin(print),
                    args: vec![crate::check::ArgSource::Given(0)],
                },
            );
            for _ in 0..20_000 {
                let body = append(
                    &mut module,
                    ExprKind::Block(ast::Block {
                        stmts: Vec::new(),
                        tail: Some(expr),
                    }),
                );
                let closure = append(
                    &mut module,
                    ExprKind::Closure {
                        params: Vec::new(),
                        ret: None,
                        body,
                    },
                );
                expr = append(&mut module, ExprKind::Spawn(closure));
            }
            let analysis = EffectAnalysis {
                fns: Vec::new(),
                tests: Vec::new(),
            };
            let mut walker = Walker::new(&world, &module, &analysis, &tables, SlotEffects::new());
            walker.enter_test();
            walker.expr(expr, Position::Value);
            assert_eq!(walker.scopes.len(), 1);
            assert!(walker.diagnostics.is_empty());
            assert!(!walker.effects.unknown);
            assert_eq!(
                walker.effects.ground,
                EffectSet::of([world.effects.lookup("io").unwrap()])
            );
        })
        .join()
        .expect("effect traversal fits the ordinary thread stack");
    }

    #[test]
    fn a_closure_summary_returns_to_its_binding_before_a_later_call() {
        let world = World::new();
        let print = BuiltinId(
            world
                .builtins
                .iter()
                .position(|builtin| matches!(builtin.kind, world::Builtin::Print))
                .expect("print builtin") as u32,
        );
        let mut module = ast::Module::default();
        let mut tables = ModuleTables::default();
        let print_name = append(&mut module, ExprKind::Name("print".into()));
        tables.name_res.insert(print_name, NameRes::Builtin(print));
        let body = append(
            &mut module,
            ExprKind::Call {
                callee: print_name,
                type_args: Vec::new(),
                args: Vec::new(),
            },
        );
        tables.call_res.insert(
            body,
            CallRes {
                target: CallTarget::Builtin(print),
                args: Vec::new(),
            },
        );
        let closure = append(
            &mut module,
            ExprKind::Closure {
                params: Vec::new(),
                ret: None,
                body,
            },
        );
        let stored = append(&mut module, ExprKind::Name("stored".into()));
        tables.name_res.insert(stored, NameRes::Local(7));
        let call = append(
            &mut module,
            ExprKind::Call {
                callee: stored,
                type_args: Vec::new(),
                args: Vec::new(),
            },
        );
        tables.call_res.insert(
            call,
            CallRes {
                target: CallTarget::Value,
                args: Vec::new(),
            },
        );
        let analysis = EffectAnalysis {
            fns: Vec::new(),
            tests: Vec::new(),
        };
        let mut walker = Walker::new(&world, &module, &analysis, &tables, SlotEffects::new());
        walker.enter_test();
        walker.expr(closure, Position::Bind(0, 7));
        let io = EffectSet::of([world.effects.lookup("io").unwrap()]);
        assert!(walker.effects.is_empty());
        assert_eq!(walker.slots[&(None, 7)].ground, io);
        walker.expr(call, Position::Value);
        assert_eq!(walker.scopes.len(), 1);
        assert_eq!(walker.effects.ground, io);
        assert!(!walker.effects.unknown);
        assert!(walker.diagnostics.is_empty());
    }
}
