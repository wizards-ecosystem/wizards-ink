use super::*;

struct StructCall {
    expr: ExprId,
    id: StructId,
    name: String,
    span: Span,
    args: Vec<ast::Arg>,
    fields: Vec<(String, Ty)>,
    generic_args: Vec<Ty>,
    sources: Vec<Option<ArgSource>>,
    next: usize,
}

impl<'a> Walk<'a> {
    pub(in super::super) fn variant_call(
        &mut self,
        expr: ExprId,
        enm: EnumId,
        index: u32,
        args: Vec<ast::Arg>,
        span: Span,
    ) {
        self.next(move |checker, walk| {
            if checker.sealed_enum(enm, span) { walk.result(Ty::Error); walk.ignored_arguments(args); return; }
            let info = checker.world.enum_info(enm);
            let name = info.variants[index as usize].0.clone();
            let bounds = info.bounds.clone();
            let generic_args = checker.instantiate_for_call(expr, &bounds, &name, span);
            let payload: Vec<_> = info.variants[index as usize].1.iter().map(|ty| ty.instantiate(&generic_args)).collect();
            if payload.is_empty() {
                checker.error("variant-arity", span, format!("`{name}` carries no values and is already a value; write `{name}` without `()`"));
                walk.result(Ty::Enum(enm, generic_args)); walk.ignored_arguments(args); return;
            }
            if args.len() != payload.len() {
                checker.error("arity", span, format!("`{name}` carries {} value{}, found {}", payload.len(), if payload.len() == 1 { "" } else { "s" }, args.len()));
            }
            let count = args.len();
            walk.next(move |checker, walk| {
                checker.insert_call_res(expr, CallRes { target: CallTarget::Variant(enm, index), args: (0..count).map(|index| ArgSource::Given(index as u32)).collect() });
                walk.result(Ty::Enum(enm, generic_args));
            });
            for (index, arg) in args.into_iter().enumerate().rev() {
                let expected = payload.get(index).cloned();
                walk.next(move |checker, walk| {
                    if arg.label.is_some() { checker.error("unexpected-label", checker.ast.expr(arg.value).span, "enum variants take positional values"); }
                    walk.discard(); walk.argument(arg.value, expected, false);
                });
            }
        });
    }

    pub(super) fn struct_variant_call(
        &mut self,
        expr: ExprId,
        name: String,
        structure: StructId,
        candidates: Vec<(EnumId, u32)>,
        args: Vec<ast::Arg>,
        span: Span,
    ) {
        self.next(move |checker, walk| {
        let [variant] = candidates.as_slice() else {
            walk.result(checker.ambiguous_variant(&name, &candidates, span)); walk.ignored_arguments(args); return;
        };
        let fields: Vec<_> = checker.world.struct_info(structure).fields.iter().map(|(name, _)| name).collect();
        let struct_shape = args.is_empty() && fields.is_empty() || args.iter().any(|arg| {
            arg.label.is_some() || matches!(&checker.ast.expr(arg.value).kind, ExprKind::Name(name) if fields.contains(&name))
        });
        if struct_shape { walk.struct_call(expr, structure, args, span); }
        else { walk.variant_call(expr, variant.0, variant.1, args, span); }
        });
    }

    pub(in super::super) fn struct_call(
        &mut self,
        expr: ExprId,
        id: StructId,
        args: Vec<ast::Arg>,
        span: Span,
    ) {
        self.next(move |checker, walk| {
            if checker.sealed_struct(id, span) {
                walk.result(Ty::Error);
                walk.ignored_arguments(args);
                return;
            }
            let info = checker.world.struct_info(id);
            let name = info.name.clone();
            let bounds = info.bounds.clone();
            let generic_args = checker.instantiate_for_call(expr, &bounds, &name, span);
            let fields: Vec<_> = info
                .fields
                .iter()
                .map(|(name, ty)| (name.clone(), ty.instantiate(&generic_args)))
                .collect();
            let sources = vec![None; fields.len()];
            walk.struct_arguments(StructCall {
                expr,
                id,
                name,
                span,
                args,
                fields,
                generic_args,
                sources,
                next: 0,
            });
        });
    }

    fn struct_arguments(&mut self, mut state: StructCall) {
        self.next(move |checker, walk| {
            let Some(arg) = state.args.get(state.next) else {
                let missing: Vec<_> = state
                    .fields
                    .iter()
                    .zip(&state.sources)
                    .filter(|(_, source)| source.is_none())
                    .map(|((name, _), _)| name.as_str())
                    .collect();
                if !missing.is_empty() {
                    checker.error(
                        "missing-fields",
                        state.span,
                        format!("`{}` is missing: {}", state.name, missing.join(", ")),
                    );
                }
                checker.insert_call_res(
                    state.expr,
                    CallRes {
                        target: CallTarget::StructCtor(state.id),
                        args: state.sources.into_iter().flatten().collect(),
                    },
                );
                walk.result(Ty::Struct(state.id, state.generic_args));
                return;
            };
            let index = state.next;
            state.next += 1;
            let value = arg.value;
            let span = checker.ast.expr(value).span;
            let label = arg
                .label
                .as_ref()
                .map(|label| (label.text.as_str(), label.span))
                .or_else(|| {
                    let ExprKind::Name(name) = &checker.ast.expr(value).kind else {
                        return None;
                    };
                    state
                        .fields
                        .iter()
                        .any(|(field, _)| field == name)
                        .then_some((name.as_str(), span))
                });
            let expected = if let Some((label, label_span)) = label {
                match state.fields.iter().position(|(name, _)| name == label) {
                    Some(field) => {
                        if state.sources[field].is_some() {
                            checker.error(
                                "duplicate-arg",
                                label_span,
                                format!("field `{label}` is given twice"),
                            );
                        }
                        state.sources[field] = Some(ArgSource::Given(index as u32));
                        Some(state.fields[field].1.clone())
                    }
                    None => {
                        checker.error(
                            "unknown-field",
                            label_span,
                            format!("`{}` has no field `{label}`", state.name),
                        );
                        None
                    }
                }
            } else {
                checker.error(
                    "labels-required",
                    span,
                    format!(
                        "`{0}` construction labels every field — `{0}(field: value)`",
                        state.name
                    ),
                );
                None
            };
            walk.struct_arguments(state);
            walk.discard();
            walk.argument(value, expected, false);
        });
    }
}
