use super::driver::Traversal;
use super::*;

struct Call {
    expr: ExprId,
    callee: Option<ExprId>,
    receiver: Option<ExprId>,
    args: Vec<ast::Arg>,
    optional: bool,
    receiver_value: Option<ChannelValue>,
    arg_values: Vec<ChannelValue>,
}

impl Checker<'_> {
    pub(super) fn enter_call(
        &mut self,
        expr: ExprId,
        callee: Option<ExprId>,
        receiver: Option<ExprId>,
        args: Vec<ast::Arg>,
        optional: bool,
        work: &mut Traversal,
    ) {
        let mut call = Call {
            expr,
            callee,
            receiver,
            args,
            optional,
            receiver_value: None,
            arg_values: Vec::new(),
        };
        if let Some(receiver) = receiver {
            work.defer(move |checker, work| {
                let mut value = std::mem::take(&mut work.value);
                if optional {
                    value = value
                        .projected(&checker.option_variant("Some"))
                        .projected(&Projection::Field(0));
                }
                call.receiver_value = Some(value);
                checker.next_call_arg(call, work);
            });
            work.expr(receiver);
        } else {
            self.next_call_arg(call, work);
        }
    }

    fn next_call_arg(&mut self, mut call: Call, work: &mut Traversal) {
        if let Some(arg) = call.args.get(call.arg_values.len()) {
            let expr = arg.value;
            work.defer(move |checker, work| {
                call.arg_values.push(std::mem::take(&mut work.value));
                checker.next_call_arg(call, work);
            });
            work.expr(expr);
        } else {
            self.resolve_call(call, work);
        }
    }

    fn resolve_call(&mut self, call: Call, work: &mut Traversal) {
        let Call {
            expr,
            callee,
            receiver,
            args,
            optional,
            receiver_value,
            arg_values,
        } = call;
        let module = work.module;
        let receiver_callable = receiver.map(|value| self.callable_value(module, value, &work.env));
        let arg_callables: Vec<_> = args
            .iter()
            .map(|arg| self.callable_value(module, arg.value, &work.env))
            .collect();
        let resolved = self.tables(module).call_res.get(&expr).cloned();
        let actuals: Vec<_> = resolved
            .as_ref()
            .map(|call| {
                call.args
                    .iter()
                    .map(|source| match source {
                        ArgSource::Receiver => receiver_value.clone().unwrap_or_default(),
                        ArgSource::Given(index) => {
                            arg_values.get(*index as usize).cloned().unwrap_or_default()
                        }
                        ArgSource::Default(_) => ChannelValue::default(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let callable_actuals: Vec<_> = resolved
            .as_ref()
            .map(|call| {
                call.args
                    .iter()
                    .map(|source| match source {
                        ArgSource::Receiver => receiver_callable.clone().unwrap_or_default(),
                        ArgSource::Given(index) => arg_callables
                            .get(*index as usize)
                            .cloned()
                            .unwrap_or_default(),
                        ArgSource::Default(_) => CallableValue {
                            targets: Vec::new(),
                            unknown: true,
                        },
                    })
                    .collect()
            })
            .unwrap_or_default();
        let outer_type_args = work
            .state
            .type_args
            .last()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let type_args = self
            .tables(module)
            .call_type_args
            .get(&expr)
            .into_iter()
            .flatten()
            .map(|ty| ty.instantiate(outer_type_args))
            .collect::<Vec<_>>();
        if callable_actuals
            .iter()
            .any(|callable| callable.unknown || !callable.targets.is_empty())
        {
            work.state.suspensions += 1;
        }
        if optional {
            work.defer(|checker, work| {
                work.value = std::mem::take(&mut work.value)
                    .prefixed(Projection::Field(0))
                    .prefixed(checker.option_variant("Some"));
            });
        }
        match resolved.as_ref().map(|call| call.target) {
            Some(CallTarget::Builtin(id)) => {
                let kind = self.world.builtin(id).kind;
                let actual_keys = resolved
                    .as_ref()
                    .map(|call| {
                        call.args
                            .iter()
                            .map(|source| {
                                self.arg_expr(*source, receiver, &args)
                                    .map(|expr| self.index_key(module, expr))
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let mutation_actuals = actuals.clone();
                work.defer(move |checker, work| {
                    if let Some(call) = &resolved {
                        checker.apply_builtin_mutation(
                            module,
                            kind,
                            call,
                            receiver,
                            &args,
                            &mutation_actuals,
                            &mut work.env,
                        );
                    }
                });
                self.enter_builtin(expr, id, actuals, actual_keys, type_args, work);
            }
            Some(CallTarget::Fn(id)) => {
                let found = &self.effects.fns[id.0 as usize];
                if found.unknown
                    || found
                        .facets
                        .contains(&crate::check::effect_check::BehaviorFacet::Suspend)
                    || found
                        .facets
                        .contains(&crate::check::effect_check::BehaviorFacet::Terminate)
                {
                    work.state.suspensions += 1;
                }
                if work.state.discover_scopes
                    && work.state.call_context.is_empty()
                    && self.reaches_scope[id.0 as usize]
                {
                    self.check_channel_aliasing(module, expr, id, &actuals);
                }
                let mutates_channels = self
                    .world
                    .fn_info(id)
                    .params
                    .iter()
                    .any(|param| param.inout && self.ty_may_hold_channel(&param.ty));
                if work.state.facts.is_some()
                    || self.expr_may_hold_channel(module, expr)
                    || mutates_channels
                {
                    work.defer(move |checker, work| {
                        if let Some(call) = &resolved {
                            checker.apply_named_mutations(
                                module,
                                id,
                                call,
                                receiver,
                                &args,
                                &work.actuals,
                                &mut work.env,
                            );
                        }
                    });
                    self.enter_named(
                        id,
                        actuals,
                        callable_actuals,
                        type_args,
                        Site::new(module, self.ast(module).expr(expr).span),
                        work,
                    );
                } else {
                    work.value = ChannelValue::default();
                }
            }
            Some(CallTarget::Value) => {
                work.state.suspensions += 1;
                let callable = callee
                    .map(|callee| self.callable_value(module, callee, &work.env))
                    .unwrap_or_else(|| CallableValue {
                        targets: Vec::new(),
                        unknown: true,
                    });
                self.enter_callable(expr, callable, actuals, callable_actuals, work);
            }
            None => {
                work.state.suspensions += 1;
                if let Some(facts) = work.state.facts.as_mut() {
                    facts
                        .unknown_calls
                        .insert(Site::new(module, self.ast(module).expr(expr).span));
                }
                work.defer(move |checker, work| {
                    work.value = checker.channel_result_or_default(module, expr)
                });
                if let Some(callee) = callee {
                    work.expr(callee);
                }
            }
            Some(CallTarget::StructCtor(_) | CallTarget::Variant(_, _)) => {
                let mut value = ChannelValue::default();
                for (index, actual) in actuals.into_iter().enumerate() {
                    value.merge(&actual.prefixed(Projection::Field(index as u32)));
                }
                if let Some(CallTarget::Variant(_, variant)) =
                    resolved.as_ref().map(|call| call.target)
                {
                    value = value.prefixed(Projection::Variant(variant));
                }
                work.value = value;
            }
        }
    }

    pub(super) fn enter_named(
        &mut self,
        id: FnId,
        actuals: Vec<ChannelValue>,
        callable_actuals: Vec<CallableValue>,
        type_args: Vec<Ty>,
        call_site: Site,
        work: &mut Traversal,
    ) {
        let info = self.world.fn_info(id);
        if !work.state.active_calls.insert(id) {
            work.actuals = actuals
                .into_iter()
                .enumerate()
                .map(|(index, actual)| {
                    if info
                        .params
                        .get(index)
                        .is_some_and(|param| param.inout && self.ty_may_hold_channel(&param.ty))
                    {
                        ChannelValue::unknown()
                    } else {
                        actual
                    }
                })
                .collect();
            work.value = ChannelValue::unknown();
            return;
        }
        let mut post_actuals = actuals.clone();
        let mut env = Env::default();
        for (index, param) in info.params.iter().enumerate() {
            self.bind_pattern(
                info.module,
                param.pattern,
                actuals
                    .get(index)
                    .cloned()
                    .unwrap_or_else(ChannelValue::unknown),
                &mut env,
                work.state.suspensions,
            );
            if matches!(param.ty, Ty::Fn(..)) {
                self.bind_callable_pattern(
                    info.module,
                    param.pattern,
                    callable_actuals
                        .get(index)
                        .cloned()
                        .unwrap_or_else(|| CallableValue {
                            targets: Vec::new(),
                            unknown: true,
                        }),
                    &mut env,
                );
            }
        }
        work.state.returns.push(ChannelValue::default());
        work.state.type_args.push(type_args);
        work.state.call_context.push(call_site);
        let discover = std::mem::replace(&mut work.state.discover_scopes, false);
        let caller = work.enter(info.module, work.owner, env);
        work.defer(move |checker, work| {
            work.state.discover_scopes = discover;
            work.value
                .merge(&work.state.returns.pop().expect("named return frame"));
            let info = checker.world.fn_info(id);
            for (index, param) in info.params.iter().enumerate() {
                if !param.inout {
                    continue;
                }
                let updated = match checker.tables(info.module).pat_res.get(&param.pattern) {
                    Some(PatRes::Binding(slot)) => work.env.locals.get(slot).cloned(),
                    _ => None,
                }
                .unwrap_or_else(|| {
                    if checker.ty_may_hold_channel(&param.ty) {
                        ChannelValue::unknown()
                    } else {
                        ChannelValue::default()
                    }
                });
                if let Some(actual) = post_actuals.get_mut(index) {
                    *actual = updated;
                }
            }
            work.state.call_context.pop().expect("named call context");
            work.state.type_args.pop().expect("named type arguments");
            work.state.active_calls.remove(&id);
            work.actuals = post_actuals;
            work.restore(caller);
        });
        work.expr(info.body);
    }
}
