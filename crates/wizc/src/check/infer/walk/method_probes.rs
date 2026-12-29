use crate::ast::{self, ExprKind};
use crate::check::infer::{CheckResult, Checker};
use crate::check::types::Ty;
use crate::check::world::ReceiverUse;
use crate::check::{CallTarget, IndexKind};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{copy_text, reserve_next};
use crate::diagnostics::Severity;
use wizir::ids::ExprId;

use super::methods::MethodInput;
use super::probes::CandidateInput;
use super::{Walk, calls};

type ContextDone<'checker> = Box<
    dyn FnOnce(&mut Checker<'checker>, &mut Walk<'checker>, Option<CallTarget>) -> CheckResult<()>
        + 'checker,
>;

pub(super) enum MethodFallback {
    Keep,
    Select(CallTarget),
    Ambiguous,
}

impl<'input> Walk<'input> {
    pub(super) fn map_place_receiver(
        &mut self,
        expr: ExprId,
        finish: impl FnOnce(&mut Checker<'input>, &mut Self, Option<(Ty, bool)>) -> CheckResult<()>
        + 'input,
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
                })
            })?;
            walk.place(expr, false)
        })
    }

    pub(super) fn contextual_method(
        &mut self,
        input: MethodInput,
        finish: impl FnOnce(&mut Checker<'input>, &mut Self, Option<CallTarget>) -> CheckResult<()>
        + 'input,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let pool = checker.world.ufcs_candidate_pool_in(
                checker.budget,
                checker.module_id,
                &input.name.text,
            )?;
            let targets = calls::call_targets(checker.budget, pool)?;
            checker.budget.work(1)?;
            checker.budget.nodes(1)?;
            checker
                .budget
                .storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
            let finish: ContextDone<'input> =
                crate::compiler_control::allocation::prepare_box(checker.budget)?.write(finish);
            walk.contextual_next(input, targets.into_iter(), Vec::new(), 0, finish)
        })
    }

    pub(super) fn method_fallback(
        &mut self,
        input: CandidateInput,
        name: String,
        receiver_ty: Ty,
        candidates: Vec<CallTarget>,
        finish: impl FnOnce(&mut Checker<'input>, &mut Self, MethodFallback) -> CheckResult<()> + 'input,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            if candidates.is_empty() || !checker.is_resolved(&receiver_ty)? {
                finish(checker, walk, MethodFallback::Keep)?;
                return Ok(());
            }
            let hidden = checker
                .world
                .shadowed_dot_candidates_in(
                    checker.budget,
                    checker.module_id,
                    &name,
                    &checker.known(&receiver_ty)?,
                    ReceiverUse::Any,
                    &checker.param_bounds,
                )?
                .for_checking();
            if hidden.is_empty() {
                hidden.retire_in(checker.budget)?;
                finish(checker, walk, MethodFallback::Keep)?;
                return Ok(());
            }
            let hidden = calls::call_targets(checker.budget, hidden)?;
            walk.candidates(
                input.copy_in(checker.budget)?,
                candidates,
                false,
                move |_checker, walk, visible| {
                    let visible_possible = visible.iter().any(|(_, probe)| probe.is_possible());
                    walk.candidates(input, hidden, false, move |checker, walk, probes| {
                        let viable = calls::possible_targets(checker.budget, &probes)?;
                        if visible_possible {
                            return finish(
                                checker,
                                walk,
                                if viable.is_empty() {
                                    MethodFallback::Keep
                                } else {
                                    MethodFallback::Ambiguous
                                },
                            );
                        }
                        let selected = match viable.as_slice() {
                            [target] => MethodFallback::Select(*target),
                            _ => MethodFallback::Keep,
                        };
                        finish(checker, walk, selected)?;
                        Ok(())
                    })
                },
            )
        })
    }

    fn contextual_next(
        &mut self,
        input: MethodInput,
        mut targets: std::vec::IntoIter<CallTarget>,
        mut selected: Vec<CallTarget>,
        mut selected_capacity: u64,
        finish: ContextDone<'input>,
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
            move |walk| walk.contextual_receiver_probe(target, base, name),
            move |checker, walk, probe| {
                if probe.is_possible() {
                    reserve_next(checker.budget, &mut selected, &mut selected_capacity)?;
                    checker.budget.work(1)?;
                    selected.push(target);
                }
                walk.contextual_next(input, targets, selected, selected_capacity, finish)
            },
        )
    }

    fn contextual_receiver_probe(
        &mut self,
        target: CallTarget,
        base: ExprId,
        name: String,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let Some(param) = checker.contextual_receiver_expected(target)? else {
                return Ok(());
            };
            walk.next(move |checker, walk| {
                reject_receiver_mismatch(checker, walk, target, base, &name)
            })?;
            if param.inout {
                walk.inout_receiver(base, param.ty)?;
            } else {
                walk.argument(base, Some(param.ty), param.nonescaping)?;
            }
            Ok(())
        })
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

fn reject_receiver_mismatch(
    checker: &mut Checker<'_>,
    walk: &mut Walk<'_>,
    target: CallTarget,
    base: ExprId,
    name: &str,
) -> CheckResult<()> {
    let receiver = checker.known(&walk.take()?)?;
    let found = checker
        .world
        .ufcs_candidates_in(
            checker.budget,
            checker.module_id,
            name,
            &receiver,
            &checker.param_bounds,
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
}
