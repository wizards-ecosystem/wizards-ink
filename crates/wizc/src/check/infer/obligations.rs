use crate::ast::{self, ExprKind};
use crate::check::traits::{self, Trait, TraitSet};
use crate::check::transaction::copy::BeforeImage;
use crate::check::transaction::retire::{
    self, Publication, Retirement, Transferred, add, finish, prepare_transfer, try_admit_fixed,
};
use crate::check::transaction::{Append, Appended, ControlledSnapshot, Snapshot, TransferredVec};
use crate::check::types::materialize::Controlled;
use crate::check::types::{InterfaceId, Ty, Unifier, WithParams, display_prepaid_in};
use crate::check::world::{BoundScope, BoundWitness, Entailment, TypeLoweringScope, World};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{append_text, copy_text, format_text, text_eq};
use crate::compiler_control::{CompilerError, diagnostics as controlled_diagnostics};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use wizir::ids::ExprId;
use wizir::ids::{BuiltinId, EnumId, ModuleId, StructId};
use wizir::prelude::SECRET;
use wizir::span::Span;

use super::finalize::retire_ty;
use super::primitives::push;
use super::{CheckResult, Checker, materialize};

pub(super) const UNKNOWN_HERE: &str = "the type here isn't known yet: annotate it";

pub(super) const UNKNOWN_ITERABLE: &str = "what this loop iterates isn't known yet: annotate it";

/// A callee's type parameter at one call, which a copy refusal and an interface bound share.
#[derive(Clone, Copy)]
pub(super) struct CallParam {
    pub(super) span: Span,
    pub(super) param: u32,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Demand {
    Discarded,
    Interpolation(Option<wizir::expr::FormatSpec>),
    MapKey,
    SetElement,
    Bound {
        wanted: Trait,
        why: String,
    },
    /// A function's copyable parameter, with the help that says what fits instead.
    Copyable {
        param: u32,
        why: String,
        help: String,
    },
    /// The obligation's type is a tuple of the conforming type and the interface's arguments; `param` is the callee's type parameter it bounds.
    Interface {
        interface: InterfaceId,
        param: u32,
        why: String,
    },
    /// An operator applied to what only a hole produces so far.
    Operator(Operator),
    /// Reported only when the operand's type resolves to something other than `Never` or `Error`.
    Unreached(String),
}

impl Demand {
    fn phase(&self) -> Phase {
        match self {
            Self::Discarded => Phase::Discarded,
            Self::Interpolation(_) => Phase::Interpolation,
            Self::MapKey | Self::SetElement => Phase::HashMembership,
            Self::Bound { .. }
            | Self::Copyable { .. }
            | Self::Interface { .. }
            | Self::Operator(_)
            | Self::Unreached(_) => Phase::Bounds,
        }
    }

    /// Whether this demand failing at the same place already says `weaker` fails.
    fn entails(&self, weaker: &Self) -> bool {
        match (self, weaker) {
            (Self::Interface { param, .. }, Self::Copyable { param: copied, .. }) => {
                param == copied
            }
            (
                Self::Bound { wanted, .. },
                Self::Bound {
                    wanted: implied, ..
                },
            ) => wanted.implied().contains(implied),
            (Self::MapKey | Self::SetElement, Self::Bound { wanted, .. }) => {
                matches!(wanted, Trait::Eq | Trait::Hash)
            }
            _ => false,
        }
    }
}

impl Retirement for Demand {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        match self {
            Self::Bound { why, .. } | Self::Interface { why, .. } | Self::Unreached(why) => {
                add(budget, 1, why.retirement_work_in(budget)?)
            }
            Self::Copyable { why, help, .. } => add(
                budget,
                add(budget, 1, why.retirement_work_in(budget)?)?,
                help.retirement_work_in(budget)?,
            ),
            _ => Ok(1),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Operator {
    Arithmetic { plus: bool },
    CompoundAssign,
    Bitwise(&'static str),
    Negate,
    Flip,
}

impl Operator {
    pub(super) fn accepts(self, ty: &Ty) -> bool {
        match self {
            Self::Arithmetic { .. } | Self::CompoundAssign => {
                matches!(ty, Ty::Int | Ty::Float | Ty::Fixed(_) | Ty::Raw(_))
            }
            Self::Bitwise(_) | Self::Flip => matches!(ty, Ty::Int | Ty::Fixed(_)),
            Self::Negate => match ty {
                Ty::Fixed(kind) => kind.is_signed(),
                _ => matches!(ty, Ty::Int | Ty::Float | Ty::Raw(_)),
            },
        }
    }

    /// The diagnostic code and message for an operand type the operator does not take.
    pub(super) fn rejection(
        self,
        budget: &dyn Budget,
        ty: &Ty,
        shown: &str,
    ) -> Result<(&'static str, String), CompilerError> {
        Ok(match self {
            Self::Arithmetic { plus: true } if matches!(ty, Ty::Str) => (
                "no-string-plus",
                copy_text(
                    budget,
                    "`+` is numeric: combine strings with interpolation: \"{a}{b}\"",
                )?,
            ),
            Self::Arithmetic { .. } => (
                "numeric-op",
                format_text(
                    budget,
                    format_args!("arithmetic works on numeric types, not {shown}"),
                )?,
            ),
            Self::CompoundAssign => (
                "numeric-op",
                format_text(
                    budget,
                    format_args!("compound assignment is numeric: this target is {shown}"),
                )?,
            ),
            Self::Bitwise(spelling) => (
                "numeric-op",
                format_text(
                    budget,
                    format_args!("`{spelling}` works on integer types, not {shown}"),
                )?,
            ),
            Self::Negate => (
                "numeric-op",
                format_text(
                    budget,
                    format_args!("`-` negates a signed integer or a float, not {shown}"),
                )?,
            ),
            Self::Flip => (
                "numeric-op",
                format_text(
                    budget,
                    format_args!("`~` flips the bits of an integer, not {shown}"),
                )?,
            ),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Discarded,
    Interpolation,
    HashMembership,
    Bounds,
}

impl Phase {
    pub(super) const FINALIZATION: [Self; 4] = [
        Self::Discarded,
        Self::Interpolation,
        Self::HashMembership,
        Self::Bounds,
    ];
}

#[derive(Clone, PartialEq, Debug)]
struct Obligation {
    ty: Ty,
    span: Span,
    demand: Demand,
}

impl Retirement for Obligation {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let work = add(budget, 1, self.ty.retirement_work_in(budget)?)?;
        add(budget, work, self.demand.retirement_work_in(budget)?)
    }
}

impl Publication for Obligation {
    const ADMISSION_WORK: u64 = 2;
}

#[derive(PartialEq, Default, Debug)]
pub(super) struct Obligations(Append<Obligation>);

impl Obligations {
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn push_discarded(
        &mut self,
        ty: Ty,
        span: Span,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        self.push_with(ty, span, budget, capacity, || Ok(Demand::Discarded))
    }

    pub(super) fn push_interpolation(
        &mut self,
        ty: Ty,
        span: Span,
        format: Option<wizir::expr::FormatSpec>,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        self.push_with(ty, span, budget, capacity, || {
            Ok(Demand::Interpolation(format))
        })
    }

    pub(super) fn push_map_key(
        &mut self,
        ty: Ty,
        span: Span,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        self.push_with(ty, span, budget, capacity, || Ok(Demand::MapKey))
    }

    pub(super) fn push_set_element(
        &mut self,
        ty: Ty,
        span: Span,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        self.push_with(ty, span, budget, capacity, || Ok(Demand::SetElement))
    }

    pub(super) fn push_operator(
        &mut self,
        ty: Ty,
        span: Span,
        operator: Operator,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        self.push_with(ty, span, budget, capacity, || {
            Ok(Demand::Operator(operator))
        })
    }

    pub(super) fn push_unreached(
        &mut self,
        ty: Ty,
        span: Span,
        message: &str,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        self.push_with(ty, span, budget, capacity, || {
            Ok(Demand::Unreached(try_admit_fixed(budget, || {
                copy_text(budget, message)
            })?))
        })
    }

    pub(super) fn push_bound(
        &mut self,
        ty: Ty,
        span: Span,
        wanted: Trait,
        why: &str,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        self.push_with(ty, span, budget, capacity, || {
            Ok(Demand::Bound {
                wanted,
                why: try_admit_fixed(budget, || copy_text(budget, why))?,
            })
        })
    }

    pub(super) fn push_copyable(
        &mut self,
        ty: Ty,
        at: CallParam,
        why: &str,
        help: &str,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        self.push_with(ty, at.span, budget, capacity, || {
            Ok(Demand::Copyable {
                param: at.param,
                why: try_admit_fixed(budget, || copy_text(budget, why))?,
                help: try_admit_fixed(budget, || copy_text(budget, help))?,
            })
        })
    }

    /// `ty` is the conforming type and the interface's arguments as one tuple, so they resolve together.
    pub(super) fn push_interface(
        &mut self,
        ty: Ty,
        at: CallParam,
        interface: InterfaceId,
        why: &str,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        self.push_with(ty, at.span, budget, capacity, || {
            Ok(Demand::Interface {
                interface,
                param: at.param,
                why: try_admit_fixed(budget, || copy_text(budget, why))?,
            })
        })
    }

    pub(super) fn discard_lookup_bounds(
        &mut self,
        start: usize,
        budget: &dyn Budget,
    ) -> Result<(), CompilerError> {
        for obligation in &self.0[start..] {
            budget.work(1)?;
            assert!(
                matches!(
                    obligation.demand,
                    Demand::Bound { .. } | Demand::Copyable { .. } | Demand::Interface { .. }
                ),
                "a discarded obligation that is a bound or an interface"
            );
        }
        Appended::restore(self, start);
        Ok(())
    }

    pub(super) fn accepts(
        &self,
        context: Context<'_>,
        start: usize,
        phase: Phase,
    ) -> Result<bool, CompilerError> {
        for obligation in &self.0[start..] {
            context.budget.work(1)?;
            if obligation.demand.phase() == phase {
                let diagnostics = context.evaluate(obligation)?;
                let failed = context.fails(&diagnostics);
                if diagnostics.finish_in(context.budget, failed)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    pub(super) fn diagnostics(
        &self,
        context: Context<'_>,
        start: usize,
        phase: Phase,
    ) -> Result<Transferred<Vec<Diagnostic>>, CompilerError> {
        let mut diagnostics = TransferredVec::new(context.budget)?;
        for obligation in &self.0[start..] {
            context.budget.work(1)?;
            if obligation.demand.phase() == phase {
                let found = context.evaluate(obligation)?;
                let subsumed = match context.fails(&found) {
                    Ok(true) => context.stronger_fails_beside(&self.0[start..], obligation),
                    other => other,
                };
                match subsumed {
                    Ok(false) => diagnostics.extend(context.budget, found)?,
                    subsumed => found.finish_in(context.budget, subsumed.map(drop))?,
                }
            }
        }
        Ok(diagnostics.finish())
    }

    fn push_with(
        &mut self,
        ty: Ty,
        span: Span,
        budget: &dyn Budget,
        capacity: &mut u64,
        make: impl FnOnce() -> Result<Demand, CompilerError>,
    ) -> Result<(), CompilerError> {
        let prepared = match self.0.prepare_push_in(budget, capacity) {
            Ok(prepared) => prepared,
            Err(error) => return finish(budget, ty, Err(error)),
        };
        let producer = match prepare_transfer::<Obligation>(budget) {
            Ok(producer) => producer,
            Err(error) => return finish(budget, ty, Err(error)),
        };
        let obligation = producer.try_create(|| {
            Ok(Obligation {
                ty,
                span,
                demand: make()?,
            })
        })?;
        prepared.publish_transferred(obligation)?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) struct Context<'input> {
    pub(super) lookups: Option<&'input crate::check::definitions::LookupRecorder>,
    pub(super) budget: &'input dyn Budget,
    pub(super) world: &'input World,
    pub(super) module: ModuleId,
    pub(super) unifier: &'input Unifier,
    pub(super) bounds: &'input [TraitSet],
    pub(super) witnesses: &'input [BoundWitness],
    pub(super) names: &'input [String],
}

impl Context<'_> {
    fn error(
        &self,
        code: &'static str,
        span: Span,
        message: &str,
    ) -> Result<Transferred<Diagnostic>, CompilerError> {
        crate::check::transaction::retire::diagnostic(
            self.budget,
            Severity::Error,
            code,
            span,
            format_args!("{message}"),
        )
    }

    fn append(
        &self,
        output: &mut TransferredVec<Diagnostic>,
        value: Transferred<Diagnostic>,
    ) -> Result<(), CompilerError> {
        output.push(self.budget, value)
    }

    fn fails(&self, diagnostics: &Transferred<Vec<Diagnostic>>) -> Result<bool, CompilerError> {
        for diagnostic in diagnostics.as_ref() {
            self.budget.work(1)?;
            if diagnostic.severity == Severity::Error {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether a demand entailing `weaker` fails at the same place on the same type, which already says it.
    fn stronger_fails_beside(
        &self,
        obligations: &[Obligation],
        weaker: &Obligation,
    ) -> Result<bool, CompilerError> {
        for other in obligations {
            self.budget.work(1)?;
            if other.span != weaker.span || !other.demand.entails(&weaker.demand) {
                continue;
            }
            // An interface obligation's type is a tuple; the parameter it bounds already names the argument.
            if !matches!(other.demand, Demand::Interface { .. })
                && !self.same_type(other, weaker)?
            {
                continue;
            }
            let found = self.evaluate(other)?;
            let failed = self.fails(&found);
            if found.finish_in(self.budget, failed)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn same_type(&self, left: &Obligation, right: &Obligation) -> Result<bool, CompilerError> {
        let left = self.unifier.resolve_in(&left.ty, self.budget)?;
        let right = match self.unifier.resolve_in(&right.ty, self.budget) {
            Ok(right) => right,
            Err(error) => return Err(retire::reject_owner(self.budget, left, error)),
        };
        let same = left.equal_with(&right, &Controlled(self.budget));
        let same = finish(self.budget, right, same);
        finish(self.budget, left, same)
    }

    fn evaluate(
        &self,
        obligation: &Obligation,
    ) -> Result<Transferred<Vec<Diagnostic>>, CompilerError> {
        self.budget.work(1)?;
        let ty = self.unifier.resolve_in(&obligation.ty, self.budget)?;
        let span = obligation.span;
        let mut diagnostics = TransferredVec::new(self.budget)?;
        match &obligation.demand {
            Demand::Discarded => {
                self.discarded(&ty, span, &mut diagnostics)?;
            }
            Demand::Interpolation(format) => {
                self.interpolation(&ty, format.as_ref(), span, &mut diagnostics)?;
            }
            Demand::Operator(operator) => {
                if !matches!(ty, Ty::Never | Ty::Error) && !operator.accepts(&ty) {
                    let named = WithParams {
                        names: self.world,
                        params: self.names,
                    };
                    let known = self.unifier.known_in(&obligation.ty, self.budget)?;
                    let shown = match display_prepaid_in(&known, &named, self.budget) {
                        Ok(shown) => shown,
                        Err(error) => {
                            return Err(retire::reject_owner(self.budget, known, error));
                        }
                    };
                    finish(self.budget, known, Ok(()))?;
                    let diagnostic = shown.retire_in(self.budget, |shown| {
                        let (code, message) = operator.rejection(self.budget, &ty, shown)?;
                        self.error(code, span, &message)
                    })?;
                    self.append(&mut diagnostics, diagnostic)?;
                }
            }
            Demand::Unreached(message) => {
                if !matches!(ty, Ty::Never | Ty::Error) {
                    let diagnostic =
                        self.error("cannot-infer", span, &copy_text(self.budget, message)?)?;
                    self.append(&mut diagnostics, diagnostic)?;
                }
            }
            Demand::MapKey => {
                if let Some(diagnostic) = self.world.require_hashable_key_in(
                    self.budget,
                    self.module,
                    &ty,
                    self.bounds,
                    self.names,
                    span,
                )? {
                    self.append(&mut diagnostics, diagnostic)?;
                }
            }
            Demand::SetElement => {
                if let Some(diagnostic) = self.world.require_hashable_set_element_in(
                    self.budget,
                    self.module,
                    &ty,
                    self.bounds,
                    self.names,
                    span,
                )? {
                    self.append(&mut diagnostics, diagnostic)?;
                }
            }
            Demand::Bound { wanted, why } => {
                self.missing_bound(&ty, *wanted, why, span, &mut diagnostics)?;
            }
            Demand::Copyable { why, help, .. } => {
                self.copyable(&ty, why, help, span, &mut diagnostics)?;
            }
            Demand::Interface { interface, why, .. } => {
                self.interface_requirement(&ty, *interface, why, span, &mut diagnostics)?;
            }
        }
        Ok(diagnostics.finish())
    }

    fn discarded(
        &self,
        ty: &Ty,
        span: Span,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        if may_discard(ty) {
            return Ok(());
        }
        let named = WithParams {
            names: self.world,
            params: self.names,
        };
        let shown = display_prepaid_in(ty, &named, self.budget)?;
        let diagnostic = shown.retire_in(self.budget, |shown| {
            let cleanup = if self
                .world
                .holds_resource_with_bounds_in(self.budget, ty, self.bounds)?
            {
                ", which runs its cleanup at that point"
            } else {
                ""
            };
            self.error(
                "unused-result",
                span,
                &format_text(
                    self.budget,
                    format_args!(
                        "this {shown} value is unused: a discarded value is written `let _ = ...`{cleanup}"
                    ),
                )?,
            )
        })?;
        let diagnostic = diagnostic.try_continue(self.budget, |diagnostic| {
            let mut edits = controlled_diagnostics::new_edits(self.budget)?;
            let mut edit_capacity = 0;
            controlled_diagnostics::push_edit(
                self.budget,
                &mut edits,
                &mut edit_capacity,
                Span::new(span.start, span.start),
                format_args!("let _ = "),
            )?;
            let mut fixit_capacity = 0;
            controlled_diagnostics::push_fixit(
                self.budget,
                diagnostic,
                &mut fixit_capacity,
                format_args!("prefix it with `let _ =` to discard it on purpose"),
                edits,
                Applicability::MaybeIncorrect,
            )
        })?;
        self.append(diagnostics, diagnostic)
    }

    fn interpolation(
        &self,
        ty: &Ty,
        format: Option<&wizir::expr::FormatSpec>,
        span: Span,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        if !traits::holds_from_in(
            self.budget,
            self.world,
            self.module,
            ty,
            Trait::Show,
            self.bounds,
        )? {
            let diagnostic = self.not_displayable(ty, span)?;
            self.append(diagnostics, diagnostic)?;
        }
        if let Some(spec) = format
            && let Some(diagnostic) = self.check_format(ty, spec, span)?
        {
            self.append(diagnostics, diagnostic)?;
        }

        Ok(())
    }

    fn not_displayable(
        &self,
        ty: &Ty,
        span: Span,
    ) -> Result<Transferred<Diagnostic>, CompilerError> {
        let named = WithParams {
            names: self.world,
            params: self.names,
        };
        let shown = display_prepaid_in(ty, &named, self.budget)?;
        let culprit = self.culprit(ty, Trait::Show)?;
        let blamed = display_prepaid_in(&culprit, &named, self.budget)?;
        shown.retire_in(self.budget, |shown| {
            blamed.retire_in(self.budget, |blamed| {
                let message = if matches!(culprit, Ty::Param(_)) {
                    format_text(
                        self.budget,
                        format_args!(
                            "`{shown}` has no text form: `{blamed}` is a type parameter without a `Show` bound"
                        ),
                    )?
                } else if text_eq(self.budget, blamed, shown)? {
                    format_text(self.budget, format_args!("`{shown}` has no text form"))?
                } else {
                    format_text(
                        self.budget,
                        format_args!("`{shown}` has no text form: `{blamed}` inside it has none"),
                    )?
                };
                self.error("not-displayable", span, &message)
            })
        })
    }

    fn missing_bound(
        &self,
        ty: &Ty,
        wanted: Trait,
        why: &str,
        span: Span,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        if traits::holds_from_in(
            self.budget,
            self.world,
            self.module,
            ty,
            wanted,
            self.bounds,
        )? {
            return Ok(());
        }
        let culprit = self.culprit(ty, wanted)?;
        if wanted == Trait::Eq && matches!(culprit, Ty::Struct(id, _) if id == SECRET) {
            let mut diagnostic = self.error(
                "secret-equality",
                span,
                "`==` on a `Secret` is refused: `secrets.equal(a, b)` reads both operands in full, whatever the first difference",
            )?;
            retire::push_lone_fixit(
                self.budget,
                &mut diagnostic,
                format_args!("write `secrets.equal(a, b)`"),
            )?;
            return self.append(diagnostics, diagnostic);
        }
        let named = WithParams {
            names: self.world,
            params: self.names,
        };
        let shown = display_prepaid_in(ty, &named, self.budget)?;
        let blamed = display_prepaid_in(&culprit, &named, self.budget)?;
        let diagnostic = shown.retire_in(self.budget, |shown| {
            blamed.retire_in(self.budget, |blamed| {
                let detail = match culprit {
                    Ty::Param(_) => {
                        let wanted = wanted.name();
                        let article = if wanted.starts_with(['A', 'E', 'I', 'O', 'U']) {
                            "an"
                        } else {
                            "a"
                        };
                        format_text(
                            self.budget,
                            format_args!(
                                "`{blamed}` is a type parameter without {article} `{wanted}` bound"
                            ),
                        )?
                    }
                    Ty::Float if wanted == Trait::Hash => {
                        copy_text(self.budget, "`Float` is deliberately not hashable")?
                    }
                    Ty::Fn(..) => {
                        format_text(self.budget, format_args!("`{blamed}` is a function"))?
                    }
                    Ty::Struct(id, _)
                        if wanted == Trait::Transfer && self.world.struct_info(id).task_bound =>
                    {
                        format_text(
                            self.budget,
                            format_args!(
                                "`{blamed}` is a component's instance or resource, which stays on the task that created it"
                            ),
                        )?
                    }
                    _ => format_text(self.budget, format_args!("`{blamed}` does not"))?,
                };
                let demand = wanted.requirement();
                self.error(
                    "missing-bound",
                    span,
                    &format_text(
                        self.budget,
                        format_args!("`{shown}` must {demand} here: {why}, but {detail}"),
                    )?,
                )
            })
        })?;
        self.append(diagnostics, diagnostic)?;

        Ok(())
    }

    fn copyable(
        &self,
        ty: &Ty,
        why: &str,
        help: &str,
        span: Span,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        if traits::holds_from_in(
            self.budget,
            self.world,
            self.module,
            ty,
            Trait::Copy,
            self.bounds,
        )? {
            return Ok(());
        }
        let culprit = self.culprit(ty, Trait::Copy)?;
        let named = WithParams {
            names: self.world,
            params: self.names,
        };
        let shown = display_prepaid_in(ty, &named, self.budget)?;
        let blamed = display_prepaid_in(&culprit, &named, self.budget)?;
        let diagnostic = shown.retire_in(self.budget, |shown| {
            blamed.retire_in(self.budget, |blamed| {
                self.takes_copyable(why, help, shown, blamed, &culprit, span)
            })
        })?;
        self.append(diagnostics, diagnostic)
    }

    fn takes_copyable(
        &self,
        why: &str,
        help: &str,
        shown: &str,
        blamed: &str,
        culprit: &Ty,
        span: Span,
    ) -> Result<Transferred<Diagnostic>, CompilerError> {
        let detail = match culprit {
            Ty::Param(_) if shown == blamed => {
                format_text(self.budget, format_args!("`{blamed}` is marked `resource`"))?
            }
            Ty::Param(_) => format_text(
                self.budget,
                format_args!("`{shown}` holds `{blamed}`, which is marked `resource`"),
            )?,
            Ty::Task(_) if shown == blamed => {
                format_text(self.budget, format_args!("`{blamed}` is a moved value"))?
            }
            Ty::Task(_) => format_text(
                self.budget,
                format_args!("`{shown}` holds the moved value `{blamed}`"),
            )?,
            _ if shown == blamed => {
                format_text(self.budget, format_args!("`{blamed}` is a resource"))?
            }
            _ => format_text(
                self.budget,
                format_args!("`{shown}` holds the resource `{blamed}`"),
            )?,
        };
        let mut diagnostic = retire::prepare_diagnostic(
            self.budget,
            Severity::Error,
            "copyable-type-argument",
            span,
        )?
        .create(format_args!("{why}, and {detail}"))?;
        retire::push_lone_fixit(self.budget, &mut diagnostic, format_args!("{help}"))?;
        Ok(diagnostic)
    }

    fn interface_requirement(
        &self,
        ty: &Ty,
        interface: InterfaceId,
        why: &str,
        span: Span,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        let Ty::Tuple(parts) = ty else {
            unreachable!("an interface obligation is a tuple of its type and arguments")
        };
        let (subject, args) = parts.split_first().expect("an interface obligation's type");
        if let Some(lookups) = self.lookups {
            lookups.interface(self.budget, interface)?;
        }
        let answer = self.world.entails_in(
            self.budget,
            subject,
            interface,
            args,
            BoundScope {
                traits: self.bounds,
                interfaces: self.witnesses,
            },
        )?;
        let missing = matches!(answer, Entailment::Missing);
        self.budget.work(1)?;
        drop(answer);
        if missing {
            let diagnostic = self.missing_conformance(subject, interface, args, why, span)?;
            self.append(diagnostics, diagnostic)?;
        }

        Ok(())
    }

    fn culprit(&self, ty: &Ty, wanted: Trait) -> Result<Ty, CompilerError> {
        match traits::blame_from_in(
            self.budget,
            self.world,
            self.module,
            ty,
            wanted,
            self.bounds,
        )? {
            Some(ty) => Ok(ty),
            None => ty.copy_in(self.budget),
        }
    }

    fn missing_conformance(
        &self,
        subject: &Ty,
        interface: InterfaceId,
        args: &[Ty],
        why: &str,
        span: Span,
    ) -> Result<Transferred<Diagnostic>, CompilerError> {
        let named = WithParams {
            names: self.world,
            params: self.names,
        };
        let mut wanted = String::new();
        let mut capacity = 0;
        append_text(
            self.budget,
            &mut wanted,
            &mut capacity,
            &self.world.interface_info(interface).name,
        )?;
        for (index, arg) in args.iter().enumerate() {
            self.budget.work(1)?;
            append_text(
                self.budget,
                &mut wanted,
                &mut capacity,
                if index == 0 { "<" } else { ", " },
            )?;
            let shown = display_prepaid_in(arg, &named, self.budget)?;
            shown.retire_in(self.budget, |shown| {
                append_text(self.budget, &mut wanted, &mut capacity, shown)
            })?;
        }
        if !args.is_empty() {
            append_text(self.budget, &mut wanted, &mut capacity, ">")?;
        }
        let rejection = match self.world.json_interface() {
            Some(json) if json == interface && !matches!(subject, Ty::Param(_)) => {
                let mut seen = Vec::new();
                Some(self.json_rejection(subject, None, &mut seen)?)
            }
            _ => None,
        };
        let shown = display_prepaid_in(subject, &named, self.budget)?;
        let diagnostic = shown.retire_in(self.budget, |shown| {
            let detail = if let Some(rejection) = rejection {
                rejection
            } else if matches!(subject, Ty::Param(_)) {
                format_text(
                    self.budget,
                    format_args!("`{shown}` is a type parameter without a `{wanted}` bound"),
                )?
            } else {
                format_text(
                    self.budget,
                    format_args!("no conformance of `{shown}` to `{wanted}` holds"),
                )?
            };
            self.error(
                "missing-bound",
                span,
                &format_text(
                    self.budget,
                    format_args!("`{shown}` must conform to `{wanted}` here: {why}, but {detail}"),
                )?,
            )
        });
        self.budget.work(1)?;
        drop(wanted);
        diagnostic
    }

    /// What keeps `ty` from having a JSON encoding; `at` says how the part was reached, as `App.run`.
    fn json_rejection(
        &self,
        ty: &Ty,
        at: Option<String>,
        seen: &mut Vec<crate::check::world::Head>,
    ) -> Result<String, CompilerError> {
        let named = WithParams {
            names: self.world,
            params: self.names,
        };
        let part = if let Some(at) = at {
            at
        } else {
            let shown = display_prepaid_in(ty, &named, self.budget)?;
            shown.retire_in(self.budget, |shown| {
                format_text(self.budget, format_args!("`{shown}`"))
            })?
        };

        let kind = match ty {
            Ty::Fn(..) => "a function",
            Ty::Task(_) => "a task handle",
            Ty::Chan(_) => "a channel",
            Ty::Param(_) => {
                return format_text(
                    self.budget,
                    format_args!("{part} is a type parameter without a `Json` bound"),
                );
            }
            Ty::Raw(_) => {
                return format_text(
                    self.budget,
                    format_args!(
                        "{part} is a raw float, which has no JSON encoding until it is converted to a finite `Float`"
                    ),
                );
            }
            Ty::Tuple(_) => {
                return format_text(
                    self.budget,
                    format_args!(
                        "{part} is a tuple, which has no JSON encoding: a struct names the parts an object writes"
                    ),
                );
            }
            Ty::Map(key, value) => {
                if !matches!(**key, Ty::Str) {
                    return format_text(
                        self.budget,
                        format_args!(
                            "{part} has keys that are not `String`, and the keys of a JSON object are strings"
                        ),
                    );
                }
                if !self.has_json_codec(value)? {
                    return self.json_rejection(value, None, seen);
                }
                return format_text(
                    self.budget,
                    format_args!(
                        "{part} has values that are not `Copy`, and reading a map copies its values in"
                    ),
                );
            }
            Ty::List(element) => {
                if !self.has_json_codec(element)? {
                    return self.json_rejection(element, None, seen);
                }
                "a list"
            }
            Ty::Struct(id, args) => {
                if let Some(rejection) = self.json_struct_rejection(&part, *id, args, seen)? {
                    return Ok(rejection);
                }
                "a struct"
            }
            Ty::Enum(id, args) => {
                if let Some(rejection) = self.json_enum_rejection(&part, *id, args, seen)? {
                    return Ok(rejection);
                }
                "an enum"
            }
            _ => {
                return format_text(self.budget, format_args!("{part} has no JSON encoding"));
            }
        };
        format_text(
            self.budget,
            format_args!("{part} is {kind}, which has no JSON encoding"),
        )
    }

    fn json_struct_rejection(
        &self,
        part: &str,
        id: StructId,
        args: &[Ty],
        seen: &mut Vec<crate::check::world::Head>,
    ) -> Result<Option<String>, CompilerError> {
        let info = self.world.struct_info(id);
        if info.resource {
            return format_text(
                self.budget,
                format_args!("{part} is a resource, which is not data and has no JSON encoding"),
            )
            .map(Some);
        }
        if info.opaque {
            return format_text(
                self.budget,
                format_args!("{part} is opaque, and its representation has no JSON encoding"),
            )
            .map(Some);
        }
        if self.world.declared_by_program(info.module) && !self.world.imports_json(info.module) {
            return self.unimported(part, info.module).map(Some);
        }
        let head = crate::check::world::Head::Struct(id);
        if !seen.contains(&head) {
            seen.push(head);
            for arg in args {
                if !self.has_json_codec(arg)? {
                    return self.json_rejection(arg, None, seen).map(Some);
                }
            }
            for (field, field_ty) in &info.fields {
                let actual = field_ty.instantiate_with(args, &Controlled(self.budget))?;
                if !self.has_json_codec(&actual)? {
                    let at = format_text(self.budget, format_args!("`{}.{field}`", info.name))?;
                    return self.json_rejection(&actual, Some(at), seen).map(Some);
                }
            }
        }

        Ok(None)
    }

    fn json_enum_rejection(
        &self,
        part: &str,
        id: EnumId,
        args: &[Ty],
        seen: &mut Vec<crate::check::world::Head>,
    ) -> Result<Option<String>, CompilerError> {
        let info = self.world.enum_info(id);
        if info.opaque {
            return format_text(
                self.budget,
                format_args!("{part} is opaque, and its representation has no JSON encoding"),
            )
            .map(Some);
        }
        if self.world.declared_by_program(info.module) && !self.world.imports_json(info.module) {
            return self.unimported(part, info.module).map(Some);
        }
        let head = crate::check::world::Head::Enum(id);
        if !seen.contains(&head) {
            seen.push(head);
            for arg in args {
                if !self.has_json_codec(arg)? {
                    return self.json_rejection(arg, None, seen).map(Some);
                }
            }
            for (variant, payload) in &info.variants {
                for part_ty in payload {
                    let actual = part_ty.instantiate_with(args, &Controlled(self.budget))?;
                    if !self.has_json_codec(&actual)? {
                        let at = format_text(
                            self.budget,
                            format_args!("the payload of `{}.{variant}`", info.name),
                        )?;
                        return self.json_rejection(&actual, Some(at), seen).map(Some);
                    }
                }
            }
        }

        Ok(None)
    }

    fn has_json_codec(&self, ty: &Ty) -> Result<bool, CompilerError> {
        let Some(json) = self.world.json_interface() else {
            return Ok(false);
        };
        let answer = self.world.entails_in(
            self.budget,
            ty,
            json,
            &[],
            BoundScope {
                traits: self.bounds,
                interfaces: self.witnesses,
            },
        )?;
        Ok(!matches!(answer, Entailment::Missing))
    }

    fn unimported(&self, part: &str, module: ModuleId) -> Result<String, CompilerError> {
        let name = &self.world.module(module).name;
        format_text(
            self.budget,
            format_args!(
                "{part} is declared in module `{name}`, which does not import `std.json`, and only the types of a module that imports it have JSON encodings"
            ),
        )
    }

    fn check_format(
        &self,
        ty: &Ty,
        spec: &wizir::expr::FormatSpec,
        span: Span,
    ) -> Result<Option<Transferred<Diagnostic>>, CompilerError> {
        self.budget.work(1)?;
        let is_int = matches!(ty, Ty::Int | Ty::Fixed(_));
        let is_float = matches!(ty, Ty::Float);
        let is_num = is_int || is_float;
        if matches!(ty, Ty::Error | Ty::Never) {
            return Ok(None);
        }
        let named = WithParams {
            names: self.world,
            params: self.names,
        };
        let shown = display_prepaid_in(ty, &named, self.budget)?;
        shown.retire_in(self.budget, |shown| {
            let wrong = match spec.kind {
                Some(
                    wizir::expr::FmtKind::HexLower
                    | wizir::expr::FmtKind::HexUpper
                    | wizir::expr::FmtKind::Binary,
                ) if !is_int => format_text(
                    self.budget,
                    format_args!("hex and binary formats need an integer: this is {shown}"),
                )?,
                Some(wizir::expr::FmtKind::Scientific | wizir::expr::FmtKind::Percent)
                    if !is_float =>
                {
                    format_text(
                        self.budget,
                        format_args!("`e` and `%` formats need Float: this is {shown}"),
                    )?
                }
                Some(kind)
                    if spec.comma
                        && matches!(
                            kind,
                            wizir::expr::FmtKind::HexLower
                                | wizir::expr::FmtKind::HexUpper
                                | wizir::expr::FmtKind::Binary
                                | wizir::expr::FmtKind::Scientific
                        ) =>
                {
                    copy_text(
                        self.budget,
                        "`,` groups thousands, which base 16, base 2 and an exponent do not have",
                    )?
                }
                _ if spec.precision.is_some() && !is_float => format_text(
                    self.budget,
                    format_args!("`.N` fixes decimal digits on Float: this is {shown}"),
                )?,
                _ if (spec.comma || spec.plus || spec.zero) && !is_num => format_text(
                    self.budget,
                    format_args!("`,`, `+`, and zero-padding are numeric: this is {shown}"),
                )?,
                _ => return Ok(None),
            };
            Ok(Some(self.error("bad-format-for-type", span, &wrong)?))
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum UnresolvedCall<'text> {
    Function(&'text str),
    Method(&'text str),
}

impl Snapshot<Obligations> for Appended {
    type Prepared = usize;
    type Saved = usize;

    fn prepare(value: &Obligations) -> Self::Prepared {
        Self::prepare(&value.0)
    }
    fn open(value: &mut Obligations, prepared: Self::Prepared) -> Self::Saved {
        Self::open(&mut value.0, prepared)
    }

    fn restore(value: &mut Obligations, saved: Self::Saved) {
        Self::restore(&mut value.0, saved);
    }
}

impl ControlledSnapshot<Obligations> for Appended {
    fn prepare_in(
        budget: &dyn Budget,
        value: &Obligations,
    ) -> Result<Self::Prepared, CompilerError> {
        Self::prepare_in(budget, &value.0)
    }

    fn settlement_work(
        budget: &dyn Budget,
        value: &Obligations,
        saved: &usize,
        rollback: bool,
    ) -> Result<u64, CompilerError> {
        Self::settlement_work(budget, &value.0, saved, rollback)
    }
}

impl Checker<'_> {
    pub(super) fn require(
        &mut self,
        ty: &Ty,
        wanted: Trait,
        span: Span,
        why: impl AsRef<str>,
    ) -> CheckResult<()> {
        let ty = self.copy_ty(ty)?;
        self.push_bound_obligation(ty, span, wanted, why.as_ref())
    }

    /// `widenable` names the parameters of a function a program can edit, so a refused argument's help can name the one to mark.
    pub(super) fn instantiate(
        &mut self,
        bounds: &[TraitSet],
        what: &str,
        widenable: Option<&[String]>,
    ) -> CheckResult<Vec<Ty>> {
        let args = self.fresh_many(bounds.len())?;
        let span = self.span_hint;
        self.require_bounds(&args, bounds, what, widenable, span)?;
        Ok(args)
    }

    pub(super) fn call_type_args(&self, expr: ExprId) -> CheckResult<Vec<ast::TypeId>> {
        self.budget.work(1)?;
        match &self.ast.expr(expr).kind {
            ExprKind::Call { type_args, .. } | ExprKind::MethodCall { type_args, .. } => {
                materialize::sequence(self.budget, type_args, |id| Ok(*id))
            }
            _ => Ok(Vec::new()),
        }
    }

    pub(super) fn instantiate_for_call(
        &mut self,
        expr: ExprId,
        bounds: &[TraitSet],
        what: &str,
        widenable: Option<&[String]>,
        span: Span,
    ) -> CheckResult<Vec<Ty>> {
        let written = self.call_type_args(expr)?;
        if written.is_empty() {
            return self.instantiate(bounds, what, widenable);
        }
        let found = written.len();
        let mut args = Vec::new();
        let mut capacity = 0;
        for arg in written {
            self.budget.work(1)?;
            let ty = self.lower_type(arg)?;
            push(self.budget, &mut args, &mut capacity, ty)?;
        }
        if found != bounds.len() {
            self.budget.work(40)?;
            self.error(
                "type-arity",
                span,
                format_text(
                    self.budget,
                    format_args!(
                        "`{what}` takes {} type argument{}, found {found}",
                        bounds.len(),
                        if bounds.len() == 1 { "" } else { "s" }
                    ),
                )?,
            )?;
            for ty in args.iter().skip(bounds.len()) {
                retire_ty(self.budget, ty)?;
            }
            args.truncate(bounds.len());
            let remaining = bounds.len().saturating_sub(args.len());
            for ty in self.fresh_many(remaining)? {
                push(self.budget, &mut args, &mut capacity, ty)?;
            }
        }
        self.require_bounds(&args, bounds, what, widenable, span)?;
        Ok(args)
    }

    pub(super) fn builtin_bounds(&self, id: BuiltinId) -> CheckResult<Vec<TraitSet>> {
        self.world.builtin_param_bounds_in(id, self.budget)
    }

    pub(super) fn lower_type(&mut self, ty: ast::TypeId) -> CheckResult<Ty> {
        if let Some(lookups) = self.lookup_dependencies {
            lookups.type_tree(
                self.budget,
                self.module_id,
                self.ast,
                ty,
                &self.generic_names,
            )?;
        }
        let generics = self.generic_names.copy_in(self.budget)?;
        let world = self.world;
        let bounds = self.param_bounds.copy_in(self.budget)?;
        // A bare function type written in a body leaves its row to inference.
        let (lowered, diagnostics) = world.lower_type(
            self.budget,
            TypeLoweringScope {
                module_id: self.module_id,
                module: self.ast,
                generics: &generics,
                bounds: &bounds,
            },
            ty,
            &mut || self.fresh_row(),
        )?;
        self.extend_diagnostics(diagnostics)?;
        Ok(lowered)
    }

    pub(super) fn already_failed(&self, span: Span) -> CheckResult<bool> {
        for diagnostic in &self.tables.diagnostics {
            self.budget.work(1)?;
            if diagnostic.severity == crate::diagnostics::Severity::Error
                && ((span.start <= diagnostic.span.start && diagnostic.span.end <= span.end)
                    || (diagnostic.span.start <= span.start && span.end <= diagnostic.span.end))
            {
                return Ok(true);
            }
        }
        if self.inside_rejected_variant_call(span)? {
            return Ok(true);
        }
        self.holds_a_mark(span)
    }

    pub(super) fn holds_a_mark(&self, span: Span) -> CheckResult<bool> {
        for expr in &self.ast.exprs {
            self.budget.work(1)?;
            if matches!(expr.kind, ExprKind::Missing(_))
                && span.start <= expr.span.start
                && expr.span.end <= span.end
            {
                return Ok(true);
            }
            if let ExprKind::Block(block) = &expr.kind {
                for statement in &block.statements {
                    self.budget.work(1)?;
                    if matches!(statement.kind, ast::StmtKind::RejectedFunction(_))
                        && span.start <= statement.span.start
                        && statement.span.end <= span.end
                    {
                        return Ok(true);
                    }
                }
            }
        }
        for pat in &self.ast.pats {
            self.budget.work(1)?;
            if matches!(pat.kind, ast::PatKind::Missing(_))
                && span.start <= pat.span.start
                && pat.span.end <= span.end
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether a type is a variable a hole's type or a hole root holds.
    pub(super) fn hole_open(&self, ty: &Ty) -> CheckResult<bool> {
        let Ty::Var(var) = self.shallow(ty)? else {
            return Ok(false);
        };
        for root in self
            .holes_found
            .iter()
            .map(|(_, ty)| ty)
            .chain(self.hole_roots.iter())
        {
            self.budget.work(1)?;
            if self.unifier.occurs_in(var, root, self.budget)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// An overloaded call is unreached if its selecting operand has a hole's type, is `Never`, or diverges.
    pub(super) fn unreached_call(
        &mut self,
        selecting: ExprId,
        first: &Ty,
        call: UnresolvedCall<'_>,
        span: Span,
    ) -> CheckResult<Option<Ty>> {
        if self.hole_open(first)? {
            let message = self.unresolved_call(call)?;
            return self.unreached(first, span, &message).map(Some);
        }
        if matches!(self.shallow(first)?, Ty::Never)
            || crate::check::diverges(&self.tables, self.ast, selecting)
        {
            return materialize::never_type(self.budget).map(Some);
        }
        Ok(None)
    }

    pub(super) fn unresolved_call(&self, call: UnresolvedCall<'_>) -> CheckResult<String> {
        let (subject, name) = match call {
            UnresolvedCall::Function(name) => ("the type here", name),
            UnresolvedCall::Method(name) => ("the receiver's type", name),
        };
        format_text(
            self.budget,
            format_args!("{subject} isn't known yet, so `{name}` can't be resolved: annotate it"),
        )
    }

    fn require_bounds(
        &mut self,
        args: &[Ty],
        bounds: &[TraitSet],
        what: &str,
        widenable: Option<&[String]>,
        span: Span,
    ) -> CheckResult<()> {
        for (index, (arg, wanted)) in args.iter().zip(bounds).enumerate() {
            self.budget.work(1)?;
            for &bound in wanted {
                self.budget.work(1)?;
                if bound != Trait::Copy {
                    let why = format_text(self.budget, format_args!("`{what}` needs it"))?;
                    self.require(arg, bound, span, why)?;
                } else if !wanted.implies_copy() {
                    self.require_copyable(
                        arg,
                        what,
                        index,
                        widenable.and_then(|names| names.get(index)),
                        span,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn require_copyable(
        &mut self,
        arg: &Ty,
        what: &str,
        index: usize,
        param: Option<&String>,
        span: Span,
    ) -> CheckResult<()> {
        let index = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
        let why = format_text(self.budget, format_args!("`{what}` takes copyable values"))?;
        let help = match param {
            Some(param) => format_text(
                self.budget,
                format_args!(
                    "if `{what}` uses each value exactly once, its author can write `<resource {param}>`"
                ),
            )?,
            None => format_text(
                self.budget,
                format_args!(
                    "`{what}` comes with the language and takes only copyable values: consume the resources with a `for` loop, `pop` or `remove`"
                ),
            )?,
        };
        let ty = self.copy_ty(arg)?;
        self.push_copyable_obligation(ty, CallParam { span, param: index }, &why, &help)
    }

    fn inside_rejected_variant_call(&self, span: Span) -> CheckResult<bool> {
        for expr in &self.ast.exprs {
            self.budget.work(1)?;
            if let ExprKind::MethodCall { name, .. } = &expr.kind
                && expr.span.start <= span.start
                && span.end <= expr.span.end
            {
                for diagnostic in &self.tables.diagnostics {
                    self.budget.work(1)?;
                    if diagnostic.code == "unknown-variant" && diagnostic.span == name.span {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }
}

/// A function's type parameter names, when the function is in the program rather than the standard library, so its author can widen one.
pub(super) fn widenable<'info>(
    world: &World,
    info: &'info crate::check::world::FnInfo,
) -> Option<&'info [String]> {
    (info.module.0 as usize >= wizir::language::std_modules()
        && !world.is_standard_module(info.module))
    .then_some(info.generic_names.as_slice())
}

pub(super) fn may_discard(ty: &Ty) -> bool {
    ty.is_unit() || matches!(ty, Ty::Never | Ty::Error)
}
