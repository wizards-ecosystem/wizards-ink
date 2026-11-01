use std::collections::HashSet;

use crate::api::member_access::{MapPlaceProjection, MemberQualifier};
use crate::api::retirement::retire_symbol;
use crate::api::{Symbol, SymbolKind, module_id};
use crate::ast::{self, ExprId};
use crate::check::traits::TraitSet;
use crate::check::types::{EnumId, ModuleId, Row, StructId, Ty};
use crate::check::world::{ReceiverUse, TypeDef, ValueDef};
use crate::check::{IndexKind, index_projection_in};
use crate::compiler_control::materialize::{
    AGGREGATE_RETIREMENT_WORK, Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, admit_aggregate_owner,
    admit_collection_growth, copy_owned_text, finish_collection, push_prepaid, reserve_set,
    retire_collection, retire_text, text_eq, u64_len,
};
use crate::compiler_control::{CompilerError, CompilerRequest};

use super::hover::VariantMatch;
use super::symbols::{
    dedup_symbols, prefer_variants, sort_symbols, symbol_hash_bytes, symbol_key_bytes,
};
use super::texts::{copy_selected_texts, insert_text, retire_text_collection};
use super::{
    DotReceiver, Projection, admit_ty_container_owner, admit_ty_vector_owner, copy_owned_ty,
    finish_scalar_buffer, instantiate_owned_ty, pop_slot, push_slot, retire_scalar_collection,
    retire_ty,
};

type MemberKey = (
    String,
    SymbolKind,
    Option<String>,
    Vec<String>,
    Option<(String, u32, u32)>,
);

impl Projection<'_, '_> {
    pub(super) fn widening(&self, index: usize, offset: u32) -> Result<Vec<ExprId>, CompilerError> {
        let meter = self.meter();
        let module = &self.session.modules[index].lowered.module;
        let mut found = Vec::new();
        let mut capacity = 0;
        for (item, expr) in module.exprs.iter().enumerate() {
            meter.work(1)?;
            if expr.span.start <= offset
                && offset <= expr.span.end
                && expr.span.end > expr.span.start
            {
                let item = u32::try_from(item).map_err(|_| meter.overflow_error())?;
                push_slot(
                    meter,
                    &mut found,
                    &mut capacity,
                    (ExprId(item), expr.span.end - expr.span.start),
                )?;
            }
        }
        let count = u64_len(meter, found.len())?;
        meter.sort(
            count,
            count.checked_mul(4).ok_or_else(|| meter.overflow_error())?,
        )?;
        found.sort_by_key(|(_, width)| *width);
        let mut output = Vec::new();
        let mut output_capacity = 0;
        for (id, _) in &found {
            push_slot(meter, &mut output, &mut output_capacity, *id)?;
        }
        retire_scalar_collection(meter, &found)?;
        meter.poll()?;
        Ok(output)
    }

    pub(in crate::api) fn first_non_missing_widening(
        &self,
        index: usize,
        offset: u32,
    ) -> Result<Option<ExprId>, CompilerError> {
        let meter = self.meter();
        let widening = self.widening(index, offset)?;
        let result = (|| {
            for expression in &widening {
                meter.work(1)?;
                if !matches!(
                    self.session.modules[index]
                        .lowered
                        .module
                        .expr(*expression)
                        .kind,
                    ast::ExprKind::Missing(_)
                ) {
                    return Ok(Some(*expression));
                }
            }
            meter.poll()?;
            Ok(None)
        })();
        let allocated = !widening.is_empty();
        finish_collection(meter, widening, allocated, result, |_, _| Ok(()))
    }

    pub(in crate::api) fn map_place_projection_type(
        &self,
        index: usize,
        expr: ExprId,
    ) -> Result<Option<MapPlaceProjection>, CompilerError> {
        let meter = self.meter();
        let module = &self.session.modules[index].lowered.module;
        let tables = &self.session.checked.module_tables[index];
        let Some((ty, derived)) = self.place_projection_type(index, expr)? else {
            return Ok(None);
        };
        if !derived {
            retire_ty(meter, &ty)?;
            return Ok(None);
        }
        let mutable = self.session.mutable_place(self, index, expr)?;
        let direct = match module.expr(expr).kind {
            ast::ExprKind::Index { base, .. } => {
                let base = self.place_projection_type(index, base)?;
                meter.work(1)?;
                meter.lookup(4)?;
                match base {
                    Some((base, derived)) => {
                        let direct = !derived
                            && matches!(base, Ty::Map(_, _))
                            && tables.index_kind.get(&expr) == Some(&IndexKind::MapKey);
                        retire_ty(meter, &base)?;
                        direct
                    }
                    None => false,
                }
            }
            _ => false,
        };
        admit_aggregate_owner(meter)?;
        meter.poll()?;
        Ok(Some(MapPlaceProjection {
            ty,
            direct,
            mutable,
        }))
    }

    pub(in crate::api) fn place_projection_type(
        &self,
        index: usize,
        mut expression: ExprId,
    ) -> Result<Option<(Ty, bool)>, CompilerError> {
        let meter = self.meter();
        let module = &self.session.modules[index].lowered.module;
        let tables = &self.session.checked.module_tables[index];
        let mut projections = Vec::new();
        let mut capacity = 0;
        let result = (|| {
            let mut ty = loop {
                meter.work(1)?;
                match &module.expr(expression).kind {
                    ast::ExprKind::Name(name) => {
                        let at = module.expr(expression).span.start;
                        meter.lookup(4)?;
                        if let Some(ty) = tables.expr_tys.get(&expression) {
                            break copy_owned_ty(meter, ty)?;
                        }
                        let Some(binding) = self.session.binding_at(self, index, name, at)? else {
                            return Ok(None);
                        };
                        break copy_owned_ty(meter, &binding.ty)?;
                    }
                    ast::ExprKind::Field {
                        base,
                        optional: false,
                        ..
                    }
                    | ast::ExprKind::Index { base, .. } => {
                        push_slot(meter, &mut projections, &mut capacity, expression)?;
                        expression = *base;
                    }
                    _ => {
                        meter.lookup(4)?;
                        let Some(ty) = tables.expr_tys.get(&expression) else {
                            return Ok(None);
                        };
                        break copy_owned_ty(meter, ty)?;
                    }
                }
            };
            let mut derived = false;
            while let Some(expression) = pop_slot(meter, &mut projections)? {
                meter.work(1)?;
                let next = match &module.expr(expression).kind {
                    ast::ExprKind::Field { name, .. } => {
                        let Ty::Struct(id, args) = &ty else {
                            retire_ty(meter, &ty)?;
                            return Ok(None);
                        };
                        let mut found = None;
                        for (field, field_ty) in &self.session.checked.world.struct_info(*id).fields
                        {
                            meter.work(1)?;
                            if text_eq(meter, field, &name.text)? {
                                found = Some(field_ty);
                                break;
                            }
                        }
                        let Some(field) = found else {
                            retire_ty(meter, &ty)?;
                            return Ok(None);
                        };
                        instantiate_owned_ty(meter, field, args)?
                    }
                    ast::ExprKind::Index { .. } => {
                        meter.lookup(4)?;
                        let kind = tables.index_kind.get(&expression).copied();
                        let Some((next, through_map)) = index_projection_in(meter, &ty, kind)?
                        else {
                            retire_ty(meter, &ty)?;
                            return Ok(None);
                        };
                        derived |= through_map;
                        next
                    }
                    _ => unreachable!("only field and index projections are queued"),
                };
                retire_ty(meter, &ty)?;
                ty = next;
            }
            meter.poll()?;
            Ok(Some((ty, derived)))
        })();
        finish_scalar_buffer(meter, projections, capacity, result)
    }

    pub(crate) fn copy_ty(&self, ty: &Ty) -> Result<Ty, CompilerError> {
        copy_owned_ty(self.meter(), ty)
    }

    pub(in crate::api) fn option_ty(&self, ty: &Ty) -> Result<Ty, CompilerError> {
        let meter = self.meter();
        let mut arguments = Vec::new();
        let mut capacity = 0;
        let ty = copy_owned_ty(meter, ty)?;
        push_prepaid(meter, &mut arguments, &mut capacity, ty)?;
        admit_ty_vector_owner(meter, &arguments)?;
        meter.poll()?;
        Ok(Ty::Enum(self.session.checked.world.option, arguments))
    }

    pub(in crate::api) fn retire_map_place_projection(
        &self,
        projection: MapPlaceProjection,
    ) -> Result<(), CompilerError> {
        let meter = self.meter();
        let retirement = meter
            .poll()
            .and_then(|()| meter.work(AGGREGATE_RETIREMENT_WORK))
            .and_then(|()| retire_ty(meter, &projection.ty));
        drop(projection);
        retirement
    }

    pub(in crate::api) fn append_fields(
        &mut self,
        module: ModuleId,
        receiver: &Ty,
        output: &mut Vec<Symbol>,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let Ty::Struct(id, args) = receiver else {
            return Ok(());
        };
        let meter = self.request.control();
        let info = self.session.checked.world.struct_info(*id);
        if info.opaque && info.module != module {
            return Ok(());
        }
        for (name, field) in &info.fields {
            meter.work(1)?;
            let ty = instantiate_owned_ty(meter, field, args)?;
            let callable = self.type_callable(&ty)?;
            let shown = self.show(&ty)?;
            retire_ty(meter, &ty)?;
            admit_aggregate_owner(meter)?;
            let symbol = Symbol {
                name: copy_owned_text(meter, name)?,
                kind: SymbolKind::Binding,
                ty: Some(shown),
                assignable: false,
                required: Vec::new(),
                callable,
                declared_at: None,
            };
            push_prepaid(meter, output, capacity, symbol)?;
        }
        meter.poll()
    }

    pub(super) fn boxed_ty(&self, value: Ty) -> Result<Box<Ty>, CompilerError> {
        let meter = self.meter();
        meter.work(AGGREGATE_RETIREMENT_WORK)?;
        meter.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        crate::compiler_control::allocation::prepare_box(meter).map(|slot| slot.write(value))
    }

    pub(super) fn qualifier_value_types(
        &self,
        index: usize,
        qualifier: &MemberQualifier,
    ) -> Result<Vec<Ty>, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let current = module_id(index);
        let mut output = Vec::new();
        let mut capacity = 0;
        match &qualifier.module {
            None => {
                if self.visible_binding(index, &qualifier.name, qualifier.at)? {
                    return Ok(output);
                }
                let variant = self.bare_variant_match(current, &qualifier.name)?;
                if matches!(variant, VariantMatch::Many) {
                    return Ok(output);
                }
                meter.lookup(u64_len(meter, qualifier.name.len())?)?;
                if let Some(TypeDef::Struct(id)) = world.module(current).types.get(&qualifier.name)
                {
                    let info = world.struct_info(*id);
                    if info.module == current || info.public && !info.opaque {
                        let ty = self.struct_value_ty(*id)?;
                        push_prepaid(meter, &mut output, &mut capacity, ty)?;
                    }
                }
                if let VariantMatch::One(id, variant) = variant {
                    let info = world.enum_info(id);
                    if info.module == current || info.public && !info.opaque {
                        let ty = self.variant_value_ty(id, variant)?;
                        push_prepaid(meter, &mut output, &mut capacity, ty)?;
                    }
                }
            }
            Some(alias) => {
                let module = world.module(current);
                meter.lookup(u64_len(meter, alias.len())?)?;
                if self.visible_binding(index, alias, qualifier.module_at)?
                    || module.values.contains_key(alias)
                {
                    return Ok(output);
                }
                meter.lookup(u64_len(meter, alias.len())?)?;
                let Some(target) = module.imports.get(alias) else {
                    return Ok(output);
                };
                let Some(TypeDef::Struct(id)) = self.declared_type(*target, &qualifier.name)?
                else {
                    return Ok(output);
                };
                let info = world.struct_info(id);
                if info.public && !info.opaque {
                    let ty = self.struct_value_ty(id)?;
                    push_prepaid(meter, &mut output, &mut capacity, ty)?;
                }
            }
        }
        meter.poll()?;
        Ok(output)
    }

    pub(in crate::api) fn append_qualifier_candidates(
        &mut self,
        index: usize,
        qualifier: &MemberQualifier,
        offset: u32,
        output: &mut Vec<Symbol>,
        capacity: &mut u64,
    ) -> Result<bool, CompilerError> {
        let meter = self.request.control();
        let types = self.qualifier_value_types(index, qualifier)?;
        let result = (|| {
            if types.is_empty() {
                return Ok(false);
            }
            let caller_bounds = match self.fn_at(index, offset)? {
                Some(id) => {
                    meter.work(1)?;
                    self.session.checked.world.fn_info(id).bounds.as_slice()
                }
                None => &[],
            };
            for ty in &types {
                meter.work(1)?;
                self.append_ufcs_candidates(
                    module_id(index),
                    DotReceiver {
                        ty,
                        usage: ReceiverUse::Read,
                    },
                    caller_bounds,
                    output,
                    capacity,
                )?;
            }
            Ok(true)
        })();
        let allocated = !types.is_empty();
        finish_collection(meter, types, allocated, result, retire_ty)
    }

    pub(super) fn ufcs_names(
        &self,
        module: ModuleId,
        receiver: &Ty,
    ) -> Result<Vec<String>, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let mut names = HashSet::new();
        let mut names_capacity = 0;
        for (name, definition) in &world.module(module).values {
            meter.work(1)?;
            if !definition.fns().is_empty() {
                insert_text(meter, &mut names, &mut names_capacity, name)?;
            }
        }
        let home = match receiver {
            Ty::Struct(id, _) => Some(world.struct_info(*id).module),
            Ty::Enum(id, _) => Some(world.enum_info(*id).module),
            _ => None,
        };
        if let Some(home) = home
            && home != module
        {
            for (name, definition) in &world.module(home).values {
                meter.work(1)?;
                let mut visible = false;
                for id in definition.fns() {
                    meter.work(1)?;
                    if world.fn_info(*id).public {
                        visible = true;
                        break;
                    }
                }
                if visible {
                    insert_text(meter, &mut names, &mut names_capacity, name)?;
                }
            }
        }
        for name in world.prelude_fns.keys() {
            meter.work(1)?;
            insert_text(meter, &mut names, &mut names_capacity, name)?;
        }
        for (name, definition) in &world.prelude_values {
            meter.work(1)?;
            if matches!(definition, ValueDef::Builtins(functions) if !functions.is_empty()) {
                insert_text(meter, &mut names, &mut names_capacity, name)?;
            }
        }
        let mut output = Vec::new();
        let mut capacity = 0;
        let mut key_bytes = 0u64;
        retire_collection(
            meter,
            names.into_iter(),
            names_capacity != 0,
            |meter, name| {
                meter.work(1)?;
                key_bytes = key_bytes
                    .checked_add(u64_len(meter, name.len())?)
                    .ok_or_else(|| meter.overflow_error())?;
                push_prepaid(meter, &mut output, &mut capacity, name)
            },
        )?;
        meter.sort(u64_len(meter, output.len())?, key_bytes)?;
        output.sort();
        meter.poll()?;
        Ok(output)
    }

    pub(in crate::api) fn module_members(
        &mut self,
        target: ModuleId,
        types_only: bool,
    ) -> Result<Vec<Symbol>, CompilerError> {
        let meter = self.request.control();
        let world = &self.session.checked.world;
        let module = world.module(target);
        let mut output = Vec::new();
        let mut capacity = 0;
        for (name, definition) in &module.types {
            meter.work(1)?;
            if self.declared_type(target, name)? != Some(*definition) {
                continue;
            }
            let visible = match definition {
                TypeDef::Struct(id) => world.struct_info(*id).public,
                TypeDef::Enum(id) => world.enum_info(*id).public,
            };
            if visible && !crate::check::world::is_anonymous(name) {
                let symbol = self.type_symbol(name, *definition)?;
                push_prepaid(meter, &mut output, &mut capacity, symbol)?;
            }
        }
        if !types_only {
            for (name, definition) in &module.values {
                meter.work(1)?;
                if crate::check::world::is_anonymous(name) {
                    continue;
                }
                let symbol = match definition {
                    ValueDef::Fns(functions) => {
                        let mut visible = None;
                        for id in functions {
                            meter.work(1)?;
                            if world.fn_info(*id).public {
                                visible = Some(*id);
                                break;
                            }
                        }
                        visible
                            .map(|id| -> Result<Symbol, CompilerError> {
                                let mut symbol = self.function_member(id)?;
                                if functions.len() != 1 {
                                    let facts = symbol.callable.take().ok_or_else(|| {
                                        meter.stop_error(CompilerError::Invalidated)
                                    })?;
                                    crate::api::retirement::retire_callable(meter, &facts)?;
                                    symbol.callable = Some(self.empty_callable(true, None)?);
                                }
                                Ok(symbol)
                            })
                            .transpose()?
                    }
                    ValueDef::Const(id) if world.const_info(*id).public => {
                        Some(self.value_symbol(name, definition)?)
                    }
                    ValueDef::Variant(id, _)
                        if {
                            let info = world.enum_info(*id);
                            info.public && !info.opaque
                        } =>
                    {
                        Some(self.value_symbol(name, definition)?)
                    }
                    ValueDef::Builtins(_) | ValueDef::Const(_) | ValueDef::Variant(_, _) => None,
                };
                if let Some(symbol) = symbol {
                    push_prepaid(meter, &mut output, &mut capacity, symbol)?;
                }
            }
        }
        let output = dedup_symbols(meter, output)?;
        sort_symbols(meter, output)
    }

    pub(super) fn append_dot_candidates(
        &mut self,
        module: ModuleId,
        name: &str,
        receiver: DotReceiver<'_>,
        caller_bounds: &[TraitSet],
        output: &mut Vec<Symbol>,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let meter = self.request.control();
        let world = &self.session.checked.world;
        let found = world.ufcs_candidates_for_use_in(
            module,
            name,
            receiver.ty,
            receiver.usage,
            caller_bounds,
            meter,
        )?;
        found.use_in(meter, |found| {
            if !found.functions().is_empty() {
                for &id in found.functions() {
                    meter.work(1)?;
                    let symbol = self.function_member(id)?;
                    push_prepaid(meter, output, capacity, symbol)?;
                }
                return Ok(());
            }
            for &id in found.builtins() {
                meter.work(1)?;
                let signature = world.builtin(id);
                let ty = self.show_signature(&signature.params, &signature.return_type, world)?;
                let callable = self.builtin_facts(id)?;
                let required =
                    copy_selected_texts(meter, callable.inferred.iter().map(String::as_str))?;
                admit_aggregate_owner(meter)?;
                let symbol = Symbol {
                    name: copy_owned_text(meter, name)?,
                    kind: SymbolKind::Builtin,
                    ty: Some(ty),
                    assignable: false,
                    required,
                    callable: Some(callable),
                    declared_at: None,
                };
                push_prepaid(meter, output, capacity, symbol)?;
            }
            meter.poll()
        })
    }

    pub(in crate::api) fn append_ufcs_candidates(
        &mut self,
        module: ModuleId,
        receiver: DotReceiver<'_>,
        caller_bounds: &[TraitSet],
        output: &mut Vec<Symbol>,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let meter = self.request.control();
        let names = self.ufcs_names(module, receiver.ty)?;
        let result = (|| {
            for name in &names {
                meter.work(1)?;
                self.append_dot_candidates(
                    module,
                    name,
                    DotReceiver {
                        ty: receiver.ty,
                        usage: receiver.usage,
                    },
                    caller_bounds,
                    output,
                    capacity,
                )?;
            }
            meter.poll()
        })();
        let allocated = !names.is_empty();
        finish_collection(meter, names, allocated, result, |meter, text| {
            retire_text(meter, text)
        })
    }

    fn struct_value_ty(&self, id: StructId) -> Result<Ty, CompilerError> {
        let meter = self.meter();
        let info = self.session.checked.world.struct_info(id);
        let args = self.generic_args(info.generics)?;
        let mut fields = Vec::new();
        let mut capacity = 0;
        for (_, field) in &info.fields {
            meter.work(1)?;
            let field = instantiate_owned_ty(meter, field, &args)?;
            push_prepaid(meter, &mut fields, &mut capacity, field)?;
        }
        admit_ty_vector_owner(meter, &args)?;
        let result = Ty::Struct(id, args);
        let result = self.boxed_ty(result)?;
        admit_ty_vector_owner(meter, &fields)?;
        meter.poll()?;
        Ok(Ty::Fn(fields, result, Row::free()))
    }

    fn variant_value_ty(&self, id: EnumId, variant: u32) -> Result<Ty, CompilerError> {
        let meter = self.meter();
        let info = self.session.checked.world.enum_info(id);
        let args = self.generic_args(info.generics)?;
        meter.work(1)?;
        let Some((_, source)) = info.variants.get(variant as usize) else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let mut payload = Vec::new();
        let mut capacity = 0;
        for ty in source {
            meter.work(1)?;
            let ty = instantiate_owned_ty(meter, ty, &args)?;
            push_prepaid(meter, &mut payload, &mut capacity, ty)?;
        }
        admit_ty_vector_owner(meter, &args)?;
        let result = Ty::Enum(id, args);
        if payload.is_empty() {
            meter.poll()?;
            return Ok(result);
        }
        let result = self.boxed_ty(result)?;
        admit_ty_vector_owner(meter, &payload)?;
        meter.poll()?;
        Ok(Ty::Fn(payload, result, Row::free()))
    }

    fn declared_type(
        &self,
        module: ModuleId,
        name: &str,
    ) -> Result<Option<TypeDef>, CompilerError> {
        let meter = self.meter();
        let info = self.session.checked.world.module(module);
        meter.lookup(u64_len(meter, name.len())?)?;
        let Some(definition) = info.types.get(name).copied() else {
            return Ok(None);
        };
        meter.work(2)?;
        let owner = match definition {
            TypeDef::Struct(id) => self.session.checked.world.struct_info(id).module,
            TypeDef::Enum(id) => self.session.checked.world.enum_info(id).module,
        };
        meter.poll()?;
        Ok((owner == module).then_some(definition))
    }

    fn generic_args(&self, count: u32) -> Result<Vec<Ty>, CompilerError> {
        let meter = self.meter();
        let mut args = Vec::new();
        let mut capacity = 0;
        for index in 0..count {
            meter.work(1)?;
            admit_ty_container_owner(meter, 0)?;
            push_prepaid(meter, &mut args, &mut capacity, Ty::Var(index))?;
        }
        meter.poll()?;
        Ok(args)
    }
}

pub(in crate::api) fn sort_member_names(
    request: &CompilerRequest,
    mut output: Vec<Symbol>,
) -> Result<Vec<Symbol>, CompilerError> {
    let meter = request.control();
    let key_bytes = symbol_key_bytes(meter, &output, false)?;
    meter.sort(u64_len(meter, output.len())?, key_bytes)?;
    output.sort_by(|left, right| left.name.cmp(&right.name));
    meter.poll()?;
    Ok(output)
}

pub(in crate::api) fn finish_qualifier_members(
    request: &CompilerRequest,
    output: Vec<Symbol>,
) -> Result<Vec<Symbol>, CompilerError> {
    let meter = request.control();
    let filtered = prefer_variants(meter, output)?;
    let filtered_owned = !filtered.is_empty();
    let mut seen = HashSet::new();
    let mut seen_capacity = 0;
    let mut unique = Vec::new();
    let mut unique_capacity = 0;
    retire_collection(
        meter,
        filtered.into_iter(),
        filtered_owned,
        |meter, symbol| {
            let ty = symbol
                .ty
                .as_deref()
                .map(|value| copy_owned_text(meter, value))
                .transpose()?;
            let key = (copy_owned_text(meter, &symbol.name)?, symbol.kind, ty);
            meter.lookup(symbol_hash_bytes(meter, &symbol)?)?;
            if seen.contains(&key) {
                retire_text(meter, &key.0)?;
                if let Some(ty) = &key.2 {
                    retire_text(meter, ty)?;
                }
                retire_symbol(meter, &symbol)?;
                return Ok(());
            }
            let required = seen
                .len()
                .checked_add(1)
                .ok_or_else(|| meter.overflow_error())?;
            admit_collection_growth(meter, seen_capacity, required)?;
            meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
            reserve_set(meter, &mut seen, &mut seen_capacity, required)?;
            meter.nodes(1)?;
            meter.work(1)?;
            seen.insert(key);
            push_prepaid(meter, &mut unique, &mut unique_capacity, symbol)
        },
    )?;
    let key_bytes = symbol_key_bytes(meter, &unique, true)?;
    meter.sort(u64_len(meter, unique.len())?, key_bytes)?;
    unique.sort_by(|left, right| left.name.cmp(&right.name).then(left.ty.cmp(&right.ty)));
    retire_collection(
        meter,
        seen.iter(),
        seen_capacity != 0,
        |meter, (name, _, ty)| {
            retire_text(meter, name)?;
            if let Some(ty) = ty {
                retire_text(meter, ty)?;
            }
            Ok(())
        },
    )?;
    drop(seen);
    Ok(unique)
}

pub(in crate::api) fn finish_members(
    request: &CompilerRequest,
    output: Vec<Symbol>,
) -> Result<Vec<Symbol>, CompilerError> {
    let meter = request.control();
    let filtered = prefer_variants(meter, output)?;
    let filtered_owned = !filtered.is_empty();
    let mut seen = HashSet::new();
    let mut seen_capacity = 0;
    let mut unique = Vec::new();
    let mut unique_capacity = 0;
    retire_collection(
        meter,
        filtered.into_iter(),
        filtered_owned,
        |meter, symbol| {
            let declared_at = match symbol.declared_at.as_ref() {
                Some(location) => Some((
                    copy_owned_text(meter, &location.file)?,
                    location.span.start,
                    location.span.end,
                )),
                None => None,
            };
            let effects = copy_selected_texts(meter, symbol.required.iter().map(String::as_str))?;
            let ty = symbol
                .ty
                .as_deref()
                .map(|value| copy_owned_text(meter, value))
                .transpose()?;
            let key = (
                copy_owned_text(meter, &symbol.name)?,
                symbol.kind,
                ty,
                effects,
                declared_at,
            );
            meter.lookup(symbol_hash_bytes(meter, &symbol)?)?;
            if seen.contains(&key) {
                retire_member_key(meter, &key)?;
                retire_symbol(meter, &symbol)?;
                return Ok(());
            }
            let required = seen
                .len()
                .checked_add(1)
                .ok_or_else(|| meter.overflow_error())?;
            admit_collection_growth(meter, seen_capacity, required)?;
            meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
            reserve_set(meter, &mut seen, &mut seen_capacity, required)?;
            meter.nodes(1)?;
            meter.work(1)?;
            seen.insert(key);
            push_prepaid(meter, &mut unique, &mut unique_capacity, symbol)
        },
    )?;
    let key_bytes = symbol_key_bytes(meter, &unique, true)?;
    meter.sort(u64_len(meter, unique.len())?, key_bytes)?;
    unique.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.ty.cmp(&right.ty))
    });
    retire_collection(meter, seen.iter(), seen_capacity != 0, |meter, key| {
        retire_member_key(meter, key)
    })?;
    drop(seen);
    Ok(unique)
}

fn retire_member_key(budget: &dyn Budget, key: &MemberKey) -> Result<(), CompilerError> {
    retire_text(budget, &key.0)?;
    if let Some(ty) = &key.2 {
        retire_text(budget, ty)?;
    }
    retire_text_collection(budget, &key.3)?;
    if let Some((file, _, _)) = &key.4 {
        retire_text(budget, file)?;
    }
    budget.poll()
}
