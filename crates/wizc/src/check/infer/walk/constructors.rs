use std::rc::Rc;

use crate::ast::{self, ExprKind};
use crate::check::infer::primitives::named;
use crate::check::infer::{CheckResult, Checker, materialize};
use crate::check::types::Ty;
use crate::check::{ArgSource, CallRes, CallTarget};
use crate::compiler_control::materialize::{
    append_format, append_text, copy_text, format_text, reserve_next,
};
use wizir::ids::ExprId;
use wizir::ids::{EnumId, StructId};
use wizir::span::Span;

use super::direct::DirectCall;
use super::{Walk, calls};

struct StructCall {
    expr: ExprId,
    /// A struct constructor or a labeled variant.
    target: CallTarget,
    name: String,
    span: Span,
    args: Vec<ast::Arg>,
    fields: Vec<(String, Ty)>,
    generic_args: Vec<Ty>,
    /// Open variables the construction's expected type gives a numeric domain.
    hints: Vec<(u32, Ty)>,
    sources: Vec<Option<ArgSource>>,
    next: usize,
}

impl<'input> Walk<'input> {
    /// A `..base` argument where no struct is constructed.
    pub(super) fn reject_update(
        &mut self,
        checker: &mut Checker<'input>,
        args: Vec<ast::Arg>,
        span: Span,
    ) -> CheckResult<()> {
        checker.error(
            "update-target",
            span,
            "`..base` updates a struct: write `Type(..base, field: value)` with a struct type",
        )?;
        self.result(materialize::error_type(checker.budget)?)?;
        self.ignored_arguments(args)
    }

    pub(super) fn variant_call(
        &mut self,
        expr: ExprId,
        enumeration: EnumId,
        index: u32,
        args: Vec<ast::Arg>,
        span: Span,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            if args.first().is_some_and(|arg| arg.base) {
                return walk.reject_update(checker, args, span);
            }
            if checker.sealed_enum(enumeration, span)? {
                walk.abandon_call(args)?;
                return Ok(());
            }
            let info = checker.world.enum_info(enumeration);
            let name = copy_text(checker.budget, &info.variants[index as usize].0)?;
            let generic_args =
                checker.instantiate_for_call(expr, &info.bounds, &name, None, span)?;
            let payload = materialize::instantiate_tys(
                checker.budget,
                &info.variants[index as usize].1,
                &generic_args,
            )?;
            if payload.is_empty() {
                reject_value_variant_arguments(checker, &name, span)?;
                walk.result(materialize::enum_type(
                    checker.budget,
                    enumeration,
                    generic_args,
                )?)?;
                walk.ignored_arguments(args)?;
                return Ok(());
            }
            let result = materialize::enum_type(
                checker.budget,
                enumeration,
                materialize::sequence(checker.budget, &generic_args, |ty| checker.copy_ty(ty))?,
            )?;
            let hints = checker.literal_var_hints(&result, expected.as_ref())?;
            drop(result);
            let info = checker.world.enum_info(enumeration);
            let labels = info.variant_labels(index);
            if !labels.is_empty() {
                let fields = labeled_variant_fields(checker, labels, payload)?;
                let sources = materialize::sequence(checker.budget, &fields, |_| Ok(None))?;
                checker.budget.work(1)?;
                checker.budget.nodes(1)?;
                walk.struct_arguments(StructCall {
                    expr,
                    target: CallTarget::Variant(enumeration, index),
                    name,
                    span,
                    args,
                    fields,
                    generic_args,
                    hints,
                    sources,
                    next: 0,
                })?;
                return Ok(());
            }
            if args.len() != payload.len() {
                reject_variant_arity(checker, &name, payload.len(), args.len(), span)?;
            }
            let count = args.len();
            walk.next(move |checker, walk| {
                checker.insert_call_resolution(
                    expr,
                    CallRes {
                        inout_sources: checker.empty_inout_sources()?,
                        target: CallTarget::Variant(enumeration, index),
                        args: calls::given_args(checker.budget, count)?,
                    },
                )?;
                walk.result(materialize::enum_type(
                    checker.budget,
                    enumeration,
                    generic_args,
                )?)
            })?;
            let hints = Rc::new(hints);
            for (index, arg) in args.into_iter().enumerate().rev() {
                let expected = checker.copy_optional_ty(payload.get(index))?;
                let hints = Rc::clone(&hints);
                walk.next(move |checker, walk| {
                    positional_variant_argument(checker, walk, &arg, expected, &hints)
                })?;
            }
            Ok(())
        })
    }

    pub(super) fn struct_variant_call(
        &mut self,
        name: String,
        structure: StructId,
        candidates: Vec<(EnumId, u32)>,
        call: DirectCall,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let DirectCall {
                expr,
                args,
                span,
                expected,
            } = call;
            let [variant] = candidates.as_slice() else {
                walk.result(checker.ambiguous_variant(&name, &candidates, span)?)?;
                walk.ignored_arguments(args)?;
                return Ok(());
            };
            let fields = &checker.world.struct_info(structure).fields;
            if has_struct_shape(checker, &args, fields)? {
                walk.struct_call(expr, structure, args, span, expected)?;
            } else {
                walk.variant_call(expr, variant.0, variant.1, args, span, expected)?;
            }
            Ok(())
        })
    }

    pub(super) fn struct_call(
        &mut self,
        expr: ExprId,
        id: StructId,
        args: Vec<ast::Arg>,
        span: Span,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let constructor = checker
                .world
                .domains
                .and_then(|domains| domains.constructor(id));
            if let Some(constructor) = constructor
                && checker.struct_is_sealed(id)
                && !args.first().is_some_and(|arg| arg.base)
            {
                let target = CallTarget::Fn(constructor);
                return walk.function_call(expr, target, args, None, span, expected);
            }
            if checker.sealed_struct(id, span)? {
                walk.abandon_call(args)?;
                return Ok(());
            }
            let info = checker.world.struct_info(id);
            let name = copy_text(checker.budget, &info.name)?;
            let generic_args =
                checker.instantiate_for_call(expr, &info.bounds, &name, None, span)?;
            let fields = materialize::sequence(checker.budget, &info.fields, |(name, ty)| {
                checker.budget.nodes(1)?;
                Ok((
                    copy_text(checker.budget, name)?,
                    checker.instantiate_ty(ty, &generic_args)?,
                ))
            })?;
            let result = materialize::struct_type(
                checker.budget,
                id,
                materialize::sequence(checker.budget, &generic_args, |ty| checker.copy_ty(ty))?,
            )?;
            let hints = checker.literal_var_hints(&result, expected.as_ref())?;
            drop(result);
            let sources = materialize::sequence(checker.budget, &fields, |_| Ok(None))?;
            checker.budget.work(1)?;
            checker.budget.nodes(1)?;
            let target = if args.first().is_some_and(|arg| arg.base) {
                CallTarget::StructUpdate(id)
            } else {
                CallTarget::StructCtor(id)
            };
            walk.struct_arguments(StructCall {
                expr,
                target,
                name,
                span,
                args,
                fields,
                generic_args,
                hints,
                sources,
                next: 0,
            })
        })
    }

    fn struct_arguments(&mut self, mut state: StructCall) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let Some(arg) = state.args.get(state.next) else {
                walk.finish_struct_call(checker, state)?;
                return Ok(());
            };
            let index = state.next;
            state.next += 1;
            let value = arg.value;
            if arg.by_ref {
                reject_constructor_ref(checker, value)?;
            }
            if let (0, CallTarget::StructUpdate(id)) = (index, state.target) {
                let generic_args =
                    materialize::sequence(checker.budget, &state.generic_args, |ty| {
                        checker.copy_ty(ty)
                    })?;
                let expected = materialize::struct_type(checker.budget, id, generic_args)?;
                walk.struct_arguments(state)?;
                walk.discard()?;
                walk.argument(value, Some(expected), false)?;
                return Ok(());
            }
            let span = checker.ast.expr(value).span;
            let label = if let Some(label) = &arg.label {
                Some((label.text.as_str(), label.span))
            } else if let ExprKind::Name(name) = &checker.ast.expr(value).kind {
                named(checker.budget, &state.fields, name)?
                    .is_some()
                    .then_some((name.as_str(), span))
            } else {
                None
            };
            let expected = if let Some(label) = label {
                labeled_field_type(
                    checker,
                    &state.fields,
                    &mut state.sources,
                    &state.name,
                    label,
                    index as u32,
                )?
            } else {
                checker.error(
                    "labels-required",
                    span,
                    format_args!(
                        "`{0}` construction labels every field: `{0}(field: value)`",
                        state.name
                    ),
                )?;
                None
            };
            if let Some(expected) = &expected {
                checker.literal_from_hints(&state.hints, expected, value)?;
            }
            walk.struct_arguments(state)?;
            walk.discard()?;
            walk.argument(value, expected, false)
        })
    }

    fn finish_struct_call(
        &mut self,
        checker: &mut Checker<'_>,
        state: StructCall,
    ) -> CheckResult<()> {
        let mut message = String::new();
        let mut capacity = 0;
        for ((name, _), source) in state.fields.iter().zip(&state.sources) {
            checker.budget.work(1)?;
            if source.is_none() {
                if message.is_empty() {
                    append_format(
                        checker.budget,
                        &mut message,
                        &mut capacity,
                        format_args!("`{}` is missing: ", state.name),
                    )?;
                } else {
                    append_text(checker.budget, &mut message, &mut capacity, ", ")?;
                }
                append_text(checker.budget, &mut message, &mut capacity, name)?;
            }
        }
        let update = matches!(state.target, CallTarget::StructUpdate(_));
        if !message.is_empty() && !update {
            checker.error("missing-fields", state.span, &message)?;
        }
        checker.budget.work(1)?;
        drop(message);
        let mut sources = Vec::new();
        let mut capacity = 0;
        for source in state.sources {
            checker.budget.work(1)?;
            if let Some(source) = source.or(update.then_some(ArgSource::Given(0))) {
                reserve_next(checker.budget, &mut sources, &mut capacity)?;
                sources.push(source);
            }
        }
        checker.insert_call_resolution(
            state.expr,
            CallRes {
                inout_sources: checker.empty_inout_sources()?,
                target: state.target,
                args: sources,
            },
        )?;
        self.result(match state.target {
            CallTarget::Variant(enumeration, _) => {
                materialize::enum_type(checker.budget, enumeration, state.generic_args)?
            }
            CallTarget::StructCtor(id) | CallTarget::StructUpdate(id) => {
                materialize::struct_type(checker.budget, id, state.generic_args)?
            }
            _ => unreachable!("a labeled construction builds a struct or a variant"),
        })
    }
}

fn reject_value_variant_arguments(
    checker: &mut Checker<'_>,
    name: &str,
    span: Span,
) -> CheckResult<()> {
    checker.error(
        "variant-arity",
        span,
        format_args!(
            "`{name}` carries no values and is already a value; write `{name}` without `()`"
        ),
    )
}

fn labeled_variant_fields(
    checker: &Checker<'_>,
    labels: &[String],
    payload: Vec<Ty>,
) -> CheckResult<Vec<(String, Ty)>> {
    let mut fields = Vec::new();
    let mut capacity = 0;
    for (label, ty) in labels.iter().zip(payload) {
        checker.budget.nodes(1)?;
        let label = copy_text(checker.budget, label)?;
        reserve_next(checker.budget, &mut fields, &mut capacity)?;
        fields.push((label, ty));
    }
    Ok(fields)
}

fn reject_variant_arity(
    checker: &mut Checker<'_>,
    name: &str,
    wanted: usize,
    found: usize,
    span: Span,
) -> CheckResult<()> {
    checker.error_with("arity", span, |budget| {
        budget.work(2)?;
        format_text(
            budget,
            format_args!(
                "`{name}` carries {wanted} value{}, found {found}",
                if wanted == 1 { "" } else { "s" }
            ),
        )
    })
}

fn positional_variant_argument(
    checker: &mut Checker<'_>,
    walk: &mut Walk<'_>,
    arg: &ast::Arg,
    expected: Option<Ty>,
    hints: &[(u32, Ty)],
) -> CheckResult<()> {
    if arg.label.is_some() {
        checker.error(
            "unexpected-label",
            checker.ast.expr(arg.value).span,
            "this variant takes positional values",
        )?;
    }
    if arg.by_ref {
        reject_constructor_ref(checker, arg.value)?;
    }
    if let Some(open) = &expected {
        checker.literal_from_hints(hints, open, arg.value)?;
    }
    walk.discard()?;
    walk.argument(arg.value, expected, false)
}

fn has_struct_shape(
    checker: &Checker<'_>,
    args: &[ast::Arg],
    fields: &[(String, Ty)],
) -> CheckResult<bool> {
    if args.is_empty() && fields.is_empty() || args.first().is_some_and(|arg| arg.base) {
        return Ok(true);
    }
    for arg in args {
        checker.budget.work(1)?;
        if arg.label.is_some() {
            return Ok(true);
        }
        if let ExprKind::Name(name) = &checker.ast.expr(arg.value).kind
            && named(checker.budget, fields, name)?.is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn reject_constructor_ref(checker: &mut Checker<'_>, value: ExprId) -> CheckResult<()> {
    checker.error(
        "ref-not-inout",
        checker.ast.expr(value).span,
        "`&` is only for inout parameters",
    )
}

fn labeled_field_type(
    checker: &mut Checker<'_>,
    fields: &[(String, Ty)],
    sources: &mut [Option<ArgSource>],
    call_name: &str,
    (label, label_span): (&str, Span),
    argument: u32,
) -> CheckResult<Option<Ty>> {
    let Some(field) = named(checker.budget, fields, label)? else {
        checker.error(
            "unknown-field",
            label_span,
            format_args!("`{call_name}` has no field `{label}`"),
        )?;
        return Ok(None);
    };
    if sources[field].is_some() {
        checker.error(
            "duplicate-arg",
            label_span,
            format_args!("field `{label}` is given twice"),
        )?;
    }
    sources[field] = Some(ArgSource::Given(argument));
    Ok(Some(checker.copy_ty(&fields[field].1)?))
}
