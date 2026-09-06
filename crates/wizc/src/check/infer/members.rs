use super::*;
use crate::compiler_control::materialize::{append_text, text_eq};

impl Checker<'_> {
    pub(super) fn infer_name(
        &mut self,
        expr: ExprId,
        name: &str,
        span: Span,
        expected: Option<&Ty>,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;

        Ok(match self.resolve_name(name)? {
            // A default is evaluated where the *caller* stands, before the
            // frame it would belong to exists, so no parameter or local is in
            // scope in one. The names resolve — the parameters are declared
            // before their defaults are checked, so that a default may be
            // written in terms of its own type — and every other const rule
            // let a bare name through, so the checker promised a value the
            // backends then indexed a frame for and did not find.
            Resolved::Value(NameRes::Local(_) | NameRes::Capture(_), _) if self.const_mode => {
                self.error(
                    "const-expr",
                    span,
                    format_text(
                        self.budget,
                        format_args!(
                            "`{name}` is not in scope here — a default argument is evaluated \
                         before the call, so it cannot read a parameter or a local"
                        ),
                    )?,
                )?;
                materialize::scalar_type(self.budget, Ty::Error)?
            }
            Resolved::Value(res, ty) => {
                if let NameRes::Fn(id) = res {
                    let info = self.world.fn_info(id);
                    let mut inout = false;
                    for param in &info.params {
                        self.budget.work(1)?;
                        if param.inout {
                            inout = true;
                            break;
                        }
                    }
                    if inout {
                        self.error(
                            "inout-fn-value",
                            span,
                            format_text(
                                self.budget,
                                format_args!(
                                    "`{name}` has an inout parameter, so it can only be called \
                                 directly, not passed as a value"
                                ),
                            )?,
                        )?;
                    }
                }
                if !self.allow_fn_param
                    && let Some((_, _, _, true, _)) = self.lookup_local(name)?
                {
                    self.error(
                        "escaping-fn-param",
                        span,
                        format_text(
                            self.budget,
                            format_args!(
                                "`{name}` is a non-escaping function parameter — call it or \
                             pass it along; storing or returning one needs an effect row \
                             in its type, which arrives in v0.3"
                            ),
                        )?,
                    )?;
                }
                self.insert_name_res(expr, res)?;
                ty
            }
            Resolved::BareVariants(candidates) => {
                self.resolve_bare_variant_value(expr, name, &candidates, span)?
            }
            Resolved::StructVariants(structure, candidates) => self.resolve_struct_variant_value(
                expr,
                name,
                structure,
                &candidates,
                expected,
                span,
            )?,
            Resolved::StructType(id) => self.struct_constructor_value(expr, id)?,
            Resolved::EnumType(id) => {
                let enum_name = &self.world.enum_info(id).name;
                self.error(
                    "type-as-value",
                    span,
                    format_text(self.budget, format_args!("`{enum_name}` is a type — construct a value with `{enum_name}.Variant(...)`"))?,
                )?;
                materialize::scalar_type(self.budget, Ty::Error)?
            }
            Resolved::Module(_) => {
                self.error(
                    "module-as-value",
                    span,
                    format_text(
                        self.budget,
                        format_args!(
                            "`{name}` is a module — use one of its items, like `{name}.item`"
                        ),
                    )?,
                )?;
                materialize::scalar_type(self.budget, Ty::Error)?
            }
            Resolved::MarkedImport(_) => materialize::scalar_type(self.budget, Ty::Error)?,
            Resolved::AmbiguousBuiltin => {
                self.error(
                    "ambiguous-name",
                    span,
                    format_text(self.budget, format_args!(
                        "`{name}` is several functions, and a value can only be one of them — call it here, or wrap the one you mean: fn(x) {{ {name}(x) }}"
                    ))?,
                )?;
                materialize::scalar_type(self.budget, Ty::Error)?
            }
            Resolved::Unknown => {
                // A reserved word is not a name the author got wrong; it is a
                // name they are not allowed yet, and the parser said so where
                // they wrote it. Saying `cannot find where` on top of that
                // invents a second mistake — and an unknown name stops effect
                // checking, so the invented one hid a real diagnostic.
                if reserved_in(self.budget, name)? {
                    return materialize::scalar_type(self.budget, Ty::Error);
                }
                let mut message = String::new();
                let mut capacity = 0;
                append_text(self.budget, &mut message, &mut capacity, "cannot find `")?;
                append_text(self.budget, &mut message, &mut capacity, name)?;
                append_text(self.budget, &mut message, &mut capacity, "`")?;
                // A bare variant name is the mistake this language invites:
                // patterns take one, and `Some`, `None`, `Ok` and `Err` are
                // written bare because the prelude exports them. Edit distance
                // answered with whatever was spelled nearest — `Red` suggested
                // the prelude's `get` — which points away from the fix.
                if let Some(help) = absent_value_in(self.budget, name)? {
                    append_text(self.budget, &mut message, &mut capacity, help)?;
                } else if let Some(qualified) = self.variant_named(name)? {
                    append_text(
                        self.budget,
                        &mut message,
                        &mut capacity,
                        " — did you mean `",
                    )?;
                    append_text(self.budget, &mut message, &mut capacity, &qualified)?;
                    append_text(self.budget, &mut message, &mut capacity, "`?")?;
                } else if let Some(suggestion) = self.suggest(name)? {
                    append_text(
                        self.budget,
                        &mut message,
                        &mut capacity,
                        " — did you mean `",
                    )?;
                    append_text(self.budget, &mut message, &mut capacity, &suggestion)?;
                    append_text(self.budget, &mut message, &mut capacity, "`?")?;
                }
                self.error("unknown-name", span, message)?;
                materialize::scalar_type(self.budget, Ty::Error)?
            }
        })
    }

    pub(super) fn field_prefix(
        &mut self,
        expr: ExprId,
        base: ExprId,
        name: &ast::Name,
        optional: bool,
        span: Span,
    ) -> CheckResult<Option<Ty>> {
        self.budget.work(1)?;

        // `module.item` and `Enum.Variant` read as field syntax; resolve those first.
        let ast = self.ast;
        if let ExprKind::Name(base_name) = &ast.expr(base).kind
            && !optional
        {
            match self.resolve_field_base_name(base_name, &name.text)? {
                Resolved::Module(id) | Resolved::MarkedImport(Some(id)) => {
                    return Ok(Some(self.module_member(expr, id, name, span)?));
                }
                Resolved::MarkedImport(None) => {
                    return Ok(Some(materialize::scalar_type(self.budget, Ty::Error)?));
                }
                Resolved::EnumType(id) => {
                    return Ok(Some(self.variant_value(expr, id, name, span)?));
                }
                _ => {}
            }
        }
        if !optional && let Some((enm, _)) = self.module_enum_base(base)? {
            return Ok(Some(self.variant_value(expr, enm, name, span)?));
        }
        if self.const_mode {
            self.error(
                "const-expr",
                span,
                "compile-time expressions cannot read fields of runtime values",
            )?;
            return Ok(Some(materialize::scalar_type(self.budget, Ty::Error)?));
        }

        Ok(None)
    }

    pub(super) fn field_result(
        &mut self,
        expr: ExprId,
        base: ExprId,
        base_ty: Ty,
        name: &ast::Name,
        optional: bool,
        span: Span,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;

        if matches!(self.shallow(&base_ty)?, Ty::Error) {
            return materialize::scalar_type(self.budget, Ty::Error);
        }
        let inner = if optional {
            let elem = self.fresh()?;
            let opt = self.option_of(self.copy_ty(&elem)?)?;
            let base_span = self.ast.expr(base).span;
            self.unify_at(&base_ty, &opt, base_span, "`?.` needs an Option, and this")?;
            elem
        } else {
            base_ty
        };

        let field_ty = match self.shallow(&inner)? {
            Ty::Struct(id, ref args) => {
                if self.sealed_struct(id, name.span)? {
                    return materialize::scalar_type(self.budget, Ty::Error);
                }
                let world = self.world;
                let info = world.struct_info(id);
                let mut found = None;
                for (index, (field, _)) in info.fields.iter().enumerate() {
                    self.budget.work(1)?;
                    if text_eq(self.budget, field, &name.text)? {
                        found = Some(index);
                        break;
                    }
                }
                match found {
                    Some(idx) => {
                        let field = u32::try_from(idx).map_err(|_| self.budget.overflow_error())?;
                        self.insert_field_res(expr, field)?;
                        self.instantiate_ty(&info.fields[idx].1, args)?
                    }
                    None => {
                        let struct_name = &info.name;
                        self.error(
                            "unknown-field",
                            name.span,
                            format_text(
                                self.budget,
                                format_args!("`{struct_name}` has no field `{}`", name.text),
                            )?,
                        )?;
                        materialize::scalar_type(self.budget, Ty::Error)?
                    }
                }
            }
            Ty::Error | Ty::Never => materialize::scalar_type(self.budget, Ty::Error)?,
            Ty::Var(_) => {
                self.error(
                    "cannot-infer",
                    span,
                    "the type here isn't known yet — add an annotation",
                )?;
                materialize::scalar_type(self.budget, Ty::Error)?
            }
            other => {
                let shown = display_in(&self.resolve(&other)?, self.world, self.budget)?;
                self.error(
                    "unknown-field",
                    name.span,
                    format_text(
                        self.budget,
                        format_args!("{shown} has no fields — functions are called with `()`"),
                    )?,
                )?;
                materialize::scalar_type(self.budget, Ty::Error)?
            }
        };

        if optional {
            self.wrap_optional(expr, field_ty)
        } else {
            Ok(field_ty)
        }
    }

    pub(super) fn wrap_optional(&mut self, expr: ExprId, member_ty: Ty) -> CheckResult<Ty> {
        self.budget.work(1)?;

        let flattens = matches!(
            self.shallow(&member_ty)?,
            Ty::Enum(id, _) if id == self.world.option
        );
        self.insert_opt_flatten(expr, flattens)?;
        if flattens {
            Ok(member_ty)
        } else {
            self.option_of(member_ty)
        }
    }

    /// `base` shaped like `module.EnumName` — the qualified enum for
    /// cross-module variant access.
    pub(super) fn module_enum_base(
        &mut self,
        base: ExprId,
    ) -> CheckResult<Option<(EnumId, ModuleId)>> {
        self.budget.work(1)?;
        let ast = self.ast;
        let ExprKind::Field {
            base: inner,
            name,
            optional: false,
        } = &ast.expr(base).kind
        else {
            return Ok(None);
        };
        let ExprKind::Name(module_name) = &ast.expr(*inner).kind else {
            return Ok(None);
        };
        let Resolved::Module(module) = self.resolve_name(module_name)? else {
            return Ok(None);
        };
        match declared_type(self.budget, self.world, module, &name.text)? {
            Some(TypeDef::Enum(id)) => {
                self.check_type_visibility(TypeDef::Enum(id), module_name, ast.expr(base).span)?;
                Ok(Some((id, module)))
            }
            _ => Ok(None),
        }
    }

    pub(super) fn check_type_visibility(
        &mut self,
        def: TypeDef,
        module_name: &str,
        span: Span,
    ) -> CheckResult<()> {
        self.budget.work(1)?;
        let world = self.world;
        let (is_pub, name) = match def {
            TypeDef::Struct(id) => {
                let info = world.struct_info(id);
                (info.is_pub, &info.name)
            }
            TypeDef::Enum(id) => {
                let info = world.enum_info(id);
                (info.is_pub, &info.name)
            }
        };
        if !is_pub {
            self.error(
                "private-item",
                span,
                format_text(
                    self.budget,
                    format_args!("`{module_name}.{name}` is private — mark it `pub`"),
                )?,
            )?;
        }
        Ok(())
    }

    pub(super) fn sealed_struct(&mut self, id: StructId, span: Span) -> CheckResult<bool> {
        self.budget.work(1)?;
        let world = self.world;
        let info = world.struct_info(id);
        if !info.is_pub || !info.is_opaque || info.module == self.module_id {
            return Ok(false);
        }
        self.report_sealed(info.module, &info.name, OpaqueNominal::Struct(id), span)?;
        Ok(true)
    }

    pub(super) fn sealed_enum(&mut self, id: EnumId, span: Span) -> CheckResult<bool> {
        self.budget.work(1)?;
        let world = self.world;
        let info = world.enum_info(id);
        if !info.is_pub || !info.is_opaque || info.module == self.module_id {
            return Ok(false);
        }
        self.report_sealed(info.module, &info.name, OpaqueNominal::Enum(id), span)?;
        Ok(true)
    }

    pub(super) fn report_sealed(
        &mut self,
        module: ModuleId,
        name: &str,
        nominal: OpaqueNominal,
        span: Span,
    ) -> CheckResult<()> {
        self.budget.work(1)?;
        let world = self.world;
        let module_name = &world.module(module).name;
        let mut qualification = None;
        for (binding, target) in &world.module(self.module_id).imports {
            self.budget.work(1)?;
            if *target == module
                && match qualification {
                    Some(current) => text_less(self.budget, binding, current)?,
                    None => true,
                }
            {
                qualification = Some(binding.as_str());
            }
        }
        let qualification = qualification.unwrap_or(module_name);
        let mut operations = Vec::new();
        let mut capacity = 0;
        for function in &world.fns {
            self.budget.work(1)?;
            if function.module == module
                && function.is_pub
                && contains_nominal_in(self.budget, &function.ret, nominal)?
            {
                let operation = format_text(
                    self.budget,
                    format_args!("`{qualification}.{}`", function.name),
                )?;
                let required = operations
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| self.budget.overflow_error())?;
                reserve_vec(self.budget, &mut operations, &mut capacity, required)?;
                self.budget.work(1)?;
                operations.push(operation);
            }
        }
        sort_unique(self.budget, &mut operations)?;
        let guidance = if operations.is_empty() {
            copy_text(
                self.budget,
                "this module exposes no public operation that returns it yet",
            )?
        } else {
            let joined = join(self.budget, &operations, ", ")?;
            format_text(
                self.budget,
                format_args!("public operations that return it: {joined}"),
            )?
        };
        self.error("sealed-representation", span,
            format_text(self.budget, format_args!(
                "`{qualification}.{name}` has a sealed representation outside module `{module_name}` — use its public operations; {guidance}"
            ))?)?;
        Ok(())
    }

    pub(super) fn module_member(
        &mut self,
        expr: ExprId,
        module: ModuleId,
        name: &ast::Name,
        span: Span,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;
        let world = self.world;
        let module_name = &world.module(module).name;
        match declared_type(self.budget, world, module, &name.text)? {
            Some(TypeDef::Struct(id)) => {
                self.check_type_visibility(TypeDef::Struct(id), module_name, span)?;
                if self.sealed_struct(id, span)? {
                    return materialize::scalar_type(self.budget, Ty::Error);
                }
                self.insert_name_res(expr, NameRes::StructCtor(id))?;
                let info = world.struct_info(id);
                let args = self.instantiate(&info.bounds, &info.name)?;
                let fields = materialize::sequence(self.budget, &info.fields, |(_, ty)| {
                    ty.instantiate_in(&args, self.budget)
                })?;
                let result = materialize::struct_type(self.budget, id, args)?;
                return materialize::function_type(self.budget, fields, result);
            }
            Some(TypeDef::Enum(_)) => {
                self.error(
                    "type-as-value",
                    span,
                    format_text(
                        self.budget,
                        format_args!(
                            "`{module_name}.{0}` is an enum — write `{module_name}.{0}.Variant`",
                            name.text
                        ),
                    )?,
                )?;
                return materialize::scalar_type(self.budget, Ty::Error);
            }
            None => {}
        }
        self.budget.lookup(name.text.len() as u64)?;
        match world.module(module).values.get(&name.text) {
            Some(def) => {
                let def = materialize::copy_value_def(self.budget, def)?;
                let private = match &def {
                    ValueDef::Fns(set) => {
                        let mut private = true;
                        for id in set {
                            self.budget.work(1)?;
                            if world.fn_info(*id).is_pub {
                                private = false;
                                break;
                            }
                        }
                        private
                    }
                    ValueDef::Const(id) => !world.const_info(*id).is_pub,
                    _ => false,
                };
                if private {
                    self.error(
                        "private-item",
                        span,
                        format_text(
                            self.budget,
                            format_args!(
                                "`{module_name}.{}` is private — mark it `pub`",
                                name.text
                            ),
                        )?,
                    )?;
                }
                match self.value_def_to_resolved(def)? {
                    Resolved::Value(res, ty) => {
                        self.insert_name_res(expr, res)?;
                        Ok(ty)
                    }
                    _ => materialize::scalar_type(self.budget, Ty::Error),
                }
            }
            None => {
                self.error(
                    "unknown-name",
                    span,
                    format_text(
                        self.budget,
                        format_args!("module `{module_name}` has no `{}`", name.text),
                    )?,
                )?;
                materialize::scalar_type(self.budget, Ty::Error)
            }
        }
    }
    pub(super) fn variant_value(
        &mut self,
        expr: ExprId,
        id: EnumId,
        name: &ast::Name,
        span: Span,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;
        if self.sealed_enum(id, span)? {
            return materialize::scalar_type(self.budget, Ty::Error);
        }
        let world = self.world;
        let info = world.enum_info(id);
        for (index, (variant, _)) in info.variants.iter().enumerate() {
            self.budget.work(1)?;
            if text_eq(self.budget, variant, &name.text)? {
                let index = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
                return self.resolved_variant_value(expr, id, index);
            }
        }
        let enum_name = &info.name;
        self.error(
            "unknown-variant",
            span,
            format_text(
                self.budget,
                format_args!("`{enum_name}` has no variant `{}`", name.text),
            )?,
        )?;
        materialize::scalar_type(self.budget, Ty::Error)
    }

    pub(super) fn resolve_bare_variant_value(
        &mut self,
        expr: ExprId,
        name: &str,
        candidates: &[(EnumId, u32)],
        span: Span,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;
        let [candidate] = candidates else {
            return self.ambiguous_variant(name, candidates, span);
        };
        self.resolved_variant_value(expr, candidate.0, candidate.1)
    }

    pub(super) fn resolve_struct_variant_value(
        &mut self,
        expr: ExprId,
        name: &str,
        structure: StructId,
        candidates: &[(EnumId, u32)],
        expected: Option<&Ty>,
        span: Span,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;
        let [variant] = candidates else {
            return self.ambiguous_variant(name, candidates, span);
        };
        let Some(expected) = expected else {
            return self.ambiguous_struct_variant(name, structure, *variant, span);
        };
        if !self.is_resolved(expected)? {
            return self.ambiguous_struct_variant(name, structure, *variant, span);
        }
        let structure_fits = self.struct_constructor_fits(structure, expected)?;
        let variant_fits = self.variant_value_fits(*variant, expected)?;
        match (structure_fits, variant_fits) {
            (true, false) => self.struct_constructor_value(expr, structure),
            (false, true) => self.resolved_variant_value(expr, variant.0, variant.1),
            _ => self.ambiguous_struct_variant(name, structure, *variant, span),
        }
    }

    pub(super) fn struct_constructor_value(
        &mut self,
        expr: ExprId,
        id: StructId,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;
        if self.sealed_struct(id, self.ast.expr(expr).span)? {
            return materialize::scalar_type(self.budget, Ty::Error);
        }
        self.insert_name_res(expr, NameRes::StructCtor(id))?;
        let world = self.world;
        let info = world.struct_info(id);
        let args = self.instantiate(&info.bounds, &info.name)?;
        let fields = materialize::sequence(self.budget, &info.fields, |(_, ty)| {
            ty.instantiate_in(&args, self.budget)
        })?;
        let result =
            materialize::struct_type(self.budget, id, materialize::copy_tys(self.budget, &args)?)?;
        materialize::function_type(self.budget, fields, result)
    }

    pub(super) fn resolved_variant_value(
        &mut self,
        expr: ExprId,
        enm: EnumId,
        variant: u32,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;
        if self.sealed_enum(enm, self.ast.expr(expr).span)? {
            return materialize::scalar_type(self.budget, Ty::Error);
        }
        self.insert_name_res(expr, NameRes::Variant(enm, variant))?;
        let world = self.world;
        let info = world.enum_info(enm);
        let args = self.instantiate(&info.bounds, &info.name)?;
        materialize::variant_value_type(self.budget, world, enm, variant, &args)
    }

    pub(super) fn struct_constructor_fits(&self, id: StructId, expected: &Ty) -> CheckResult<bool> {
        self.budget.work(1)?;
        let info = self.world.struct_info(id);
        self.budget.nodes(1)?;
        let mut probe = Unifier::default();
        let storage = UnifierStorage::new(&probe);
        let args = probe.fresh_many_in(info.generics as usize, self.budget, &storage)?;
        let fields = materialize::sequence(self.budget, &info.fields, |(_, ty)| {
            ty.instantiate_in(&args, self.budget)
        })?;
        let result = materialize::struct_type(self.budget, id, args)?;
        let candidate = materialize::function_type(self.budget, fields, result)?;
        let expected = self.resolve(expected)?;
        Ok(probe
            .unify_in(&candidate, &expected, self.budget, &storage)?
            .is_ok())
    }

    pub(super) fn variant_value_fits(
        &self,
        candidate: (EnumId, u32),
        expected: &Ty,
    ) -> CheckResult<bool> {
        self.budget.work(1)?;
        let (enm, variant) = candidate;
        let info = self.world.enum_info(enm);
        self.budget.nodes(1)?;
        let mut probe = Unifier::default();
        let storage = UnifierStorage::new(&probe);
        let args = probe.fresh_many_in(info.generics as usize, self.budget, &storage)?;
        let candidate =
            materialize::variant_value_type(self.budget, self.world, enm, variant, &args)?;
        let expected = self.resolve(expected)?;
        Ok(probe
            .unify_in(&candidate, &expected, self.budget, &storage)?
            .is_ok())
    }

    pub(super) fn ambiguous_variant(
        &mut self,
        name: &str,
        candidates: &[(EnumId, u32)],
        span: Span,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;
        let mut choices = materialize::sequence(self.budget, candidates, |(enm, _)| {
            format_text(
                self.budget,
                format_args!("{}.{name}", self.enum_qualifier(*enm)?),
            )
        })?;
        sort_unique(self.budget, &mut choices)?;
        let joined = join(self.budget, &choices, " or ")?;
        self.error(
            "ambiguous-variant",
            span,
            format_text(
                self.budget,
                format_args!("`{name}` is declared by more than one enum; write {joined}"),
            )?,
        )?;
        materialize::scalar_type(self.budget, Ty::Error)
    }

    pub(super) fn enum_qualifier(&self, enm: EnumId) -> CheckResult<&str> {
        self.budget.work(1)?;
        let mut best = None;
        for (name, definition) in &self.world.module(self.module_id).types {
            self.budget.work(1)?;
            if matches!(definition, TypeDef::Enum(id) if *id == enm)
                && match best {
                    Some(current) => text_less(self.budget, name, current)?,
                    None => true,
                }
            {
                best = Some(name.as_str());
            }
        }
        Ok(best.unwrap_or(&self.world.enum_info(enm).name))
    }

    pub(super) fn ambiguous_struct_variant(
        &mut self,
        name: &str,
        structure: StructId,
        variant: (EnumId, u32),
        span: Span,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;

        let structure = &self.world.struct_info(structure).name;
        let enm = &self.world.enum_info(variant.0).name;
        self.error(
            "ambiguous-variant",
            span,
            format_text(self.budget, format_args!(
                "`{name}` could mean the struct constructor `{structure}` or `{enm}.{name}`; qualify the variant or add a constraining type"
            ))?,
        )?;
        materialize::scalar_type(self.budget, Ty::Error)
    }
}

fn declared_type(
    budget: &dyn Budget,
    world: &World,
    module: ModuleId,
    name: &str,
) -> CheckResult<Option<TypeDef>> {
    budget.lookup(name.len() as u64)?;
    Ok(world.declared_type(module, name))
}

fn text_less(budget: &dyn Budget, left: &str, right: &str) -> CheckResult<bool> {
    budget.work(1)?;
    for index in 0..left.len().min(right.len()) {
        budget.work(2)?;
        let left = left.as_bytes()[index];
        let right = right.as_bytes()[index];
        if left != right {
            return Ok(left < right);
        }
    }
    Ok(left.len() < right.len())
}

fn sort_unique(budget: &dyn Budget, values: &mut Vec<String>) -> CheckResult<()> {
    let mut bytes = 0u64;
    for value in values.iter() {
        budget.work(1)?;
        bytes = bytes
            .checked_add(value.len() as u64)
            .ok_or_else(|| budget.overflow_error())?;
    }
    budget.sort(values.len() as u64, bytes)?;
    values.sort_unstable();
    let mut kept = 0;
    for index in 0..values.len() {
        budget.work(1)?;
        if kept == 0 || !text_eq(budget, &values[kept - 1], &values[index])? {
            budget.work(2)?;
            values.swap(kept, index);
            kept += 1;
        }
    }
    values.truncate(kept);
    budget.poll()
}

fn join(budget: &dyn Budget, values: &[String], separator: &str) -> CheckResult<String> {
    let mut output = String::new();
    let mut capacity = 0;
    for (index, value) in values.iter().enumerate() {
        budget.work(1)?;
        if index > 0 {
            append_text(budget, &mut output, &mut capacity, separator)?;
        }
        append_text(budget, &mut output, &mut capacity, value)?;
    }
    budget.poll()?;
    Ok(output)
}
