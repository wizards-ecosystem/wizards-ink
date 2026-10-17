use super::*;

mod calls;
mod constructors;
mod control;
mod direct;
mod expr;
pub(super) use expr::numeric_literal;
mod method_choice;
mod method_probes;
mod methods;
mod overloads;
mod places;
mod probes;
#[cfg(test)]
mod tests;
use super::transactions::Transaction;

type Action<'a> = Box<dyn FnOnce(&mut Checker<'a>, &mut Walk<'a>) -> CheckResult<()> + 'a>;

pub(super) struct Walk<'a> {
    budget: &'a dyn Budget,
    pending: Vec<Action<'a>>,
    pending_capacity: u64,
    values: Vec<Ty>,
    values_capacity: u64,
    transactions: Vec<Transaction<'a>>,
    transactions_capacity: u64,
}

struct Running<'c, 'a> {
    checker: &'c mut Checker<'a>,
    walk: Walk<'a>,
}

impl Drop for Running<'_, '_> {
    fn drop(&mut self) {
        while let Some(mut transaction) = self.walk.transactions.pop() {
            transaction.restore_after_stop(self.checker);
        }
    }
}

impl<'a> Walk<'a> {
    pub(super) fn run(
        checker: &mut Checker<'a>,
        enter: impl FnOnce(&mut Self) -> CheckResult<()>,
    ) -> CheckResult<Ty> {
        Self::run_with(checker, enter, |walk| {
            assert_eq!(walk.values.len(), 1);
            walk.take()
        })
    }

    #[cfg(test)]
    pub(super) fn run_empty(
        checker: &mut Checker<'a>,
        enter: impl FnOnce(&mut Self) -> CheckResult<()>,
    ) -> CheckResult<()> {
        Self::run_with(checker, enter, |walk| {
            assert!(walk.values.is_empty());
            Ok(())
        })
    }

    fn run_with<T>(
        checker: &mut Checker<'a>,
        enter: impl FnOnce(&mut Self) -> CheckResult<()>,
        finish: impl FnOnce(&mut Self) -> CheckResult<T>,
    ) -> CheckResult<T> {
        checker.budget.work(1)?;
        checker.budget.nodes(1)?;
        let walk = Self {
            budget: checker.budget,
            pending: Vec::new(),
            pending_capacity: 0,
            values: Vec::new(),
            values_capacity: 0,
            transactions: Vec::new(),
            transactions_capacity: 0,
        };
        let mut running = Running { checker, walk };
        enter(&mut running.walk)?;
        while !running.walk.pending.is_empty() {
            running.walk.budget.work(1)?;
            let action = running
                .walk
                .pending
                .pop()
                .expect("a scheduled inference action");
            #[cfg(feature = "stack-profile")]
            crate::stack_profile::sample("check.infer");
            action(running.checker, &mut running.walk)?;
        }
        assert!(running.walk.transactions.is_empty());
        finish(&mut running.walk)
    }

    fn prepare_next(
        &mut self,
        action: impl FnOnce(&mut Checker<'a>, &mut Self) -> CheckResult<()> + 'a,
    ) -> CheckResult<Action<'a>> {
        self.budget.work(1)?;
        self.budget.nodes(1)?;
        self.budget
            .storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let needed = self
            .pending
            .len()
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_vec(
            self.budget,
            &mut self.pending,
            &mut self.pending_capacity,
            needed,
        )?;
        let prepared = crate::compiler_control::allocation::prepare_box(self.budget)?;
        Ok(prepared.write(action))
    }

    fn publish_next(&mut self, action: Action<'a>) {
        assert!(
            self.pending.capacity() > self.pending.len(),
            "prepared inference action slot"
        );
        self.pending.push(action);
    }

    fn next(
        &mut self,
        action: impl FnOnce(&mut Checker<'a>, &mut Self) -> CheckResult<()> + 'a,
    ) -> CheckResult<()> {
        let prepared = self.prepare_next(action)?;
        self.publish_next(prepared);
        Ok(())
    }

    fn take(&mut self) -> CheckResult<Ty> {
        self.budget.work(1)?;
        Ok(self.values.pop().expect("an inference result"))
    }

    fn take_many(&mut self, start: usize) -> CheckResult<Vec<Ty>> {
        self.budget.work(1)?;
        let count = self
            .values
            .len()
            .checked_sub(start)
            .expect("an inference value suffix");
        let mut output = Vec::new();
        reserve_vec(self.budget, &mut output, &mut 0, count)?;
        self.budget
            .work(u64::try_from(count).map_err(|_| self.budget.overflow_error())?)?;
        output.extend(self.values.drain(start..));
        Ok(output)
    }

    fn result(&mut self, ty: Ty) -> CheckResult<()> {
        self.budget.work(1)?;
        let needed = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_vec(
            self.budget,
            &mut self.values,
            &mut self.values_capacity,
            needed,
        )?;
        self.values.push(ty);
        Ok(())
    }

    fn discard(&mut self) -> CheckResult<()> {
        self.next(|checker, walk| {
            let ty = walk.take()?;
            let work = ty.retirement_work_in(checker.budget)?;
            checker.budget.work(work)?;
            drop(ty);
            Ok(())
        })
    }

    pub(super) fn infer(&mut self, expr: ExprId, expected: Option<Ty>) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let potential_events = checker.probes.potential_events();
            let span = checker.ast.expr(expr).span;
            let finish_expected = checker.copy_optional_ty(expected.as_ref())?;
            let outer = checker.span_hint;
            let finish = walk.prepare_next(move |checker, walk| {
                let ty = checker.share_type(walk.take()?)?;
                checker.span_hint = outer;
                if let Some(expected) = finish_expected {
                    checker.flow_into(expr, &ty, &expected, span, "this expression")?;
                }
                Self::record(checker, expr, span, &ty, potential_events)?;
                walk.result(ty)
            })?;
            checker.span_hint = span;
            walk.publish_next(finish);
            walk.expression(checker, expr, expected)
        })
    }

    fn record(
        checker: &mut Checker<'a>,
        expr: ExprId,
        span: Span,
        ty: &Ty,
        potential_events: u32,
    ) -> CheckResult<()> {
        let audit = checker.push_audit(span, checker.copy_ty(ty)?)?;
        let expr_ty = checker.push_expr_ty(expr, checker.copy_ty(ty)?)?;
        checker.probes.record(
            audit,
            expr_ty,
            potential_events,
            checker.budget,
            &mut checker.resources.probes,
        )
    }

    pub(super) fn argument(
        &mut self,
        expr: ExprId,
        expected: Option<Ty>,
        nonescaping: bool,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            if matches!(checker.ast.expr(expr).kind, ExprKind::Closure { .. }) {
                let potential_events = checker.probes.potential_events();
                let finish_expected = checker.copy_optional_ty(expected.as_ref())?;
                walk.next(move |checker, walk| {
                    let ty = checker.share_type(walk.take()?)?;
                    let span = checker.ast.expr(expr).span;
                    if let Some(expected) = finish_expected {
                        checker.flow_into(expr, &ty, &expected, span, "this closure")?;
                    }
                    Self::record(checker, expr, span, &ty, potential_events)?;
                    walk.result(ty)
                })?;
                walk.closure(expr, expected, !nonescaping)
            } else {
                let saved = checker.allow_fn_param;
                let finish = walk.prepare_next(move |checker, _| {
                    checker.allow_fn_param = saved;
                    Ok(())
                })?;
                checker.allow_fn_param = true;
                walk.publish_next(finish);
                walk.infer(expr, expected)
            }
        })
    }
}
