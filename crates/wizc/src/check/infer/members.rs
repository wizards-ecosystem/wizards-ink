use crate::ast::{self, ExprKind};
use crate::check::NameRes;
use crate::check::transaction::retire;
use crate::check::types::{Row, Ty, Unifier};
use crate::check::world::{TypeDef, ValueDef, World, is_anonymous};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{append_format, append_text, format_text, text_eq};
use wizir::ids::ExprId;
use wizir::ids::{EnumId, ModuleId, StructId};
use wizir::span::Span;

use super::obligations::UNKNOWN_HERE;
use super::primitives::{absent_value_in, contains_nominal_in, named, reserved_in};
use super::suggestions::{BorrowedCandidate, BorrowedCandidates};
use super::{CheckResult, Checker, OpaqueNominal, Resolved, materialize};

impl Checker<'_> {
    pub(super) fn infer_name(
        &mut self,
        expr: ExprId,
        name: &str,
        span: Span,
        expected: Option<&Ty>,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;

        Ok(match self.resolve_name(expr, name)? {
            Resolved::MarkedLocal(mark, ty) => {
                self.insert_marked_name(expr, mark)?;
                if self.const_mode && !matches!(ty, Ty::Error) {
                    self.error("const-expr", span, format_args!(
                        "`{name}` is not in scope here: a default argument is evaluated before the call, so it cannot read a parameter or a local"
                    ))?;
                    materialize::error_type(self.budget)?
                } else {
                    ty
                }
            }
            // A default is evaluated before the frame it would belong to exists.
            Resolved::Value(NameRes::Local(_) | NameRes::Capture(_), _) if self.const_mode => {
                self.error(
                    "const-expr",
                    span,
                    format_text(
                        self.budget,
                        format_args!(
                            "`{name}` is not in scope here: a default argument is evaluated \
                         before the call, so it cannot read a parameter or a local"
                        ),
                    )?,
                )?;
                materialize::error_type(self.budget)?
            }
            Resolved::Value(resolution, ty) => {
                self.reject_fn_value(resolution, None, name, span)?;
                if let NameRes::Builtin(id) = resolution {
                    self.refuse_builtin_use(id, expr, span)?;
                }
                self.insert_name_resolution(expr, resolution)?;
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
                    format_text(self.budget, format_args!("`{enum_name}` is a type: construct a value with `{enum_name}.Variant(...)`"))?,
                )?;
                materialize::error_type(self.budget)?
            }
            Resolved::Module(_) => {
                self.error(
                    "module-as-value",
                    span,
                    format_text(
                        self.budget,
                        format_args!(
                            "`{name}` is a module: use one of its items, like `{name}.item`"
                        ),
                    )?,
                )?;
                materialize::error_type(self.budget)?
            }
            Resolved::MarkedImport => materialize::error_type(self.budget)?,
            Resolved::Ambiguous => {
                self.error(
                    "ambiguous-name",
                    span,
                    format_text(self.budget, format_args!(
                        "`{name}` is several functions, and a value can only be one of them: call it here, or wrap the one you mean: fn(x) {{ {name}(x) }}"
                    ))?,
                )?;
                materialize::error_type(self.budget)?
            }
            Resolved::Unknown => self.unknown_name(name, span)?,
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
            match self.resolve_field_base_name(base, base_name, &name.text)? {
                Resolved::Module(id) => {
                    return Ok(Some(self.module_member(expr, id, name, span)?));
                }
                Resolved::MarkedImport => {
                    return Ok(Some(materialize::error_type(self.budget)?));
                }
                Resolved::EnumType(id) => {
                    return Ok(Some(self.variant_value(expr, id, name, span)?));
                }
                _ => {}
            }
        }
        if !optional && let Some((enumeration, _)) = self.module_enum_base(base)? {
            return Ok(Some(self.variant_value(expr, enumeration, name, span)?));
        }
        if self.const_mode {
            self.error(
                "const-expr",
                span,
                "compile-time expressions cannot read fields of runtime values",
            )?;
            return Ok(Some(materialize::error_type(self.budget)?));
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
            return materialize::error_type(self.budget);
        }
        let inner = if optional {
            let element = self.fresh()?;
            let option = self.option_of(self.copy_ty(&element)?)?;
            let base_span = self.ast.expr(base).span;
            self.unify_at(
                &base_ty,
                &option,
                base_span,
                "`?.` needs an Option, and this",
            )?;
            element
        } else {
            base_ty
        };

        let open = self.hole_open(&inner)?;
        let field_ty = match self.shallow(&inner)? {
            Ty::Struct(id, ref args) => {
                if self.sealed_struct(id, name.span)? {
                    return materialize::error_type(self.budget);
                }
                self.struct_field_type(expr, id, args, name)?
            }
            Ty::Never => materialize::never_type(self.budget)?,
            Ty::Error => materialize::error_type(self.budget)?,
            Ty::Var(_) if open => self.unreached(&inner, span, UNKNOWN_HERE)?,
            Ty::Var(_) => {
                self.error("cannot-infer", span, UNKNOWN_HERE)?;
                materialize::error_type(self.budget)?
            }
            other => {
                self.reject_resolved("unknown-field", name.span, &other, |budget, shown| {
                    format_text(
                        budget,
                        format_args!("{shown} has no fields: functions are called with `()`"),
                    )
                })?
            }
        };

        if optional {
            self.wrap_optional(expr, field_ty)
        } else {
            Ok(field_ty)
        }
    }

    pub(super) fn struct_field_type(
        &mut self,
        expr: ExprId,
        id: StructId,
        args: &[Ty],
        name: &ast::Name,
    ) -> CheckResult<Ty> {
        let info = self.world.struct_info(id);
        let Some(index) = named(self.budget, &info.fields, &name.text)? else {
            let struct_name = &info.name;
            self.error(
                "unknown-field",
                name.span,
                format_text(
                    self.budget,
                    format_args!("`{struct_name}` has no field `{}`", name.text),
                )?,
            )?;
            return materialize::error_type(self.budget);
        };
        let field = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
        self.insert_field_resolution(expr, field)?;
        self.instantiate_ty(&info.fields[index].1, args)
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

    /// `base` shaped like `module.EnumName`: the qualified enum for cross-module variant access.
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
        let Resolved::Module(module) = self.resolve_name(*inner, module_name)? else {
            return Ok(None);
        };
        if let Some(lookups) = self.lookup_dependencies {
            lookups.value(self.budget, module, &name.text)?;
        }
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
        let (public, name) = match def {
            TypeDef::Struct(id) => {
                let info = world.struct_info(id);
                (info.public, &info.name)
            }
            TypeDef::Enum(id) => {
                let info = world.enum_info(id);
                (info.public, &info.name)
            }
        };
        if !public {
            self.error(
                "private-item",
                span,
                format_text(
                    self.budget,
                    format_args!("`{module_name}.{name}` is private: mark it `pub`"),
                )?,
            )?;
        }
        Ok(())
    }

    pub(super) fn struct_is_sealed(&self, id: StructId) -> bool {
        let info = self.world.struct_info(id);
        info.public && info.opaque && info.module != self.module_id
    }

    pub(super) fn sealed_struct(&mut self, id: StructId, span: Span) -> CheckResult<bool> {
        self.budget.work(1)?;
        let world = self.world;
        let info = world.struct_info(id);
        if !self.struct_is_sealed(id) {
            return Ok(false);
        }
        self.report_sealed(info.module, &info.name, OpaqueNominal::Struct(id), span)?;
        Ok(true)
    }

    pub(super) fn sealed_enum(&mut self, id: EnumId, span: Span) -> CheckResult<bool> {
        self.budget.work(1)?;
        let world = self.world;
        let info = world.enum_info(id);
        if !info.public || !info.opaque || info.module == self.module_id {
            return Ok(false);
        }
        self.report_sealed(info.module, &info.name, OpaqueNominal::Enum(id), span)?;
        Ok(true)
    }

    pub(super) fn names_module_callable(&mut self, expr: ExprId) -> CheckResult<bool> {
        let ast = self.ast;
        let ExprKind::Field {
            base,
            name,
            optional: false,
        } = &ast.expr(expr).kind
        else {
            return Ok(false);
        };
        let ExprKind::Name(base_name) = &ast.expr(*base).kind else {
            return Ok(false);
        };
        let Resolved::Module(module) =
            self.resolve_field_base_name(*base, base_name, &name.text)?
        else {
            return Ok(false);
        };
        if declared_type(self.budget, self.world, module, &name.text)?.is_some() {
            return Ok(false);
        }
        self.budget.lookup(name.text.len() as u64)?;
        Ok(matches!(
            self.world.module(module).values.get(&name.text),
            Some(ValueDef::Fns(_) | ValueDef::Const(_) | ValueDef::Builtins(_))
        ))
    }

    pub(super) fn struct_constructor_fits(&self, id: StructId, expected: &Ty) -> CheckResult<bool> {
        self.budget.work(1)?;
        let info = self.world.struct_info(id);
        Unifier::with_temporary_in(self.budget, |probe, storage| {
            let args = probe.fresh_many_in(info.generics as usize, self.budget, storage)?;
            let fields = materialize::sequence(self.budget, &info.fields, |(_, ty)| {
                ty.instantiate_in(&args, self.budget)
            })?;
            let result = materialize::struct_type(self.budget, id, args)?;
            let row = probe.fresh_row_in(self.budget, storage)?;
            let candidate = materialize::function_type(self.budget, fields, result, row)?;
            let expected = self.unifier.resolve_detached_in(expected, self.budget)?;
            let result = probe.is_compatible_in(&candidate, &expected, self.budget, storage);
            let result = retire::finish(self.budget, expected, result);
            retire::finish(self.budget, candidate, result)
        })
    }

    pub(super) fn variant_value_fits(
        &self,
        candidate: (EnumId, u32),
        expected: &Ty,
    ) -> CheckResult<bool> {
        self.budget.work(1)?;
        let (enumeration, variant) = candidate;
        let info = self.world.enum_info(enumeration);
        Unifier::with_temporary_in(self.budget, |probe, storage| {
            let args = probe.fresh_many_in(info.generics as usize, self.budget, storage)?;
            let mut candidate = materialize::variant_value_type(
                self.budget,
                self.world,
                enumeration,
                variant,
                &args,
            )?;
            if let Ty::Fn(_, _, row) = &mut candidate {
                *row = probe.fresh_row_in(self.budget, storage)?;
            }
            let expected = self.unifier.resolve_detached_in(expected, self.budget)?;
            let result = probe.is_compatible_in(&candidate, &expected, self.budget, storage);
            let result = retire::finish(self.budget, expected, result);
            let result = retire::finish(self.budget, candidate, result);
            retire::finish(self.budget, args, result)
        })
    }

    pub(super) fn ambiguous_variant(
        &mut self,
        name: &str,
        candidates: &[(EnumId, u32)],
        span: Span,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;
        let world = self.world;
        let budget = self.budget;
        let module = self.module_id;
        let choices = BorrowedCandidates::collect(budget, |choices| {
            for (enumeration, _) in candidates {
                budget.work(1)?;
                let qualifier = enum_qualifier_in(budget, world, module, *enumeration)?;
                if !is_anonymous(qualifier) && !qualifier.is_empty() {
                    choices.push_candidate(budget, qualifier, 0, true)?;
                }
            }
            Ok(())
        })?;
        choices.with_sorted(budget, |choices| {
            self.error_with("ambiguous-variant", span, |budget| {
                let mut message = String::new();
                let mut capacity = 0;
                append_format(
                    budget,
                    &mut message,
                    &mut capacity,
                    format_args!("`{name}` is declared by more than one enum"),
                )?;
                let mut first = true;
                for_each_unique_candidate(budget, choices, |qualifier| {
                    let separator = if first { "; write " } else { " or " };
                    append_text(budget, &mut message, &mut capacity, separator)?;
                    first = false;
                    append_text(budget, &mut message, &mut capacity, qualifier)?;
                    append_text(budget, &mut message, &mut capacity, ".")?;
                    append_text(budget, &mut message, &mut capacity, name)
                })?;
                Ok(message)
            })
        })?;
        materialize::error_type(self.budget)
    }

    pub(super) fn unknown_name(&mut self, name: &str, span: Span) -> CheckResult<Ty> {
        // The parser reported a reserved word where it was written; a second report here
        // would invent a mistake and stop effect checking, hiding a real diagnostic.
        if reserved_in(self.budget, name)? {
            return materialize::error_type(self.budget);
        }
        let mut message = String::new();
        let mut capacity = 0;
        append_text(self.budget, &mut message, &mut capacity, "cannot find `")?;
        append_text(self.budget, &mut message, &mut capacity, name)?;
        append_text(self.budget, &mut message, &mut capacity, "`")?;
        if let Some(help) = absent_value_in(self.budget, name)? {
            append_text(self.budget, &mut message, &mut capacity, help)?;
        } else if let Some(enumeration) = self.enum_with_variant(name)? {
            append_text(self.budget, &mut message, &mut capacity, ". Did you mean `")?;
            append_text(self.budget, &mut message, &mut capacity, enumeration)?;
            append_text(self.budget, &mut message, &mut capacity, ".")?;
            append_text(self.budget, &mut message, &mut capacity, name)?;
            append_text(self.budget, &mut message, &mut capacity, "`?")?;
        } else if let Some(suggestion) = self.suggest(name)? {
            append_text(self.budget, &mut message, &mut capacity, ". Did you mean `")?;
            append_text(self.budget, &mut message, &mut capacity, suggestion)?;
            append_text(self.budget, &mut message, &mut capacity, "`?")?;
        }
        self.error("unknown-name", span, message)?;
        materialize::error_type(self.budget)
    }

    /// A function type has no place for parameter passing contracts or a bound's conformances.
    fn reject_fn_value(
        &mut self,
        resolution: NameRes,
        module: Option<&str>,
        name: &str,
        span: Span,
    ) -> CheckResult<()> {
        let dot = if module.is_some() { "." } else { "" };
        let module = module.unwrap_or("");
        let (inout, read, transfer, bounded) = match resolution {
            NameRes::Fn(id) => {
                let info = self.world.fn_info(id);
                let mut inout = false;
                let mut read = false;
                let mut transfer = false;
                for param in &info.params {
                    self.budget.work(1)?;
                    inout |= param.inout;
                    read |= param.read;
                    transfer |= param.transfer;
                }
                (inout, read, transfer, !info.witnesses.is_empty())
            }
            NameRes::Builtin(id) => {
                let written = &self.world.builtin(id).written;
                (written.first_inout, written.first_read, false, false)
            }
            _ => return Ok(()),
        };
        if inout {
            self.error(
                "inout-fn-value",
                span,
                format_text(
                    self.budget,
                    format_args!(
                        "`{module}{dot}{name}` has an inout parameter, so it can only be called \
                         directly, not passed as a value"
                    ),
                )?,
            )?;
        } else if read {
            self.error(
                "read-fn-value",
                span,
                format_text(
                    self.budget,
                    format_args!(
                        "`{module}{dot}{name}` has a read parameter, so it can only be called \
                         directly, not passed as a value: pass a closure that calls it"
                    ),
                )?,
            )?;
        } else if transfer {
            self.error(
                "transfer-fn-value",
                span,
                format_text(
                    self.budget,
                    format_args!(
                        "`{module}{dot}{name}` has a `transfer fn` parameter, so it can only be called directly: a function value would lose its transfer contract"
                    ),
                )?,
            )?;
        } else if bounded {
            self.error(
                "bounded-fn-value",
                span,
                format_text(
                    self.budget,
                    format_args!(
                        "`{module}{dot}{name}` has an interface bound, so it can only be called \
                         directly, not passed as a value: pass a closure that calls it"
                    ),
                )?,
            )?;
        }
        Ok(())
    }

    fn resolve_bare_variant_value(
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

    fn resolve_struct_variant_value(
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

    fn struct_constructor_value(&mut self, expr: ExprId, id: StructId) -> CheckResult<Ty> {
        self.budget.work(1)?;
        if self.sealed_struct(id, self.ast.expr(expr).span)? {
            return materialize::error_type(self.budget);
        }
        self.insert_name_resolution(expr, NameRes::StructCtor(id))?;
        let world = self.world;
        let info = world.struct_info(id);
        let args = self.instantiate(&info.bounds, &info.name, None)?;
        let fields = materialize::sequence(self.budget, &info.fields, |(_, ty)| {
            ty.instantiate_in(&args, self.budget)
        })?;
        let result =
            materialize::struct_type(self.budget, id, materialize::copy_tys(self.budget, &args)?)?;
        materialize::function_type(self.budget, fields, result, Row::free())
    }

    fn module_member(
        &mut self,
        expr: ExprId,
        module: ModuleId,
        name: &ast::Name,
        span: Span,
    ) -> CheckResult<Ty> {
        if let Some(lookups) = self.lookup_dependencies {
            lookups.value(self.budget, module, &name.text)?;
        }
        self.budget.work(1)?;
        let world = self.world;
        let module_name = &world.module(module).name;
        match declared_type(self.budget, world, module, &name.text)? {
            Some(TypeDef::Struct(id)) => {
                return self.module_struct_constructor(expr, id, module_name, span);
            }
            Some(TypeDef::Enum(_)) => {
                self.error(
                    "type-as-value",
                    span,
                    format_text(
                        self.budget,
                        format_args!(
                            "`{module_name}.{0}` is an enum: write `{module_name}.{0}.Variant`",
                            name.text
                        ),
                    )?,
                )?;
                return materialize::error_type(self.budget);
            }
            None => {}
        }
        self.budget.lookup(name.text.len() as u64)?;
        let Some(def) = world.module(module).values.get(&name.text) else {
            self.error(
                "unknown-name",
                span,
                format_text(
                    self.budget,
                    format_args!("module `{module_name}` has no `{}`", name.text),
                )?,
            )?;
            return materialize::error_type(self.budget);
        };
        let mut def = materialize::copy_value_def(self.budget, def)?;
        if let ValueDef::Builtins(set) = &mut def {
            // A module member named as a value is its ambient form, not one of the capability overloads.
            let mut ambient = set.iter().copied().filter(|id| {
                !matches!(
                    world.builtin(*id).written.kind,
                    wizir::builtin::Builtin::Cap(op) if !op.is_ambient()
                )
            });
            if let (Some(only), None) = (ambient.next(), ambient.next()) {
                *set = vec![only];
            }
        }
        if self.value_is_private(&def)? {
            self.error(
                "private-item",
                span,
                format_text(
                    self.budget,
                    format_args!("`{module_name}.{}` is private: mark it `pub`", name.text),
                )?,
            )?;
        }
        match self.value_def_to_resolved(def)? {
            Resolved::Value(resolution, ty) => {
                self.reject_fn_value(resolution, Some(module_name), &name.text, span)?;
                self.insert_name_resolution(expr, resolution)?;
                Ok(ty)
            }
            Resolved::Ambiguous => {
                self.error(
                    "ambiguous-name",
                    span,
                    format_text(self.budget, format_args!(
                        "`{module_name}.{0}` is several functions, and a value can only be one of them: call it here, or wrap the one you mean: fn(x) {{ {module_name}.{0}(x) }}",
                        name.text
                    ))?,
                )?;
                materialize::error_type(self.budget)
            }
            _ => materialize::error_type(self.budget),
        }
    }

    fn variant_value(
        &mut self,
        expr: ExprId,
        id: EnumId,
        name: &ast::Name,
        span: Span,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;
        if self.sealed_enum(id, span)? {
            return materialize::error_type(self.budget);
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
        materialize::error_type(self.budget)
    }

    fn report_sealed(
        &mut self,
        module: ModuleId,
        name: &str,
        nominal: OpaqueNominal,
        span: Span,
    ) -> CheckResult<()> {
        self.budget.work(1)?;
        let world = self.world;
        let budget = self.budget;
        let current_module = self.module_id;
        let module_name = &world.module(module).name;
        let imports = BorrowedCandidates::collect(budget, |imports| {
            for (binding, target) in &world.module(current_module).imports {
                budget.work(1)?;
                imports.push_candidate(budget, binding, 0, *target == module)?;
            }
            Ok(())
        })?;
        let qualification = imports.with_sorted(budget, |imports| {
            for candidate in imports {
                budget.work(1)?;
                if candidate.payload {
                    return Ok(Some(candidate.name));
                }
            }
            Ok(None)
        })?;
        let (qualification, separator) = if world.is_prelude(module) {
            ("", "")
        } else {
            (qualification.unwrap_or(module_name.as_str()), ".")
        };
        let operations = BorrowedCandidates::collect(budget, |operations| {
            for function in &world.fns {
                budget.work(1)?;
                if function.module == module
                    && function.public
                    && contains_nominal_in(budget, &function.return_type, nominal)?
                {
                    operations.push_candidate(budget, &function.name, 0, true)?;
                }
            }
            Ok(())
        })?;
        operations.with_sorted(budget, |operations| {
            self.error_with("sealed-representation", span, |budget| {
                let mut message = String::new();
                let mut capacity = 0;
                append_format(
                    budget,
                    &mut message,
                    &mut capacity,
                    format_args!(
                        "`{qualification}{separator}{name}` has a sealed representation outside module `{module_name}`: use its public operations; "
                    ),
                )?;
                if operations.is_empty() {
                    append_text(
                        budget,
                        &mut message,
                        &mut capacity,
                        "this module exposes no public operation that returns it yet",
                    )?;
                } else {
                    append_text(
                        budget,
                        &mut message,
                        &mut capacity,
                        "public operations that return it: ",
                    )?;
                    let mut first = true;
                    for_each_unique_candidate(budget, operations, |operation| {
                        if !first {
                            append_text(budget, &mut message, &mut capacity, ", ")?;
                        }
                        first = false;
                        append_text(budget, &mut message, &mut capacity, "`")?;
                        append_text(budget, &mut message, &mut capacity, qualification)?;
                        append_text(budget, &mut message, &mut capacity, separator)?;
                        append_text(budget, &mut message, &mut capacity, operation)?;
                        append_text(budget, &mut message, &mut capacity, "`")
                    })?;
                }
                Ok(message)
            })
        })
    }

    fn resolved_variant_value(
        &mut self,
        expr: ExprId,
        enumeration: EnumId,
        variant: u32,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;
        if self.sealed_enum(enumeration, self.ast.expr(expr).span)? {
            return materialize::error_type(self.budget);
        }
        self.insert_name_resolution(expr, NameRes::Variant(enumeration, variant))?;
        let world = self.world;
        let info = world.enum_info(enumeration);
        let args = self.instantiate(&info.bounds, &info.name, None)?;
        materialize::variant_value_type(self.budget, world, enumeration, variant, &args)
    }

    fn ambiguous_struct_variant(
        &mut self,
        name: &str,
        structure: StructId,
        variant: (EnumId, u32),
        span: Span,
    ) -> CheckResult<Ty> {
        self.budget.work(1)?;

        let structure = &self.world.struct_info(structure).name;
        let enumeration = &self.world.enum_info(variant.0).name;
        self.error(
            "ambiguous-variant",
            span,
            format_text(self.budget, format_args!(
                "`{name}` could mean the struct constructor `{structure}` or `{enumeration}.{name}`; qualify the variant or add a constraining type"
            ))?,
        )?;
        materialize::error_type(self.budget)
    }

    fn module_struct_constructor(
        &mut self,
        expr: ExprId,
        id: StructId,
        module_name: &str,
        span: Span,
    ) -> CheckResult<Ty> {
        self.check_type_visibility(TypeDef::Struct(id), module_name, span)?;
        if self.sealed_struct(id, span)? {
            return materialize::error_type(self.budget);
        }
        self.insert_name_resolution(expr, NameRes::StructCtor(id))?;
        let info = self.world.struct_info(id);
        let args = self.instantiate(&info.bounds, &info.name, None)?;
        let fields = materialize::sequence(self.budget, &info.fields, |(_, ty)| {
            ty.instantiate_in(&args, self.budget)
        })?;
        let result = materialize::struct_type(self.budget, id, args)?;
        materialize::function_type(self.budget, fields, result, Row::free())
    }

    fn value_is_private(&self, def: &ValueDef) -> CheckResult<bool> {
        match def {
            ValueDef::Fns(set) => {
                for id in set {
                    self.budget.work(1)?;
                    if self.world.fn_info(*id).public {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            ValueDef::Const(id) => Ok(!self.world.const_info(*id).public),
            _ => Ok(false),
        }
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

fn enum_qualifier_in<'world>(
    budget: &dyn Budget,
    world: &'world World,
    module: ModuleId,
    enumeration: EnumId,
) -> CheckResult<&'world str> {
    budget.work(1)?;
    let names = BorrowedCandidates::collect(budget, |names| {
        for (name, definition) in &world.module(module).types {
            budget.work(1)?;
            names.push_candidate(
                budget,
                name,
                0,
                matches!(definition, TypeDef::Enum(id) if *id == enumeration),
            )?;
        }
        Ok(())
    })?;
    let name = names.with_sorted(budget, |names| {
        for candidate in names {
            budget.work(1)?;
            if candidate.payload {
                return Ok(Some(candidate.name));
            }
        }
        Ok(None)
    })?;
    Ok(name.unwrap_or(&world.enum_info(enumeration).name))
}

fn for_each_unique_candidate<T>(
    budget: &dyn Budget,
    candidates: &[BorrowedCandidate<'_, T>],
    mut use_candidate: impl FnMut(&str) -> CheckResult<()>,
) -> CheckResult<()> {
    let mut previous: Option<&str> = None;
    for candidate in candidates {
        budget.work(1)?;
        if let Some(previous) = previous
            && text_eq(budget, previous, candidate.name)?
        {
            continue;
        }
        use_candidate(candidate.name)?;
        previous = Some(candidate.name);
    }
    budget.poll()
}
