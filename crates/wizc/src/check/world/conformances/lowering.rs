use std::fmt;

use crate::ast;
use crate::check::effects::EffectSet;
use crate::check::traits::{Trait, TraitSet};
use crate::check::transaction::retire::{self, TransferredVec};
use crate::check::types::materialize::{Controlled, Materializer};
use crate::check::types::{ConformanceId, InterfaceId, Ty};
use crate::check::world::builtins::is_reserved_type_name;
use crate::check::world::signatures::{forwarded_effect_params, param_label};
use crate::check::world::type_lowering::{
    BoundRequirement, LoweredTypePath, TypeLoweringOutput, TypeLoweringScope, report_error,
    scalar_type, type_arity,
};
use crate::check::world::{
    ParamSig, World, copy_ty_for_world, dotted_text, prepare_bounds_drop, prepare_texts_drop,
    prepare_ty_drop, prepare_ty_vector_drop,
};
use crate::compiler_control::CompilerError;
use crate::compiler_control::diagnostics::{new_edits, push_edit};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use wizir::ids::{FnId, ModuleId};
use wizir::span::Span;

use super::materialize;
use super::{BoundWitness, Head, equal_tys};

fn report_generic_spelling(
    meter: &Controlled<'_>,
    module: &ast::Module,
    param: &ast::GenericParam,
    place: InterfaceBounds,
    diagnostics: &mut TransferredVec<Diagnostic>,
) -> Result<(), CompilerError> {
    if let (Some(marker), InterfaceBounds::Refused) = (param.resource, place) {
        report_removal(
            meter,
            diagnostics,
            "resource-type-parameter",
            marker,
            format_args!(
                "a struct's, an enum's or an interface's parameter takes any type already, and its structure decides whether the whole is linear"
            ),
            Span::new(marker.start, param.name.span.start),
            format_args!("remove `resource`"),
        )?;
    }
    for (index, bound) in param.bounds.iter().enumerate() {
        meter.work(1)?;
        let type_ref = module.ty(*bound);
        let ast::TypeRefKind::Path { segments, args } = &type_ref.kind else {
            continue;
        };
        let ([name], true) = (segments.as_slice(), args.is_empty()) else {
            continue;
        };
        let Some(written) = Trait::parse_in(meter.0, &name.text)? else {
            continue;
        };
        if written == Trait::Copy {
            let span = type_ref.span;
            let removed = if index > 0 {
                Span::new(module.ty(param.bounds[index - 1]).span.end, span.end)
            } else if let Some(next) = param.bounds.get(1) {
                Span::new(span.start, module.ty(*next).span.start)
            } else {
                Span::new(param.name.span.end, span.end)
            };
            report_removal(
                meter,
                diagnostics,
                "copy-bound",
                span,
                format_args!(
                    "`Copy` is not written: a function's or a conformance's `<T>` is copyable already, and a type's parameter is whatever its argument is"
                ),
                removed,
                format_args!("remove the `Copy` bound"),
            )?;
        } else if param.resource.is_some() && written.implied().contains(&Trait::Copy) {
            let mut diagnostic = retire::diagnostic(
                meter.0,
                Severity::Error,
                "resource-with-copy-bound",
                type_ref.span,
                format_args!(
                    "`{}` holds only for copyable types, so `{}` cannot be both `resource` and `{}`",
                    written.name(),
                    param.name.text,
                    written.name()
                ),
            )?;
            retire::push_lone_fixit(
                meter.0,
                &mut diagnostic,
                format_args!("remove `resource`, or remove the bound"),
            )?;
            diagnostics.push(meter.0, diagnostic)?;
        }
    }
    Ok(())
}

fn report_removal(
    meter: &Controlled<'_>,
    diagnostics: &mut TransferredVec<Diagnostic>,
    code: &'static str,
    span: Span,
    message: fmt::Arguments<'_>,
    removed: Span,
    help: fmt::Arguments<'_>,
) -> Result<(), CompilerError> {
    let mut diagnostic = retire::diagnostic(meter.0, Severity::Error, code, span, message)?;
    let mut edits = new_edits(meter.0)?;
    let edited = push_edit(meter.0, &mut edits, &mut 0, removed, format_args!("")).and_then(|()| {
        retire::push_diagnostic_fixit(
            meter.0,
            &mut diagnostic,
            &mut 0,
            help,
            edits,
            Applicability::MachineApplicable,
        )
    });
    if let Err(error) = edited {
        return diagnostic.finish_in(meter.0, Err(error));
    }
    diagnostics.push(meter.0, diagnostic)
}

/// A conformance's header as signature lowering reads it, with the implementations its block supplies.
pub(in crate::check::world) struct ConformanceUpdate {
    pub(in crate::check::world) id: ConformanceId,
    pub(in crate::check::world) head: Option<Head>,
    pub(in crate::check::world) interface: Option<InterfaceId>,
    pub(in crate::check::world) args: Vec<Ty>,
    pub(in crate::check::world) witnesses: Vec<BoundWitness>,
    pub(in crate::check::world) implementations: Vec<Option<FnId>>,
}

/// An interface's requirement signatures, in requirement order.
pub(in crate::check::world) struct InterfaceUpdate {
    pub(in crate::check::world) id: InterfaceId,
    pub(in crate::check::world) requirements: Vec<RequirementSignature>,
}

pub(in crate::check::world) struct RequirementSignature {
    pub(in crate::check::world) params: Vec<ParamSig>,
    pub(in crate::check::world) return_type: Ty,
    pub(in crate::check::world) declared_effects: EffectSet,
    pub(in crate::check::world) effect_params: Vec<u32>,
}

/// What a bound, or the interface after `to`, names.
#[derive(Clone, Copy)]
enum NamedBound {
    Interface(InterfaceId),
    /// An interface its module keeps private.
    Private,
    Trait,
    Type,
    /// `alias.Name`, where `alias` is not an imported module.
    NoModule,
    Missing,
}

#[derive(Clone, Copy)]
pub(in crate::check::world) enum InterfaceBounds {
    Allowed,
    Refused,
}

/// Where a bound name is read, which decides what a name that is not an interface is told.
#[derive(Clone, Copy)]
enum BoundSite {
    Bound,
    Conformance,
}

impl World {
    /// The interface bounds written on `generics`, the first of them type parameter `offset`.
    pub(in crate::check::world) fn interface_bounds(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        offset: u32,
        generics: &[ast::GenericParam],
        place: InterfaceBounds,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Vec<BoundWitness>, CompilerError> {
        let mut witnesses: Vec<BoundWitness> = materialize::vector(meter)?;
        let mut capacity = 0;
        for (index, param) in generics.iter().enumerate() {
            meter.work(1)?;
            let param_index = meter.index(meter.add(offset as usize, index)?)?;
            report_generic_spelling(meter, scope.module, param, place, output.diagnostics)?;
            for bound in &param.bounds {
                meter.work(1)?;
                let Some((id, args)) =
                    self.written_interface_bound(meter, scope, *bound, place, output)?
                else {
                    continue;
                };
                if witness_repeats(meter, &witnesses, param_index, id, &args)? {
                    prepare_ty_vector_drop(&args, meter)?;
                    drop(args);
                    continue;
                }
                let witness = materialize::record(meter, || {
                    Ok(BoundWitness {
                        param: param_index,
                        interface: id,
                        args,
                    })
                })?;
                meter.grow(&mut witnesses, &mut capacity, 1)?;
                witnesses.push(witness);
            }
        }
        Ok(witnesses)
    }

    pub(in crate::check::world) fn reject_interface_bounds(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        generics: &[ast::GenericParam],
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<(), CompilerError> {
        let refused =
            self.interface_bounds(meter, scope, 0, generics, InterfaceBounds::Refused, output)?;
        meter.work(1)?;
        drop(refused);
        Ok(())
    }

    /// Each requirement's signature, read with `Self` as the type parameter after the interface's own.
    pub(in crate::check::world) fn interface_signatures(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        module: &ast::Module,
        id: InterfaceId,
        def: &ast::InterfaceDef,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<InterfaceUpdate, CompilerError> {
        let info = self.interface_info(id);
        let receiver = info.generics;
        let mut names = materialize::vector(meter)?;
        meter.grow(&mut names, &mut 0, info.generic_names.len() + 1)?;
        for name in &info.generic_names {
            names.push(materialize::text_record(meter, name)?);
        }
        names.push(materialize::text_record(meter, "Self")?);
        let mut bounds = materialize::vector(meter)?;
        meter.grow(&mut bounds, &mut 0, info.bounds.len() + 1)?;
        for set in &info.bounds {
            bounds.push(set.copy_with(meter)?);
        }
        bounds.push(TraitSet::new_in(meter.0)?);
        let scope = TypeLoweringScope {
            module_id,
            module,
            generics: &names,
            bounds: &bounds,
        };
        self.reject_interface_bounds(meter, scope, &def.generics, output)?;
        let mut requirements = materialize::vector(meter)?;
        let mut capacity = 0;
        for registered in &info.requirements {
            meter.work(1)?;
            let mut written = None;
            for requirement in &def.requirements {
                meter.work(1)?;
                if requirement.span == registered.span {
                    written = Some(requirement);
                    break;
                }
            }
            let written = written.expect("a registered requirement is written in its interface");
            let signature = self.requirement_signature(meter, scope, receiver, written, output)?;
            meter.grow(&mut requirements, &mut capacity, 1)?;
            requirements.push(signature);
        }
        prepare_texts_drop(&names, meter)?;
        prepare_bounds_drop(&bounds, meter)?;
        drop((names, bounds));
        materialize::record(meter, || Ok(InterfaceUpdate { id, requirements }))
    }

    /// The conforming type's head, the interface instance, and the bounds a conformance's header declares.
    pub(in crate::check::world) fn conformance_header(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        module: &ast::Module,
        id: ConformanceId,
        def: &ast::ConformDef,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<ConformanceUpdate, CompilerError> {
        let info = self.conformance_info(id);
        let scope = TypeLoweringScope {
            module_id,
            module,
            generics: &info.generic_names,
            bounds: &info.bounds,
        };
        let target_shadows =
            self.report_shadowing_parameters(meter, module_id, def, output.diagnostics)?;
        let head = if target_shadows {
            None
        } else {
            self.conformance_head(meter, scope, def, info.generics, output)?
        };
        let found = self.conformed_interface(meter, scope, def, output)?;
        let (interface, args) = match found {
            Some((interface, args)) => (Some(interface), args),
            None => (None, materialize::vector(meter)?),
        };
        let witnesses = self.interface_bounds(
            meter,
            scope,
            0,
            &def.generics,
            InterfaceBounds::Allowed,
            output,
        )?;
        let mut implementations = materialize::vector(meter)?;
        if let Some(interface) = interface {
            let count = self.interface_info(interface).requirements.len();
            meter.grow(&mut implementations, &mut 0, count)?;
            for _ in 0..count {
                meter.work(1)?;
                implementations.push(None);
            }
        }
        materialize::record(meter, || {
            Ok(ConformanceUpdate {
                id,
                head,
                interface,
                args,
                witnesses,
                implementations,
            })
        })
    }

    /// `id` recorded as its conformance's implementation of the requirement it is named for.
    pub(in crate::check::world) fn match_implementation(
        &self,
        meter: &Controlled<'_>,
        update: &mut ConformanceUpdate,
        id: FnId,
        def: &ast::FnDef,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        let Some(interface) = update.interface else {
            return Ok(());
        };
        let info = self.interface_info(interface);
        let mut found = None;
        for (index, requirement) in info.requirements.iter().enumerate() {
            meter.work(1)?;
            if meter.text_eq(&requirement.name, &def.name.text)? {
                found = Some(index);
                break;
            }
        }
        match found {
            None => report_error(
                meter,
                diagnostics,
                "unknown-requirement",
                def.name.span,
                format_args!(
                    "`{}` has no requirement `{}`: a `conform` block holds only the functions its interface requires, and a helper goes at the top level of the module",
                    info.name, def.name.text
                ),
            ),
            Some(index) if update.implementations[index].is_some() => report_error(
                meter,
                diagnostics,
                "duplicate-implementation",
                def.name.span,
                format_args!(
                    "`{}.{}` is already implemented in this conformance: a requirement has one implementation",
                    info.name, def.name.text
                ),
            ),
            Some(index) => {
                update.implementations[index] = Some(id);
                Ok(())
            }
        }
    }

    pub(in crate::check::world) fn report_missing_implementations(
        &self,
        meter: &Controlled<'_>,
        update: &ConformanceUpdate,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        let Some(interface) = update.interface else {
            return Ok(());
        };
        let info = self.interface_info(interface);
        let span = self.conformance_info(update.id).span;
        for (index, implementation) in update.implementations.iter().enumerate() {
            meter.work(1)?;
            if implementation.is_none() {
                report_error(
                    meter,
                    diagnostics,
                    "missing-requirement",
                    span,
                    format_args!(
                        "this conformance supplies no `{}`, which `{}` requires: write it in the block with the requirement's signature, `Self` read as the conforming type",
                        info.requirements[index].name, info.name
                    ),
                )?;
            }
        }
        Ok(())
    }

    /// A world-owned copy of `values` followed by `then`, which it takes.
    pub(in crate::check::world) fn leading_witnesses(
        meter: &Controlled<'_>,
        values: &[BoundWitness],
        then: Vec<BoundWitness>,
    ) -> Result<Vec<BoundWitness>, CompilerError> {
        let mut copied = materialize::vector(meter)?;
        meter.grow(&mut copied, &mut 0, meter.add(values.len(), then.len())?)?;
        for value in values {
            meter.work(1)?;
            let mut args = materialize::vector(meter)?;
            meter.grow(&mut args, &mut 0, value.args.len())?;
            for arg in &value.args {
                args.push(copy_ty_for_world(arg, meter)?);
            }
            copied.push(materialize::record(meter, || {
                Ok(BoundWitness {
                    param: value.param,
                    interface: value.interface,
                    args,
                })
            })?);
        }
        meter.work(meter.add(then.len(), 1)?)?;
        copied.extend(then);
        Ok(copied)
    }

    fn written_interface_bound(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        bound: ast::TypeId,
        place: InterfaceBounds,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Option<(InterfaceId, Vec<Ty>)>, CompilerError> {
        let type_ref = scope.module.ty(bound);
        let span = type_ref.span;
        let (segments, written) = match &type_ref.kind {
            ast::TypeRefKind::Missing => return Ok(None),
            ast::TypeRefKind::Path { segments, args } => (segments, args),
            _ => {
                report_not_a_bound(meter, span, output.diagnostics)?;
                return Ok(None);
            }
        };
        if written.is_empty()
            && let [name] = segments.as_slice()
            && Trait::parse_in(meter.0, &name.text)?.is_some()
        {
            return Ok(None);
        }
        let id = match self.named_bound(meter, scope.module_id, segments)? {
            Some(NamedBound::Interface(id)) => id,
            Some(other) => {
                Self::report_bound_name(
                    meter,
                    other,
                    segments,
                    span,
                    BoundSite::Bound,
                    output.diagnostics,
                )?;
                return Ok(None);
            }
            None => {
                report_not_a_bound(meter, span, output.diagnostics)?;
                return Ok(None);
            }
        };
        if matches!(place, InterfaceBounds::Refused) {
            report_error(
                meter,
                output.diagnostics,
                "interface-bound-place",
                span,
                format_args!(
                    "an interface bound goes on a function's or a conformance's type parameter, where a call can go through it; a type's or an interface's own parameters take derived traits only"
                ),
            )?;
            return Ok(None);
        }
        let args = self.interface_arguments(meter, scope, id, written, span, output)?;
        Ok(args.map(|args| (id, args)))
    }

    fn requirement_signature(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        receiver: u32,
        written: &ast::Requirement,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<RequirementSignature, CompilerError> {
        if let Some(first) = written.generics.first() {
            report_error(
                meter,
                output.diagnostics,
                "generic-requirement",
                first.name.span,
                format_args!(
                    "a requirement takes no type parameters of its own: give the interface the parameter, as in `interface Decode<T>`, and each conformance and bound supplies it"
                ),
            )?;
            // The refused parameters stay in scope, so the signature that names them draws nothing more.
            let mut names: Vec<String> = materialize::vector(meter)?;
            let count = meter.add(scope.generics.len(), written.generics.len())?;
            meter.grow(&mut names, &mut 0, count)?;
            for name in scope.generics {
                names.push(materialize::text_record(meter, name)?);
            }
            for generic in &written.generics {
                names.push(materialize::text_record(meter, &generic.name.text)?);
            }
            let mut bounds: Vec<TraitSet> = materialize::vector(meter)?;
            meter.grow(&mut bounds, &mut 0, count)?;
            for set in scope.bounds {
                bounds.push(set.copy_with(meter)?);
            }
            for _ in &written.generics {
                bounds.push(TraitSet::new_in(meter.0)?);
            }
            let widened = TypeLoweringScope {
                generics: &names,
                bounds: &bounds,
                ..scope
            };
            let signature = self.requirement_types(meter, widened, receiver, written, output);
            prepare_texts_drop(&names, meter)?;
            prepare_bounds_drop(&bounds, meter)?;
            drop((names, bounds));
            return signature;
        }
        self.requirement_types(meter, scope, receiver, written, output)
    }

    /// Whether the reported parameters include the name the target is, which leaves it no type.
    fn report_shadowing_parameters(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        def: &ast::ConformDef,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<bool, CompilerError> {
        let mut target_shadows = false;
        for param in &def.generics {
            meter.work(1)?;
            let name = param.name.text.as_str();
            let shadows = self.names_type(meter, module_id, name)? || {
                meter.work(meter.add(1, name.len())?)?;
                self.module(module_id).interfaces.contains_key(name)
            };
            if shadows {
                report_error(
                    meter,
                    diagnostics,
                    "conformance-target",
                    param.name.span,
                    format_args!(
                        "this declares a type parameter named `{name}`: a conformance's parameters stand for its type's own, so it conforms the type for every argument, as in `conform List<T> to ...`"
                    ),
                )?;
                target_shadows |=
                    matches!(def.target.as_slice(), [only] if only.text == param.name.text);
            }
        }
        Ok(target_shadows)
    }

    fn conformance_head(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        def: &ast::ConformDef,
        generics: u32,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Option<Head>, CompilerError> {
        match (def.target.first(), def.target.last()) {
            (Some(first), Some(last)) => {
                let span = Span::new(first.span.start, last.span.end);
                let takes_no_arguments = matches!(def.target.as_slice(), [only]
                    if scalar_type(&only.text).is_some()
                        || scope.generics.contains(&only.text));
                let forwarded = if takes_no_arguments { 0 } else { generics };
                let mut args = materialize::vector(meter)?;
                meter.grow(&mut args, &mut 0, forwarded as usize)?;
                for index in 0..forwarded {
                    args.push(materialize::leaf(meter, || Ty::Param(index))?);
                }
                output.arity_code = "conformance-target";
                let ty = self.lower_path_type_with(
                    meter,
                    scope,
                    LoweredTypePath {
                        segments: &def.target,
                        args,
                        span,
                    },
                    output,
                )?;
                output.arity_code = "type-arity";
                let mut head = Head::of(&ty);
                if head.is_none() && !matches!(ty, Ty::Error) {
                    report_error(
                        meter,
                        output.diagnostics,
                        "conformance-target",
                        span,
                        format_args!(
                            "a conformance names a struct, an enum, or a built-in type, followed by its own type parameters"
                        ),
                    )?;
                }
                meter.work(1)?;
                let takes = ty.children().count();
                if head.is_some() && takes != generics as usize {
                    report_error(
                        meter,
                        output.diagnostics,
                        "conformance-target",
                        span,
                        format_args!(
                            "`{}` takes {takes} type parameters and this conformance declares {}: a conformance names its type followed by exactly the type's own parameters",
                            last.text, generics
                        ),
                    )?;
                    head = None;
                }
                prepare_ty_drop(&ty, meter)?;
                drop(ty);
                Ok(head)
            }
            _ => Ok(None),
        }
    }

    fn conformed_interface(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        def: &ast::ConformDef,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Option<(InterfaceId, Vec<Ty>)>, CompilerError> {
        let interface_ref = scope.module.ty(def.interface);
        let span = interface_ref.span;
        Ok(match &interface_ref.kind {
            ast::TypeRefKind::Missing => None,
            ast::TypeRefKind::Path { segments, args } => {
                match self.named_bound(meter, scope.module_id, segments)? {
                    Some(NamedBound::Interface(interface)) => self
                        .interface_arguments(meter, scope, interface, args, span, output)?
                        .map(|args| (interface, args)),
                    Some(other) => {
                        Self::report_bound_name(
                            meter,
                            other,
                            segments,
                            span,
                            BoundSite::Conformance,
                            output.diagnostics,
                        )?;
                        None
                    }
                    None => {
                        report_error(
                            meter,
                            output.diagnostics,
                            "not-an-interface",
                            span,
                            format_args!("`conform` names an interface after `to`"),
                        )?;
                        None
                    }
                }
            }
            _ => {
                report_error(
                    meter,
                    output.diagnostics,
                    "not-an-interface",
                    span,
                    format_args!("`conform` names an interface after `to`"),
                )?;
                None
            }
        })
    }

    /// What `segments` name where a bound or a conformance's interface goes, or `None` for a path no bound has.
    fn named_bound(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        segments: &[ast::Name],
    ) -> Result<Option<NamedBound>, CompilerError> {
        let found = match segments {
            [name] => {
                let text = name.text.as_str();
                meter.work(meter.add(1, text.len())?)?;
                if let Some(&id) = self.module(module_id).interfaces.get(text) {
                    return Ok(Some(NamedBound::Interface(id)));
                }
                if let Some(prelude) = self.prelude_module {
                    meter.work(meter.add(1, text.len())?)?;
                    if let Some(&id) = self.module(prelude).interfaces.get(text)
                        && self.interface_info(id).public
                    {
                        return Ok(Some(NamedBound::Interface(id)));
                    }
                }
                if Trait::parse_in(meter.0, text)?.is_some() {
                    NamedBound::Trait
                } else if self.names_type(meter, module_id, text)? {
                    NamedBound::Type
                } else {
                    NamedBound::Missing
                }
            }
            [alias, name] => {
                meter.work(meter.add(1, alias.text.len())?)?;
                let Some(&target) = self.module(module_id).imports.get(&alias.text) else {
                    return Ok(Some(NamedBound::NoModule));
                };
                meter.work(meter.add(1, name.text.len())?)?;
                match self.module(target).interfaces.get(&name.text) {
                    Some(&id) if self.interface_info(id).module == target => {
                        if self.interface_info(id).public {
                            NamedBound::Interface(id)
                        } else {
                            NamedBound::Private
                        }
                    }
                    _ => {
                        meter.work(meter.add(1, name.text.len())?)?;
                        if self.module(target).types.contains_key(&name.text) {
                            NamedBound::Type
                        } else {
                            NamedBound::Missing
                        }
                    }
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(found))
    }

    fn report_bound_name(
        meter: &Controlled<'_>,
        found: NamedBound,
        segments: &[ast::Name],
        span: Span,
        site: BoundSite,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        let mut written = materialize::vector(meter)?;
        meter.grow(&mut written, &mut 0, segments.len())?;
        for segment in segments {
            written.push(materialize::text_record(meter, &segment.text)?);
        }
        let path = dotted_text(meter, &written)?;
        prepare_texts_drop(&written, meter)?;
        drop(written);
        let mut report = |code, message: fmt::Arguments<'_>| {
            report_error(meter, diagnostics, code, span, message)
        };
        match found {
            NamedBound::Interface(_) => unreachable!("an interface is not reported"),
            NamedBound::Private => report(
                "private-item",
                format_args!("`{path}` is private: mark it `pub` to use it here"),
            ),
            NamedBound::Trait => match site {
                BoundSite::Bound => report(
                    "type-arity",
                    format_args!("`{path}` is a derived trait and takes no type arguments"),
                ),
                BoundSite::Conformance => report(
                    "not-an-interface",
                    format_args!(
                        "`{path}` is a derived trait, which a type has structurally: no conformance supplies it"
                    ),
                ),
            },
            NamedBound::Type => match site {
                BoundSite::Bound => report(
                    "not-an-interface",
                    format_args!(
                        "`{path}` is a type, not an interface: a bound names a derived trait or an interface"
                    ),
                ),
                BoundSite::Conformance => report(
                    "not-an-interface",
                    format_args!(
                        "`{path}` is a type, not an interface: `conform` names an interface after `to`"
                    ),
                ),
            },
            NamedBound::NoModule => report(
                "unknown-module",
                format_args!("`{}` is not an imported module", segments[0].text),
            ),
            NamedBound::Missing => match site {
                BoundSite::Bound => report(
                    "unknown-trait",
                    format_args!(
                        "no trait or interface `{path}`: a bound names one of the derived traits Show, Eq, Ord, Hash, and Transfer, and a program declares an interface with `interface`"
                    ),
                ),
                BoundSite::Conformance => report(
                    "unknown-trait",
                    format_args!("no interface `{path}` is declared or imported here"),
                ),
            },
        }?;
        meter.work(1)?;
        drop(path);
        Ok(())
    }

    /// `interface<written>` lowered in `scope`, when the arguments fit it.
    fn interface_arguments(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        id: InterfaceId,
        written: &[ast::TypeId],
        span: Span,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Option<Vec<Ty>>, CompilerError> {
        let mut args = materialize::vector(meter)?;
        let mut capacity = 0;
        for arg in written {
            meter.work(1)?;
            let ty = self.lower_signature_type(meter, scope, *arg, output)?;
            meter.grow(&mut args, &mut capacity, 1)?;
            args.push(ty);
        }
        let info = self.interface_info(id);
        if !type_arity(
            meter,
            args.len(),
            info.generics as usize,
            &info.name,
            span,
            output,
        )? {
            prepare_ty_vector_drop(&args, meter)?;
            drop(args);
            return Ok(None);
        }
        for (arg, wanted) in args.iter().zip(&info.bounds) {
            for &trait_ in wanted {
                meter.work(1)?;
                output.require_bound(
                    meter,
                    self,
                    BoundRequirement {
                        scope: scope.bound_scope(),
                        arg,
                        wanted: trait_,
                        owner: &info.name,
                        span,
                    },
                )?;
            }
        }
        Ok(Some(args))
    }

    fn requirement_types(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        receiver: u32,
        written: &ast::Requirement,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<RequirementSignature, CompilerError> {
        let mut params = materialize::vector(meter)?;
        let mut capacity = 0;
        for param in &written.params {
            meter.work(1)?;
            let ty = self.lower_parameter_type(meter, scope, param.ty, param.inout, output)?;
            if param.transfer && !matches!(ty, Ty::Fn(..)) {
                report_error(
                    meter,
                    output.diagnostics,
                    "transfer-needs-fn",
                    scope.module.pat(param.pat).span,
                    format_args!("`transfer` is a contract for a function parameter"),
                )?;
            }
            if let Some(default) = param.default {
                report_error(
                    meter,
                    output.diagnostics,
                    "requirement-default",
                    scope.module.expr(default).span,
                    format_args!(
                        "a requirement's parameters take no defaults: a call through the interface supplies every argument"
                    ),
                )?;
            }
            let pattern = scope.module.pat(param.pat);
            let label = param_label(meter, pattern)?;
            let lent = matches!(ty, Ty::Fn(..));
            let value = materialize::record(meter, || {
                Ok(ParamSig {
                    label,
                    pattern: param.pat,
                    inout: param.inout,
                    read: param.read,
                    transfer: param.transfer,
                    ty,
                    default: None,
                    span: pattern.span,
                    nonescaping: lent,
                })
            })?;
            meter.grow(&mut params, &mut capacity, 1)?;
            params.push(value);
        }
        let receives = match params.first() {
            Some(first) => match first.ty {
                Ty::Param(index) => index == receiver,
                Ty::Error => true,
                _ => false,
            },
            None => false,
        };
        if !receives && self.json_module != Some(scope.module_id) {
            report_error(
                meter,
                output.diagnostics,
                "requirement-receiver",
                written.name.span,
                format_args!(
                    "`{}` must take the conforming type first, as `value: Self` or `value: inout Self`: that parameter is what a call dispatches on",
                    written.name.text
                ),
            )?;
        }
        let return_type = self.lower_return_type(meter, scope, written.return_type, output)?;
        let declared_effects = self.resolve_uses_with(
            meter,
            scope.module_id,
            written.uses.as_ref(),
            output.diagnostics,
        )?;
        let effect_params = forwarded_effect_params(meter, &params)?;
        materialize::record(meter, || {
            Ok(RequirementSignature {
                params,
                return_type,
                declared_effects,
                effect_params,
            })
        })
    }

    /// Whether `name` is a built-in type or a type `module_id` can name.
    fn names_type(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        name: &str,
    ) -> Result<bool, CompilerError> {
        if is_reserved_type_name(meter, name)? {
            return Ok(true);
        }
        meter.work(meter.add(1, name.len())?)?;
        Ok(self.module(module_id).types.contains_key(name))
    }
}

fn witness_repeats(
    meter: &Controlled<'_>,
    witnesses: &[BoundWitness],
    param: u32,
    interface: InterfaceId,
    args: &[Ty],
) -> Result<bool, CompilerError> {
    for witness in witnesses {
        meter.work(1)?;
        if witness.param == param
            && witness.interface == interface
            && equal_tys(meter, &witness.args, args)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn report_not_a_bound(
    meter: &Controlled<'_>,
    span: Span,
    diagnostics: &mut TransferredVec<Diagnostic>,
) -> Result<(), CompilerError> {
    report_error(
        meter,
        diagnostics,
        "unknown-trait",
        span,
        format_args!("a bound names a derived trait or an interface, as `Name` or `module.Name`"),
    )
}
