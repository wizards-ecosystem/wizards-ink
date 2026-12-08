use std::collections::HashSet;

use crate::api::retirement::retire_symbol;
use crate::api::{Symbol, SymbolKind, module_id};
use crate::check::CallTarget;
use crate::check::effects::EffectSet;
use crate::check::types::{Ty, TypeNames, WithParams};
use crate::check::world::{FnInfo, RequirementNames, TypeDef, ValueDef};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    COLLECTION_ELEMENT_RETIREMENT_WORK, admit_aggregate_owner, admit_collection_growth,
    append_prepaid_text, copy_prepaid_text, format_prepaid_text, next_len, push_admitting_shell,
    reserve_set, retire_collection, retire_text, text_eq, u64_len,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use wizir::ids::{EnumId, FnId, ModuleId};

use super::texts::{
    append_and_retire_text, copy_selected_texts, dedup_sorted_texts, retire_string_set,
};
use super::{
    Projection, admit_ty_container_owner, display_owned_type, push_node, push_slot,
    retire_scalar_collection, retire_ty,
};

pub(super) enum VariantMatch {
    None,
    One(EnumId, u32),
    Many,
}

impl Projection<'_, '_> {
    pub(in crate::api) fn variant_symbol(
        &mut self,
        name: &str,
        id: EnumId,
        variant: u32,
    ) -> Result<Symbol, CompilerError> {
        let meter = self.request.control();
        let info = self.view.checked.world.enum_info(id);
        let ty = self.show_variant(id, variant, true)?;
        let callable = if info
            .variants
            .get(variant as usize)
            .is_some_and(|(_, payload)| !payload.is_empty())
        {
            Some(self.empty_callable(false, None)?)
        } else {
            None
        };
        let declared_at = self.openable(info.module, info.name_span)?;
        admit_aggregate_owner(meter)?;
        Ok(Symbol {
            name: copy_prepaid_text(meter, name)?,
            kind: SymbolKind::Variant,
            ty: Some(ty),
            assignable: false,
            required: Vec::new(),
            callable,
            declared_at,
        })
    }

    pub(super) fn value_symbol(
        &mut self,
        name: &str,
        definition: &ValueDef,
    ) -> Result<Symbol, CompilerError> {
        let meter = self.request.control();
        let world = &self.view.checked.world;
        let (kind, ty, mut effects) = match definition {
            ValueDef::Fns(functions) if !functions.is_empty() => {
                meter.work(1)?;
                let id = functions[0];
                let info = world.fn_info(id);
                (
                    SymbolKind::Function,
                    Some(self.show_fn_signature(info)?),
                    self.render_effects(&info.declared_effects)?,
                )
            }
            ValueDef::Fns(_) => (SymbolKind::Function, None, Vec::new()),
            ValueDef::Const(id) => (
                SymbolKind::Constant,
                Some({
                    meter.work(1)?;
                    let ty = self
                        .view
                        .checked
                        .const_tys
                        .get(id.0 as usize)
                        .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                    self.show(ty)?
                }),
                Vec::new(),
            ),
            ValueDef::Variant(id, variant) => return self.variant_symbol(name, *id, *variant),
            ValueDef::Builtins(ids) => {
                meter.work(1)?;
                let shown = match ids.first() {
                    Some(id) => {
                        let signature = world.builtin(*id);
                        Some(self.show_signature(
                            &signature.params,
                            &signature.return_type,
                            world,
                        )?)
                    }
                    None => None,
                };
                (SymbolKind::Builtin, shown, Vec::new())
            }
        };
        let callable = match definition {
            ValueDef::Fns(functions) if functions.len() == 1 => {
                Some(self.function_facts(functions[0])?)
            }
            ValueDef::Builtins(ids) if ids.len() == 1 => {
                let facts = self.builtin_facts(ids[0])?;
                effects = copy_selected_texts(meter, facts.inferred.iter().map(String::as_str))?;
                Some(facts)
            }
            ValueDef::Fns(_) | ValueDef::Builtins(_) => Some(self.empty_callable(true, None)?),
            ValueDef::Const(id) => {
                let ty = self
                    .view
                    .checked
                    .const_tys
                    .get(id.0 as usize)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                self.type_callable(ty)?
            }
            ValueDef::Variant(..) => return Err(meter.stop_error(CompilerError::Invalidated)),
        };
        admit_aggregate_owner(meter)?;
        Ok(Symbol {
            name: copy_prepaid_text(meter, name)?,
            kind,
            ty,
            assignable: false,
            required: effects,
            callable,
            declared_at: None,
        })
    }

    pub(super) fn type_symbol(
        &mut self,
        name: &str,
        definition: TypeDef,
    ) -> Result<Symbol, CompilerError> {
        let meter = self.request.control();
        let world = &self.view.checked.world;
        let (kind, module, span) = match definition {
            TypeDef::Struct(id) => {
                let info = world.struct_info(id);
                (SymbolKind::Struct, info.module, info.name_span)
            }
            TypeDef::Enum(id) => {
                let info = world.enum_info(id);
                (SymbolKind::Enum, info.module, info.name_span)
            }
        };
        let declared_at = self.openable(module, span)?;
        admit_aggregate_owner(meter)?;
        Ok(Symbol {
            name: copy_prepaid_text(meter, name)?,
            kind,
            ty: None,
            assignable: false,
            required: Vec::new(),
            callable: None,
            declared_at,
        })
    }

    pub(super) fn function_member(&mut self, id: FnId) -> Result<Symbol, CompilerError> {
        let meter = self.request.control();
        let info = self.view.checked.world.fn_info(id);
        let ty = self.show_fn_signature(info)?;
        let effects = self.render_effects(&info.declared_effects)?;
        let callable = self.function_facts(id)?;
        let declared_at = self.openable(info.module, info.name_span)?;
        admit_aggregate_owner(meter)?;
        Ok(Symbol {
            name: copy_prepaid_text(meter, &info.name)?,
            kind: SymbolKind::Function,
            ty: Some(ty),
            assignable: false,
            required: effects,
            callable: Some(callable),
            declared_at,
        })
    }

    pub(in crate::api) fn visible_binding(
        &self,
        index: usize,
        name: &str,
        at: u32,
    ) -> Result<bool, CompilerError> {
        let meter = self.meter();
        for binding in &self.view.checked.module_tables[index].bindings {
            meter.work(1)?;
            if text_eq(meter, &binding.name, name)?
                && binding.visible_from <= at
                && binding.over.start <= at
                && at <= binding.over.end
            {
                return Ok(true);
            }
        }
        meter.poll()?;
        Ok(false)
    }

    pub(super) fn symbols_at(
        &mut self,
        index: usize,
        offset: u32,
    ) -> Result<Vec<Symbol>, CompilerError> {
        let meter = self.request.control();
        let module = module_id(index);
        let mut output = Vec::new();
        let mut output_capacity = 0;
        self.push_binding_symbols(index, offset, &mut output, &mut output_capacity)?;
        let info = self.view.checked.world.module(module);
        for (name, definition) in &info.values {
            meter.work(1)?;
            if crate::check::world::is_anonymous(name) {
                continue;
            }
            let symbol = self.value_symbol(name, definition)?;
            push_admitting_shell(meter, &mut output, &mut output_capacity, symbol)?;
        }

        self.push_variant_symbols(module, &mut output, &mut output_capacity)?;
        for (name, definition) in &self.view.checked.world.prelude_values {
            meter.work(1)?;
            if matches!(definition, ValueDef::Variant(_, _)) {
                continue;
            }
            let symbol = self.value_symbol(name, definition)?;
            push_admitting_shell(meter, &mut output, &mut output_capacity, symbol)?;
        }
        for (name, functions) in &self.view.checked.world.prelude_fns {
            meter.work(1)?;
            let symbol = self.function_value_symbol(name, functions)?;
            push_admitting_shell(meter, &mut output, &mut output_capacity, symbol)?;
        }
        for (name, definition) in &info.types {
            meter.work(1)?;
            if crate::check::world::is_anonymous(name) {
                continue;
            }
            let symbol = self.type_symbol(name, *definition)?;
            push_admitting_shell(meter, &mut output, &mut output_capacity, symbol)?;
        }
        for name in crate::check::world::reserved_type_names() {
            meter.work(1)?;
            let kind = if self.view.checked.world.prelude_enum(name).is_some() {
                SymbolKind::Enum
            } else {
                SymbolKind::Struct
            };
            let symbol = named_symbol(meter, name, kind)?;
            push_admitting_shell(meter, &mut output, &mut output_capacity, symbol)?;
        }
        for name in info.imports.keys() {
            meter.work(1)?;
            let symbol = named_symbol(meter, name, SymbolKind::Module)?;
            push_admitting_shell(meter, &mut output, &mut output_capacity, symbol)?;
        }
        let output = dedup_symbols(meter, output)?;
        sort_symbols(meter, output)
    }

    fn push_binding_symbols(
        &mut self,
        index: usize,
        offset: u32,
        output: &mut Vec<Symbol>,
        output_capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let meter = self.request.control();
        let tables = &self.view.checked.module_tables[index];
        let mut visible = Vec::new();
        let mut visible_capacity = 0;
        for binding in &tables.bindings {
            meter.work(1)?;
            if binding.name != "_"
                && binding.over.start <= offset
                && offset <= binding.over.end
                && binding.visible_from <= offset
            {
                push_slot(meter, &mut visible, &mut visible_capacity, binding)?;
            }
        }
        meter.sort(
            u64_len(meter, visible.len())?,
            u64_len(meter, visible.len())?
                .checked_mul(4)
                .ok_or_else(|| meter.overflow_error())?,
        )?;
        visible.sort_by_key(|binding| binding.over.end - binding.over.start);
        let enclosing = self.fn_at(index, offset)?;

        for binding in &visible {
            meter.work(1)?;
            let callable = self.type_callable(&binding.ty)?;
            let ty = match enclosing {
                Some(id) => self.show_fn(id, &binding.ty)?,
                None => self.show(&binding.ty)?,
            };
            let declared_at = self.locate(index, binding.declaration)?;
            admit_aggregate_owner(meter)?;
            let symbol = Symbol {
                name: copy_prepaid_text(meter, &binding.name)?,
                kind: if binding.parameter {
                    SymbolKind::Parameter
                } else {
                    SymbolKind::Binding
                },
                ty: Some(ty),
                assignable: binding.assignable,
                required: Vec::new(),
                callable,
                declared_at: Some(declared_at),
            };
            push_admitting_shell(meter, output, output_capacity, symbol)?;
        }
        retire_scalar_collection(meter, &visible)
    }

    fn push_variant_symbols(
        &mut self,
        module: ModuleId,
        output: &mut Vec<Symbol>,
        output_capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let meter = self.request.control();
        let info = self.view.checked.world.module(module);
        let mut variant_names = Vec::new();
        let mut variant_capacity = 0;
        let mut variant_key_bytes = 0u64;
        for name in info.variants.keys() {
            meter.work(1)?;
            variant_key_bytes = variant_key_bytes
                .checked_add(u64_len(meter, name.len())?)
                .ok_or_else(|| meter.overflow_error())?;
            push_slot(
                meter,
                &mut variant_names,
                &mut variant_capacity,
                name.as_str(),
            )?;
        }
        for (name, definition) in &self.view.checked.world.prelude_values {
            meter.work(1)?;
            if matches!(definition, ValueDef::Variant(_, _)) {
                variant_key_bytes = variant_key_bytes
                    .checked_add(u64_len(meter, name.len())?)
                    .ok_or_else(|| meter.overflow_error())?;
                push_slot(
                    meter,
                    &mut variant_names,
                    &mut variant_capacity,
                    name.as_str(),
                )?;
            }
        }
        meter.sort(u64_len(meter, variant_names.len())?, variant_key_bytes)?;
        variant_names.sort_unstable();
        let mut previous = None;
        for name in &variant_names {
            meter.work(1)?;
            if let Some(previous) = previous
                && text_eq(meter, previous, name)?
            {
                continue;
            }
            previous = Some(*name);
            let symbol = match self.bare_variant(module, name)? {
                Some((id, variant)) => self.variant_symbol(name, id, variant)?,
                None => named_symbol(meter, name, SymbolKind::Variant)?,
            };
            push_admitting_shell(meter, output, output_capacity, symbol)?;
        }
        retire_scalar_collection(meter, &variant_names)
    }

    fn function_value_symbol(
        &mut self,
        name: &str,
        functions: &[FnId],
    ) -> Result<Symbol, CompilerError> {
        self.request.control().work(1)?;
        let Some(id) = functions.first().copied() else {
            let meter = self.request.control();
            admit_aggregate_owner(meter)?;
            return Ok(Symbol {
                name: copy_prepaid_text(meter, name)?,
                kind: SymbolKind::Function,
                ty: None,
                assignable: false,
                required: Vec::new(),
                callable: Some(self.empty_callable(true, None)?),
                declared_at: None,
            });
        };
        let meter = self.request.control();
        let info = self.view.checked.world.fn_info(id);
        let ty = self.show_fn_signature(info)?;
        let effects = self.render_effects(&info.declared_effects)?;
        let callable = if functions.len() == 1 {
            self.function_facts(id)?
        } else {
            self.empty_callable(true, None)?
        };
        admit_aggregate_owner(meter)?;
        Ok(Symbol {
            name: copy_prepaid_text(meter, name)?,
            kind: SymbolKind::Function,
            ty: Some(ty),
            assignable: false,
            required: effects,
            callable: Some(callable),
            declared_at: None,
        })
    }
}

impl Projection<'_, '_> {
    pub(in crate::api) fn fn_at(
        &self,
        index: usize,
        offset: u32,
    ) -> Result<Option<FnId>, CompilerError> {
        let meter = self.meter();
        let module = module_id(index);
        let ast = self.view.modules[index].ast();
        let mut best: Option<(FnId, u32)> = None;
        for (item, info) in self.view.checked.world.fns.iter().enumerate() {
            meter.work(1)?;
            if info.module != module || ast.is_generated_expr(info.body) {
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
        display_owned_type(ty, &self.view.checked.world, self.meter())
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
        let info = self.view.checked.world.fn_info(id);
        display_owned_type(
            ty,
            &WithParams {
                names: &self.view.checked.world,
                params: &info.generic_names,
            },
            self.meter(),
        )
    }

    pub(super) fn show_fn_signature(&self, info: &FnInfo) -> Result<String, CompilerError> {
        let names = WithParams {
            names: &self.view.checked.world,
            params: &info.generic_names,
        };
        self.show_signature(
            info.params.iter().map(|parameter| &parameter.ty),
            &info.return_type,
            &names,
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
        append_prepaid_text(meter, &mut output, &mut capacity, "fn(")?;
        for (index, ty) in params.into_iter().enumerate() {
            meter.work(1)?;
            if index != 0 {
                append_prepaid_text(meter, &mut output, &mut capacity, ", ")?;
            }
            let shown = display_owned_type(ty, names, meter)?;
            append_and_retire_text(meter, &mut output, &mut capacity, shown)?;
        }
        append_prepaid_text(meter, &mut output, &mut capacity, ")")?;
        meter.work(1)?;
        if !return_type.is_unit() {
            append_prepaid_text(meter, &mut output, &mut capacity, " -> ")?;
            let shown = display_owned_type(return_type, names, meter)?;
            append_and_retire_text(meter, &mut output, &mut capacity, shown)?;
        }
        meter.poll()?;
        Ok(output)
    }

    pub(super) fn show_target(&self, target: CallTarget) -> Result<Option<String>, CompilerError> {
        let world = &self.view.checked.world;
        let shown = match target {
            CallTarget::Fn(id) => self.show_fn_signature(world.fn_info(id))?,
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
            let path = self.view.checked.world.effects.path(id);
            key_bytes = key_bytes
                .checked_add(u64_len(meter, path.len())?)
                .ok_or_else(|| meter.overflow_error())?;
            let name = copy_prepaid_text(meter, path)?;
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
                .render_effects(&self.view.checked.world.fn_info(id).declared_effects)
                .map(Some);
        }
        let module_id = module_id(index);
        let module = &self.view.modules[index].lowered.module;
        let meter = self.meter();
        let mut in_test = false;
        for info in &self.view.checked.world.tests {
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
        for id in self.view.checked.world.effects.all() {
            meter.work(1)?;
            if !self.view.checked.world.effects.is_declared(id) {
                continue;
            }
            let path = self.view.checked.world.effects.path(id);
            key_bytes = key_bytes
                .checked_add(u64_len(meter, path.len())?)
                .ok_or_else(|| meter.overflow_error())?;
            let path = copy_prepaid_text(meter, path)?;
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
        let world = &self.view.checked.world;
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
        let world = &self.view.checked.world;
        let info = world.enum_info(id);
        meter.work(1)?;
        let Some((name, payload)) = info.variants.get(variant as usize) else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let mut heading = format_prepaid_text(meter, format_args!("{}.{name}", info.name))?;
        let labels = info.variant_labels(variant);
        if labels.is_empty() {
            return Ok(heading);
        }
        let mut capacity = 0;
        append_prepaid_text(meter, &mut heading, &mut capacity, "(")?;
        for (index, (label, ty)) in labels.iter().zip(payload).enumerate() {
            meter.work(1)?;
            if index != 0 {
                append_prepaid_text(meter, &mut heading, &mut capacity, ", ")?;
            }
            append_prepaid_text(meter, &mut heading, &mut capacity, label)?;
            append_prepaid_text(meter, &mut heading, &mut capacity, ": ")?;
            let shown = display_owned_type(ty, world, meter)?;
            append_and_retire_text(meter, &mut heading, &mut capacity, shown)?;
        }
        append_prepaid_text(meter, &mut heading, &mut capacity, ")")?;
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
        let world = &self.view.checked.world;
        let info = world.enum_info(id);
        meter.work(1)?;
        let Some((_, payload)) = info.variants.get(variant as usize) else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let mut result_type = String::new();
        let mut result_type_capacity = 0;
        append_prepaid_text(
            meter,
            &mut result_type,
            &mut result_type_capacity,
            &info.name,
        )?;
        if generic_result && info.generics != 0 {
            append_prepaid_text(meter, &mut result_type, &mut result_type_capacity, "<")?;
            for index in 0..info.generics {
                meter.work(1)?;
                if index != 0 {
                    append_prepaid_text(meter, &mut result_type, &mut result_type_capacity, ", ")?;
                }
                if let Some(name) = ["T", "U", "V", "W", "X", "Y", "Z"].get(index as usize) {
                    append_prepaid_text(meter, &mut result_type, &mut result_type_capacity, name)?;
                } else {
                    let name = format_prepaid_text(meter, format_args!("T{index}"))?;
                    append_and_retire_text(
                        meter,
                        &mut result_type,
                        &mut result_type_capacity,
                        name,
                    )?;
                }
            }
            append_prepaid_text(meter, &mut result_type, &mut result_type_capacity, ">")?;
        }
        if payload.is_empty() {
            return Ok(result_type);
        }
        let mut output = String::new();
        let mut capacity = 0;
        append_prepaid_text(meter, &mut output, &mut capacity, "fn(")?;
        for (index, ty) in payload.iter().enumerate() {
            meter.work(1)?;
            if index != 0 {
                append_prepaid_text(meter, &mut output, &mut capacity, ", ")?;
            }
            let shown = display_owned_type(ty, world, meter)?;
            append_and_retire_text(meter, &mut output, &mut capacity, shown)?;
        }
        append_prepaid_text(meter, &mut output, &mut capacity, ") -> ")?;
        append_and_retire_text(meter, &mut output, &mut capacity, result_type)?;
        meter.poll()?;
        Ok(output)
    }
}

pub(super) fn dedup_symbols(
    budget: &dyn Budget,
    symbols: Vec<Symbol>,
) -> Result<Vec<Symbol>, CompilerError> {
    let symbols_owned = !symbols.is_empty();
    let mut seen = HashSet::new();
    let mut seen_capacity = 0;
    let mut output = Vec::new();
    let mut output_capacity = 0;
    retire_collection(
        budget,
        symbols.into_iter(),
        symbols_owned,
        |budget, symbol| {
            budget.lookup(u64_len(budget, symbol.name.len())?)?;
            let key = (copy_prepaid_text(budget, &symbol.name)?, symbol.kind);
            if seen.contains(&key) {
                retire_text(budget, &key.0)?;
                retire_symbol(budget, &symbol)?;
                return Ok(());
            }
            let required = next_len(budget, seen.len())?;
            admit_collection_growth(budget, seen_capacity, required)?;
            budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
            reserve_set(budget, &mut seen, &mut seen_capacity, required)?;
            budget.nodes(1)?;
            budget.work(1)?;
            seen.insert(key);
            push_admitting_shell(budget, &mut output, &mut output_capacity, symbol)
        },
    )?;
    retire_collection(
        budget,
        seen.iter(),
        seen_capacity != 0,
        |budget, (name, _)| {
            retire_text(budget, name)?;
            Ok(())
        },
    )?;
    drop(seen);
    Ok(output)
}

pub(super) fn sort_symbols(
    budget: &dyn Budget,
    mut symbols: Vec<Symbol>,
) -> Result<Vec<Symbol>, CompilerError> {
    let mut key_bytes = 0u64;
    for symbol in &symbols {
        budget.work(1)?;
        key_bytes = key_bytes
            .checked_add(u64_len(budget, symbol.name.len())?)
            .ok_or_else(|| budget.overflow_error())?;
    }
    budget.sort(u64_len(budget, symbols.len())?, key_bytes)?;
    symbols.sort_by(|left, right| left.name.cmp(&right.name));
    budget.poll()?;
    Ok(symbols)
}

pub(in crate::api) fn append_symbol(
    request: &CompilerRequest,
    output: &mut Vec<Symbol>,
    capacity: &mut u64,
    symbol: Symbol,
) -> Result<(), CompilerError> {
    push_admitting_shell(request.control(), output, capacity, symbol)
}

pub(super) fn prefer_variants(
    budget: &dyn Budget,
    output: Vec<Symbol>,
) -> Result<Vec<Symbol>, CompilerError> {
    let output_owned = !output.is_empty();
    let mut variant_names = HashSet::new();
    let mut variant_capacity = 0;
    for symbol in &output {
        budget.work(1)?;
        if symbol.kind != SymbolKind::Variant {
            continue;
        }
        let key = copy_prepaid_text(budget, &symbol.name)?;
        budget.lookup(u64_len(budget, key.len())?)?;
        if variant_names.contains(&key) {
            retire_text(budget, &key)?;
            continue;
        }
        let required = next_len(budget, variant_names.len())?;
        admit_collection_growth(budget, variant_capacity, required)?;
        budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
        reserve_set(budget, &mut variant_names, &mut variant_capacity, required)?;
        budget.nodes(1)?;
        budget.work(1)?;
        variant_names.insert(key);
    }
    let mut filtered = Vec::new();
    let mut capacity = 0;
    retire_collection(
        budget,
        output.into_iter(),
        output_owned,
        |budget, symbol| {
            let keep = if symbol.kind == SymbolKind::Variant {
                true
            } else {
                budget.lookup(u64_len(budget, symbol.name.len())?)?;
                !variant_names.contains(&symbol.name)
            };
            if keep {
                push_admitting_shell(budget, &mut filtered, &mut capacity, symbol)?;
            } else {
                retire_symbol(budget, &symbol)?;
            }
            Ok(())
        },
    )?;
    retire_string_set(budget, &variant_names, variant_capacity)?;
    drop(variant_names);
    Ok(filtered)
}

pub(super) fn symbol_key_bytes(
    budget: &dyn Budget,
    output: &[Symbol],
    include_type: bool,
) -> Result<u64, CompilerError> {
    let mut total = 0u64;
    for symbol in output {
        budget.work(1)?;
        total = total
            .checked_add(u64_len(budget, symbol.name.len())?)
            .ok_or_else(|| budget.overflow_error())?;
        if include_type && let Some(ty) = &symbol.ty {
            total = total
                .checked_add(u64_len(budget, ty.len())?)
                .ok_or_else(|| budget.overflow_error())?;
        }
    }
    Ok(total)
}

pub(super) fn symbol_hash_bytes(
    budget: &dyn Budget,
    symbol: &Symbol,
) -> Result<u64, CompilerError> {
    let mut total = u64_len(budget, symbol.name.len())?;
    if let Some(ty) = &symbol.ty {
        total = total
            .checked_add(u64_len(budget, ty.len())?)
            .ok_or_else(|| budget.overflow_error())?;
    }
    for effect in &symbol.required {
        total = total
            .checked_add(u64_len(budget, effect.len())?)
            .ok_or_else(|| budget.overflow_error())?;
    }
    if let Some(location) = &symbol.declared_at {
        total = total
            .checked_add(u64_len(budget, location.file.len())?)
            .ok_or_else(|| budget.overflow_error())?;
    }
    Ok(total)
}

fn named_symbol(
    budget: &dyn Budget,
    name: &str,
    kind: SymbolKind,
) -> Result<Symbol, CompilerError> {
    admit_aggregate_owner(budget)?;
    Ok(Symbol {
        name: copy_prepaid_text(budget, name)?,
        kind,
        ty: None,
        assignable: false,
        required: Vec::new(),
        callable: None,
        declared_at: None,
    })
}
