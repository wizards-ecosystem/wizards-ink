use super::*;

#[derive(Clone, Copy)]
pub(super) struct Scope(usize);

#[derive(Clone)]
pub(super) struct CallInput {
    pub(super) expr: ExprId,
    pub(super) args: std::rc::Rc<[ast::Arg]>,
    pub(super) span: Span,
}

#[derive(Clone)]
pub(super) enum ProbeReceiver {
    Direct(Option<(ExprId, Ty)>),
    Method {
        expr: ExprId,
        ty: Ty,
        optional: bool,
    },
}

#[derive(Clone)]
pub(super) struct CandidateInput {
    pub(super) call: CallInput,
    pub(super) receiver: ProbeReceiver,
}

type CandidatesDone<'a> =
    Box<dyn FnOnce(&mut Checker<'a>, &mut Walk<'a>, Vec<(CallTarget, ProbeOutcome)>) + 'a>;

impl<'a> Walk<'a> {
    pub(super) fn candidates(
        &mut self,
        input: CandidateInput,
        targets: Vec<CallTarget>,
        stop_on_possible: bool,
        finish: impl FnOnce(&mut Checker<'a>, &mut Self, Vec<(CallTarget, ProbeOutcome)>) + 'a,
    ) {
        self.candidate_next(
            input,
            targets.into_iter(),
            stop_on_possible,
            Vec::new(),
            Box::new(finish),
        );
    }

    fn candidate_next(
        &mut self,
        input: CandidateInput,
        mut targets: std::vec::IntoIter<CallTarget>,
        stop_on_possible: bool,
        mut results: Vec<(CallTarget, ProbeOutcome)>,
        finish: CandidatesDone<'a>,
    ) {
        let Some(target) = targets.next() else {
            self.next(move |checker, walk| finish(checker, walk, results));
            return;
        };
        let checked = input.clone();
        self.probe(
            move |walk| {
                walk.discard();
                match checked.receiver {
                    ProbeReceiver::Direct(receiver) => walk.function_call(
                        checked.call.expr,
                        target,
                        checked.call.args.to_vec(),
                        receiver.map(|(expr, ty)| CallReceiver::Known(expr, ty)),
                        checked.call.span,
                    ),
                    ProbeReceiver::Method { expr, ty, optional } => walk.method_ufcs(
                        checked.call.expr,
                        target,
                        checked.call.args.to_vec(),
                        MethodReceiver { expr, ty, optional },
                        checked.call.span,
                    ),
                }
            },
            move |_, walk, result| {
                let stop = stop_on_possible && result.is_possible();
                results.push((target, result));
                if stop {
                    walk.next(move |checker, walk| finish(checker, walk, results));
                } else {
                    walk.candidate_next(input, targets, stop_on_possible, results, finish);
                }
            },
        );
    }

    pub(super) fn direct_fallback(
        &mut self,
        input: CandidateInput,
        name: String,
        known_first: Ty,
        found: UfcsCandidates,
        finish: impl FnOnce(&mut Checker<'a>, &mut Self, UfcsCandidates) + 'a,
    ) {
        self.next(move |checker, walk| {
            if found.is_empty() || !checker.u.is_resolved(&known_first) {
                finish(checker, walk, found);
                return;
            }
            let hidden = checker
                .world
                .shadowed_direct_candidates(
                    checker.module_id,
                    &name,
                    &known_first,
                    &checker.param_bounds,
                )
                .for_checking();
            if hidden.is_empty() {
                finish(checker, walk, found);
                return;
            }
            let targets = |set: &UfcsCandidates| {
                set.functions
                    .iter()
                    .copied()
                    .map(CallTarget::Fn)
                    .chain(set.builtins.iter().copied().map(CallTarget::Builtin))
                    .collect()
            };
            let visible = targets(&found);
            let hidden = targets(&hidden);
            walk.candidates(
                input.clone(),
                visible,
                true,
                move |checker, walk, results| {
                    if results.iter().any(|(_, probe)| probe.is_possible()) {
                        finish(checker, walk, found);
                        return;
                    }
                    walk.candidates(input, hidden, false, move |checker, walk, results| {
                        let viable: Vec<_> = results
                            .into_iter()
                            .filter(|(_, probe)| probe.is_possible())
                            .map(|(target, _)| target)
                            .collect();
                        let selected = match viable.as_slice() {
                            [CallTarget::Fn(id)] => UfcsCandidates::just_function(*id),
                            [CallTarget::Builtin(id)] => UfcsCandidates::just_builtin(*id),
                            _ => found,
                        };
                        finish(checker, walk, selected);
                    });
                },
            );
        });
    }
    pub(super) fn transaction(&mut self, checker: &mut Checker<'a>, enabled: bool) -> Scope {
        let scope = self.start_transaction(checker, enabled);
        self.next(move |checker, walk| walk.end_transaction(checker, scope));
        scope
    }

    pub(super) fn start_transaction(&mut self, checker: &mut Checker<'a>, enabled: bool) -> Scope {
        let scope = Scope(self.transactions.len());
        self.transactions.push(Transaction::new(checker, enabled));
        scope
    }

    fn current_transaction(&mut self, scope: Scope) -> &mut Transaction<'a> {
        assert_eq!(
            self.transactions.len(),
            scope.0 + 1,
            "inference continuations must nest transactions"
        );
        self.transactions
            .last_mut()
            .expect("an inference transaction")
    }

    pub(super) fn transaction_open(&mut self, scope: Scope) -> bool {
        self.current_transaction(scope).is_open()
    }

    pub(super) fn rollback(&mut self, checker: &mut Checker<'a>, scope: Scope) {
        self.current_transaction(scope).rollback(checker);
    }

    pub(super) fn commit(&mut self, checker: &mut Checker<'a>, scope: Scope) {
        self.current_transaction(scope).commit(checker);
    }

    pub(super) fn end_transaction(&mut self, checker: &mut Checker<'a>, scope: Scope) {
        self.rollback(checker, scope);
        self.transactions.pop();
    }

    pub(super) fn probe(
        &mut self,
        check: impl FnOnce(&mut Self) + 'a,
        finish: impl FnOnce(&mut Checker<'a>, &mut Self, ProbeOutcome) + 'a,
    ) {
        self.next(move |checker, walk| {
            let scope = Scope(walk.transactions.len());
            walk.transactions.push(Transaction::candidate(checker));
            let context = checker.begin_probe();
            walk.next(move |checker, walk| {
                let result = checker.finish_probe(context);
                walk.end_transaction(checker, scope);
                walk.next(move |checker, walk| finish(checker, walk, result));
            });
            check(walk);
        });
    }
}
