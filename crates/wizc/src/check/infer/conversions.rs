//! `try` across two error types, converted through the prelude's `ConvertsTo`
//! ([ADR-0158](../../../../../docs/decisions/0158-a-local-interface-argument-owns-its-conformance.md)).

use crate::ast::ExprId;
use crate::check::transaction::copy::{BeforeImage, charge_before_image};
use crate::check::transaction::retire;
use crate::check::types::materialize::Controlled;
use crate::check::types::{ConformanceId, Ty};
use crate::check::world::{BoundScope, Entailment, Evidence, World};
use crate::check::{ArgSource, CallRes, CallTarget};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, RetirementPermit, reserve_vec};
use crate::span::Span;

use super::{CheckResult, Checker, materialize};

/// A `try` whose error and enclosing error were not one type, settled once the body's types are final.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct PendingConversion {
    expr: ExprId,
    from: Ty,
    to: Ty,
    span: Span,
}

impl retire::Retirement for PendingConversion {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        retire::record(budget, [&self.from as &dyn retire::Retirement, &self.to])
    }
}

impl retire::Publication for PendingConversion {
    const ADMISSION_WORK: u64 = 1;
}

impl BeforeImage for PendingConversion {
    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        use crate::check::transaction::retire::Retirement;
        let work = self.retirement_work_in(budget)?;
        let copied = RetirementPermit::new(budget, work)?.try_create(
            || -> Result<Self, CompilerError> {
                charge_before_image(budget)?;
                Ok(Self {
                    expr: self.expr,
                    from: self.from.copy_in(budget)?,
                    to: self.to.copy_in(budget)?,
                    span: self.span,
                })
            },
        )?;
        budget.poll()?;
        Ok(copied.into_inner())
    }
}

impl Checker<'_> {
    /// `try` propagates `from` out of a body whose error type is `to`; a still unknown side unifies with the other.
    pub(super) fn propagate_error(
        &mut self,
        expr: ExprId,
        from: Ty,
        to: Ty,
        span: Span,
    ) -> CheckResult<()> {
        let found = self.shallow(&from)?;
        let wanted = self.shallow(&to)?;
        self.budget.work(2)?;
        let open = |ty: &Ty| matches!(ty, Ty::Var(_) | Ty::Error | Ty::Never);
        if open(&found) || open(&wanted) {
            self.unify_compatible(&from, &to)?;
            return Ok(());
        }
        let prepared = match self
            .conversions
            .prepare_push_in(self.budget, &mut self.resources.conversions)
        {
            Ok(prepared) => prepared,
            Err(error) => return retire::finish(self.budget, (from, to), Err(error)),
        };
        let producer = match prepared.producer() {
            Ok(producer) => producer,
            Err(error) => return retire::finish(self.budget, (from, to), Err(error)),
        };
        producer.publish(|| PendingConversion {
            expr,
            from,
            to,
            span,
        })?;
        Ok(())
    }

    pub(super) fn settle_conversion(&mut self, pending: PendingConversion) -> CheckResult<()> {
        let result = (|| {
            let from = self.resolve(&pending.from)?;
            let to = self.resolve(&pending.to)?;
            let result = (|| {
                if from.agrees_with(&to, &Controlled(self.budget))? {
                    return Ok(());
                }
                if !self.is_resolved(&pending.from)? || !self.is_resolved(&pending.to)? {
                    if !self.unify_compatible(&pending.from, &pending.to)? {
                        self.error(
                            "cannot-infer",
                            pending.span,
                            "the error type here can't be inferred, and `try` needs it to \
                             convert into the function's error type: annotate it",
                        )?;
                    }
                    return Ok(());
                }
                self.convert_error(pending.expr, &from, &to, pending.span)
            })();
            let result = retire::finish(self.budget, to, result);
            retire::finish(self.budget, from, result)
        })();
        retire::finish(self.budget, pending, result)
    }

    fn convert_error(&mut self, expr: ExprId, from: &Ty, to: &Ty, span: Span) -> CheckResult<()> {
        let world = self.world;
        let Some(interface) = world.converts_to() else {
            return self.missing_conversion(from, to, span);
        };
        if let Some(lookups) = self.lookup_dependencies {
            lookups.interface(self.budget, interface)?;
        }
        let args =
            materialize::sequence(self.budget, std::slice::from_ref(to), |ty| self.copy_ty(ty))?;
        let result = (|| {
            let scope = BoundScope {
                traits: &self.param_bounds,
                interfaces: self.active_witnesses(),
            };
            let steps = match world.entails_in(self.budget, from, interface, &args, scope)? {
                Entailment::Holds(steps) => steps,
                Entailment::Missing => return self.missing_conversion(from, to, span),
                // An earlier error already explains a type that failed.
                Entailment::Unknown => return Ok(()),
            };
            let target = match steps[0] {
                Evidence::Bound(bound) => CallTarget::Requirement {
                    interface,
                    requirement: 0,
                    bound,
                },
                Evidence::Conformance(id) => {
                    if let Some(other) = world.competing_conformance_in(
                        self.budget,
                        id,
                        from,
                        interface,
                        &args,
                        scope,
                    )? {
                        return self.ambiguous_conversion(id, other, span);
                    }
                    let Some(function) = world.conformance_info(id).implementations[0] else {
                        // `missing-requirement` already names the conformance.
                        return Ok(());
                    };
                    if !world.fn_info(function).witnesses.is_empty() {
                        let mut nested = Vec::new();
                        reserve_vec(self.budget, &mut nested, &mut 0, steps.len() - 1)?;
                        for step in &steps[1..] {
                            self.budget.work(1)?;
                            nested.push(*step);
                        }
                        self.insert_dictionaries(expr, nested)?;
                    }
                    let type_args = World::head_arguments_in(self.budget, from)?;
                    self.push_call_type_args(expr, type_args)?;
                    CallTarget::Fn(function)
                }
            };
            self.budget.work(1)?;
            drop(steps);
            let mut args = Vec::new();
            reserve_vec(self.budget, &mut args, &mut 0, 1)?;
            args.push(ArgSource::Given(0));
            self.insert_call_resolution(
                expr,
                CallRes {
                    inout_sources: self.empty_inout_sources()?,
                    target,
                    args,
                },
            )
        })();
        retire::finish(self.budget, args, result)
    }

    fn missing_conversion(&mut self, from: &Ty, to: &Ty, span: Span) -> CheckResult<()> {
        let found = self.show(from)?;
        found.retire_in(self.budget, |found| {
            let wanted = self.show(to)?;
            wanted.retire_in(self.budget, |wanted| {
                self.error(
                    "missing-conversion",
                    span,
                    format_args!(
                        "`try` propagates a `{found}` out of a function whose error type is \
                         `{wanted}`, and `{found}` does not conform to `ConvertsTo<{wanted}>`: \
                         declare `conform {found} to ConvertsTo<{wanted}>`, or handle the error \
                         here"
                    ),
                )
            })
        })
    }

    fn ambiguous_conversion(
        &mut self,
        first: ConformanceId,
        second: ConformanceId,
        span: Span,
    ) -> CheckResult<()> {
        let first = self.world.conformance_text_in(self.budget, first)?;
        let second = self.world.conformance_text_in(self.budget, second)?;
        let result = self.error(
            "ambiguous-conversion",
            span,
            format_args!(
                "`try` could convert this error through two conformances, {first} and \
                 {second}: a type converts into another through one conformance, so remove \
                 one of them"
            ),
        );
        let result = retire::finish(self.budget, second, result);
        retire::finish(self.budget, first, result)
    }
}
