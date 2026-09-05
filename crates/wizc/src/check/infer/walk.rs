use super::*;

mod calls;
mod constructors;
mod control;
mod direct;
mod expr;
mod method_choice;
mod method_probes;
mod methods;
mod overloads;
mod patterns;
mod places;
mod probes;
#[cfg(test)]
mod tests;
use super::transactions::Transaction;
pub(super) use patterns::StructPattern;

type Action<'a> = Box<dyn FnOnce(&mut Checker<'a>, &mut Walk<'a>) + 'a>;

pub(super) struct Walk<'a> {
    pending: Vec<Action<'a>>,
    values: Vec<Ty>,
    transactions: Vec<Transaction<'a>>,
}

struct Running<'c, 'a> {
    checker: &'c mut Checker<'a>,
    walk: Walk<'a>,
}

impl Drop for Running<'_, '_> {
    fn drop(&mut self) {
        while let Some(mut transaction) = self.walk.transactions.pop() {
            transaction.rollback(self.checker);
        }
    }
}

impl<'a> Walk<'a> {
    pub(super) fn run(checker: &mut Checker<'a>, enter: impl FnOnce(&mut Self)) -> Ty {
        Self::run_with(checker, enter, |walk| {
            assert_eq!(walk.values.len(), 1);
            walk.take()
        })
    }

    pub(super) fn run_empty(checker: &mut Checker<'a>, enter: impl FnOnce(&mut Self)) {
        Self::run_with(checker, enter, |walk| assert!(walk.values.is_empty()));
    }

    fn run_with<T>(
        checker: &mut Checker<'a>,
        enter: impl FnOnce(&mut Self),
        finish: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let walk = Self {
            pending: Vec::new(),
            values: Vec::new(),
            transactions: Vec::new(),
        };
        let mut running = Running { checker, walk };
        enter(&mut running.walk);
        while let Some(action) = running.walk.pending.pop() {
            #[cfg(feature = "stack-profile")]
            crate::stack_profile::sample("check.infer");
            action(running.checker, &mut running.walk);
        }
        assert!(running.walk.transactions.is_empty());
        finish(&mut running.walk)
    }

    fn next(&mut self, action: impl FnOnce(&mut Checker<'a>, &mut Self) + 'a) {
        self.pending.push(Box::new(action));
    }

    fn take(&mut self) -> Ty {
        self.values.pop().expect("an inference result")
    }

    fn result(&mut self, ty: Ty) {
        self.values.push(ty);
    }

    fn discard(&mut self) {
        self.next(|_, walk| {
            walk.take();
        });
    }

    pub(super) fn infer(&mut self, expr: ExprId, expected: Option<Ty>) {
        self.next(move |checker, walk| {
            let potential_events = checker
                .candidate_probe
                .as_ref()
                .map_or(0, |probe| probe.potential_events);
            let span = checker.ast.expr(expr).span;
            let outer = std::mem::replace(&mut checker.span_hint, span);
            let finish_expected = expected.clone();
            walk.next(move |checker, walk| {
                let ty = walk.take();
                checker.span_hint = outer;
                if let Some(expected) = finish_expected {
                    checker.unify_at(&ty, &expected, span, "this expression");
                }
                Self::record(checker, expr, span, &ty, potential_events);
                walk.result(ty);
            });
            walk.expression(checker, expr, expected);
        });
    }

    fn record(checker: &mut Checker<'a>, expr: ExprId, span: Span, ty: &Ty, potential_events: u32) {
        let audit = checker.audit.len();
        checker.audit.push((span, ty.clone()));
        let expr_ty = checker.expr_tys.len();
        checker.expr_tys.push((expr, ty.clone()));
        if let Some(probe) = &mut checker.candidate_probe
            && probe.potential_events > potential_events
        {
            probe.tainted_audit.push(audit);
            probe.tainted_expr_tys.push(expr_ty);
        }
    }

    pub(super) fn argument(&mut self, expr: ExprId, expected: Option<Ty>, nonescaping: bool) {
        self.next(move |checker, walk| {
            if matches!(checker.ast.expr(expr).kind, ExprKind::Closure { .. }) {
                let potential_events = checker
                    .candidate_probe
                    .as_ref()
                    .map_or(0, |probe| probe.potential_events);
                let finish_expected = expected.clone();
                walk.next(move |checker, walk| {
                    let ty = walk.take();
                    let span = checker.ast.expr(expr).span;
                    if let Some(expected) = finish_expected {
                        checker.unify_at(&ty, &expected, span, "this closure");
                    }
                    Self::record(checker, expr, span, &ty, potential_events);
                    walk.result(ty);
                });
                walk.closure(expr, expected, !nonescaping);
            } else {
                let saved = std::mem::replace(&mut checker.allow_fn_param, true);
                walk.next(move |checker, _| checker.allow_fn_param = saved);
                walk.infer(expr, expected);
            }
        });
    }
}
