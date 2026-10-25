//! Function values flowing into typed positions
//! ([ADR-0037](../../../../../docs/decisions/0037-surface-forks.md) section 4).
//!
//! A row is a set beside a type, and a smaller row flows where a larger one is
//! expected. A function value's type is copied at the flow with fresh rows:
//! its own row becomes the position's, which the effect checker holds its
//! authority to, and each row nested in its parameters and result is held to
//! the expected type's once the body's types are final, contravariantly in a
//! parameter and covariantly in a result.

use super::*;
use crate::check::transaction::copy::{BeforeImage, record};

/// The row of the position a function value flows into, beside the value's
/// own row.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PendingFlow {
    expr: ExprId,
    row: Row,
    own: Row,
}

/// A row nested in a flowing function's type, beside the row it was copied
/// to. `widens` when the copy may hold more than the original: in a result.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PendingRowCheck {
    span: Span,
    own: Row,
    copied: Row,
    widens: bool,
}

impl retire::Retirement for PendingFlow {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        retire::record(budget, [&self.row as &dyn retire::Retirement, &self.own])
    }
}

impl retire::Publication for PendingFlow {
    const ADMISSION_WORK: u64 = 1;
}

impl BeforeImage for PendingFlow {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        record(budget)?;
        Ok(self.clone())
    }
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
        record(budget)?;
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
    /// Unifies `found`, the type of `expr`, with `expected`, where a function
    /// value's rows may be smaller than the position's.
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

    /// The type a binding written without an annotation takes from `found`,
    /// the type of `expr`: a function value's rows are the binding's own to
    /// infer, so a later value may reach further.
    pub(super) fn binding_type(&mut self, expr: ExprId, found: &Ty, span: Span) -> CheckResult<Ty> {
        match self.flowing(expr, found, span)? {
            Some(copied) => Ok(copied),
            None => self.copy_ty(found),
        }
    }

    /// The type `arm` and its earlier branches' `joined` produce. Function
    /// types with different known rows meet at their union; each arm is still
    /// held to the row of the position the branches' value flows into.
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

    fn union_row(&mut self, arm: &Ty, joined: &Ty) -> CheckResult<Option<Row>> {
        let arm = self.shallow(arm)?;
        let joined = self.shallow(joined)?;
        let rows = match (&arm, &joined) {
            (Ty::Fn(_, _, left), Ty::Fn(_, _, right)) => Some((
                self.u.row_in(left, self.budget)?,
                self.u.row_in(right, self.budget)?,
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
        let Ty::Fn(params, ret, _) = &mut shallow else {
            unreachable!("a branch's function type")
        };
        let (params, ret) = (std::mem::take(params), ret.take());
        retire::finish(self.budget, shallow, Ok(()))?;
        self.function_type(params, ret, row)
    }

    /// A copy of a function type with fresh rows, the flow of `expr` recorded;
    /// `None` for any other type.
    fn flowing(&mut self, expr: ExprId, found: &Ty, span: Span) -> CheckResult<Option<Ty>> {
        let shallow = self.shallow(found)?;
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
                    let Ty::Fn(params, ret, own) = &mut shallow else {
                        retire::finish(self.budget, shallow, Ok(()))?;
                        let required = values.len() + 1;
                        reserve_vec(self.budget, &mut values, &mut values_capacity, required)?;
                        values.push(ty);
                        continue;
                    };
                    let (params, ret, own) = (std::mem::take(params), ret.take(), own.clone());
                    retire::finish(self.budget, shallow, Ok(()))?;
                    retire::finish(self.budget, ty, Ok(()))?;
                    let required = pending.len() + params.len() + 2;
                    reserve_vec(self.budget, &mut pending, &mut pending_capacity, required)?;
                    pending.push(Step::Finish {
                        count: params.len(),
                        own,
                        widens,
                    });
                    pending.push(Step::Enter(ret, widens));
                    for param in params.into_iter().rev() {
                        self.budget.work(1)?;
                        pending.push(Step::Enter(param, !widens));
                    }
                }
                Step::Finish { count, own, widens } => {
                    let ret = values.pop().expect("a flowing function's result");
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
                    let ty = materialize::function_type(self.budget, params, ret, copied)?;
                    let required = values.len() + 1;
                    reserve_vec(self.budget, &mut values, &mut values_capacity, required)?;
                    values.push(ty);
                }
            }
        }
        let ty = values.pop().expect("a flowing function type");
        let (row, own) = top.expect("a flowing function's own row");
        self.push_flow(PendingFlow { expr, row, own })?;
        let ty = self.share_type(ty)?;
        Ok(Some(ty))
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

    /// Holds a nested row to the row it was copied to. A row still unknown is
    /// the other; two known rows meet by inclusion.
    pub(super) fn settle_row_check(&mut self, check: PendingRowCheck) -> CheckResult<()> {
        let own = self.u.row_in(&check.own, self.budget)?;
        let copied = self.u.row_in(&check.copied, self.budget)?;
        let (smaller, larger) = if check.widens {
            (own, copied)
        } else {
            (copied, own)
        };
        match (&smaller, &larger) {
            (Row::Forwarded, _) | (_, Row::Forwarded) => Ok(()),
            (Row::Var(_), _) | (_, Row::Var(_)) => {
                self.u
                    .unify_rows_in(&smaller, &larger, self.budget, &self.resources.unifier)?;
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

    /// Settles a constant's rows before its type leaves this unifier: each is
    /// the union of the rows of the function values that reach it, and a
    /// constant holds no closure, so every one of those is known.
    pub(super) fn settle_constant_rows(&mut self) -> CheckResult<()> {
        for check in std::mem::take(&mut self.row_checks) {
            self.settle_row_check(check)?;
        }
        for index in 0..self.flows.len() {
            self.budget.work(1)?;
            let own = self.u.row_in(&self.flows[index].own, self.budget)?;
            if matches!(own, Row::Var(_)) {
                let row = self.u.row_in(&self.flows[index].row, self.budget)?;
                self.u
                    .unify_rows_in(&own, &row, self.budget, &self.resources.unifier)?;
            }
        }
        let mut reached: Vec<(u32, crate::check::effects::EffectSet)> = Vec::new();
        let mut capacity = 0;
        for index in 0..self.flows.len() {
            self.budget.work(1)?;
            let Row::Var(var) = self.u.row_in(&self.flows[index].row, self.budget)? else {
                continue;
            };
            self.budget.work(reached.len() as u64)?;
            let at = match reached.iter().position(|(known, _)| *known == var) {
                Some(at) => at,
                None => {
                    let required = reached.len() + 1;
                    reserve_vec(self.budget, &mut reached, &mut capacity, required)?;
                    let effects = crate::check::effects::EffectSet::new_in(self.budget)?;
                    reached.push((var, effects));
                    reached.len() - 1
                }
            };
            if let Row::Uses(own) = self.u.row_in(&self.flows[index].own, self.budget)? {
                for &effect in own.effects() {
                    self.budget.work(1)?;
                    reached[at].1.insert_in(self.budget, effect)?;
                }
            }
        }
        for (var, effects) in reached {
            let row = Row::Uses(self.world.declared_row_in(self.budget, &effects)?);
            effects.retire_in(self.budget)?;
            self.u
                .unify_rows_in(&Row::Var(var), &row, self.budget, &self.resources.unifier)?;
        }
        Ok(())
    }

    /// Records the row each function value flowed into, as inference left it.
    pub(super) fn publish_flow(&mut self, flow: PendingFlow) -> CheckResult<()> {
        let row = self.u.row_in(&flow.row, self.budget)?;
        let result = finalize::insert_flow(self, flow.expr, row);
        retire::finish(self.budget, flow, result)
    }
}

#[cfg(test)]
mod tests {
    use crate::check::interfaces::{Stop, StopBudget, check_named_body};
    use crate::check::types::Row;
    use crate::compiler_control::{
        CompilerControl, CompilerError, CompilerLimits, CompilerProfile,
    };
    use crate::project;

    const FLOWS: &str = "struct Saved {
    run: fn(Int) -> Int uses io
    later: fn() -> fn(Int) -> Int
}

fn widen(f: fn(Int) -> Int uses io) -> fn(Int) -> Int uses io {
    f
}

fn same(n: Int) -> Int {
    n
}

fn run(f: fn(Int) -> Int uses io) -> Int uses io {
    let g = f
    let saved = Saved(run: g, later: fn() { fn(n) { n } })
    let chosen = match saved.run(0) {
        0 => same
        _ => saved.run
    }
    widen(chosen)(1)
}
";

    /// Each function value that flows into a typed position records that
    /// position's row; one bound to a binding written without a row records
    /// a row left to inference.
    #[test]
    fn a_flowing_function_value_records_the_row_it_flows_into() {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", FLOWS.to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        for table in checked.module_tables() {
            assert!(table.diagnostics.is_empty(), "{:?}", table.diagnostics);
        }
        let flows = &checked.module_tables()[0].fn_flows;
        assert!(flows.values().any(|row| matches!(row, Row::Var(_))));
        assert!(
            flows
                .values()
                .any(|row| matches!(row, Row::Uses(row) if row.effects().len() == 1))
        );
        assert!(
            flows
                .values()
                .any(|row| matches!(row, Row::Uses(row) if row.is_free()))
        );
    }

    /// Checking a body whose function values flow and join, nested rows
    /// settled among it, has an exact bill and refuses a unit under on work
    /// or storage; and an error, a cancellation or a panic at any admission or
    /// poll stops it with that error or that panic, charging nothing after the
    /// stop.
    #[test]
    fn a_flowing_body_check_stops_cleanly_at_every_admission_and_poll() {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", FLOWS.to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let measured = CompilerControl::new(CompilerProfile::default());
        let tables = check_named_body(&measured, &checked, &modules[0], "run").unwrap();
        assert_eq!(tables.diagnostics, []);
        let usage = measured.usage();
        for (work, storage, succeeds) in [
            (usage.work, usage.storage, true),
            (usage.work - 1, usage.storage, false),
            (usage.work, usage.storage - 1, false),
        ] {
            let budget = CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let result = check_named_body(&budget, &checked, &modules[0], "run");
            if succeeds {
                assert_eq!(result.unwrap().fn_flows, tables.fn_flows);
                assert_eq!(budget.usage(), usage);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
        let trace = StopBudget::new(None);
        check_named_body(&trace, &checked, &modules[0], "run").unwrap();
        let targets = (1..=trace.admissions.get())
            .map(|index| (true, index))
            .chain((1..=trace.polls.get()).map(|index| (false, index)));
        for (admission, index) in targets {
            for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
                let budget = StopBudget::new(Some((admission, index, stop)));
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    check_named_body(&budget, &checked, &modules[0], "run")
                }));
                match (stop, result) {
                    (Stop::Error, Ok(Err(error))) => assert_eq!(error, CompilerError::Invalidated),
                    (Stop::Cancel, Ok(Err(error))) => assert_eq!(error, CompilerError::Cancelled),
                    (Stop::Panic, Err(_)) => {}
                    _ => panic!("an unexpected outcome at {admission} {index}"),
                }
                assert_eq!(
                    budget.control.usage(),
                    budget.usage_at_stop.get().expect("the stop was reached"),
                    "charged after a stop at {admission} {index}"
                );
            }
        }
    }
}
