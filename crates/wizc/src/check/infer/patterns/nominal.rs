use crate::ast;
use crate::check::PatRes;
use crate::check::infer::{CheckResult, materialize};
use crate::check::transaction::retire;
use crate::check::types::{EnumId, StructId, Ty};
use crate::check::world::TypeDef;
use crate::compiler_control::materialize::{
    Budget, append_format, copy_text, format_text, text_eq,
};
use crate::db::phase::scan::character;
use crate::span::Span;

use super::{
    FieldOwner, Mode, PatternInput, Patterns, SharedBindings, StructPattern, named, push_node,
};

struct NamedPattern<'pattern> {
    name: &'pattern ast::Name,
    args: Option<&'pattern ast::PatArgs>,
    expected: &'pattern Ty,
    span: Span,
    scrutinee: Ty,
    uppercase: bool,
    named: Option<TypeDef>,
    unknown: bool,
}

impl Patterns<'_, '_> {
    pub(super) fn bind_path_pattern(
        &mut self,
        input: PatternInput,
        segments: &[ast::Name],
        args: Option<&ast::PatArgs>,
        expected: &Ty,
        span: Span,
    ) -> CheckResult<()> {
        self.checker.budget.work(1)?;
        let PatternInput { pat, shared } = input;
        if matches!(self.mode, Mode::Binder { .. })
            && segments.len() == 1
            && args.is_none()
            && character(self.checker.budget, &segments[0].text, 0)?
                .is_some_and(|first| first.is_ascii_uppercase())
        {
            self.refutable_binder(span)?;
            return Ok(());
        }
        let scrutinee = self.checker.shallow(expected)?;

        if segments.len() == 2 {
            return self.bind_qualified_pattern(
                PatternInput { pat, shared },
                segments,
                args,
                expected,
                span,
            );
        }

        if segments.len() == 3 {
            return self.bind_imported_variant_pattern(
                PatternInput { pat, shared },
                segments,
                args,
                expected,
            );
        }
        if segments.len() > 3 {
            self.checker.error(
                "pattern-type",
                span,
                "variant patterns are `Name`, `Enum.Variant`, or `binding.Enum.Variant`",
            )?;
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice))?;
            return Ok(());
        }

        self.bind_name_path(
            PatternInput { pat, shared },
            &segments[0],
            args,
            expected,
            span,
            scrutinee,
        )?;
        Ok(())
    }

    fn bind_qualified_pattern(
        &mut self,
        input: PatternInput,
        segments: &[ast::Name],
        args: Option<&ast::PatArgs>,
        expected: &Ty,
        span: Span,
    ) -> CheckResult<()> {
        let PatternInput { pat, shared } = input;
        if let Some(lookups) = self.checker.lookup_dependencies {
            lookups.qualifier(
                self.checker.budget,
                self.checker.module_id,
                &segments[0].text,
                &segments[1].text,
            )?;
        }
        let candidate = self
            .checker
            .world
            .field_type_qualifier(self.checker.module_id, &segments[0].text);
        if let Some(TypeDef::Enum(enumeration)) = candidate {
            self.bind_selected_variant_pattern(
                PatternInput { pat, shared },
                enumeration,
                &segments[1],
                args,
                expected,
            )?;
            return Ok(());
        }
        self.checker.budget.lookup(segments[0].text.len() as u64)?;
        let imported = self
            .checker
            .world
            .module(self.checker.module_id)
            .imports
            .get(&segments[0].text);
        let imported = if let Some(module) = imported {
            if let Some(lookups) = self.checker.lookup_dependencies {
                lookups.value(self.checker.budget, *module, &segments[1].text)?;
            }
            self.checker.budget.lookup(segments[1].text.len() as u64)?;
            self.checker.world.declared_type(*module, &segments[1].text)
        } else {
            None
        };
        if let Some(TypeDef::Struct(structure)) = imported {
            self.checker.check_type_visibility(
                TypeDef::Struct(structure),
                &segments[0].text,
                segments[1].span,
            )?;
            if self.checker.sealed_struct(structure, span)? {
                self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice))?;
            } else if let Some(args) = args {
                self.bind_selected_struct_pattern(
                    PatternInput { pat, shared },
                    structure,
                    args,
                    expected,
                    span,
                )?;
            } else {
                self.pattern_type_error(
                    span,
                    format_args!(
                        "`{}.{}` is a struct pattern and needs `(...)`",
                        segments[0].text, segments[1].text
                    ),
                )?;
            }
            return Ok(());
        }
        self.pattern_type_error(
            segments[0].span,
            format_args!(
                "`{}` is neither a local enum nor an imported module with struct `{}`",
                segments[0].text, segments[1].text
            ),
        )?;
        self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice))?;
        Ok(())
    }

    fn bind_imported_variant_pattern(
        &mut self,
        input: PatternInput,
        segments: &[ast::Name],
        args: Option<&ast::PatArgs>,
        expected: &Ty,
    ) -> CheckResult<()> {
        let PatternInput { pat, shared } = input;
        let binding = &segments[0];
        let enum_name = &segments[1];
        let variant = &segments[2];
        if let Some(lookups) = self.checker.lookup_dependencies {
            lookups.qualifier(
                self.checker.budget,
                self.checker.module_id,
                &binding.text,
                &enum_name.text,
            )?;
        }
        self.checker.budget.lookup(binding.text.len() as u64)?;
        let module = self
            .checker
            .world
            .module(self.checker.module_id)
            .imports
            .get(&binding.text)
            .copied();
        let candidate = if let Some(module) = module {
            if let Some(lookups) = self.checker.lookup_dependencies {
                lookups.value(self.checker.budget, module, &enum_name.text)?;
            }
            self.checker.budget.lookup(enum_name.text.len() as u64)?;
            self.checker.world.declared_type(module, &enum_name.text)
        } else {
            None
        };
        let Some(TypeDef::Enum(enumeration)) = candidate else {
            self.pattern_type_error(
                enum_name.span,
                format_args!(
                    "`{}.{}` is not an imported enum",
                    binding.text, enum_name.text
                ),
            )?;
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice))?;
            return Ok(());
        };
        self.checker.check_type_visibility(
            TypeDef::Enum(enumeration),
            &binding.text,
            enum_name.span,
        )?;
        self.bind_selected_variant_pattern(
            PatternInput { pat, shared },
            enumeration,
            variant,
            args,
            expected,
        )?;
        Ok(())
    }

    fn bind_name_path(
        &mut self,
        input: PatternInput,
        name: &ast::Name,
        args: Option<&ast::PatArgs>,
        expected: &Ty,
        span: Span,
        scrutinee: Ty,
    ) -> CheckResult<()> {
        let PatternInput { pat, shared } = input;

        let uppercase = character(self.checker.budget, &name.text, 0)?
            .is_some_and(|first| first.is_ascii_uppercase());
        if (uppercase || args.is_some())
            && let Some(lookups) = self.checker.lookup_dependencies
        {
            lookups.value(self.checker.budget, self.checker.module_id, &name.text)?;
        }
        let variants = if uppercase {
            self.checker
                .world
                .bare_variants(self.checker.module_id, &name.text)
        } else {
            Vec::new()
        };
        let named = self.named_type(&name.text)?;
        let structure = match named {
            Some(TypeDef::Struct(id)) => Some(id),
            _ => None,
        };
        if variants.len() > 1 {
            self.checker
                .ambiguous_variant(&name.text, &variants, name.span)?;
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice))?;
            return Ok(());
        }
        if uppercase {
            if let Some(pat_args) = args
                && let Some(structure) = structure
                && (variants.is_empty() || self.struct_pattern_shape(structure, pat_args)?)
            {
                self.bind_selected_struct_pattern(
                    PatternInput { pat, shared },
                    structure,
                    pat_args,
                    expected,
                    span,
                )?;
                return Ok(());
            }
            if let [variant] = variants.as_slice() {
                self.bind_selected_variant_pattern(
                    PatternInput { pat, shared },
                    variant.0,
                    name,
                    args,
                    expected,
                )?;
                return Ok(());
            }
        }
        let names_scrutinee = match &scrutinee {
            Ty::Struct(id, _) => text_eq(
                self.checker.budget,
                &self.checker.world.struct_info(*id).name,
                &name.text,
            )?,
            _ => false,
        };
        let unknown = variants.is_empty()
            && named.is_none()
            && !names_scrutinee
            && (uppercase || args.is_some());
        self.bind_unselected_name(
            PatternInput { pat, shared },
            NamedPattern {
                name,
                args,
                expected,
                span,
                scrutinee,
                uppercase,
                named,
                unknown,
            },
        )
    }

    fn bind_selected_variant_pattern(
        &mut self,
        input: PatternInput,
        enumeration: EnumId,
        variant: &ast::Name,
        args: Option<&ast::PatArgs>,
        expected: &Ty,
    ) -> CheckResult<()> {
        let PatternInput { pat, shared } = input;
        self.refutable_binder(self.checker.ast.pat(pat).span)?;
        if self.checker.sealed_enum(enumeration, variant.span)? {
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice))?;
            return Ok(());
        }
        match self.checker.shallow(expected)? {
            Ty::Enum(found, ref type_args) if found == enumeration => {
                self.bind_variant_pattern(
                    PatternInput { pat, shared },
                    enumeration,
                    type_args,
                    variant,
                    args,
                )?;
            }
            Ty::Var(_) if self.checker.hole_open(expected)? => {
                let budget = self.checker.budget;
                let type_args = self
                    .checker
                    .fresh_many(self.checker.world.enum_info(enumeration).generics as usize)?;
                let result = (|| {
                    let found = materialize::enum_type(
                        budget,
                        enumeration,
                        materialize::copy_tys(budget, &type_args)?,
                    )?;
                    let result = self.checker.unify_at(
                        &found,
                        expected,
                        variant.span,
                        "this variant pattern",
                    );
                    retire::finish(budget, found, result)?;
                    self.bind_variant_pattern(
                        PatternInput { pat, shared },
                        enumeration,
                        &type_args,
                        variant,
                        args,
                    )
                })();
                retire::finish(budget, type_args, result)?;
            }
            Ty::Never => {
                let budget = self.checker.budget;
                let type_args =
                    self.nevers(self.checker.world.enum_info(enumeration).generics as usize)?;
                let shape = materialize::enum_type(
                    budget,
                    enumeration,
                    materialize::copy_tys(budget, &type_args)?,
                )?;
                self.checker.push_pat_ty(pat, shape)?;
                let result = self.bind_variant_pattern(
                    PatternInput { pat, shared },
                    enumeration,
                    &type_args,
                    variant,
                    args,
                );
                retire::finish(budget, type_args, result)?;
            }
            Ty::Error => self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice))?,
            other => {
                let wanted = copy_text(
                    self.checker.budget,
                    &self.checker.world.enum_info(enumeration).name,
                )?;
                let shown = self.checker.show_resolved(&other)?;
                shown.retire_in(self.checker.budget, |shown| {
                    self.pattern_type_error(
                        variant.span,
                        format_args!(
                            "`{wanted}.{}` matches `{wanted}`, but the value is {shown}",
                            variant.text
                        ),
                    )
                })?;
                self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice))?;
            }
        }
        Ok(())
    }

    fn bind_selected_struct_pattern(
        &mut self,
        input: PatternInput,
        structure: StructId,
        args: &ast::PatArgs,
        expected: &Ty,
        span: Span,
    ) -> CheckResult<()> {
        let PatternInput { pat, shared } = input;
        if self.checker.sealed_struct(structure, span)? {
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice))?;
            return Ok(());
        }
        match self.checker.shallow(expected)? {
            Ty::Struct(found, ref type_args) if found == structure => {
                self.bind_struct_pattern(
                    PatternInput { pat, shared },
                    structure,
                    type_args,
                    args,
                    span,
                )?;
            }
            Ty::Var(_) if self.checker.hole_open(expected)? => {
                let budget = self.checker.budget;
                let type_args = self
                    .checker
                    .fresh_many(self.checker.world.struct_info(structure).generics as usize)?;
                let result = (|| {
                    let found = materialize::struct_type(
                        budget,
                        structure,
                        materialize::copy_tys(budget, &type_args)?,
                    )?;
                    let result =
                        self.checker
                            .unify_at(&found, expected, span, "this struct pattern");
                    retire::finish(budget, found, result)?;
                    self.bind_struct_pattern(
                        PatternInput { pat, shared },
                        structure,
                        &type_args,
                        args,
                        span,
                    )
                })();
                retire::finish(budget, type_args, result)?;
            }
            Ty::Never => {
                let budget = self.checker.budget;
                let type_args =
                    self.nevers(self.checker.world.struct_info(structure).generics as usize)?;
                let shape = materialize::struct_type(
                    budget,
                    structure,
                    materialize::copy_tys(budget, &type_args)?,
                )?;
                self.checker.push_pat_ty(pat, shape)?;
                let result = self.bind_struct_pattern(
                    PatternInput { pat, shared },
                    structure,
                    &type_args,
                    args,
                    span,
                );
                retire::finish(budget, type_args, result)?;
            }
            Ty::Error => self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice))?,
            other => {
                let wanted = copy_text(
                    self.checker.budget,
                    &self.checker.world.struct_info(structure).name,
                )?;
                let shown = self.checker.show_resolved(&other)?;
                shown.retire_in(self.checker.budget, |shown| {
                    self.pattern_type_error(
                        span,
                        format_args!(
                            "`{wanted}(...)` matches `{wanted}`, but the value is {shown}"
                        ),
                    )
                })?;
                self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice))?;
            }
        }
        Ok(())
    }

    fn pattern_type_error(
        &mut self,
        span: Span,
        message: std::fmt::Arguments<'_>,
    ) -> CheckResult<()> {
        let message = format_text(self.checker.budget, message)?;
        self.checker.error("pattern-type", span, message)
    }

    fn named_type(&mut self, name: &str) -> CheckResult<Option<TypeDef>> {
        self.checker.budget.lookup(name.len() as u64)?;
        let local = self
            .checker
            .world
            .module(self.checker.module_id)
            .types
            .get(name)
            .copied();
        let named = match (local, self.checker.world.prelude_module) {
            (None, Some(prelude)) => {
                self.checker.budget.lookup(name.len() as u64)?;
                self.checker.world.declared_type(prelude, name)
            }
            (local, _) => local,
        };
        let named = match named {
            None => {
                self.checker.budget.lookup(name.len() as u64)?;
                let world = self.checker.world;
                world
                    .prelude_struct(name)
                    .map(TypeDef::Struct)
                    .or_else(|| world.prelude_enum(name).map(TypeDef::Enum))
            }
            named => named,
        };

        Ok(named)
    }

    fn struct_pattern_shape(&self, structure: StructId, args: &ast::PatArgs) -> CheckResult<bool> {
        let fields = &self.checker.world.struct_info(structure).fields;
        self.checker.budget.work(1)?;
        if args.rest || args.args.is_empty() && fields.is_empty() {
            return Ok(true);
        }
        for arg in &args.args {
            self.checker.budget.work(1)?;
            if arg.label.is_some() {
                return Ok(true);
            }
            if let ast::PatKind::Path {
                segments,
                args: None,
            } = &self.checker.ast.pat(arg.pat).kind
                && let [name] = segments.as_slice()
                && named(self.checker.budget, fields, &name.text)?.is_some()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn bind_unselected_name(
        &mut self,
        input: PatternInput,
        named_pattern: NamedPattern<'_>,
    ) -> CheckResult<()> {
        let PatternInput { pat, shared } = input;
        let NamedPattern {
            name,
            args,
            expected,
            span,
            scrutinee,
            uppercase,
            named,
            unknown,
        } = named_pattern;
        let bindings = shared.as_deref().map(Vec::as_slice);
        match (&scrutinee, args, uppercase) {
            // Bare name, no args: a variant of the scrutinee's enum, else a binding.
            (Ty::Enum(id, _), None, false) if matches!(self.mode, Mode::Match) => {
                self.reject_lowercase_variant(*id, name)?;
                self.bind_name(pat, &name.text, expected, bindings, span)?;
            }
            (Ty::Error, _, _) => self.mark_pattern(pat, bindings)?,
            _ if uppercase && let Some(TypeDef::Enum(enumeration)) = named => {
                if !self.checker.sealed_enum(enumeration, name.span)? {
                    let message = self.type_name_pattern(enumeration, &name.text)?;
                    self.checker.error("pattern-type", name.span, message)?;
                }
                self.mark_pattern(pat, bindings)?;
            }
            _ if unknown => {
                self.pattern_type_error(
                    name.span,
                    format_args!(
                        "`{}` names no variant or struct in scope: write a binding in lowercase, or a variant as `Type.Variant`",
                        name.text
                    ),
                )?;
                self.mark_pattern(pat, bindings)?;
            }
            (Ty::Never | Ty::Var(_), None, true) => {
                self.pattern_type_error(
                    name.span,
                    format_args!("`{}` is a struct pattern and needs `(...)`", name.text),
                )?;
                self.mark_pattern(pat, bindings)?;
            }
            (_, None, false) => self.bind_name(pat, &name.text, expected, bindings, span)?,
            (_, None, true) => {
                let shown = self.checker.show(&scrutinee)?;
                shown.retire_in(self.checker.budget, |shown| {
                    self.pattern_type_error(
                        span,
                        format_args!(
                            "`{}` is a variant pattern, but the value is {shown}",
                            name.text
                        ),
                    )
                })?;
            }
            (Ty::Struct(id, type_args), Some(pat_args), _) => {
                let (id, type_args) = (*id, type_args.as_slice());
                let info = self.checker.world.struct_info(id);
                if !text_eq(self.checker.budget, &info.name, &name.text)? {
                    self.pattern_type_error(
                        name.span,
                        format_args!("the value here is `{}`, not `{}`", info.name, name.text),
                    )?;
                    self.mark_pattern(pat, bindings)?;
                    return Ok(());
                }
                self.bind_struct_pattern(
                    PatternInput { pat, shared },
                    id,
                    type_args,
                    pat_args,
                    span,
                )?;
            }
            // The pattern still binds its names so the arm's body is checked ([ADR-0029](../../../../../../docs/decisions/0029-marked-core.md)).
            (other, Some(_), _) => {
                let shown = self.checker.show(other)?;
                shown.retire_in(self.checker.budget, |shown| {
                    self.pattern_type_error(
                        span,
                        format_args!("this pattern destructures, but the value is {shown}"),
                    )
                })?;
                self.mark_pattern(pat, bindings)?;
            }
        }

        Ok(())
    }

    fn bind_variant_pattern(
        &mut self,
        input: PatternInput,
        enumeration: EnumId,
        enum_args: &[Ty],
        variant_name: &ast::Name,
        args: Option<&ast::PatArgs>,
    ) -> CheckResult<()> {
        let PatternInput { pat, shared } = input;
        let info = self.checker.world.enum_info(enumeration);
        let Some(index) = named(self.checker.budget, &info.variants, &variant_name.text)? else {
            let enum_name = copy_text(self.checker.budget, &info.name)?;
            self.checker.error(
                "unknown-variant",
                variant_name.span,
                format_text(
                    self.checker.budget,
                    format_args!("`{enum_name}` has no variant `{}`", variant_name.text),
                )?,
            )?;
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice))?;
            return Ok(());
        };
        let payload =
            materialize::instantiate_tys(self.checker.budget, &info.variants[index].1, enum_args)?;
        let index = u32::try_from(index).map_err(|_| self.checker.budget.overflow_error())?;
        let labels = info.variant_labels(index);
        if let Some(pat_args) = args
            && !labels.is_empty()
        {
            return self.bind_labeled_variant_pattern(
                PatternInput { pat, shared },
                enumeration,
                index,
                variant_name,
                pat_args,
                payload,
            );
        }
        let mut fields = Vec::new();
        let mut capacity = 0;
        if let Some(pat_args) = args {
            for (index, arg) in pat_args.args.iter().take(payload.len()).enumerate() {
                let index =
                    u32::try_from(index).map_err(|_| self.checker.budget.overflow_error())?;
                push_node(
                    self.checker.budget,
                    &mut fields,
                    &mut capacity,
                    (index, arg.pat),
                )?;
            }
        }
        self.checker.insert_pattern_resolution(
            pat,
            PatRes::Variant {
                enumeration,
                variant: index,
                fields,
            },
        )?;

        self.bind_positional_payload(args, &payload, variant_name, &shared)?;
        Ok(())
    }

    fn nevers(&self, count: usize) -> CheckResult<Vec<Ty>> {
        let budget = self.checker.budget;
        materialize::sequence(budget, &vec![(); count], |()| {
            materialize::never_type(budget)
        })
    }

    fn bind_struct_pattern(
        &mut self,
        input: PatternInput,
        id: StructId,
        type_args: &[Ty],
        pat_args: &ast::PatArgs,
        span: Span,
    ) -> CheckResult<()> {
        let PatternInput { pat, shared } = input;
        if self.checker.sealed_struct(id, span)? {
            self.mark_pattern(pat, shared.as_deref().map(Vec::as_slice))?;
            return Ok(());
        }
        let info = self.checker.world.struct_info(id);
        let struct_name = copy_text(self.checker.budget, &info.name)?;
        let fields = materialize::sequence(self.checker.budget, &info.fields, |(name, ty)| {
            self.checker.budget.nodes(1)?;
            Ok((
                copy_text(self.checker.budget, name)?,
                ty.instantiate_in(type_args, self.checker.budget)?,
            ))
        })?;

        self.checker.budget.nodes(1)?;
        self.struct_pattern(StructPattern {
            pat,
            owner: FieldOwner::Struct(id),
            name: struct_name,
            fields,
            args: materialize::copy_pat_args(self.checker.budget, pat_args)?,
            shared,
            span,
        })?;
        Ok(())
    }

    fn reject_lowercase_variant(&mut self, id: EnumId, name: &ast::Name) -> CheckResult<()> {
        let info = self.checker.world.enum_info(id);
        let mut selected = None;
        for (variant, _) in &info.variants {
            self.checker.budget.work(1)?;
            if ascii_equal(self.checker.budget, variant, &name.text)? {
                selected = Some(variant);
                break;
            }
        }
        if let Some(variant) = selected {
            let qualified = self.variant_qualification(id, variant)?;
            self.checker.error(
                        "variant-case",
                        name.span,
                        format_text(self.checker.budget, format_args!(
                            "`{}` is lowercase, so it binds a new name; match `{qualified}` to name the variant",
                            name.text
                        ))?,
                    )?;
        }

        Ok(())
    }

    fn type_name_pattern(&self, enumeration: EnumId, name: &str) -> CheckResult<String> {
        let budget = self.checker.budget;
        let variants = &self.checker.world.enum_info(enumeration).variants;
        if variants.is_empty() {
            return format_text(
                budget,
                format_args!("`{name}` is a type with no variants: match it with `_`"),
            );
        }
        let mut message = String::new();
        let mut capacity = 0;
        append_format(
            budget,
            &mut message,
            &mut capacity,
            format_args!("`{name}` is a type: match one of its variants, "),
        )?;
        let listed = if variants.len() > 5 {
            4
        } else {
            variants.len()
        };
        for (index, (variant, payload)) in variants.iter().take(listed).enumerate() {
            budget.work(1)?;
            let separator = match index {
                0 => "",
                index if index + 1 == variants.len() => " or ",
                _ => ", ",
            };
            let qualified = self.variant_qualification(enumeration, variant)?;
            let call = if payload.is_empty() { "" } else { "(...)" };
            append_format(
                budget,
                &mut message,
                &mut capacity,
                format_args!("{separator}`{qualified}{call}`"),
            )?;
        }
        if listed < variants.len() {
            append_format(
                budget,
                &mut message,
                &mut capacity,
                format_args!(" and {} more", variants.len() - listed),
            )?;
        }
        Ok(message)
    }

    fn bind_labeled_variant_pattern(
        &mut self,
        input: PatternInput,
        enumeration: EnumId,
        index: u32,
        variant_name: &ast::Name,
        pat_args: &ast::PatArgs,
        payload: Vec<Ty>,
    ) -> CheckResult<()> {
        let PatternInput { pat, shared } = input;
        let span = variant_name.span;
        let labels = self
            .checker
            .world
            .enum_info(enumeration)
            .variant_labels(index);
        let name = copy_text(self.checker.budget, &variant_name.text)?;
        let mut fields = Vec::new();
        let mut capacity = 0;
        for (label, ty) in labels.iter().zip(payload) {
            let label = copy_text(self.checker.budget, label)?;
            push_node(self.checker.budget, &mut fields, &mut capacity, (label, ty))?;
        }
        self.checker.budget.nodes(1)?;
        self.struct_pattern(StructPattern {
            pat,
            owner: FieldOwner::Variant(enumeration, index),
            name,
            fields,
            args: materialize::copy_pat_args(self.checker.budget, pat_args)?,
            shared,
            span,
        })?;
        Ok(())
    }

    fn bind_positional_payload(
        &mut self,
        args: Option<&ast::PatArgs>,
        payload: &[Ty],
        variant_name: &ast::Name,
        shared: &SharedBindings,
    ) -> CheckResult<()> {
        let span = variant_name.span;
        let Some(pat_args) = args else {
            if !payload.is_empty() {
                self.checker.budget.work(1)?;
                self.checker.error(
                    "variant-arity",
                    span,
                    format_text(
                        self.checker.budget,
                        format_args!("`{}` carries {} value(s)", variant_name.text, payload.len()),
                    )?,
                )?;
            }
            return Ok(());
        };
        if payload.is_empty() {
            self.checker.error(
                "variant-arity",
                span,
                format_text(
                    self.checker.budget,
                    format_args!(
                        "`{}` carries no values; match it as `{}` without `()`",
                        variant_name.text, variant_name.text
                    ),
                )?,
            )?;
            for arg in pat_args.args.iter().rev() {
                let error = materialize::error_type(self.checker.budget)?;
                self.pattern(arg.pat, error, shared.clone())?;
            }
            return Ok(());
        }
        if pat_args.rest {
            self.checker.error(
                "rest-in-variant",
                span,
                "`..` is for struct patterns and labeled variants: this variant's payload is positional",
            )?;
        }
        let mut labeled = false;
        for arg in &pat_args.args {
            self.checker.budget.work(1)?;
            if arg.label.is_some() {
                labeled = true;
                break;
            }
        }
        if labeled {
            self.checker.error(
                "label-in-variant",
                span,
                "this variant's payload is positional: labels are for struct patterns and labeled variants",
            )?;
        }
        if pat_args.args.len() != payload.len() {
            self.checker.budget.work(40)?;
            self.checker.error(
                "variant-arity",
                span,
                format_text(
                    self.checker.budget,
                    format_args!(
                        "`{}` carries {} value{}, this pattern has {}",
                        variant_name.text,
                        payload.len(),
                        if payload.len() == 1 { "" } else { "s" },
                        pat_args.args.len()
                    ),
                )?,
            )?;
        }
        for arg in pat_args.args.iter().skip(payload.len()).rev() {
            let error = materialize::error_type(self.checker.budget)?;
            self.pattern(arg.pat, error, shared.clone())?;
        }
        for (arg, ty) in pat_args.args.iter().zip(payload).rev() {
            self.pattern(arg.pat, self.checker.copy_ty(ty)?, shared.clone())?;
        }

        Ok(())
    }

    fn variant_qualification(&self, enumeration: EnumId, variant: &str) -> CheckResult<String> {
        let budget = self.checker.budget;
        let info = self.checker.world.enum_info(enumeration);
        let mut type_bindings = Vec::new();
        let mut capacity = 0;
        let mut key_bytes = 0u64;
        for (binding, definition) in &self.checker.world.module(self.checker.module_id).types {
            budget.work(1)?;
            if matches!(definition, TypeDef::Enum(id) if *id == enumeration) {
                key_bytes = key_bytes
                    .checked_add(binding.len() as u64)
                    .ok_or_else(|| budget.overflow_error())?;
                push_node(budget, &mut type_bindings, &mut capacity, binding.as_str())?;
            }
        }
        budget.sort(type_bindings.len() as u64, key_bytes)?;
        type_bindings.sort_unstable();
        if let Some(binding) = type_bindings.first() {
            return format_text(budget, format_args!("{binding}.{variant}"));
        }
        if info.module == self.checker.module_id
            || Some(info.module) == self.checker.world.prelude_module
        {
            return format_text(budget, format_args!("{}.{variant}", info.name));
        }
        let mut bindings = Vec::new();
        let mut capacity = 0;
        let mut key_bytes = 0u64;
        for (binding, module) in &self.checker.world.module(self.checker.module_id).imports {
            budget.work(1)?;
            if *module == info.module {
                key_bytes = key_bytes
                    .checked_add(binding.len() as u64)
                    .ok_or_else(|| budget.overflow_error())?;
                push_node(budget, &mut bindings, &mut capacity, binding.as_str())?;
            }
        }
        budget.sort(bindings.len() as u64, key_bytes)?;
        bindings.sort_unstable();
        match bindings.first() {
            Some(binding) => format_text(budget, format_args!("{binding}.{}.{variant}", info.name)),
            None => format_text(budget, format_args!("{}.{variant}", info.name)),
        }
    }
}

fn ascii_equal(budget: &dyn Budget, left: &str, right: &str) -> CheckResult<bool> {
    budget.work(1)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for index in 0..left.len() {
        budget.work(2)?;
        if !left.as_bytes()[index].eq_ignore_ascii_case(&right.as_bytes()[index]) {
            return Ok(false);
        }
    }
    Ok(true)
}
