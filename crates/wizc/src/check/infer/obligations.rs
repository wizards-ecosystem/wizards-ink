use crate::ast;
use crate::check::traits::{self, Trait, TraitSet};
use crate::check::transaction::retire::{
    Publication, Retirement, Transferred, add, finish, prepare_transfer, try_admit_fixed,
};
use crate::check::transaction::{Append, Appended, ControlledSnapshot, Snapshot, TransferredVec};
use crate::check::types::materialize::Controlled;
use crate::check::types::{InterfaceId, ModuleId, Ty, Unifier, WithParams, display_prepaid_in};
use crate::check::world::{BoundScope, BoundWitness, Entailment, World};
use crate::compiler_control::CompilerError;
use crate::compiler_control::diagnostics as controlled_diagnostics;
use crate::compiler_control::materialize::{Budget, append_text, copy_text, format_text, text_eq};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use crate::span::Span;

#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Requirement {
    Discarded,
    Interpolation(Option<ast::FormatSpec>),
    MapKey,
    SetElement,
    Bound {
        wanted: Trait,
        why: String,
    },
    /// The obligation's type is a tuple of the conforming type and the
    /// interface's arguments.
    Interface {
        interface: InterfaceId,
        why: String,
    },
    /// An operator applied to what only a hole produces so far: its operand
    /// type has to be one the operator takes once the hole is settled.
    Operator(Operator),
    /// Reported only when the operand's type resolves to something other than `Never` or `Error`.
    Unreached(String),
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
                Ty::Fixed(kind) => kind.signed(),
                _ => matches!(ty, Ty::Int | Ty::Float | Ty::Raw(_)),
            },
        }
    }

    /// The diagnostic code and message for an operand type the operator does
    /// not take.
    pub(super) fn refusal(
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

impl Requirement {
    fn phase(&self) -> Phase {
        match self {
            Self::Discarded => Phase::Discarded,
            Self::Interpolation(_) => Phase::Interpolation,
            Self::MapKey | Self::SetElement => Phase::HashMembership,
            Self::Bound { .. }
            | Self::Interface { .. }
            | Self::Operator(_)
            | Self::Unreached(_) => Phase::Bounds,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
struct Obligation {
    ty: Ty,
    span: Span,
    requirement: Requirement,
}

impl Retirement for Requirement {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        match self {
            Self::Bound { why, .. } | Self::Interface { why, .. } | Self::Unreached(why) => {
                add(budget, 1, why.retirement_work_in(budget)?)
            }
            _ => Ok(1),
        }
    }
}

impl Retirement for Obligation {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let work = add(budget, 1, self.ty.retirement_work_in(budget)?)?;
        add(budget, work, self.requirement.retirement_work_in(budget)?)
    }
}

impl Publication for Obligation {
    const ADMISSION_WORK: u64 = 2;
}

#[derive(PartialEq, Default, Debug)]
pub(super) struct Obligations(Append<Obligation>);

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
        value: &Obligations,
        budget: &dyn Budget,
    ) -> Result<Self::Prepared, CompilerError> {
        Self::prepare_in(&value.0, budget)
    }

    fn settlement_work(
        value: &Obligations,
        saved: &usize,
        rollback: bool,
        budget: &dyn Budget,
    ) -> Result<u64, CompilerError> {
        Self::settlement_work(&value.0, saved, rollback, budget)
    }
}

impl Obligations {
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    fn push_with(
        &mut self,
        ty: Ty,
        span: Span,
        budget: &dyn Budget,
        capacity: &mut u64,
        make: impl FnOnce() -> Result<Requirement, CompilerError>,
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
                requirement: make()?,
            })
        })?;
        prepared.publish_transferred(obligation)?;
        Ok(())
    }

    pub(super) fn push_discarded(
        &mut self,
        ty: Ty,
        span: Span,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        self.push_with(ty, span, budget, capacity, || Ok(Requirement::Discarded))
    }

    pub(super) fn push_interpolation(
        &mut self,
        ty: Ty,
        span: Span,
        format: Option<ast::FormatSpec>,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        self.push_with(ty, span, budget, capacity, || {
            Ok(Requirement::Interpolation(format))
        })
    }

    pub(super) fn push_map_key(
        &mut self,
        ty: Ty,
        span: Span,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        self.push_with(ty, span, budget, capacity, || Ok(Requirement::MapKey))
    }

    pub(super) fn push_set_element(
        &mut self,
        ty: Ty,
        span: Span,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        self.push_with(ty, span, budget, capacity, || Ok(Requirement::SetElement))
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
            Ok(Requirement::Operator(operator))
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
            Ok(Requirement::Unreached(try_admit_fixed(budget, || {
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
            Ok(Requirement::Bound {
                wanted,
                why: try_admit_fixed(budget, || copy_text(budget, why))?,
            })
        })
    }

    /// `ty` is the conforming type followed by the interface's arguments, as
    /// one tuple, so they resolve together.
    pub(super) fn push_interface(
        &mut self,
        ty: Ty,
        span: Span,
        interface: InterfaceId,
        why: &str,
        budget: &dyn Budget,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        self.push_with(ty, span, budget, capacity, || {
            Ok(Requirement::Interface {
                interface,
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
            assert!(matches!(
                obligation.requirement,
                Requirement::Bound { .. } | Requirement::Interface { .. }
            ));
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
            if obligation.requirement.phase() == phase {
                let diagnostics = context.evaluate(obligation)?;
                let accepted = (|| {
                    for diagnostic in diagnostics.as_ref() {
                        context.budget.work(1)?;
                        if diagnostic.severity == Severity::Error {
                            return Ok(false);
                        }
                    }
                    Ok(true)
                })();
                if !diagnostics.finish_in(context.budget, accepted)? {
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
            if obligation.requirement.phase() == phase {
                let found = context.evaluate(obligation)?;
                diagnostics.extend(context.budget, found)?;
            }
        }
        Ok(diagnostics.finish())
    }
}

pub(super) struct Context<'lookups> {
    pub(super) lookups: Option<&'lookups crate::check::definitions::LookupRecorder>,
    pub(super) budget: &'lookups dyn Budget,
    pub(super) world: &'lookups World,
    pub(super) module: ModuleId,
    pub(super) unifier: &'lookups Unifier,
    pub(super) bounds: &'lookups [TraitSet],
    pub(super) witnesses: &'lookups [BoundWitness],
    pub(super) names: &'lookups [String],
}

pub(super) fn may_discard(ty: &Ty) -> bool {
    ty.is_unit() || matches!(ty, Ty::Never | Ty::Error)
}

impl Context<'_> {
    fn error(
        &self,
        code: &'static str,
        span: Span,
        message: String,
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

    fn evaluate(
        &self,
        obligation: &Obligation,
    ) -> Result<Transferred<Vec<Diagnostic>>, CompilerError> {
        self.budget.work(1)?;
        let ty = self.unifier.resolve_in(&obligation.ty, self.budget)?;
        let span = obligation.span;
        let mut diagnostics = TransferredVec::new(self.budget)?;
        match &obligation.requirement {
            Requirement::Discarded => {
                if !may_discard(&ty) {
                    let shown = display_prepaid_in(&ty, self.world, self.budget)?;
                    let diagnostic = shown.retire_in(self.budget, |shown| {
                        self.error(
                            "unused-result",
                            span,
                            format_text(self.budget, format_args!(
                                "this {shown} value is unused: a discarded value is written `let _ = ...`{}",
                                if self.world.holds_resource_in(self.budget, &ty)? {
                                    ", which runs its cleanup at that point"
                                } else {
                                    ""
                                }
                            ))?,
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
                    self.append(&mut diagnostics, diagnostic)?;
                }
            }
            Requirement::Interpolation(format) => {
                if !traits::holds_from_in(
                    self.budget,
                    self.world,
                    self.module,
                    &ty,
                    Trait::Show,
                    self.bounds,
                )? {
                    let shown = display_prepaid_in(&ty, self.world, self.budget)?;
                    let culprit = match traits::blame_from_in(
                        self.budget,
                        self.world,
                        self.module,
                        &ty,
                        Trait::Show,
                        self.bounds,
                    )? {
                        Some(ty) => ty,
                        None => ty.copy_in(self.budget)?,
                    };
                    let blamed = display_prepaid_in(&culprit, self.world, self.budget)?;
                    let diagnostic = shown.retire_in(self.budget, |shown| {
                        blamed.retire_in(self.budget, |blamed| {
                            let message = if matches!(culprit, Ty::Param(_)) {
                                format_text(
                                    self.budget,
                                    format_args!(
                                        "`{shown}` has no text form: `{blamed}` is a type parameter without a `Show` bound"
                                    ),
                                )?
                            } else if text_eq(self.budget, blamed, shown)? {
                                format_text(
                                    self.budget,
                                    format_args!("`{shown}` has no text form"),
                                )?
                            } else {
                                format_text(
                                    self.budget,
                                    format_args!(
                                        "`{shown}` has no text form: `{blamed}` inside it has none"
                                    ),
                                )?
                            };
                            self.error("not-displayable", span, message)
                        })
                    })?;
                    self.append(&mut diagnostics, diagnostic)?;
                }
                if let Some(spec) = format
                    && let Some(diagnostic) = self.check_format(&ty, spec, span)?
                {
                    self.append(&mut diagnostics, diagnostic)?;
                }
            }
            Requirement::Operator(operator) => {
                if !matches!(ty, Ty::Never | Ty::Error) && !operator.accepts(&ty) {
                    let named = WithParams {
                        names: self.world,
                        params: self.names,
                    };
                    let shown = display_prepaid_in(&ty, &named, self.budget)?;
                    let diagnostic = shown.retire_in(self.budget, |shown| {
                        let (code, message) = operator.refusal(self.budget, &ty, shown)?;
                        self.error(code, span, message)
                    })?;
                    self.append(&mut diagnostics, diagnostic)?;
                }
            }
            Requirement::Unreached(message) => {
                if !matches!(ty, Ty::Never | Ty::Error) {
                    let diagnostic =
                        self.error("cannot-infer", span, copy_text(self.budget, message)?)?;
                    self.append(&mut diagnostics, diagnostic)?;
                }
            }
            Requirement::MapKey => {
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
            Requirement::SetElement => {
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
            Requirement::Bound { wanted, why } => {
                if traits::holds_from_in(
                    self.budget,
                    self.world,
                    self.module,
                    &ty,
                    *wanted,
                    self.bounds,
                )? {
                    return Ok(diagnostics.finish());
                }
                let culprit = match traits::blame_from_in(
                    self.budget,
                    self.world,
                    self.module,
                    &ty,
                    *wanted,
                    self.bounds,
                )? {
                    Some(ty) => ty,
                    None => ty.copy_in(self.budget)?,
                };
                let named = WithParams {
                    names: self.world,
                    params: self.names,
                };
                let shown = display_prepaid_in(&ty, &named, self.budget)?;
                let blamed = display_prepaid_in(&culprit, &named, self.budget)?;
                let diagnostic = shown.retire_in(self.budget, |shown| {
                    blamed.retire_in(self.budget, |blamed| {
                        let detail = match culprit {
                            Ty::Param(_) => {
                                let wanted = wanted.name();
                                let article =
                                    if wanted.starts_with(['A', 'E', 'I', 'O', 'U']) {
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
                            Ty::Float if *wanted == Trait::Hash => {
                                copy_text(self.budget, "`Float` is deliberately not hashable")?
                            }
                            Ty::Fn(..) => format_text(
                                self.budget,
                                format_args!("`{blamed}` is a function"),
                            )?,
                            _ => {
                                format_text(self.budget, format_args!("`{blamed}` does not"))?
                            }
                        };
                        let requirement = wanted.requirement();
                        self.error(
                            "missing-bound",
                            span,
                            format_text(
                                self.budget,
                                format_args!(
                                    "`{shown}` must {requirement} here: {why}, but {detail}"
                                ),
                            )?,
                        )
                    })
                })?;
                self.append(&mut diagnostics, diagnostic)?;
            }
            Requirement::Interface { interface, why } => {
                let Ty::Tuple(parts) = &ty else {
                    unreachable!("an interface obligation is a tuple of its type and arguments")
                };
                let (subject, args) = parts.split_first().expect("an interface obligation's type");
                if let Some(lookups) = self.lookups {
                    lookups.interface(self.budget, *interface)?;
                }
                let answer = self.world.entails_in(
                    self.budget,
                    subject,
                    *interface,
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
                    let diagnostic =
                        self.missing_conformance(subject, *interface, args, why, span)?;
                    self.append(&mut diagnostics, diagnostic)?;
                }
            }
        }
        Ok(diagnostics.finish())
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
        let refusal = match self.world.json_interface() {
            Some(json) if json == interface && !matches!(subject, Ty::Param(_)) => {
                let mut seen = Vec::new();
                Some(self.json_refusal(subject, None, &mut seen)?)
            }
            _ => None,
        };
        let shown = display_prepaid_in(subject, &named, self.budget)?;
        let diagnostic = shown.retire_in(self.budget, |shown| {
            let detail = if let Some(refusal) = refusal {
                refusal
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
                format_text(
                    self.budget,
                    format_args!("`{shown}` must conform to `{wanted}` here: {why}, but {detail}"),
                )?,
            )
        });
        self.budget.work(1)?;
        drop(wanted);
        diagnostic
    }

    /// What keeps `ty` from having a JSON encoding, named down to the part
    /// that has none: `at` says how the part was reached, as `App.run`.
    fn json_refusal(
        &self,
        ty: &Ty,
        at: Option<String>,
        seen: &mut Vec<crate::check::world::Head>,
    ) -> Result<String, CompilerError> {
        let named = WithParams {
            names: self.world,
            params: self.names,
        };
        let part = match at {
            Some(at) => at,
            None => {
                let shown = display_prepaid_in(ty, &named, self.budget)?;
                shown.retire_in(self.budget, |shown| {
                    format_text(self.budget, format_args!("`{shown}`"))
                })?
            }
        };
        let has_codec = |ty: &Ty| -> Result<bool, CompilerError> {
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
                if !has_codec(value)? {
                    return self.json_refusal(value, None, seen);
                }
                return format_text(
                    self.budget,
                    format_args!(
                        "{part} has values that are not `Copy`, and reading a map copies its values in"
                    ),
                );
            }
            Ty::List(element) => {
                if !has_codec(element)? {
                    return self.json_refusal(element, None, seen);
                }
                "a list"
            }
            Ty::Struct(id, args) => {
                let info = self.world.struct_info(*id);
                if info.is_resource {
                    return format_text(
                        self.budget,
                        format_args!(
                            "{part} is a resource, which is not data and has no JSON encoding"
                        ),
                    );
                }
                if info.is_opaque {
                    return format_text(
                        self.budget,
                        format_args!(
                            "{part} is opaque, and its representation has no JSON encoding"
                        ),
                    );
                }
                if self.world.declared_by_program(info.module)
                    && !self.world.imports_json(info.module)
                {
                    return self.unimported(&part, info.module);
                }
                let head = crate::check::world::Head::Struct(*id);
                if !seen.contains(&head) {
                    seen.push(head);
                    for arg in args {
                        if !has_codec(arg)? {
                            return self.json_refusal(arg, None, seen);
                        }
                    }
                    for (field, field_ty) in &info.fields {
                        let actual = field_ty.instantiate_for(&Controlled(self.budget), args)?;
                        if !has_codec(&actual)? {
                            let at =
                                format_text(self.budget, format_args!("`{}.{field}`", info.name))?;
                            return self.json_refusal(&actual, Some(at), seen);
                        }
                    }
                }
                "a struct"
            }
            Ty::Enum(id, args) => {
                let info = self.world.enum_info(*id);
                if info.is_opaque {
                    return format_text(
                        self.budget,
                        format_args!(
                            "{part} is opaque, and its representation has no JSON encoding"
                        ),
                    );
                }
                if self.world.declared_by_program(info.module)
                    && !self.world.imports_json(info.module)
                {
                    return self.unimported(&part, info.module);
                }
                let head = crate::check::world::Head::Enum(*id);
                if !seen.contains(&head) {
                    seen.push(head);
                    for arg in args {
                        if !has_codec(arg)? {
                            return self.json_refusal(arg, None, seen);
                        }
                    }
                    for (variant, payload) in &info.variants {
                        for part_ty in payload {
                            let actual = part_ty.instantiate_for(&Controlled(self.budget), args)?;
                            if !has_codec(&actual)? {
                                let at = format_text(
                                    self.budget,
                                    format_args!("the payload of `{}.{variant}`", info.name),
                                )?;
                                return self.json_refusal(&actual, Some(at), seen);
                            }
                        }
                    }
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
        spec: &ast::FormatSpec,
        span: Span,
    ) -> Result<Option<Transferred<Diagnostic>>, CompilerError> {
        self.budget.work(1)?;
        let is_int = matches!(ty, Ty::Int | Ty::Fixed(_));
        let is_float = matches!(ty, Ty::Float);
        let is_num = is_int || is_float;
        if matches!(ty, Ty::Error) {
            return Ok(None);
        }
        let shown = display_prepaid_in(ty, self.world, self.budget)?;
        shown.retire_in(self.budget, |shown| {
            // Report the first incompatible format rule once.
            let wrong = match spec.kind {
                Some(ast::FmtKind::HexLower | ast::FmtKind::HexUpper | ast::FmtKind::Binary)
                    if !is_int =>
                {
                    format_text(
                        self.budget,
                        format_args!("hex and binary formats need an integer: this is {shown}"),
                    )?
                }
                Some(ast::FmtKind::Scientific | ast::FmtKind::Percent) if !is_float => format_text(
                    self.budget,
                    format_args!("`e` and `%` formats need Float: this is {shown}"),
                )?,
                Some(kind)
                    if spec.comma
                        && matches!(
                            kind,
                            ast::FmtKind::HexLower
                                | ast::FmtKind::HexUpper
                                | ast::FmtKind::Binary
                                | ast::FmtKind::Scientific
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
            Ok(Some(self.error("bad-format-for-type", span, wrong)?))
        })
    }
}
