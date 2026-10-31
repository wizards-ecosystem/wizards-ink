use crate::ast::{self, ExprId, ExprKind};
use crate::check::infer::{CheckResult, Checker, materialize};
use crate::check::types::Ty;
use crate::check::world::ReceiverUse;
use crate::check::{CallTarget, IndexKind};
use crate::compiler_control::materialize::{Budget, copy_text, reserve_vec};
use crate::diagnostics::Severity;

use super::Walk;
use super::methods::MethodInput;
use super::probes::CandidateInput;

type ContextDone<'checker> = Box<
    dyn FnOnce(&mut Checker<'checker>, &mut Walk<'checker>, Option<CallTarget>) -> CheckResult<()>
        + 'checker,
>;

impl<'budget> Walk<'budget> {
    pub(super) fn map_place_receiver(
        &mut self,
        expr: ExprId,
        finish: impl FnOnce(&mut Checker<'budget>, &mut Self, Option<(Ty, bool)>) -> CheckResult<()>
        + 'budget,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            if !map_place_shape(checker.budget, checker.ast, expr)? {
                return walk.next(move |checker, walk| finish(checker, walk, None));
            }
            let scope = walk.start_transaction(checker, true)?;
            let diagnostics = checker.tables.diagnostics.len();
            walk.next(move |checker, walk| {
                let ty = walk.take()?;
                let direct = checker.tables.index_kind.get(&expr) == Some(&IndexKind::MapKey)
                    && match checker.ast.expr(expr).kind {
                        ExprKind::Index { base, .. } => !checker.place_path_contains_map(base)?,
                        _ => false,
                    };
                let derived = checker.place_path_contains_map(expr)?;
                let clean = !checker.tables.diagnostics[diagnostics..]
                    .iter()
                    .any(|diagnostic| diagnostic.severity == Severity::Error);
                let result = if !derived
                    || !clean
                    || !checker.is_resolved(&ty)?
                    || matches!(ty, Ty::Error)
                {
                    walk.rollback(checker, scope)?;
                    None
                } else {
                    let ty = checker.known(&ty)?;
                    if direct {
                        walk.rollback(checker, scope)?;
                    } else {
                        walk.commit(checker, scope)?;
                        checker.push_expr_ty(expr, checker.copy_ty(&ty)?)?;
                    }
                    Some((ty, direct))
                };
                walk.end_transaction(checker, scope)?;
                walk.next(move |checker, walk| {
                    finish(checker, walk, result)?;
                    Ok(())
                })?;

                Ok(())
            })?;
            walk.place(expr, false)?;

            Ok(())
        })?;

        Ok(())
    }

    pub(super) fn contextual_method(
        &mut self,
        input: MethodInput,
        finish: impl FnOnce(&mut Checker<'budget>, &mut Self, Option<CallTarget>) -> CheckResult<()>
        + 'budget,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let pool = checker.world.ufcs_candidate_pool_in(
                checker.module_id,
                &input.name.text,
                checker.budget,
            )?;
            let targets = materialize::call_targets(checker.budget, pool)?;
            checker.budget.work(1)?;
            checker.budget.nodes(1)?;
            checker
                .budget
                .storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
            let finish: ContextDone<'budget> =
                crate::compiler_control::allocation::prepare_box(checker.budget)?.write(finish);
            walk.contextual_next(input, targets.into_iter(), Vec::new(), 0, finish)?;

            Ok(())
        })?;

        Ok(())
    }

    pub(super) fn method_fallback(
        &mut self,
        input: CandidateInput,
        name: String,
        recv_ty: Ty,
        candidates: Vec<CallTarget>,
        finish: impl FnOnce(&mut Checker<'budget>, &mut Self, Option<CallTarget>) -> CheckResult<()>
        + 'budget,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            if candidates.is_empty() || !checker.is_resolved(&recv_ty)? {
                finish(checker, walk, None)?;
                return Ok(());
            }
            let hidden = checker
                .world
                .shadowed_dot_candidates_in(
                    checker.module_id,
                    &name,
                    &checker.known(&recv_ty)?,
                    ReceiverUse::Any,
                    &checker.param_bounds,
                    checker.budget,
                )?
                .for_checking();
            if hidden.is_empty() {
                hidden.retire_in(checker.budget)?;
                finish(checker, walk, None)?;
                return Ok(());
            }
            let hidden = materialize::call_targets(checker.budget, hidden)?;
            walk.candidates(
                input.copy_in(checker.budget)?,
                candidates,
                false,
                move |checker, walk, visible| {
                    if visible.iter().any(|(_, probe)| probe.is_possible()) {
                        finish(checker, walk, None)?;
                        return Ok(());
                    }
                    walk.candidates(input, hidden, false, move |checker, walk, probes| {
                        let viable = materialize::possible_targets(checker.budget, &probes)?;
                        let selected = match viable.as_slice() {
                            [target] => Some(*target),
                            _ => None,
                        };
                        finish(checker, walk, selected)?;

                        Ok(())
                    })?;

                    Ok(())
                },
            )?;

            Ok(())
        })?;

        Ok(())
    }

    fn contextual_next(
        &mut self,
        input: MethodInput,
        mut targets: std::vec::IntoIter<CallTarget>,
        mut selected: Vec<CallTarget>,
        mut selected_capacity: u64,
        finish: ContextDone<'budget>,
    ) -> CheckResult<()> {
        let Some(target) = targets.next() else {
            let result = match selected.as_slice() {
                [target] => Some(*target),
                _ => None,
            };
            self.next(move |checker, walk| {
                finish(checker, walk, result)?;
                Ok(())
            })?;
            return Ok(());
        };
        let base = input.base;
        let name = copy_text(self.budget, &input.name.text)?;
        self.probe(
            move |walk| {
                walk.next(move |checker, walk| {
                    let Some((expected, nonescaping, inout)) =
                        checker.contextual_receiver_expected(target)?
                    else {
                        return Ok(());
                    };
                    walk.next(move |checker, walk| {
                        let receiver = checker.known(&walk.take()?)?;
                        let found = checker
                            .world
                            .ufcs_candidates_in(
                                checker.module_id,
                                &name,
                                &receiver,
                                &checker.param_bounds,
                                checker.budget,
                            )?
                            .for_checking();
                        let result = (|| {
                            let selected = match target {
                                CallTarget::Fn(id) => found.functions().contains(&id),
                                CallTarget::Builtin(id) => found.builtins().contains(&id),
                                _ => false,
                            };
                            if !selected {
                                checker.error(
                                    "unknown-method",
                                    checker.ast.expr(base).span,
                                    "receiver mismatch",
                                )?;
                            }

                            Ok(())
                        })();
                        found.finish_in(checker.budget, result)
                    })?;
                    if inout {
                        walk.next(move |checker, walk| {
                            let receiver = walk.take()?;
                            checker.unify_at(
                                &receiver,
                                &expected,
                                checker.ast.expr(base).span,
                                "the receiver",
                            )?;
                            walk.result(receiver)?;

                            Ok(())
                        })?;
                        walk.place(base, true)?;
                    } else {
                        walk.argument(base, Some(expected), nonescaping)?;
                    }

                    Ok(())
                })?;

                Ok(())
            },
            move |checker, walk, probe| {
                if probe.is_possible() {
                    let required = selected
                        .len()
                        .checked_add(1)
                        .ok_or_else(|| checker.budget.overflow_error())?;
                    reserve_vec(
                        checker.budget,
                        &mut selected,
                        &mut selected_capacity,
                        required,
                    )?;
                    checker.budget.work(1)?;
                    selected.push(target);
                }
                walk.contextual_next(input, targets, selected, selected_capacity, finish)?;

                Ok(())
            },
        )?;

        Ok(())
    }
}

fn map_place_shape(budget: &dyn Budget, ast: &ast::Module, mut expr: ExprId) -> CheckResult<bool> {
    let mut indexed = false;
    loop {
        budget.work(1)?;
        match &ast.expr(expr).kind {
            ExprKind::Name(_) => return Ok(indexed),
            ExprKind::Field {
                base,
                optional: false,
                ..
            } => expr = *base,
            ExprKind::Index { base, .. } => {
                indexed = true;
                expr = *base;
            }
            _ => return Ok(false),
        }
    }
}

#[cfg(test)]
mod tests;
