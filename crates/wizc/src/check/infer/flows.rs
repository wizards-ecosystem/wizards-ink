//! Function values flowing into typed positions
//! ([ADR-0037] section 4).

use crate::check::transaction::copy::{BeforeImage, charge_before_image};
use crate::check::transaction::retire;
use crate::check::types::{Row, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::reserve_vec;
use wizir::ids::ExprId;
use wizir::span::Span;

use super::{CheckResult, Checker, finalize, materialize};

/// The row of the position a function value flows into, beside the value's own row.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum PendingFlow {
    Function { expr: ExprId, row: Row, own: Row },
    Unified { expr: ExprId, variable: u32 },
}

impl retire::Retirement for PendingFlow {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        match self {
            Self::Function { row, own, .. } => {
                retire::record(budget, [row as &dyn retire::Retirement, own])
            }
            Self::Unified { .. } => Ok(1),
        }
    }
}

impl retire::Publication for PendingFlow {
    const ADMISSION_WORK: u64 = 1;
}

impl BeforeImage for PendingFlow {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        Ok(self.clone())
    }
}

/// A row nested in a flowing function's type; `widens` when the copy may hold more than the original.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct PendingRowCheck {
    span: Span,
    own: Row,
    copied: Row,
    widens: bool,
}

impl retire::Retirement for PendingRowCheck {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        retire::record(budget, [&self.own as &dyn retire::Retirement, &self.copied])
    }
}

impl retire::Publication for PendingRowCheck {
    const ADMISSION_WORK: u64 = 1;
}

impl BeforeImage for PendingRowCheck {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        charge_before_image(budget)?;
        Ok(self.clone())
    }
}

enum Step {
    Enter(Ty, bool),
    Finish {
        count: usize,
        own: Row,
        widens: bool,
    },
}

impl Checker<'_> {
    pub(super) fn flow_into(
        &mut self,
        expr: ExprId,
        found: &Ty,
        expected: &Ty,
        span: Span,
        what: &str,
    ) -> CheckResult<()> {
        let Some(copied) = self.flowing(expr, found, span)? else {
            return self.unify_at(found, expected, span, what);
        };
        let result = self.unify_at(&copied, expected, span, what);
        retire::finish(self.budget, copied, result)
    }

    /// The type an unannotated binding takes from `found`; a function value's rows are the binding's own to infer.
    pub(super) fn binding_type(&mut self, expr: ExprId, found: &Ty, span: Span) -> CheckResult<Ty> {
        match self.flowing(expr, found, span)? {
            Some(copied) => Ok(copied),
            None => self.copy_ty(found),
        }
    }

    /// The type `arm` and its earlier branches' `joined` produce; known rows meet at their union.
    pub(super) fn meet_branch(
        &mut self,
        arm: &Ty,
        joined: &Ty,
        span: Span,
        what: &str,
    ) -> CheckResult<Ty> {
        let Some(row) = self.union_row(arm, joined)? else {
            self.unify_at(arm, joined, span, what)?;
            return self.join(joined, arm);
        };
        let arm = self.with_own_row(arm, row.clone())?;
        let joined = self.with_own_row(joined, row)?;
        let result = self.unify_at(&arm, &joined, span, what);
        retire::finish(self.budget, arm, result)?;
        Ok(joined)
    }

    pub(super) fn settle_row_check(&mut self, check: &PendingRowCheck) -> CheckResult<()> {
        let own = self.unifier.row_in(&check.own, self.budget)?;
        let copied = self.unifier.row_in(&check.copied, self.budget)?;
        let (smaller, larger) = if check.widens {
            (own, copied)
        } else {
            (copied, own)
        };
        match (&smaller, &larger) {
            (Row::Forwarded, _) | (_, Row::Forwarded) => Ok(()),
            (Row::Var(_), _) | (_, Row::Var(_)) => {
                self.unifier.unify_rows_in(
                    &smaller,
                    &larger,
                    self.budget,
                    &self.resources.unifier,
                )?;
                Ok(())
            }
            (Row::Uses(smaller), Row::Uses(larger)) => {
                let world = self.world;
                let mut beyond = crate::check::effects::EffectSet::new_in(self.budget)?;
                for &effect in smaller.effects() {
                    if !world.row_admits_in(self.budget, larger, effect)? {
                        beyond.insert_in(self.budget, effect)?;
                    }
                }
                if beyond.is_empty() {
                    return beyond.retire_in(self.budget);
                }
                let names = world.effects.render_in(self.budget, &beyond)?;
                beyond.retire_in(self.budget)?;
                let result = if check.widens {
                    self.error(
                        "row-exceeded",
                        check.span,
                        format_args!(
                            "a function this value returns may exercise {names}, which the \
                             expected type's result does not allow: a result's row may only \
                             be smaller than the one expected"
                        ),
                    )
                } else {
                    self.error(
                        "row-exceeded",
                        check.span,
                        format_args!(
                            "the expected type passes this value functions that may exercise \
                             {names}, which its parameter does not accept: a parameter's row \
                             may only be larger than the one expected"
                        ),
                    )
                };
                retire::finish(self.budget, names, result)
            }
        }
    }

    /// Whether `ty` is a function type whose own row is not decided yet.
    pub(super) fn has_open_row(&self, ty: &Ty) -> CheckResult<bool> {
        let shallow = self.shallow(ty)?;
        let open = match &shallow {
            Ty::Fn(_, _, row) => matches!(self.unifier.row_in(row, self.budget)?, Row::Var(_)),
            _ => false,
        };
        retire::finish(self.budget, shallow, Ok(open))
    }

    /// A constant's rows are the union of those of the function values that reach it, all known since it holds no closure;
    /// `from` is its first flow.
    pub(super) fn settle_constant_rows(&mut self, from: usize) -> CheckResult<()> {
        for check in std::mem::take(&mut self.row_checks) {
            self.settle_row_check(&check)?;
        }
        for index in from..self.flows.len() {
            self.budget.work(1)?;
            let PendingFlow::Function { row, own, .. } = &self.flows[index] else {
                continue;
            };
            let own = self.unifier.row_in(own, self.budget)?;
            if matches!(own, Row::Var(_)) {
                let row = self.unifier.row_in(row, self.budget)?;
                self.unifier
                    .unify_rows_in(&own, &row, self.budget, &self.resources.unifier)?;
            }
        }
        let mut reached: Vec<(u32, crate::check::effects::EffectSet)> = Vec::new();
        let mut capacity = 0;
        for index in from..self.flows.len() {
            self.budget.work(1)?;
            let PendingFlow::Function { row, own, .. } = &self.flows[index] else {
                continue;
            };
            let Row::Var(var) = self.unifier.row_in(row, self.budget)? else {
                continue;
            };
            self.budget.work(reached.len() as u64)?;
            let position =
                if let Some(position) = reached.iter().position(|(known, _)| *known == var) {
                    position
                } else {
                    let required = reached.len() + 1;
                    reserve_vec(self.budget, &mut reached, &mut capacity, required)?;
                    let effects = crate::check::effects::EffectSet::new_in(self.budget)?;
                    reached.push((var, effects));
                    reached.len() - 1
                };
            if let Row::Uses(own) = self.unifier.row_in(own, self.budget)? {
                for &effect in own.effects() {
                    self.budget.work(1)?;
                    reached[position].1.insert_in(self.budget, effect)?;
                }
            }
        }
        for (var, effects) in reached {
            let row = Row::Uses(self.world.declared_row_in(self.budget, &effects)?);
            effects.retire_in(self.budget)?;
            self.unifier.unify_rows_in(
                &Row::Var(var),
                &row,
                self.budget,
                &self.resources.unifier,
            )?;
        }
        Ok(())
    }

    pub(super) fn publish_flow(&mut self, flow: PendingFlow) -> CheckResult<()> {
        let (expr, row) = match &flow {
            PendingFlow::Function { expr, row, .. } => {
                (*expr, self.unifier.row_in(row, self.budget)?)
            }
            PendingFlow::Unified { expr, variable } => {
                let ty = self.shallow(&Ty::Var(*variable))?;
                let row = match &ty {
                    Ty::Fn(_, _, row) => Some(self.unifier.row_in(row, self.budget)?),
                    _ => None,
                };
                retire::finish(self.budget, ty, Ok(()))?;
                let Some(row) = row else {
                    return retire::finish(self.budget, flow, Ok(()));
                };
                (*expr, row)
            }
        };
        let result = finalize::insert_flow(self, expr, row);
        retire::finish(self.budget, flow, result)
    }

    /// A copy of a function type with fresh rows; `None` for any other type.
    fn flowing(&mut self, expr: ExprId, found: &Ty, span: Span) -> CheckResult<Option<Ty>> {
        let shallow = self.shallow(found)?;
        if let Ty::Var(variable) = shallow {
            self.push_flow(PendingFlow::Unified { expr, variable })?;
        }
        if !matches!(shallow, Ty::Fn(..)) {
            retire::finish(self.budget, shallow, Ok(()))?;
            return Ok(None);
        }
        let mut pending = Vec::new();
        let mut pending_capacity = 0;
        let mut values = Vec::new();
        let mut values_capacity = 0;
        reserve_vec(self.budget, &mut pending, &mut pending_capacity, 1)?;
        pending.push(Step::Enter(shallow, true));
        let mut top = None;
        while let Some(step) = pending.pop() {
            self.budget.work(1)?;
            match step {
                Step::Enter(ty, widens) => {
                    let mut shallow = self.shallow(&ty)?;
                    let Ty::Fn(params, return_type, own) = &mut shallow else {
                        retire::finish(self.budget, shallow, Ok(()))?;
                        let required = values.len() + 1;
                        reserve_vec(self.budget, &mut values, &mut values_capacity, required)?;
                        values.push(ty);
                        continue;
                    };
                    let (params, return_type, own) =
                        (std::mem::take(params), return_type.take(), own.clone());
                    retire::finish(self.budget, shallow, Ok(()))?;
                    retire::finish(self.budget, ty, Ok(()))?;
                    let required = pending.len() + params.len() + 2;
                    reserve_vec(self.budget, &mut pending, &mut pending_capacity, required)?;
                    pending.push(Step::Finish {
                        count: params.len(),
                        own,
                        widens,
                    });
                    pending.push(Step::Enter(return_type, widens));
                    for param in params.into_iter().rev() {
                        self.budget.work(1)?;
                        pending.push(Step::Enter(param, !widens));
                    }
                }
                Step::Finish { count, own, widens } => {
                    let return_type = values.pop().expect("a flowing function's result");
                    let params = values.split_off(values.len() - count);
                    let copied = self.fresh_row()?;
                    if pending.is_empty() {
                        top = Some((copied.clone(), own));
                    } else {
                        self.push_row_check(PendingRowCheck {
                            span,
                            own,
                            copied: copied.clone(),
                            widens,
                        })?;
                    }
                    let ty = materialize::function_type(self.budget, params, return_type, copied)?;
                    let required = values.len() + 1;
                    reserve_vec(self.budget, &mut values, &mut values_capacity, required)?;
                    values.push(ty);
                }
            }
        }
        let ty = values.pop().expect("a flowing function type");
        let (row, own) = top.expect("a flowing function's own row");
        self.push_flow(PendingFlow::Function { expr, row, own })?;
        let ty = self.share_type(ty)?;
        Ok(Some(ty))
    }

    fn union_row(&mut self, arm: &Ty, joined: &Ty) -> CheckResult<Option<Row>> {
        let arm = self.shallow(arm)?;
        let joined = self.shallow(joined)?;
        let rows = match (&arm, &joined) {
            (Ty::Fn(_, _, left), Ty::Fn(_, _, right)) => Some((
                self.unifier.row_in(left, self.budget)?,
                self.unifier.row_in(right, self.budget)?,
            )),
            _ => None,
        };
        retire::finish(self.budget, arm, Ok(()))?;
        retire::finish(self.budget, joined, Ok(()))?;
        let Some((Row::Uses(left), Row::Uses(right))) = rows else {
            return Ok(None);
        };
        if left == right {
            return Ok(None);
        }
        let mut effects = crate::check::effects::EffectSet::new_in(self.budget)?;
        for &effect in left.effects().iter().chain(right.effects()) {
            self.budget.work(1)?;
            effects.insert_in(self.budget, effect)?;
        }
        let row = self.world.declared_row_in(self.budget, &effects)?;
        effects.retire_in(self.budget)?;
        Ok(Some(Row::Uses(row)))
    }

    fn with_own_row(&mut self, ty: &Ty, row: Row) -> CheckResult<Ty> {
        let mut shallow = self.shallow(ty)?;
        let Ty::Fn(params, return_type, _) = &mut shallow else {
            unreachable!("a branch's function type")
        };
        let (params, return_type) = (std::mem::take(params), return_type.take());
        retire::finish(self.budget, shallow, Ok(()))?;
        self.function_type(params, return_type, row)
    }

    fn push_row_check(&mut self, check: PendingRowCheck) -> CheckResult<()> {
        let prepared = match self
            .row_checks
            .prepare_push_in(self.budget, &mut self.resources.row_checks)
        {
            Ok(prepared) => prepared,
            Err(error) => return retire::finish(self.budget, check, Err(error)),
        };
        let producer = match prepared.producer() {
            Ok(producer) => producer,
            Err(error) => return retire::finish(self.budget, check, Err(error)),
        };
        producer.publish(|| check)?;
        Ok(())
    }

    fn push_flow(&mut self, flow: PendingFlow) -> CheckResult<()> {
        if self.recovery_boundary().is_some() {
            return retire::finish(self.budget, flow, Ok(()));
        }
        let prepared = match self
            .flows
            .prepare_push_in(self.budget, &mut self.resources.flows)
        {
            Ok(prepared) => prepared,
            Err(error) => return retire::finish(self.budget, flow, Err(error)),
        };
        let producer = match prepared.producer() {
            Ok(producer) => producer,
            Err(error) => return retire::finish(self.budget, flow, Err(error)),
        };
        producer.publish(|| flow)?;
        Ok(())
    }
}
