use super::*;
use crate::compiler_control::materialize::{append_format, append_text};

struct StructCall {
    expr: ExprId,
    /// A struct constructor or a labeled variant.
    target: CallTarget,
    name: String,
    span: Span,
    args: Vec<ast::Arg>,
    fields: Vec<(String, Ty)>,
    generic_args: Vec<Ty>,
    sources: Vec<Option<ArgSource>>,
    next: usize,
}

impl<'a> Walk<'a> {
    /// A `..base` argument where no struct is constructed: reported once, and
    /// the arguments are still checked for what they say on their own.
    pub(in super::super) fn refuse_update(
        &mut self,
        checker: &mut Checker<'a>,
        args: Vec<ast::Arg>,
        span: Span,
    ) -> CheckResult<()> {
        checker.error(
            "update-target",
            span,
            "`..base` updates a struct: write `Type(..base, field: value)` with a struct type",
        )?;
        self.result(materialize::error_type(self.budget)?)?;
        self.ignored_arguments(args)
    }

    pub(in super::super) fn variant_call(
        &mut self,
        expr: ExprId,
        enm: EnumId,
        index: u32,
        args: Vec<ast::Arg>,
        span: Span,
        expected: Option<Ty>,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            if args.first().is_some_and(|arg| arg.is_base) {
                return walk.refuse_update(checker, args, span);
            }
            if checker.sealed_enum(enm, span)? { walk.result(materialize::error_type(walk.budget)?)?; walk.ignored_arguments(args)?; return Ok(()); }
            let info = checker.world.enum_info(enm);
            let name = crate::compiler_control::materialize::copy_text(checker.budget, &info.variants[index as usize].0)?;
            let generic_args = checker.instantiate_for_call(expr, &info.bounds, &name, span)?;
            let payload = materialize::instantiate_tys(checker.budget, &info.variants[index as usize].1, &generic_args)?;
            if payload.is_empty() {
                checker.error("variant-arity", span, format_args!("`{name}` carries no values and is already a value; write `{name}` without `()`"))?;
                walk.result(materialize::enum_type(checker.budget, enm, generic_args)?)?; walk.ignored_arguments(args)?; return Ok(());
            }
            let labels = info.variant_labels(index);
            if !labels.is_empty() {
                let mut fields = Vec::new();
                let mut capacity = 0;
                for (label, ty) in labels.iter().zip(payload) {
                    checker.budget.nodes(1)?;
                    let label = crate::compiler_control::materialize::copy_text(checker.budget, label)?;
                    let required = fields.len().checked_add(1).ok_or_else(|| checker.budget.overflow_error())?;
                    crate::compiler_control::materialize::reserve_vec(checker.budget, &mut fields, &mut capacity, required)?;
                    fields.push((label, ty));
                }
                let sources = materialize::sequence(checker.budget, &fields, |_| Ok(None))?;
                checker.budget.work(1)?;
                checker.budget.nodes(1)?;
                walk.struct_arguments(StructCall { expr, target: CallTarget::Variant(enm, index), name, span, args, fields, generic_args, sources, next: 0 })?;
                return Ok(());
            }
            if args.len() != payload.len() {
                checker.error_with("arity", span, |budget| {
                    budget.work(2)?;
                    format_text(budget, format_args!("`{name}` carries {} value{}, found {}", payload.len(), if payload.len() == 1 { "" } else { "s" }, args.len()))
                })?;
            }
            let outer = expected.as_ref().map(|ty| checker.shallow(ty)).transpose()?;
            let hints = match &outer {
                Some(Ty::Enum(id, expected_args)) if *id == enm && expected_args.len() == generic_args.len() => {
                    let hinted = materialize::instantiate_tys(checker.budget, &checker.world.enum_info(enm).variants[index as usize].1, expected_args)?;
                    let mut hints = Vec::with_capacity(hinted.len());
                    for ty in &hinted {
                        hints.push(checker.literal_hint(Some(ty))?);
                    }
                    hints
                }
                _ => Vec::new(),
            };
            let count = args.len();
            walk.next(move |checker, walk| {
                checker.insert_call_res(expr, CallRes { inout_sources: checker.empty_inout_sources()?, target: CallTarget::Variant(enm, index), args: materialize::given_args(checker.budget, count)? })?;
                walk.result(materialize::enum_type(checker.budget, enm, generic_args)?)?;

Ok(())
})?;
            let mut hints = hints.into_iter();
            let mut ordered = Vec::with_capacity(args.len());
            for arg in args {
                ordered.push((arg, hints.next().flatten()));
            }
            for (index, (arg, hint)) in ordered.into_iter().enumerate().rev() {
                let expected = checker.copy_optional_ty(payload.get(index))?;
                walk.next(move |checker, walk| {
                    if arg.label.is_some() { checker.error("unexpected-label", checker.ast.expr(arg.value).span, "this variant takes positional values")?; }
                    // `Some(5)` against `Option<Uint8>`: the literal takes the
                    // domain the expected type gives its still-open parameter.
                    if let (Some(hint), Some(open)) = (hint, expected.as_ref())
                        && super::expr::numeric_literal(&checker.ast.expr(arg.value).kind)
                        && matches!(checker.shallow(open)?, Ty::Var(_))
                    {
                        checker.unify_at(open, &hint, checker.ast.expr(arg.value).span, "this value")?;
                    }
                    walk.discard()?; walk.argument(arg.value, expected, false)?;

Ok(())
})?;
            }

Ok(())
})?;

        Ok(())
    }

    pub(super) fn struct_variant_call(
        &mut self,
        expr: ExprId,
        name: String,
        structure: StructId,
        candidates: Vec<(EnumId, u32)>,
        args: Vec<ast::Arg>,
        span: Span,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let [variant] = candidates.as_slice() else {
                walk.result(checker.ambiguous_variant(&name, &candidates, span)?)?;
                walk.ignored_arguments(args)?;
                return Ok(());
            };
            let fields = &checker.world.struct_info(structure).fields;
            let mut struct_shape =
                args.is_empty() && fields.is_empty() || args.first().is_some_and(|arg| arg.is_base);
            if !struct_shape {
                for arg in &args {
                    checker.budget.work(1)?;
                    if arg.label.is_some() {
                        struct_shape = true;
                        break;
                    }
                    if let ExprKind::Name(name) = &checker.ast.expr(arg.value).kind {
                        for (field, _) in fields {
                            checker.budget.work(1)?;
                            if crate::compiler_control::materialize::text_eq(
                                checker.budget,
                                field,
                                name,
                            )? {
                                struct_shape = true;
                                break;
                            }
                        }
                        if struct_shape {
                            break;
                        }
                    }
                }
            }
            if struct_shape {
                walk.struct_call(expr, structure, args, span)?;
            } else {
                walk.variant_call(expr, variant.0, variant.1, args, span, None)?;
            }

            Ok(())
        })?;

        Ok(())
    }

    pub(in super::super) fn struct_call(
        &mut self,
        expr: ExprId,
        id: StructId,
        args: Vec<ast::Arg>,
        span: Span,
    ) -> CheckResult<()> {
        self.next(move |checker, walk| {
            if checker.sealed_struct(id, span)? {
                walk.result(materialize::error_type(walk.budget)?)?;
                walk.ignored_arguments(args)?;
                return Ok(());
            }
            let info = checker.world.struct_info(id);
            let name = crate::compiler_control::materialize::copy_text(checker.budget, &info.name)?;
            let generic_args = checker.instantiate_for_call(expr, &info.bounds, &name, span)?;
            let fields = materialize::sequence(checker.budget, &info.fields, |(name, ty)| {
                checker.budget.nodes(1)?;
                Ok((
                    crate::compiler_control::materialize::copy_text(checker.budget, name)?,
                    checker.instantiate_ty(ty, &generic_args)?,
                ))
            })?;
            let sources = materialize::sequence(checker.budget, &fields, |_| Ok(None))?;
            checker.budget.work(1)?;
            checker.budget.nodes(1)?;
            let target = if args.first().is_some_and(|arg| arg.is_base) {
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
                sources,
                next: 0,
            })?;

            Ok(())
        })?;

        Ok(())
    }

    fn struct_arguments(&mut self, mut state: StructCall) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let Some(arg) = state.args.get(state.next) else {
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
                        let required = sources
                            .len()
                            .checked_add(1)
                            .ok_or_else(|| checker.budget.overflow_error())?;
                        crate::compiler_control::materialize::reserve_vec(
                            checker.budget,
                            &mut sources,
                            &mut capacity,
                            required,
                        )?;
                        sources.push(source);
                    }
                }
                checker.insert_call_res(
                    state.expr,
                    CallRes {
                        inout_sources: checker.empty_inout_sources()?,
                        target: state.target,
                        args: sources,
                    },
                )?;
                walk.result(match state.target {
                    CallTarget::Variant(enm, _) => {
                        materialize::enum_type(checker.budget, enm, state.generic_args)?
                    }
                    CallTarget::StructCtor(id) | CallTarget::StructUpdate(id) => {
                        materialize::struct_type(checker.budget, id, state.generic_args)?
                    }
                    _ => unreachable!("a labeled construction builds a struct or a variant"),
                })?;
                return Ok(());
            };
            let index = state.next;
            state.next += 1;
            let value = arg.value;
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
                let mut found = None;
                for (field, _) in &state.fields {
                    checker.budget.work(1)?;
                    if crate::compiler_control::materialize::text_eq(checker.budget, field, name)? {
                        found = Some((name.as_str(), span));
                        break;
                    }
                }
                found
            } else {
                None
            };
            let expected = if let Some((label, label_span)) = label {
                let mut selected = None;
                for (index, (name, _)) in state.fields.iter().enumerate() {
                    checker.budget.work(1)?;
                    if crate::compiler_control::materialize::text_eq(checker.budget, name, label)? {
                        selected = Some(index);
                        break;
                    }
                }
                match selected {
                    Some(field) => {
                        if state.sources[field].is_some() {
                            checker.error(
                                "duplicate-arg",
                                label_span,
                                format_args!("field `{label}` is given twice"),
                            )?;
                        }
                        state.sources[field] = Some(ArgSource::Given(index as u32));
                        Some(checker.copy_ty(&state.fields[field].1)?)
                    }
                    None => {
                        checker.error(
                            "unknown-field",
                            label_span,
                            format_args!("`{}` has no field `{label}`", state.name),
                        )?;
                        None
                    }
                }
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
            walk.struct_arguments(state)?;
            walk.discard()?;
            walk.argument(value, expected, false)?;

            Ok(())
        })?;

        Ok(())
    }
}
