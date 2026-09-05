use super::*;

pub(super) type Shared = Option<std::rc::Rc<Vec<(String, u32)>>>;

pub(super) struct PatternInput {
    pub(super) pat: PatId,
    pub(super) shared: Shared,
}

impl<'a> Checker<'a> {
    pub(super) fn bind_pattern(
        &mut self,
        pat: PatId,
        expected: &Ty,
        shared: Option<&[(String, u32)]>,
    ) {
        let shared = shared.map(|bindings| std::rc::Rc::new(bindings.to_vec()));
        walk::Walk::run_empty(self, |walk| walk.pattern(pat, expected.clone(), shared));
    }

    pub(super) fn refutable_binder(&mut self, span: Span) {
        if self.binder.is_some() {
            self.error(
                "refutable-binder",
                span,
                "this pattern can fail to match — binders accept only names, `_`, tuples, and structs",
            );
        }
    }

    pub(super) fn bind_binder_pattern(
        &mut self,
        pat: PatId,
        ty: &Ty,
        mutable: bool,
        is_param: bool,
        root: Option<u32>,
    ) {
        let direct_name = match &self.ast.pat(pat).kind {
            ast::PatKind::Path {
                segments,
                args: None,
            } if segments.len() == 1
                && !segments[0]
                    .text
                    .chars()
                    .next()
                    .is_some_and(char::is_uppercase) =>
            {
                Some((segments[0].text.clone(), segments[0].span))
            }
            _ => None,
        };
        if let (Some(root), Some((name, span))) = (root, direct_name) {
            self.pat_tys.push((pat, ty.clone()));
            self.attach_param_name(root, &name, span);
            self.insert_pat_res(pat, PatRes::Binding(root));
            return;
        }
        let previous = self.binder.replace((mutable, is_param));
        self.bind_pattern(pat, ty, None);
        self.binder = previous;
    }

    /// Binds every name a pattern introduces, with nothing known about it.
    ///
    /// Used where the value's type is already marked: the pattern cannot be
    /// checked, but the names it writes are still in scope for the body, and
    /// a body full of `cannot find x` is a cascade rather than a diagnosis.
    pub(super) fn mark_pattern(&mut self, pat: PatId, shared: Option<&[(String, u32)]>) {
        let mut pending = vec![pat];
        while let Some(pat) = pending.pop() {
            let span = self.ast.pat(pat).span;
            match self.ast.pat(pat).kind.clone() {
                ast::PatKind::Tuple(elems) => {
                    pending.extend(elems.into_iter().rev());
                }
                ast::PatKind::Path { segments, args } => {
                    match args {
                        Some(args) => {
                            pending.extend(args.args.iter().rev().map(|arg| arg.pat));
                        }
                        // A bare lowercase path is a binding; a qualified one names
                        // a variant, and binds nothing.
                        None if segments.len() == 1
                            && !segments[0]
                                .text
                                .chars()
                                .next()
                                .is_some_and(|c| c.is_ascii_uppercase()) =>
                        {
                            let name = segments[0].text.clone();
                            self.bind_name(pat, &name, &Ty::Error, shared, span);
                        }
                        None => {}
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn current_scope_bindings(&mut self) -> Vec<(String, u32)> {
        self.body().scopes.last().cloned().unwrap_or_default()
    }

    fn bind_name(
        &mut self,
        pat: PatId,
        name: &str,
        ty: &Ty,
        shared: Option<&[(String, u32)]>,
        span: Span,
    ) {
        match shared {
            Some(bindings) => match bindings.iter().find(|(n, _)| n == name) {
                Some((_, slot)) => {
                    let slot_ty = self.body().locals[*slot as usize].ty.clone();
                    self.unify_at(ty, &slot_ty, span, "this or-pattern binding");
                    self.insert_pat_res(pat, PatRes::Binding(*slot));
                }
                None => {
                    self.error(
                        "or-pattern-bindings",
                        span,
                        format!("`{name}` is not bound by every alternative of this or-pattern"),
                    );
                }
            },
            None => {
                let (mutable, is_param) = self.binder.unwrap_or((false, false));
                let slot = self.declare(name, mutable, is_param, ty.clone(), span);
                self.insert_pat_res(pat, PatRes::Binding(slot));
            }
        }
    }

    pub(super) fn bind_path_pattern(
        &mut self,
        walk: &mut walk::Walk<'a>,
        input: PatternInput,
        segments: &[ast::Name],
        args: Option<&ast::PatArgs>,
        expected: &Ty,
        span: Span,
    ) {
        let PatternInput { pat, shared } = input;
        if self.binder.is_some()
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
        if self.binder.is_some()
            && (segments.len() != 1
                || (args.is_some() && matches!(self.u.shallow(expected), Ty::Enum(..))))
        {
            self.refutable_binder(span);
        }
        let scrut = self.u.shallow(expected);

        // Qualified local variant: `Shape.Circle(...)`.
        if segments.len() == 2 {
            let candidate = self
                .world
                .field_type_qualifier(self.module_id, &segments[0].text);
            if let Some(TypeDef::Enum(enm)) = candidate {
                self.bind_selected_variant_pattern(
                    walk,
                    PatternInput { pat, shared },
                    enm,
                    &segments[1],
                    args,
                    expected,
                );
                return;
            }
            let imported = self
                .world
                .module(self.module_id)
                .imports
                .get(&segments[0].text)
                .and_then(|module| self.world.declared_type(*module, &segments[1].text));
            if let Some(TypeDef::Struct(structure)) = imported {
                self.check_type_visibility(
                    TypeDef::Struct(structure),
                    &segments[0].text,
                    segments[1].span,
                );
                if self.sealed_struct(structure, span) {
                    self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
                } else if let Some(args) = args {
                    self.bind_selected_struct_pattern(
                        walk,
                        PatternInput { pat, shared },
                        structure,
                        args,
                        expected,
                        span,
                    );
                } else {
                    self.error(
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
            self.error(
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
                .world
                .module(self.module_id)
                .imports
                .get(&binding.text)
                .copied();
            let candidate =
                module.and_then(|module| self.world.declared_type(module, &enum_name.text));
            let Some(TypeDef::Enum(enm)) = candidate else {
                self.error(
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
            self.check_type_visibility(TypeDef::Enum(enm), &binding.text, enum_name.span);
            self.bind_selected_variant_pattern(
                walk,
                PatternInput { pat, shared },
                enm,
                variant,
                args,
                expected,
            );
            return;
        }
        if segments.len() > 3 {
            self.error(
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
            self.world.bare_variants(self.module_id, &name.text)
        } else {
            Vec::new()
        };
        let structure = self
            .world
            .module(self.module_id)
            .types
            .get(&name.text)
            .and_then(|definition| match definition {
                TypeDef::Struct(id) => Some(*id),
                TypeDef::Enum(_) => None,
            });
        if variants.len() > 1 {
            self.ambiguous_variant(&name.text, &variants, name.span);
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            return;
        }
        if uppercase {
            if let Some(pat_args) = args
                && let Some(structure) = structure
                && (variants.is_empty() || self.struct_pattern_shape(structure, pat_args))
            {
                self.bind_selected_struct_pattern(
                    walk,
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
                    walk,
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
            (Ty::Enum(id, _), None, false) if self.binder.is_none() => {
                let info = self.world.enum_info(*id);
                if let Some((variant, _)) = info
                    .variants
                    .iter()
                    .find(|(variant, _)| variant.eq_ignore_ascii_case(&name.text))
                {
                    let qualified = self.variant_qualification(*id, variant);
                    self.error(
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
                let shown = self.show(&scrut);
                self.error(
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
                let info = self.world.struct_info(id);
                if info.name != name.text {
                    self.error(
                        "pattern-type",
                        name.span,
                        format!("the value here is `{}`, not `{}`", info.name, name.text),
                    );
                    return;
                }
                self.bind_struct_pattern(
                    walk,
                    PatternInput { pat, shared },
                    id,
                    targs,
                    pat_args,
                    span,
                );
            }
            // Nothing is known about the value, and that was already
            // reported where it became unknown. The pattern still binds its
            // names — marked — so the arm's body is checked rather than
            // complaining about names the reader can plainly see
            // ([ADR-0029](../../../../../docs/decisions/0029-marked-core.md)).
            (other, Some(_), _) => {
                let shown = self.show(other);
                self.error(
                    "pattern-type",
                    span,
                    format!("this pattern destructures, but the value is {shown}"),
                );
                self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            }
        }
    }

    fn variant_qualification(&self, enm: EnumId, variant: &str) -> String {
        let info = self.world.enum_info(enm);
        let mut type_bindings: Vec<&str> = self
            .world
            .module(self.module_id)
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
        if info.module == self.module_id || Some(info.module) == self.world.prelude_module {
            return format!("{}.{variant}", info.name);
        }
        let mut bindings: Vec<&str> = self
            .world
            .module(self.module_id)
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
        walk: &mut walk::Walk<'a>,
        input: PatternInput,
        enm: EnumId,
        enum_args: &[Ty],
        variant_name: &ast::Name,
        args: Option<&ast::PatArgs>,
    ) {
        let PatternInput { pat, shared } = input;
        let span = variant_name.span;
        let info = self.world.enum_info(enm);
        let Some(idx) = info.variant(&variant_name.text) else {
            let enum_name = info.name.clone();
            self.error(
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
        self.insert_pat_res(pat, PatRes::Variant { enm, variant: idx });

        let Some(pat_args) = args else {
            if !payload.is_empty() {
                self.error(
                    "variant-arity",
                    span,
                    format!("`{}` carries {} value(s)", variant_name.text, payload.len()),
                );
            }
            return;
        };
        if payload.is_empty() {
            self.error(
                "variant-arity",
                span,
                format!(
                    "`{}` carries no values; match it as `{}` without `()`",
                    variant_name.text, variant_name.text
                ),
            );
            for arg in pat_args.args.iter().rev() {
                walk.pattern(arg.pat, Ty::Error, shared.clone());
            }
            return;
        }
        if pat_args.has_rest {
            self.error(
                "rest-in-variant",
                span,
                "`..` is for struct patterns — variant payloads are positional",
            );
        }
        if pat_args.args.iter().any(|a| a.label.is_some()) {
            self.error(
                "label-in-variant",
                span,
                "variant payloads are positional — labels are for struct patterns",
            );
        }
        if pat_args.args.len() != payload.len() {
            self.error(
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
            walk.pattern(arg.pat, Ty::Error, shared.clone());
        }
        for (arg, ty) in pat_args.args.iter().zip(&payload).rev() {
            walk.pattern(arg.pat, ty.clone(), shared.clone());
        }
    }

    fn bind_selected_variant_pattern(
        &mut self,
        walk: &mut walk::Walk<'a>,
        input: PatternInput,
        enm: EnumId,
        variant: &ast::Name,
        args: Option<&ast::PatArgs>,
        expected: &Ty,
    ) {
        let PatternInput { pat, shared } = input;
        if self.sealed_enum(enm, variant.span) {
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            return;
        }
        match self.u.shallow(expected) {
            Ty::Enum(found, ref targs) if found == enm => {
                self.bind_variant_pattern(
                    walk,
                    PatternInput { pat, shared },
                    enm,
                    targs,
                    variant,
                    args,
                );
            }
            Ty::Error | Ty::Never => self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice)),
            other => {
                let wanted = self.world.enum_info(enm).name.clone();
                let shown = display(&self.u.resolve(&other), self.world);
                self.error(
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
        walk: &mut walk::Walk<'a>,
        input: PatternInput,
        structure: StructId,
        args: &ast::PatArgs,
        expected: &Ty,
        span: Span,
    ) {
        let PatternInput { pat, shared } = input;
        if self.sealed_struct(structure, span) {
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            return;
        }
        match self.u.shallow(expected) {
            Ty::Struct(found, ref targs) if found == structure => {
                self.bind_struct_pattern(
                    walk,
                    PatternInput { pat, shared },
                    structure,
                    targs,
                    args,
                    span,
                );
            }
            Ty::Error | Ty::Never => self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice)),
            other => {
                let wanted = self.world.struct_info(structure).name.clone();
                let shown = display(&self.u.resolve(&other), self.world);
                self.error(
                    "pattern-type",
                    span,
                    format!("`{wanted}(...)` matches `{wanted}`, but the value is {shown}"),
                );
                self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            }
        }
    }

    pub(super) fn struct_pattern_shape(&self, structure: StructId, args: &ast::PatArgs) -> bool {
        let fields: Vec<&str> = self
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
                        &self.ast.pat(arg.pat).kind,
                        ast::PatKind::Path { segments, args: None }
                            if matches!(segments.as_slice(), [name] if fields.contains(&name.text.as_str()))
                    )
            })
    }

    fn bind_struct_pattern(
        &mut self,
        walk: &mut walk::Walk<'a>,
        input: PatternInput,
        id: StructId,
        targs: &[Ty],
        pat_args: &ast::PatArgs,
        span: Span,
    ) {
        let PatternInput { pat, shared } = input;
        if self.sealed_struct(id, span) {
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice));
            return;
        }
        let info = self.world.struct_info(id);
        let struct_name = info.name.clone();
        let fields: Vec<(String, Ty)> = info
            .fields
            .iter()
            .map(|(n, t)| (n.clone(), t.instantiate(targs)))
            .collect();

        walk.struct_pattern(walk::StructPattern {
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
