use crate::ast::{self, ExprId};
use crate::check::CallTarget;
use crate::check::infer::probes::ProbeOutcome;
use crate::check::infer::transactions::PreparedTransaction;
use crate::check::infer::transactions::Transaction;
use crate::check::infer::{CallReceiver, CheckResult, Checker, MethodReceiver, materialize};
use crate::check::types::Ty;
use crate::check::world::{UfcsCandidates, UfcsSelection};
use crate::compiler_control::allocation::prepare_box;
use crate::compiler_control::materialize::{Budget, reserve_vec};
use crate::compiler_control::{CompilerError, LOGICAL_SLOT_BYTES};
use crate::span::Span;

use super::Walk;

type CandidatesDone<'checker> = Box<
    dyn FnOnce(
            &mut Checker<'checker>,
            &mut Walk<'checker>,
            Vec<(CallTarget, ProbeOutcome)>,
        ) -> CheckResult<()>
        + 'checker,
>;

#[derive(Clone, Copy)]
pub(super) struct Scope(usize);

#[derive(Clone)]
pub(super) struct CallInput {
    pub(super) expr: ExprId,
    pub(super) args: std::rc::Rc<[ast::Arg]>,
    pub(super) span: Span,
}

impl CallInput {
    pub(super) fn new(
        budget: &dyn Budget,
        expr: ExprId,
        args: Vec<ast::Arg>,
        span: Span,
    ) -> CheckResult<Self> {
        budget.work(1)?;
        budget.nodes(1)?;
        budget.storage(LOGICAL_SLOT_BYTES)?;
        budget.work(args.len() as u64)?;
        budget.poll()?;
        let args = std::rc::Rc::from(args);
        budget.poll()?;
        Ok(Self { expr, args, span })
    }
    pub(super) fn copy_in(&self, budget: &dyn Budget) -> CheckResult<Self> {
        budget.work(1)?;
        budget.nodes(1)?;
        budget.storage(LOGICAL_SLOT_BYTES)?;
        Ok(Self {
            expr: self.expr,
            args: std::rc::Rc::clone(&self.args),
            span: self.span,
        })
    }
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

impl ProbeReceiver {
    pub(super) fn copy_in(&self, budget: &dyn Budget) -> CheckResult<Self> {
        budget.work(1)?;
        budget.nodes(1)?;
        Ok(match self {
            Self::Direct(value) => Self::Direct(
                value
                    .as_ref()
                    .map(|(expr, ty)| Ok::<_, CompilerError>((*expr, ty.copy_in(budget)?)))
                    .transpose()?,
            ),
            Self::Method { expr, ty, optional } => Self::Method {
                expr: *expr,
                ty: ty.copy_in(budget)?,
                optional: *optional,
            },
        })
    }
}

#[derive(Clone)]
pub(super) struct CandidateInput {
    pub(super) call: CallInput,
    pub(super) receiver: ProbeReceiver,
}

impl CandidateInput {
    pub(super) fn copy_in(&self, budget: &dyn Budget) -> CheckResult<Self> {
        budget.work(1)?;
        budget.nodes(1)?;
        Ok(Self {
            call: self.call.copy_in(budget)?,
            receiver: self.receiver.copy_in(budget)?,
        })
    }
}

impl<'budget> Walk<'budget> {
    pub(super) fn candidates(
        &mut self,
        input: CandidateInput,
        targets: Vec<CallTarget>,
        stop_on_possible: bool,
        finish: impl FnOnce(
            &mut Checker<'budget>,
            &mut Self,
            Vec<(CallTarget, ProbeOutcome)>,
        ) -> CheckResult<()>
        + 'budget,
    ) -> CheckResult<()> {
        self.budget.work(1)?;
        self.budget.nodes(1)?;
        self.budget.storage(LOGICAL_SLOT_BYTES)?;
        let finish = prepare_box(self.budget)?.write(finish);
        self.candidate_next(
            input,
            targets.into_iter(),
            stop_on_possible,
            Vec::new(),
            0,
            finish,
        )
    }

    pub(super) fn direct_fallback(
        &mut self,
        checker: &mut Checker<'budget>,
        input: CandidateInput,
        name: String,
        known_first: Ty,
        found: &UfcsCandidates,
        finish: impl FnOnce(&mut Checker<'budget>, &mut Self, UfcsSelection) -> CheckResult<()>
        + 'budget,
    ) -> CheckResult<()> {
        let selected = found.selection();
        if found.is_empty() || !checker.is_resolved(&known_first)? {
            return finish(checker, self, selected);
        }
        let hidden = checker
            .world
            .shadowed_direct_candidates_in(
                checker.module_id,
                &name,
                &known_first,
                &checker.param_bounds,
                checker.budget,
            )?
            .for_checking();
        if hidden.is_empty() {
            hidden.retire_in(checker.budget)?;
            return finish(checker, self, selected);
        }
        let hidden = materialize::call_targets(checker.budget, hidden)?;
        let mut visible = Vec::new();
        let mut capacity = 0;
        let required = found
            .functions()
            .len()
            .checked_add(found.builtins().len())
            .ok_or_else(|| checker.budget.overflow_error())?;
        reserve_vec(checker.budget, &mut visible, &mut capacity, required)?;
        for id in found.functions() {
            checker.budget.work(1)?;
            checker.budget.nodes(1)?;
            visible.push(CallTarget::Fn(*id));
        }
        for id in found.builtins() {
            checker.budget.work(1)?;
            checker.budget.nodes(1)?;
            visible.push(CallTarget::Builtin(*id));
        }
        self.candidates(
            input.copy_in(checker.budget)?,
            visible,
            true,
            move |checker, walk, results| {
                let mut possible = false;
                for (_, probe) in &results {
                    checker.budget.work(1)?;
                    if probe.is_possible() {
                        possible = true;
                        break;
                    }
                }
                if possible {
                    return finish(checker, walk, selected);
                }
                walk.candidates(input, hidden, false, move |checker, walk, results| {
                    let mut viable = Vec::new();
                    let mut capacity = 0;
                    for (target, probe) in results {
                        checker.budget.work(1)?;
                        if probe.is_possible() {
                            let required = viable
                                .len()
                                .checked_add(1)
                                .ok_or_else(|| checker.budget.overflow_error())?;
                            reserve_vec(checker.budget, &mut viable, &mut capacity, required)?;
                            checker.budget.nodes(1)?;
                            viable.push(target);
                        }
                    }
                    let selected = match viable.as_slice() {
                        [CallTarget::Fn(id)] => UfcsSelection::Function(*id),
                        [CallTarget::Builtin(id)] => UfcsSelection::Builtin(*id),
                        _ => selected,
                    };
                    finish(checker, walk, selected)
                })
            },
        )
    }

    pub(super) fn transaction(
        &mut self,
        checker: &mut Checker<'budget>,
        enabled: bool,
    ) -> CheckResult<Scope> {
        let scope = self.reserve_transaction()?;
        let prepared = PreparedTransaction::prepare_in(checker, self.budget, enabled)?;
        let finish =
            self.prepare_next(move |checker, walk| walk.end_transaction(checker, scope))?;
        self.transactions.push(prepared.open(checker));
        self.publish_next(finish);
        Ok(scope)
    }

    pub(super) fn start_transaction(
        &mut self,
        checker: &mut Checker<'budget>,
        enabled: bool,
    ) -> CheckResult<Scope> {
        let scope = self.reserve_transaction()?;
        let prepared = PreparedTransaction::prepare_in(checker, self.budget, enabled)?;
        self.transactions.push(prepared.open(checker));
        Ok(scope)
    }

    pub(super) fn transaction_open(&mut self, scope: Scope) -> bool {
        self.current_transaction(scope).is_open()
    }

    pub(super) fn rollback(
        &mut self,
        checker: &mut Checker<'budget>,
        scope: Scope,
    ) -> CheckResult<()> {
        self.current_transaction(scope).rollback(checker)
    }

    pub(super) fn commit(
        &mut self,
        checker: &mut Checker<'budget>,
        scope: Scope,
    ) -> CheckResult<()> {
        self.current_transaction(scope).commit(checker)
    }

    pub(super) fn end_transaction(
        &mut self,
        checker: &mut Checker<'budget>,
        scope: Scope,
    ) -> CheckResult<()> {
        self.rollback(checker, scope)?;
        self.budget.work(1)?;
        self.transactions.pop();
        Ok(())
    }

    pub(super) fn probe(
        &mut self,
        check: impl FnOnce(&mut Self) -> CheckResult<()> + 'budget,
        finish: impl FnOnce(&mut Checker<'budget>, &mut Self, ProbeOutcome) -> CheckResult<()> + 'budget,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let scope = walk.reserve_transaction()?;
            let context = checker.begin_probe()?;
            let prepared = PreparedTransaction::candidate_in(checker, walk.budget)?;
            let complete = walk.prepare_next(move |checker, walk| {
                let result = checker.finish_probe(context)?;
                walk.end_transaction(checker, scope)?;
                walk.next(move |checker, walk| finish(checker, walk, result))
            })?;
            walk.transactions.push(prepared.open(checker));
            walk.publish_next(complete);
            check(walk)
        })
    }

    fn candidate_next(
        &mut self,
        input: CandidateInput,
        mut targets: std::vec::IntoIter<CallTarget>,
        stop_on_possible: bool,
        mut results: Vec<(CallTarget, ProbeOutcome)>,
        mut capacity: u64,
        finish: CandidatesDone<'budget>,
    ) -> CheckResult<()> {
        self.budget.work(1)?;
        let Some(target) = targets.next() else {
            return self.next(move |checker, walk| finish(checker, walk, results));
        };
        let checked = input.copy_in(self.budget)?;
        self.probe(
            move |walk| {
                walk.discard()?;
                let args = materialize::copy_args(walk.budget, &checked.call.args)?;
                match checked.receiver {
                    ProbeReceiver::Direct(receiver) => walk.function_call(
                        checked.call.expr,
                        target,
                        args,
                        receiver.map(|(expr, ty)| CallReceiver::Known(expr, ty)),
                        checked.call.span,
                        None,
                    ),
                    ProbeReceiver::Method { expr, ty, optional } => walk.method_ufcs(
                        checked.call.expr,
                        target,
                        args,
                        MethodReceiver { expr, ty, optional },
                        checked.call.span,
                        None,
                    ),
                }
            },
            move |_, walk, result| {
                let stop = stop_on_possible && result.is_possible();
                walk.budget.work(1)?;
                walk.budget.nodes(1)?;
                let required = results
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| walk.budget.overflow_error())?;
                reserve_vec(walk.budget, &mut results, &mut capacity, required)?;
                results.push((target, result));
                if stop {
                    walk.next(move |checker, walk| finish(checker, walk, results))
                } else {
                    walk.candidate_next(input, targets, stop_on_possible, results, capacity, finish)
                }
            },
        )
    }

    fn reserve_transaction(&mut self) -> CheckResult<Scope> {
        self.budget.work(1)?;
        let scope = Scope(self.transactions.len());
        let required = scope
            .0
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_vec(
            self.budget,
            &mut self.transactions,
            &mut self.transactions_capacity,
            required,
        )?;
        Ok(scope)
    }

    fn current_transaction(&mut self, scope: Scope) -> &mut Transaction<'budget> {
        assert_eq!(
            self.transactions.len(),
            scope.0 + 1,
            "inference continuations must nest transactions"
        );
        self.transactions
            .last_mut()
            .expect("an inference transaction")
    }
}
