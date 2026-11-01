use crate::api::{CallableFacts, Hover, Location, module_id};
use crate::ast::ExprId;
use crate::check::effects::EffectSet;
use crate::check::types::{
    EnumId, FnId, InterfaceId, ModuleId, StructId, Ty, TypeNames, WithParams,
};
use crate::check::world::{RequirementNames, TypeDef, ValueDef};
use crate::check::{CallTarget, NameRes, PatRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{
    Budget, admit_aggregate_owner, append_owned_text, copy_owned_text, format_owned_text, text_eq,
    u64_len,
};

use crate::span::Span;

use super::texts::{append_temporary_text, dedup_sorted_texts};
use super::{
    Projection, admit_ty_container_owner, display_owned_type, push_node, retire_scalar_collection,
    retire_ty,
};

pub(super) enum VariantMatch {
    None,
    One(EnumId, u32),
    Many,
}

impl Projection<'_, '_> {
    pub(in crate::api) fn fn_at(
        &self,
        index: usize,
        offset: u32,
    ) -> Result<Option<FnId>, CompilerError> {
        let meter = self.meter();
        let module = module_id(index);
        let mut best: Option<(FnId, u32)> = None;
        for (item, info) in self.session.checked.world.fns.iter().enumerate() {
            meter.work(1)?;
            if info.module != module {
                continue;
            }
            let span = info.span;
            if span.start > offset || span.end < offset {
                continue;
            }
            let width = span.end - span.start;
            if best.is_none_or(|(_, best_width)| width <= best_width) {
                let item = u32::try_from(item).map_err(|_| meter.overflow_error())?;
                best = Some((FnId(item), width));
            }
        }
        meter.poll()?;
        Ok(best.map(|(id, _)| id))
    }

    pub(in crate::api) fn show(&self, ty: &Ty) -> Result<String, CompilerError> {
        display_owned_type(ty, &self.session.checked.world, self.meter())
    }

    pub(super) fn show_at(
        &self,
        index: usize,
        offset: u32,
        ty: &Ty,
    ) -> Result<String, CompilerError> {
        match self.fn_at(index, offset)? {
            Some(id) => self.show_fn(id, ty),
            None => self.show(ty),
        }
    }

    pub(super) fn show_fn(&self, id: FnId, ty: &Ty) -> Result<String, CompilerError> {
        let info = self.session.checked.world.fn_info(id);
        display_owned_type(
            ty,
            &WithParams {
                names: &self.session.checked.world,
                params: &info.generic_names,
            },
            self.meter(),
        )
    }

    pub(super) fn show_signature<'params>(
        &self,
        params: impl IntoIterator<Item = &'params Ty>,
        return_type: &Ty,
        names: &dyn TypeNames,
    ) -> Result<String, CompilerError> {
        let meter = self.meter();
        let mut output = String::new();
        let mut capacity = 0;
        append_owned_text(meter, &mut output, &mut capacity, "fn(")?;
        for (index, ty) in params.into_iter().enumerate() {
            meter.work(1)?;
            if index != 0 {
                append_owned_text(meter, &mut output, &mut capacity, ", ")?;
            }
            let shown = display_owned_type(ty, names, meter)?;
            append_temporary_text(meter, &mut output, &mut capacity, shown)?;
        }
        append_owned_text(meter, &mut output, &mut capacity, ")")?;
        meter.work(1)?;
        if !return_type.is_unit() {
            append_owned_text(meter, &mut output, &mut capacity, " -> ")?;
            let shown = display_owned_type(return_type, names, meter)?;
            append_temporary_text(meter, &mut output, &mut capacity, shown)?;
        }
        meter.poll()?;
        Ok(output)
    }

    pub(super) fn show_target(&self, target: CallTarget) -> Result<Option<String>, CompilerError> {
        let world = &self.session.checked.world;
        let shown = match target {
            CallTarget::Fn(id) => {
                let info = world.fn_info(id);
                let names = WithParams {
                    names: world,
                    params: &info.generic_names,
                };
                self.show_signature(
                    info.params.iter().map(|param| &param.ty),
                    &info.return_type,
                    &names,
                )?
            }
            CallTarget::StructCtor(id) | CallTarget::StructUpdate(id) => {
                let info = world.struct_info(id);
                admit_ty_container_owner(self.meter(), 1)?;
                let result = Ty::Struct(id, Vec::new());
                let shown =
                    self.show_signature(info.fields.iter().map(|(_, ty)| ty), &result, world)?;
                retire_ty(self.meter(), &result)?;
                shown
            }
            CallTarget::Variant(id, variant) => {
                let info = world.enum_info(id);
                self.meter().work(1)?;
                let Some((_, payload)) = info.variants.get(variant as usize) else {
                    return Err(self.meter().stop_error(CompilerError::Invalidated));
                };
                admit_ty_container_owner(self.meter(), 1)?;
                let result = Ty::Enum(id, Vec::new());
                let shown = self.show_signature(payload, &result, world)?;
                retire_ty(self.meter(), &result)?;
                shown
            }
            CallTarget::Builtin(id) => {
                let signature = world.builtin(id);
                self.show_signature(&signature.params, &signature.return_type, world)?
            }
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => {
                let info = world.interface_info(interface);
                let requirement = &info.requirements[requirement as usize];
                let names = RequirementNames {
                    world,
                    interface: info,
                };
                self.show_signature(
                    requirement.params.iter().map(|param| &param.ty),
                    &requirement.return_type,
                    &names,
                )?
            }
            CallTarget::Value => return Ok(None),
        };
        Ok(Some(shown))
    }

    pub(super) fn render_effects(&self, set: &EffectSet) -> Result<Vec<String>, CompilerError> {
        let meter = self.meter();
        let mut names = Vec::new();
        let mut capacity = 0;
        let mut key_bytes = 0u64;
        for id in set.iter() {
            meter.work(1)?;
            let path = self.session.checked.world.effects.path(id);
            key_bytes = key_bytes
                .checked_add(u64_len(meter, path.len())?)
                .ok_or_else(|| meter.overflow_error())?;
            let name = copy_owned_text(meter, path)?;
            push_node(meter, &mut names, &mut capacity, name)?;
        }
        meter.sort(u64_len(meter, names.len())?, key_bytes)?;
        names.sort();
        dedup_sorted_texts(meter, names)
    }

    pub(super) fn allowed_effects_at(
        &self,
        index: usize,
        offset: u32,
    ) -> Result<Option<Vec<String>>, CompilerError> {
        if let Some(id) = self.fn_at(index, offset)? {
            return self
                .render_effects(&self.session.checked.world.fn_info(id).declared_effects)
                .map(Some);
        }
        let module_id = module_id(index);
        let module = &self.session.modules[index].lowered.module;
        let meter = self.meter();
        let mut in_test = false;
        for info in &self.session.checked.world.tests {
            meter.work(1)?;
            if info.module == module_id {
                let span = module.expr(info.body).span;
                if span.start <= offset && offset <= span.end {
                    in_test = true;
                    break;
                }
            }
        }
        if !in_test {
            meter.poll()?;
            return Ok(None);
        }
        let mut all = Vec::new();
        let mut capacity = 0;
        let mut key_bytes = 0u64;
        for id in self.session.checked.world.effects.all() {
            meter.work(1)?;
            if !self.session.checked.world.effects.is_declared(id) {
                continue;
            }
            let path = self.session.checked.world.effects.path(id);
            key_bytes = key_bytes
                .checked_add(u64_len(meter, path.len())?)
                .ok_or_else(|| meter.overflow_error())?;
            let path = copy_owned_text(meter, path)?;
            push_node(meter, &mut all, &mut capacity, path)?;
        }
        meter.sort(u64_len(meter, all.len())?, key_bytes)?;
        all.sort();
        meter.poll()?;
        Ok(Some(all))
    }

    pub(super) fn bare_variant_match(
        &self,
        module: ModuleId,
        name: &str,
    ) -> Result<VariantMatch, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let info = world.module(module);
        let mut found = None;
        meter.lookup(u64_len(meter, name.len())?)?;
        if let Some(candidates) = info.variants.get(name) {
            for candidate in candidates {
                meter.work(1)?;
                if found.is_some_and(|current| current != *candidate) {
                    return Ok(VariantMatch::Many);
                }
                found = Some(*candidate);
            }
        }
        // The walk finishes before answering: stopping early would tie the bill to hash order.
        let mut many = false;
        for definition in info.types.values() {
            meter.work(1)?;
            let TypeDef::Enum(id) = definition else {
                continue;
            };
            let enum_info = world.enum_info(*id);
            if enum_info.module == module || enum_info.opaque {
                continue;
            }
            for (variant, (candidate, _)) in enum_info.variants.iter().enumerate() {
                meter.work(1)?;
                if !text_eq(meter, candidate, name)? {
                    continue;
                }
                let variant = u32::try_from(variant).map_err(|_| meter.overflow_error())?;
                let candidate = (*id, variant);
                many |= found.is_some_and(|current| current != candidate);
                found = Some(candidate);
                break;
            }
        }
        if many {
            return Ok(VariantMatch::Many);
        }
        meter.lookup(u64_len(meter, name.len())?)?;
        if let Some(ValueDef::Variant(id, variant)) = world.prelude_values.get(name) {
            let enum_info = world.enum_info(*id);
            if !enum_info.opaque || enum_info.module == module {
                let candidate = (*id, *variant);
                if found.is_some_and(|current| current != candidate) {
                    return Ok(VariantMatch::Many);
                }
                found = Some(candidate);
            }
        }
        meter.poll()?;
        Ok(match found {
            Some((id, variant)) => VariantMatch::One(id, variant),
            None => VariantMatch::None,
        })
    }

    pub(super) fn bare_variant(
        &self,
        module: ModuleId,
        name: &str,
    ) -> Result<Option<(EnumId, u32)>, CompilerError> {
        Ok(match self.bare_variant_match(module, name)? {
            VariantMatch::One(id, variant) => Some((id, variant)),
            VariantMatch::None | VariantMatch::Many => None,
        })
    }

    /// `Enum.Variant`, with its labeled fields when the variant has labels.
    pub(super) fn variant_heading(
        &self,
        id: EnumId,
        variant: u32,
    ) -> Result<String, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let info = world.enum_info(id);
        meter.work(1)?;
        let Some((name, payload)) = info.variants.get(variant as usize) else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let mut heading = format_owned_text(meter, format_args!("{}.{name}", info.name))?;
        let labels = info.variant_labels(variant);
        if labels.is_empty() {
            return Ok(heading);
        }
        let mut capacity = 0;
        append_owned_text(meter, &mut heading, &mut capacity, "(")?;
        for (index, (label, ty)) in labels.iter().zip(payload).enumerate() {
            meter.work(1)?;
            if index != 0 {
                append_owned_text(meter, &mut heading, &mut capacity, ", ")?;
            }
            append_owned_text(meter, &mut heading, &mut capacity, label)?;
            append_owned_text(meter, &mut heading, &mut capacity, ": ")?;
            let shown = display_owned_type(ty, world, meter)?;
            append_temporary_text(meter, &mut heading, &mut capacity, shown)?;
        }
        append_owned_text(meter, &mut heading, &mut capacity, ")")?;
        meter.poll()?;
        Ok(heading)
    }

    pub(super) fn show_variant(
        &self,
        id: EnumId,
        variant: u32,
        generic_result: bool,
    ) -> Result<String, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let info = world.enum_info(id);
        meter.work(1)?;
        let Some((_, payload)) = info.variants.get(variant as usize) else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let mut result_type = String::new();
        let mut result_type_capacity = 0;
        append_owned_text(
            meter,
            &mut result_type,
            &mut result_type_capacity,
            &info.name,
        )?;
        if generic_result && info.generics != 0 {
            append_owned_text(meter, &mut result_type, &mut result_type_capacity, "<")?;
            for index in 0..info.generics {
                meter.work(1)?;
                if index != 0 {
                    append_owned_text(meter, &mut result_type, &mut result_type_capacity, ", ")?;
                }
                if let Some(name) = ["T", "U", "V", "W", "X", "Y", "Z"].get(index as usize) {
                    append_owned_text(meter, &mut result_type, &mut result_type_capacity, name)?;
                } else {
                    let name = format_owned_text(meter, format_args!("T{index}"))?;
                    append_temporary_text(
                        meter,
                        &mut result_type,
                        &mut result_type_capacity,
                        name,
                    )?;
                }
            }
            append_owned_text(meter, &mut result_type, &mut result_type_capacity, ">")?;
        }
        if payload.is_empty() {
            return Ok(result_type);
        }
        let mut output = String::new();
        let mut capacity = 0;
        append_owned_text(meter, &mut output, &mut capacity, "fn(")?;
        for (index, ty) in payload.iter().enumerate() {
            meter.work(1)?;
            if index != 0 {
                append_owned_text(meter, &mut output, &mut capacity, ", ")?;
            }
            let shown = display_owned_type(ty, world, meter)?;
            append_temporary_text(meter, &mut output, &mut capacity, shown)?;
        }
        append_owned_text(meter, &mut output, &mut capacity, ") -> ")?;
        append_temporary_text(meter, &mut output, &mut capacity, result_type)?;
        meter.poll()?;
        Ok(output)
    }

    pub(super) fn hover_value(
        &self,
        what: String,
        ty: Option<String>,
        callable: Option<CallableFacts>,
        docs: String,
        span: Option<Location>,
    ) -> Result<Hover, CompilerError> {
        admit_aggregate_owner(self.meter())?;
        Ok(Hover {
            what,
            ty,
            callable,
            docs,
            span,
        })
    }

    pub(super) fn hover_at(
        &mut self,
        index: usize,
        offset: u32,
    ) -> Result<Option<Hover>, CompilerError> {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("query.hover");
        if let Some((id, field, ty)) = self.callable_field_at(index, offset)? {
            return self.hover_callable_field(id, field, ty).map(Some);
        }
        let callee = self.callee_at(index, offset)?;
        match callee {
            Some(CallTarget::Fn(id)) => return self.hover_function_call(id).map(Some),
            Some(CallTarget::StructCtor(id)) => return self.hover_struct_call(id).map(Some),
            Some(CallTarget::Variant(id, variant)) => {
                return self.hover_variant_call(id, variant).map(Some);
            }
            Some(CallTarget::Requirement {
                interface,
                requirement,
                ..
            }) => {
                return self
                    .hover_requirement_call(interface, requirement)
                    .map(Some);
            }
            _ => {}
        }
        if let Some(hover) = self.hover_pattern(index, offset)? {
            return Ok(Some(hover));
        }
        let Some(expression) = self.expr_at(index, offset)? else {
            return Ok(None);
        };
        self.hover_expression(index, offset, expression, callee)
            .map(Some)
    }

    fn hover_callable_field(
        &mut self,
        id: StructId,
        field: u32,
        ty: Ty,
    ) -> Result<Hover, CompilerError> {
        let meter = self.request.control();
        let info = self.session.checked.world.struct_info(id);
        meter.work(1)?;
        let Some((name, _)) = info.fields.get(field as usize) else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let what = format_owned_text(meter, format_args!("field {}.{name}", info.name))?;
        let shown = self.show(&ty)?;
        let callable = self.type_callable(&ty)?;
        retire_ty(meter, &ty)?;
        let ty = Some(shown);
        let span = self.field_location(id, field)?;
        self.hover_value(what, ty, callable, String::new(), span)
    }

    fn hover_function_call(&mut self, id: FnId) -> Result<Hover, CompilerError> {
        let meter = self.request.control();
        let info = self.session.checked.world.fn_info(id);
        let names = WithParams {
            names: &self.session.checked.world,
            params: &info.generic_names,
        };
        let what = format_owned_text(meter, format_args!("fn {}", info.name))?;
        let ty = Some(self.show_signature(
            info.params.iter().map(|parameter| &parameter.ty),
            &info.return_type,
            &names,
        )?);
        let callable = Some(self.function_facts(id)?);
        let docs = copy_owned_text(meter, &info.docs)?;
        let span = self.openable(info.module, info.span)?;
        self.hover_value(what, ty, callable, docs, span)
    }

    fn hover_struct_call(&mut self, id: StructId) -> Result<Hover, CompilerError> {
        let meter = self.request.control();
        let info = self.session.checked.world.struct_info(id);
        admit_ty_container_owner(meter, 1)?;
        let result = Ty::Struct(id, Vec::new());
        let what = format_owned_text(meter, format_args!("struct {}", info.name))?;
        let ty = Some(self.show_signature(
            info.fields.iter().map(|(_, ty)| ty),
            &result,
            &self.session.checked.world,
        )?);
        retire_ty(meter, &result)?;
        let docs = copy_owned_text(meter, &info.docs)?;
        let span = self.openable(info.module, info.span)?;
        self.hover_value(
            what,
            ty,
            Some(self.empty_callable(false, None)?),
            docs,
            span,
        )
    }

    fn hover_variant_call(&mut self, id: EnumId, variant: u32) -> Result<Hover, CompilerError> {
        let meter = self.request.control();
        let info = self.session.checked.world.enum_info(id);
        let what = self.variant_heading(id, variant)?;
        let ty = Some(self.show_variant(id, variant, false)?);
        let docs = copy_owned_text(meter, &info.docs)?;
        let span = self.openable(info.module, info.span)?;
        self.hover_value(
            what,
            ty,
            Some(self.empty_callable(false, None)?),
            docs,
            span,
        )
    }

    fn hover_requirement_call(
        &mut self,
        interface: InterfaceId,
        requirement: u32,
    ) -> Result<Hover, CompilerError> {
        let meter = self.request.control();
        let world = &self.session.checked.world;
        let info = world.interface_info(interface);
        let requirement = &info.requirements[requirement as usize];
        let names = RequirementNames {
            world,
            interface: info,
        };
        let what = format_owned_text(meter, format_args!("fn {}.{}", info.name, requirement.name))?;
        let ty = Some(self.show_signature(
            requirement.params.iter().map(|parameter| &parameter.ty),
            &requirement.return_type,
            &names,
        )?);
        let declared = if requirement.uses_span.is_some() {
            Some(self.render_effects(&requirement.declared_effects)?)
        } else {
            None
        };
        let callable = Some(self.empty_callable(true, declared)?);
        let docs = copy_owned_text(meter, &requirement.docs)?;
        let span = self.openable(info.module, requirement.span)?;
        self.hover_value(what, ty, callable, docs, span)
    }

    fn hover_pattern(&mut self, index: usize, offset: u32) -> Result<Option<Hover>, CompilerError> {
        let meter = self.request.control();
        let tables = &self.session.checked.module_tables[index];
        let module = &self.session.modules[index].lowered.module;
        if let Some(pattern) = self.pat_at(index, offset)? {
            meter.lookup(4)?;
            let pattern_ty = tables.pat_tys.get(&pattern);
            let narrower_than_expression = self.expr_at(index, offset)?.is_none_or(|expression| {
                narrower(module.pat(pattern).span, module.expr(expression).span)
            });
            if let Some(ty) = pattern_ty
                && narrower_than_expression
            {
                meter.lookup(4)?;
                let (what, docs, span) = match tables.pattern_resolutions.get(&pattern) {
                    Some(PatRes::Variant {
                        enumeration,
                        variant,
                        ..
                    }) => {
                        let info = self.session.checked.world.enum_info(*enumeration);
                        (
                            self.variant_heading(*enumeration, *variant)?,
                            copy_owned_text(meter, &info.docs)?,
                            self.openable(info.module, info.name_span)?,
                        )
                    }
                    Some(PatRes::Struct { id, .. }) => {
                        let info = self.session.checked.world.struct_info(*id);
                        (
                            format_owned_text(meter, format_args!("struct {}", info.name))?,
                            copy_owned_text(meter, &info.docs)?,
                            self.openable(info.module, info.name_span)?,
                        )
                    }
                    _ => (
                        copy_owned_text(meter, "binding")?,
                        String::new(),
                        Some(self.locate(index, module.pat(pattern).span)?),
                    ),
                };
                let callable = self.type_callable(ty)?;
                let ty = Some(self.show(ty)?);
                return self.hover_value(what, ty, callable, docs, span).map(Some);
            }
        }
        Ok(None)
    }

    fn hover_expression(
        &mut self,
        index: usize,
        offset: u32,
        expression: ExprId,
        callee: Option<CallTarget>,
    ) -> Result<Hover, CompilerError> {
        let meter = self.request.control();
        let tables = &self.session.checked.module_tables[index];
        let module = &self.session.modules[index].lowered.module;
        meter.lookup(4)?;
        if let Some(marked) = tables.marked_names.get(&expression) {
            meter.lookup(4)?;
            let ty = self.show_at(
                index,
                offset,
                tables.expr_tys.get(&expression).unwrap_or(&Ty::Error),
            )?;
            let what = copy_owned_text(meter, "marked name")?;
            let declaration = Some(self.locate(index, marked.declaration)?);
            return self.hover_value(what, Some(ty), None, String::new(), declaration);
        }
        let mut ty = None;
        let widening = self.widening(index, offset)?;
        for widened in &widening {
            meter.lookup(4)?;
            if let Some(found) = tables.expr_tys.get(widened)
                && !matches!(found, Ty::Error)
            {
                ty = Some(self.show_at(index, offset, found)?);
                break;
            }
        }
        retire_scalar_collection(meter, &widening)?;
        meter.lookup(4)?;
        let (what, callable, docs) = self.expression_summary(index, offset, expression, callee)?;
        let span = Some(self.locate(index, module.expr(expression).span)?);
        self.hover_value(what, ty, callable, docs, span)
    }

    fn expression_summary(
        &mut self,
        index: usize,
        offset: u32,
        expression: ExprId,
        callee: Option<CallTarget>,
    ) -> Result<(String, Option<CallableFacts>, String), CompilerError> {
        let meter = self.request.control();
        let tables = &self.session.checked.module_tables[index];
        Ok(match tables.name_resolutions.get(&expression) {
            Some(NameRes::Fn(id)) => {
                let info = self.session.checked.world.fn_info(*id);
                (
                    format_owned_text(meter, format_args!("fn {}", info.name))?,
                    Some(self.function_facts(*id)?),
                    copy_owned_text(meter, &info.docs)?,
                )
            }
            Some(NameRes::Builtin(id)) => (
                format_owned_text(
                    meter,
                    format_args!("fn {}", self.session.checked.world.builtin(*id).name),
                )?,
                Some(self.builtin_facts(*id)?),
                String::new(),
            ),
            Some(NameRes::Local(_)) => (
                copy_owned_text(meter, "binding")?,
                self.expression_callable(index, expression, offset)?,
                String::new(),
            ),
            Some(NameRes::Capture(_)) => (
                copy_owned_text(meter, "capture")?,
                self.expression_callable(index, expression, offset)?,
                String::new(),
            ),
            Some(NameRes::Const(id)) => {
                let info = self.session.checked.world.const_info(*id);
                let ty = self
                    .session
                    .checked
                    .const_tys
                    .get(id.0 as usize)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                (
                    format_owned_text(meter, format_args!("const {}", info.name))?,
                    self.type_callable(ty)?,
                    copy_owned_text(meter, &info.docs)?,
                )
            }
            Some(NameRes::StructCtor(id)) => {
                let info = self.session.checked.world.struct_info(*id);
                (
                    copy_owned_text(meter, &info.name)?,
                    Some(self.empty_callable(false, None)?),
                    copy_owned_text(meter, &info.docs)?,
                )
            }
            Some(NameRes::Variant(id, variant)) => {
                let info = self.session.checked.world.enum_info(*id);
                meter.work(1)?;
                let Some((_, payload)) = info.variants.get(*variant as usize) else {
                    return Err(meter.stop_error(CompilerError::Invalidated));
                };
                (
                    self.variant_heading(*id, *variant)?,
                    if payload.is_empty() {
                        None
                    } else {
                        Some(self.empty_callable(false, None)?)
                    },
                    copy_owned_text(meter, &info.docs)?,
                )
            }
            _ => (
                copy_owned_text(meter, "expression")?,
                match callee {
                    Some(CallTarget::Builtin(id)) => Some(self.builtin_facts(id)?),
                    _ => self.expression_callable(index, expression, offset)?,
                },
                String::new(),
            ),
        })
    }
}

fn narrower(left: Span, right: Span) -> bool {
    left.end - left.start <= right.end - right.start
}
