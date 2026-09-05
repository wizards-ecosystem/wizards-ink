use super::*;

impl Patterns<'_, '_> {
    pub(super) fn bind_path_pattern(
        &mut self,
        input: PatternInput,
        segments: &[ast::Name],
        args: Option<&ast::PatArgs>,
        expected: &Ty,
        span: Span,
    ) {
        let PatternInput { pat, shared } = input;
        if matches!(self.mode, Mode::Binder { .. })
            && segments.len() == 1
            && args.is_none()
            && segments[0]
                .text
                .chars()
                .next()
                .is_some_and(char::is_uppercase)
        {
            self.refutable_binder(span);
            return;
        }
        if matches!(self.mode, Mode::Binder { .. })
            && (segments.len() != 1
                || (args.is_some() && matches!(self.checker.u.shallow(expected), Ty::Enum(..))))
        {
            self.refutable_binder(span);
        }
        let scrut = self.checker.u.shallow(expected);

        // Qualified local variant: `Shape.Circle(...)`.
        if segments.len() == 2 {
            let candidate = self
                .checker
                .world
                .field_type_qualifier(self.checker.module_id, &segments[0].text);
            if let Some(TypeDef::Enum(enm)) = candidate {
                self.bind_selected_variant_pattern(
                    PatternInput { pat, shared },
                    enm,
                    &segments[1],
                    args,
                    expected,
                );
                return;
            }
            let imported = self
                .checker
                .world
                .module(self.checker.module_id)
                .imports
                .get(&segments[0].text)
                .and_then(|module| self.checker.world.declared_type(*module, &segments[1].text));
            if let Some(TypeDef::Struct(structure)) = imported {
                self.checker.check_type_visibility(
                    TypeDef::Struct(structure),
                    &segments[0].text,
                    segments[1].span,
                );
                if self.checker.sealed_struct(structure, span) {
                    self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
                } else if let Some(args) = args {
                    self.bind_selected_struct_pattern(
                        PatternInput { pat, shared },
                        structure,
                        args,
                        expected,
                        span,
                    );
                } else {
                    self.checker.error(
                        "pattern-type",
                        span,
                        format!(
                            "`{}.{}` is a struct pattern and needs `(...)`",
                            segments[0].text, segments[1].text
                        ),
                    );
                }
                return;
            }
            self.checker.error(
                "pattern-type",
                segments[0].span,
                format!(
                    "`{}` is neither a local enum nor an imported module with struct `{}`",
                    segments[0].text, segments[1].text
                ),
            );
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            return;
        }

        // Imported variant: `binding.Enum.Variant(...)`.
        if segments.len() == 3 {
            let binding = &segments[0];
            let enum_name = &segments[1];
            let variant = &segments[2];
            let module = self
                .checker
                .world
                .module(self.checker.module_id)
                .imports
                .get(&binding.text)
                .copied();
            let candidate =
                module.and_then(|module| self.checker.world.declared_type(module, &enum_name.text));
            let Some(TypeDef::Enum(enm)) = candidate else {
                self.checker.error(
                    "pattern-type",
                    enum_name.span,
                    format!(
                        "`{}.{}` is not an imported enum",
                        binding.text, enum_name.text
                    ),
                );
                self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
                return;
            };
            self.checker
                .check_type_visibility(TypeDef::Enum(enm), &binding.text, enum_name.span);
            self.bind_selected_variant_pattern(
                PatternInput { pat, shared },
                enm,
                variant,
                args,
                expected,
            );
            return;
        }
        if segments.len() > 3 {
            self.checker.error(
                "pattern-type",
                span,
                "variant patterns are `Name`, `Enum.Variant`, or `binding.Enum.Variant`",
            );
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            return;
        }

        let name = &segments[0];
        let uppercase = name
            .text
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase());
        let variants = if uppercase {
            self.checker
                .world
                .bare_variants(self.checker.module_id, &name.text)
        } else {
            Vec::new()
        };
        let structure = self
            .checker
            .world
            .module(self.checker.module_id)
            .types
            .get(&name.text)
            .and_then(|definition| match definition {
                TypeDef::Struct(id) => Some(*id),
                TypeDef::Enum(_) => None,
            });
        if variants.len() > 1 {
            self.checker
                .ambiguous_variant(&name.text, &variants, name.span);
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            return;
        }
        if uppercase {
            if let Some(pat_args) = args
                && let Some(structure) = structure
                && (variants.is_empty() || self.struct_pattern_shape(structure, pat_args))
            {
                self.bind_selected_struct_pattern(
                    PatternInput { pat, shared },
                    structure,
                    pat_args,
                    expected,
                    span,
                );
                return;
            }
            if let [variant] = variants.as_slice() {
                self.bind_selected_variant_pattern(
                    PatternInput { pat, shared },
                    variant.0,
                    name,
                    args,
                    expected,
                );
                return;
            }
        }
        match (&scrut, args, uppercase) {
            // Bare name, no args: a variant of the scrutinee's enum, else a binding.
            (Ty::Enum(id, _), None, false) if matches!(self.mode, Mode::Match) => {
                let info = self.checker.world.enum_info(*id);
                if let Some((variant, _)) = info
                    .variants
                    .iter()
                    .find(|(variant, _)| variant.eq_ignore_ascii_case(&name.text))
                {
                    let qualified = self.variant_qualification(*id, variant);
                    self.checker.error(
                        "variant-case",
                        name.span,
                        format!(
                            "`{}` is lowercase, so it binds a new name; match `{qualified}` to name the variant",
                            name.text
                        ),
                    );
                }
                self.bind_name(
                    pat,
                    &name.text,
                    expected,
                    shared.as_deref().map(Vec::as_slice),
                    span,
                );
            }
            (Ty::Error | Ty::Never, _, _) | (Ty::Var(_), _, true) => {
                self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            }
            (_, None, false) => self.bind_name(
                pat,
                &name.text,
                expected,
                shared.as_deref().map(Vec::as_slice),
                span,
            ),
            (_, None, true) => {
                let shown = self.checker.show(&scrut);
                self.checker.error(
                    "pattern-type",
                    span,
                    format!(
                        "`{}` is a variant pattern, but the value is {shown}",
                        name.text
                    ),
                );
            }
            // With args: the scrutinee struct destructured.
            (Ty::Struct(id, targs), Some(pat_args), _) => {
                let (id, targs) = (*id, targs.as_slice());
                let info = self.checker.world.struct_info(id);
                if info.name != name.text {
                    self.checker.error(
                        "pattern-type",
                        name.span,
                        format!("the value here is `{}`, not `{}`", info.name, name.text),
                    );
                    return;
                }
                self.bind_struct_pattern(PatternInput { pat, shared }, id, targs, pat_args, span);
            }
            // Nothing is known about the value, and that was already
            // reported where it became unknown. The pattern still binds its
            // names — marked — so the arm's body is checked rather than
            // complaining about names the reader can plainly see
            // ([ADR-0029](../../../../../../docs/decisions/0029-marked-core.md)).
            (other, Some(_), _) => {
                let shown = self.checker.show(other);
                self.checker.error(
                    "pattern-type",
                    span,
                    format!("this pattern destructures, but the value is {shown}"),
                );
                self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            }
        }
    }

    fn variant_qualification(&self, enm: EnumId, variant: &str) -> String {
        let info = self.checker.world.enum_info(enm);
        let mut type_bindings: Vec<&str> = self
            .checker
            .world
            .module(self.checker.module_id)
            .types
            .iter()
            .filter_map(|(binding, definition)| match definition {
                TypeDef::Enum(id) if *id == enm => Some(binding.as_str()),
                _ => None,
            })
            .collect();
        type_bindings.sort_unstable();
        if let Some(binding) = type_bindings.first() {
            return format!("{binding}.{variant}");
        }
        if info.module == self.checker.module_id
            || Some(info.module) == self.checker.world.prelude_module
        {
            return format!("{}.{variant}", info.name);
        }
        let mut bindings: Vec<&str> = self
            .checker
            .world
            .module(self.checker.module_id)
            .imports
            .iter()
            .filter_map(|(binding, module)| (*module == info.module).then_some(binding.as_str()))
            .collect();
        bindings.sort_unstable();
        match bindings.first() {
            Some(binding) => format!("{binding}.{}.{variant}", info.name),
            None => format!("{}.{variant}", info.name),
        }
    }

    fn bind_variant_pattern(
        &mut self,
        input: PatternInput,
        enm: EnumId,
        enum_args: &[Ty],
        variant_name: &ast::Name,
        args: Option<&ast::PatArgs>,
    ) {
        let PatternInput { pat, shared } = input;
        let span = variant_name.span;
        let info = self.checker.world.enum_info(enm);
        let Some(idx) = info.variant(&variant_name.text) else {
            let enum_name = info.name.clone();
            self.checker.error(
                "unknown-variant",
                variant_name.span,
                format!("`{enum_name}` has no variant `{}`", variant_name.text),
            );
            return;
        };
        let payload: Vec<Ty> = info.variants[idx as usize]
            .1
            .iter()
            .map(|t| t.instantiate(enum_args))
            .collect();
        self.checker
            .insert_pat_res(pat, PatRes::Variant { enm, variant: idx });

        let Some(pat_args) = args else {
            if !payload.is_empty() {
                self.checker.error(
                    "variant-arity",
                    span,
                    format!("`{}` carries {} value(s)", variant_name.text, payload.len()),
                );
            }
            return;
        };
        if payload.is_empty() {
            self.checker.error(
                "variant-arity",
                span,
                format!(
                    "`{}` carries no values; match it as `{}` without `()`",
                    variant_name.text, variant_name.text
                ),
            );
            for arg in pat_args.args.iter().rev() {
                self.pattern(arg.pat, Ty::Error, shared.clone());
            }
            return;
        }
        if pat_args.has_rest {
            self.checker.error(
                "rest-in-variant",
                span,
                "`..` is for struct patterns — variant payloads are positional",
            );
        }
        if pat_args.args.iter().any(|a| a.label.is_some()) {
            self.checker.error(
                "label-in-variant",
                span,
                "variant payloads are positional — labels are for struct patterns",
            );
        }
        if pat_args.args.len() != payload.len() {
            self.checker.error(
                "variant-arity",
                span,
                format!(
                    "`{}` carries {} value{}, this pattern has {}",
                    variant_name.text,
                    payload.len(),
                    if payload.len() == 1 { "" } else { "s" },
                    pat_args.args.len()
                ),
            );
        }
        for arg in pat_args.args.iter().skip(payload.len()).rev() {
            self.pattern(arg.pat, Ty::Error, shared.clone());
        }
        for (arg, ty) in pat_args.args.iter().zip(&payload).rev() {
            self.pattern(arg.pat, ty.clone(), shared.clone());
        }
    }

    fn bind_selected_variant_pattern(
        &mut self,
        input: PatternInput,
        enm: EnumId,
        variant: &ast::Name,
        args: Option<&ast::PatArgs>,
        expected: &Ty,
    ) {
        let PatternInput { pat, shared } = input;
        if self.checker.sealed_enum(enm, variant.span) {
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            return;
        }
        match self.checker.u.shallow(expected) {
            Ty::Enum(found, ref targs) if found == enm => {
                self.bind_variant_pattern(PatternInput { pat, shared }, enm, targs, variant, args);
            }
            Ty::Error | Ty::Never => self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice)),
            other => {
                let wanted = self.checker.world.enum_info(enm).name.clone();
                let shown = display(&self.checker.u.resolve(&other), self.checker.world);
                self.checker.error(
                    "pattern-type",
                    variant.span,
                    format!(
                        "`{wanted}.{}` matches `{wanted}`, but the value is {shown}",
                        variant.text
                    ),
                );
                self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            }
        }
    }

    fn bind_selected_struct_pattern(
        &mut self,
        input: PatternInput,
        structure: StructId,
        args: &ast::PatArgs,
        expected: &Ty,
        span: Span,
    ) {
        let PatternInput { pat, shared } = input;
        if self.checker.sealed_struct(structure, span) {
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            return;
        }
        match self.checker.u.shallow(expected) {
            Ty::Struct(found, ref targs) if found == structure => {
                self.bind_struct_pattern(
                    PatternInput { pat, shared },
                    structure,
                    targs,
                    args,
                    span,
                );
            }
            Ty::Error | Ty::Never => self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice)),
            other => {
                let wanted = self.checker.world.struct_info(structure).name.clone();
                let shown = display(&self.checker.u.resolve(&other), self.checker.world);
                self.checker.error(
                    "pattern-type",
                    span,
                    format!("`{wanted}(...)` matches `{wanted}`, but the value is {shown}"),
                );
                self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            }
        }
    }

    fn struct_pattern_shape(&self, structure: StructId, args: &ast::PatArgs) -> bool {
        let fields: Vec<&str> = self
            .checker
            .world
            .struct_info(structure)
            .fields
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        args.has_rest
            || args.args.is_empty() && fields.is_empty()
            || args.args.iter().any(|arg| {
                arg.label.is_some()
                    || matches!(
                        &self.checker.ast.pat(arg.pat).kind,
                        ast::PatKind::Path { segments, args: None }
                            if matches!(segments.as_slice(), [name] if fields.contains(&name.text.as_str()))
                    )
            })
    }

    fn bind_struct_pattern(
        &mut self,
        input: PatternInput,
        id: StructId,
        targs: &[Ty],
        pat_args: &ast::PatArgs,
        span: Span,
    ) {
        let PatternInput { pat, shared } = input;
        if self.checker.sealed_struct(id, span) {
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            return;
        }
        let info = self.checker.world.struct_info(id);
        let struct_name = info.name.clone();
        let fields: Vec<(String, Ty)> = info
            .fields
            .iter()
            .map(|(n, t)| (n.clone(), t.instantiate(targs)))
            .collect();

        self.struct_pattern(StructPattern {
            pat,
            id,
            name: struct_name,
            fields,
            args: pat_args.clone(),
            shared,
            span,
        });
    }
}
