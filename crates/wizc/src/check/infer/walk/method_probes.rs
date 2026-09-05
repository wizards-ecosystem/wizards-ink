use super::methods::MethodInput;
use super::probes::CandidateInput;
use super::*;

type ContextDone<'a> = Box<dyn FnOnce(&mut Checker<'a>, &mut Walk<'a>, Option<CallTarget>) + 'a>;

impl<'a> Walk<'a> {
    pub(super) fn map_place_receiver(
        &mut self,
        expr: ExprId,
        finish: impl FnOnce(&mut Checker<'a>, &mut Self, Option<(Ty, bool)>) + 'a,
    ) {
        self.next(move |checker, walk| {
            let scope = walk.start_transaction(checker, true);
            let diagnostics = checker.tables.diagnostics.len();
            walk.next(move |checker, walk| {
                let ty = walk.take();
                let direct = checker.tables.index_kind.get(&expr) == Some(&IndexKind::MapKey)
                    && match checker.ast.expr(expr).kind {
                        ExprKind::Index { base, .. } => !checker.place_path_contains_map(base),
                        _ => false,
                    };
                let derived = checker.place_path_contains_map(expr);
                let clean = !checker.tables.diagnostics[diagnostics..]
                    .iter()
                    .any(|diagnostic| diagnostic.severity == Severity::Error);
                let result =
                    if !derived || !clean || !checker.u.is_resolved(&ty) || matches!(ty, Ty::Error)
                    {
                        walk.rollback(checker, scope);
                        None
                    } else {
                        let ty = checker.u.known(&ty);
                        if direct {
                            walk.rollback(checker, scope);
                        } else {
                            walk.commit(checker, scope);
                            checker.expr_tys.push((expr, ty.clone()));
                        }
                        Some((ty, direct))
                    };
                walk.end_transaction(checker, scope);
                walk.next(move |checker, walk| finish(checker, walk, result));
            });
            walk.place(expr, false);
        });
    }

    pub(super) fn contextual_method(
        &mut self,
        input: MethodInput,
        finish: impl FnOnce(&mut Checker<'a>, &mut Self, Option<CallTarget>) + 'a,
    ) {
        self.next(move |checker, walk| {
            let pool = checker
                .world
                .ufcs_candidate_pool(checker.module_id, &input.name.text);
            let targets: Vec<_> = pool
                .functions
                .into_iter()
                .map(CallTarget::Fn)
                .chain(pool.builtins.into_iter().map(CallTarget::Builtin))
                .collect();
            walk.contextual_next(input, targets.into_iter(), Vec::new(), Box::new(finish));
        });
    }

    fn contextual_next(
        &mut self,
        input: MethodInput,
        mut targets: std::vec::IntoIter<CallTarget>,
        mut selected: Vec<CallTarget>,
        finish: ContextDone<'a>,
    ) {
        let Some(target) = targets.next() else {
            let result = match selected.as_slice() {
                [target] => Some(*target),
                _ => None,
            };
            self.next(move |checker, walk| finish(checker, walk, result));
            return;
        };
        let base = input.base;
        let name = input.name.text.clone();
        self.probe(
            move |walk| {
                walk.next(move |checker, walk| {
                    let Some((expected, nonescaping, inout)) =
                        checker.contextual_receiver_expected(target)
                    else {
                        return;
                    };
                    walk.next(move |checker, walk| {
                        let receiver = checker.u.known(&walk.take());
                        let found = checker
                            .world
                            .ufcs_candidates(
                                checker.module_id,
                                &name,
                                &receiver,
                                &checker.param_bounds,
                            )
                            .for_checking();
                        let selected = match target {
                            CallTarget::Fn(id) => found.functions.contains(&id),
                            CallTarget::Builtin(id) => found.builtins.contains(&id),
                            _ => false,
                        };
                        if !selected {
                            checker.error(
                                "unknown-method",
                                checker.ast.expr(base).span,
                                "receiver mismatch",
                            );
                        }
                    });
                    if inout {
                        walk.next(move |checker, walk| {
                            let receiver = walk.take();
                            checker.unify_at(
                                &receiver,
                                &expected,
                                checker.ast.expr(base).span,
                                "the receiver",
                            );
                            walk.result(receiver);
                        });
                        walk.place(base, true);
                    } else {
                        walk.argument(base, Some(expected), nonescaping);
                    }
                });
            },
            move |_, walk, probe| {
                if probe.is_possible() {
                    selected.push(target);
                }
                walk.contextual_next(input, targets, selected, finish);
            },
        );
    }

    pub(super) fn method_fallback(
        &mut self,
        input: CandidateInput,
        name: String,
        recv_ty: Ty,
        candidates: Vec<CallTarget>,
        finish: impl FnOnce(&mut Checker<'a>, &mut Self, Option<CallTarget>) + 'a,
    ) {
        self.next(move |checker, walk| {
            if candidates.is_empty() || !checker.u.is_resolved(&recv_ty) {
                finish(checker, walk, None);
                return;
            }
            let hidden = checker
                .world
                .shadowed_dot_candidates(
                    checker.module_id,
                    &name,
                    &checker.u.known(&recv_ty),
                    ReceiverUse::Any,
                    &checker.param_bounds,
                )
                .for_checking();
            if hidden.is_empty() {
                finish(checker, walk, None);
                return;
            }
            let hidden: Vec<_> = hidden
                .functions
                .into_iter()
                .map(CallTarget::Fn)
                .chain(hidden.builtins.into_iter().map(CallTarget::Builtin))
                .collect();
            walk.candidates(
                input.clone(),
                candidates,
                false,
                move |checker, walk, visible| {
                    if visible.iter().any(|(_, probe)| probe.is_possible()) {
                        finish(checker, walk, None);
                        return;
                    }
                    walk.candidates(input, hidden, false, move |checker, walk, probes| {
                        let viable: Vec<_> = probes
                            .into_iter()
                            .filter(|(_, probe)| probe.is_possible())
                            .map(|(target, _)| target)
                            .collect();
                        let selected = match viable.as_slice() {
                            [target] => Some(*target),
                            _ => None,
                        };
                        finish(checker, walk, selected);
                    });
                },
            );
        });
    }
}
