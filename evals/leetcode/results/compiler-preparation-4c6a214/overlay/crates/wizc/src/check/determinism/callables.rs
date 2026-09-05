use super::driver::Traversal;
use super::*;

struct Targets {
    call: ExprId,
    targets: std::vec::IntoIter<Callable>,
    actuals: Vec<ChannelValue>,
    callable_actuals: Vec<CallableValue>,
    result: ChannelValue,
}

impl Checker<'_> {
    pub(super) fn enter_callable(
        &mut self,
        call: ExprId,
        mut callable: CallableValue,
        actuals: Vec<ChannelValue>,
        callable_actuals: Vec<CallableValue>,
        work: &mut Traversal,
    ) {
        if (callable.unknown || callable.targets.is_empty())
            && let Some(facts) = work.state.facts.as_mut()
        {
            facts.unknown_calls.insert(Site::new(
                work.module,
                self.ast(work.module).expr(call).span,
            ));
        }
        self.next_callable(
            Targets {
                call,
                targets: std::mem::take(&mut callable.targets).into_iter(),
                actuals,
                callable_actuals,
                result: ChannelValue::default(),
            },
            work,
        );
    }

    fn next_callable(&mut self, mut targets: Targets, work: &mut Traversal) {
        let Some(target) = targets.targets.next() else {
            work.value = targets.result;
            return;
        };
        let call = targets.call;
        let module = work.module;
        let site = Site::new(module, self.ast(module).expr(call).span);
        let actuals = targets.actuals.clone();
        let callable_actuals = targets.callable_actuals.clone();
        work.defer(move |checker, work| {
            targets.result.merge(&work.value);
            checker.next_callable(targets, work);
        });
        match target {
            Callable::Named(id) => {
                if work.state.discover_scopes
                    && work.state.call_context.is_empty()
                    && self.reaches_scope[id.0 as usize]
                {
                    self.check_channel_aliasing(module, call, id, &actuals);
                }
                self.enter_named(id, actuals, callable_actuals, Vec::new(), site, work);
            }
            Callable::Builtin(id) => {
                self.enter_builtin(call, id, actuals, Vec::new(), Vec::new(), work)
            }
            Callable::Closure {
                module,
                expr,
                captures,
                capture_callables,
            } => {
                let ExprKind::Closure { params, body, .. } =
                    self.ast(module).expr(expr).kind.clone()
                else {
                    work.value = ChannelValue::default();
                    return;
                };
                let mut env = Env {
                    locals: HashMap::new(),
                    captures,
                    callables: HashMap::new(),
                    capture_callables,
                    born: HashMap::new(),
                };
                for (index, param) in params.iter().enumerate() {
                    self.bind_pattern(
                        module,
                        param.pattern,
                        actuals
                            .get(index)
                            .cloned()
                            .unwrap_or_else(ChannelValue::unknown),
                        &mut env,
                        work.state.suspensions,
                    );
                    if self.pattern_is_callable(module, param.pattern) {
                        self.bind_callable_pattern(
                            module,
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
                let caller = work.enter(module, work.owner, env);
                work.state.returns.push(ChannelValue::default());
                work.state.call_context.push(site);
                work.defer(move |_, work| {
                    work.state.call_context.pop().expect("closure call context");
                    work.value
                        .merge(&work.state.returns.pop().expect("closure return frame"));
                    work.restore(caller);
                });
                work.expr(body);
            }
        }
    }
}
