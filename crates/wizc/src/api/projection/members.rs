use std::cmp::Reverse;
use std::collections::HashSet;
use std::hash::Hash;

use crate::api::member_access::{MapPlaceProjection, MemberQualifier};
use crate::api::retirement::retire_symbol;
use crate::api::retirement::retire_text_collection;
use crate::api::{Symbol, SymbolKind, module_id};
use crate::ast;
use crate::check::types::{InterfaceId, Row, Ty};
use crate::check::world::{ReceiverUse, RequirementNames, TypeDef, ValueDef};
use crate::check::{IndexKind, index_projection_in};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    AGGREGATE_RETIREMENT_WORK, COLLECTION_ELEMENT_RETIREMENT_WORK, admit_aggregate_owner,
    admit_collection_growth, copy_prepaid_text, finish_collection, next_len, push_admitting_shell,
    reserve_set, retire_collection, retire_text, text_eq, u64_len,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use wizir::ids::ExprId;
use wizir::ids::{EnumId, FnId, ModuleId, StructId};

use super::symbols::VariantMatch;
use super::symbols::{
    dedup_symbols, prefer_variants, sort_symbols, symbol_hash_bytes, symbol_key_bytes,
};
use super::texts::{copy_selected_texts, insert_text};
use super::{
    DotReceiver, Projection, admit_ty_container_owner, admit_ty_vector_owner, copy_owned_ty,
    finish_scalar_buffer, instantiate_owned_ty, pop_slot, push_slot, retire_scalar_collection,
    retire_ty,
};

type QualifierKey = (String, SymbolKind, Option<String>);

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
        let module = &self.view.modules[index].lowered.module;
        let mut found = Vec::new();
        let mut capacity = 0;
        for (item, expr) in module.written_exprs().iter().enumerate() {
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
        found.sort_by_key(|(id, width)| (*width, Reverse(id.0)));
        let mut output = Vec::new();
        let mut output_capacity = 0;
        for (id, _) in &found {
            // The closure a `spawn` wraps its body in is nobody's expression.
            let wrapped = output.last().is_some_and(
                |last| matches!(module.expr(*last).kind, ast::ExprKind::Spawn(body) if body == *id),
            );
            if !wrapped {
                push_slot(meter, &mut output, &mut output_capacity, *id)?;
            }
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
                    self.view.modules[index]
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
        let module = &self.view.modules[index].lowered.module;
        let tables = &self.view.checked.module_tables[index];
        let Some((ty, derived)) = self.place_projection_type(index, expr)? else {
            return Ok(None);
        };
        if !derived {
            retire_ty(meter, &ty)?;
            return Ok(None);
        }
        let mutable = self.view.mutable_place(self, index, expr)?;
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
        expression: ExprId,
    ) -> Result<Option<(Ty, bool)>, CompilerError> {
        let meter = self.meter();
        let module = &self.view.modules[index].lowered.module;
        let tables = &self.view.checked.module_tables[index];
        let mut projections = Vec::new();
        let mut capacity = 0;
        let result = (|| {
            let Some(mut ty) =
                self.place_root_type(index, expression, &mut projections, &mut capacity)?
            else {
                return Ok(None);
            };
            let mut derived = false;
            while let Some(expression) = pop_slot(meter, &mut projections)? {
                meter.work(1)?;
                let next = match &module.expr(expression).kind {
                    ast::ExprKind::Field { name, .. } => {
                        let Some(next) = self.field_projection_type(&ty, &name.text)? else {
                            retire_ty(meter, &ty)?;
                            return Ok(None);
                        };
                        next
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
        push_admitting_shell(meter, &mut arguments, &mut capacity, ty)?;
        admit_ty_vector_owner(meter, &arguments)?;
        meter.poll()?;
        Ok(Ty::Enum(self.view.checked.world.option, arguments))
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
        let info = self.view.checked.world.struct_info(*id);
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
                name: copy_prepaid_text(meter, name)?,
                kind: SymbolKind::Binding,
                ty: Some(shown),
                assignable: false,
                required: Vec::new(),
                callable,
                declared_at: None,
            };
            push_admitting_shell(meter, output, capacity, symbol)?;
        }
        meter.poll()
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
            let caller = self.fn_at(index, offset)?;
            for ty in &types {
                meter.work(1)?;
                self.append_ufcs_candidates(
                    module_id(index),
                    DotReceiver {
                        ty,
                        usage: ReceiverUse::Read,
                    },
                    caller,
                    output,
                    capacity,
                )?;
            }
            Ok(true)
        })();
        let allocated = !types.is_empty();
        finish_collection(meter, types, allocated, result, retire_ty)
    }

    pub(in crate::api) fn module_members(
        &mut self,
        target: ModuleId,
        types_only: bool,
    ) -> Result<Vec<Symbol>, CompilerError> {
        let meter = self.request.control();
        let world = &self.view.checked.world;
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
                push_admitting_shell(meter, &mut output, &mut capacity, symbol)?;
            }
        }
        if !types_only {
            for (name, definition) in &module.values {
                meter.work(1)?;
                if crate::check::world::is_anonymous(name) {
                    continue;
                }
                if let Some(symbol) = self.public_value_symbol(name, definition)? {
                    push_admitting_shell(meter, &mut output, &mut capacity, symbol)?;
                }
            }
        }
        let output = dedup_symbols(meter, output)?;
        sort_symbols(meter, output)
    }

    pub(in crate::api) fn append_ufcs_candidates(
        &mut self,
        module: ModuleId,
        receiver: DotReceiver<'_>,
        caller: Option<FnId>,
        output: &mut Vec<Symbol>,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let meter = self.request.control();
        let names = self.ufcs_names(module, receiver.ty, caller)?;
        let result = (|| {
            for name in &names {
                meter.work(1)?;
                self.append_dot_candidates(module, name, receiver, caller, output, capacity)?;
            }
            meter.poll()
        })();
        let allocated = !names.is_empty();
        finish_collection(meter, names, allocated, result, |budget, text| {
            retire_text(budget, text)
        })
    }

    fn place_root_type(
        &self,
        index: usize,
        mut expression: ExprId,
        projections: &mut Vec<ExprId>,
        capacity: &mut u64,
    ) -> Result<Option<Ty>, CompilerError> {
        let meter = self.meter();
        let module = &self.view.modules[index].lowered.module;
        let tables = &self.view.checked.module_tables[index];
        loop {
            meter.work(1)?;
            match &module.expr(expression).kind {
                ast::ExprKind::Name(name) => {
                    let at = module.expr(expression).span.start;
                    meter.lookup(4)?;
                    if let Some(ty) = tables.expr_tys.get(&expression) {
                        return copy_owned_ty(meter, ty).map(Some);
                    }
                    let Some(binding) = self.view.binding_at(self, index, name, at)? else {
                        return Ok(None);
                    };
                    return copy_owned_ty(meter, &binding.ty).map(Some);
                }
                ast::ExprKind::Field {
                    base,
                    optional: false,
                    ..
                }
                | ast::ExprKind::Index { base, .. } => {
                    push_slot(meter, projections, capacity, expression)?;
                    expression = *base;
                }
                _ => {
                    meter.lookup(4)?;
                    let Some(ty) = tables.expr_tys.get(&expression) else {
                        return Ok(None);
                    };
                    return copy_owned_ty(meter, ty).map(Some);
                }
            }
        }
    }

    fn field_projection_type(&self, ty: &Ty, name: &str) -> Result<Option<Ty>, CompilerError> {
        let meter = self.meter();
        let Ty::Struct(id, args) = ty else {
            return Ok(None);
        };
        for (field, field_ty) in &self.view.checked.world.struct_info(*id).fields {
            meter.work(1)?;
            if text_eq(meter, field, name)? {
                return instantiate_owned_ty(meter, field_ty, args).map(Some);
            }
        }
        Ok(None)
    }

    fn qualifier_value_types(
        &self,
        index: usize,
        qualifier: &MemberQualifier,
    ) -> Result<Vec<Ty>, CompilerError> {
        let meter = self.meter();
        let world = &self.view.checked.world;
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
                        push_admitting_shell(meter, &mut output, &mut capacity, ty)?;
                    }
                }
                if let VariantMatch::One(id, variant) = variant {
                    let info = world.enum_info(id);
                    if info.module == current || info.public && !info.opaque {
                        let ty = self.variant_value_ty(id, variant)?;
                        push_admitting_shell(meter, &mut output, &mut capacity, ty)?;
                    }
                }
            }
            Some((alias, alias_at)) => {
                let module = world.module(current);
                meter.lookup(u64_len(meter, alias.len())?)?;
                if self.visible_binding(index, alias, *alias_at)?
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
                    push_admitting_shell(meter, &mut output, &mut capacity, ty)?;
                }
            }
        }
        meter.poll()?;
        Ok(output)
    }

    fn declared_type(
        &self,
        module: ModuleId,
        name: &str,
    ) -> Result<Option<TypeDef>, CompilerError> {
        let meter = self.meter();
        let info = self.view.checked.world.module(module);
        meter.lookup(u64_len(meter, name.len())?)?;
        let Some(definition) = info.types.get(name).copied() else {
            return Ok(None);
        };
        meter.work(2)?;
        let owner = match definition {
            TypeDef::Struct(id) => self.view.checked.world.struct_info(id).module,
            TypeDef::Enum(id) => self.view.checked.world.enum_info(id).module,
        };
        meter.poll()?;
        Ok((owner == module).then_some(definition))
    }

    fn public_value_symbol(
        &mut self,
        name: &str,
        definition: &ValueDef,
    ) -> Result<Option<Symbol>, CompilerError> {
        let world = &self.view.checked.world;
        match definition {
            ValueDef::Fns(functions) => self.public_function_symbol(functions),
            ValueDef::Const(id) if world.const_info(*id).public => {
                self.value_symbol(name, definition).map(Some)
            }
            ValueDef::Variant(id, _)
                if {
                    let info = world.enum_info(*id);
                    info.public && !info.opaque
                } =>
            {
                self.value_symbol(name, definition).map(Some)
            }
            ValueDef::Builtins(_) => self.value_symbol(name, definition).map(Some),
            ValueDef::Const(_) | ValueDef::Variant(_, _) => Ok(None),
        }
    }

    fn ufcs_names(
        &self,
        module: ModuleId,
        receiver: &Ty,
        caller: Option<FnId>,
    ) -> Result<Vec<String>, CompilerError> {
        let meter = self.meter();
        let world = &self.view.checked.world;
        let mut names = HashSet::new();
        let mut names_capacity = 0;
        let offers_builtin = |definition: &ValueDef| match definition {
            ValueDef::Builtins(functions) => functions
                .iter()
                .any(|id| !world.builtin(*id).written.wrapper_only),
            _ => false,
        };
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
                let mut visible = offers_builtin(definition);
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
            if offers_builtin(definition) {
                insert_text(meter, &mut names, &mut names_capacity, name)?;
            }
        }
        for (interface, requirement) in self.bound_requirements(module, receiver, caller)? {
            let name = &world.interface_info(interface).requirements[requirement].name;
            insert_text(meter, &mut names, &mut names_capacity, name)?;
        }
        let mut output = Vec::new();
        let mut capacity = 0;
        let mut key_bytes = 0u64;
        retire_collection(
            meter,
            names.into_iter(),
            names_capacity != 0,
            |budget, name| {
                budget.work(1)?;
                key_bytes = key_bytes
                    .checked_add(u64_len(budget, name.len())?)
                    .ok_or_else(|| budget.overflow_error())?;
                push_admitting_shell(budget, &mut output, &mut capacity, name)
            },
        )?;
        meter.sort(u64_len(meter, output.len())?, key_bytes)?;
        output.sort();
        meter.poll()?;
        Ok(output)
    }

    fn append_dot_candidates(
        &mut self,
        module: ModuleId,
        name: &str,
        receiver: DotReceiver<'_>,
        caller: Option<FnId>,
        output: &mut Vec<Symbol>,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let meter = self.request.control();
        let world = &self.view.checked.world;
        let mut required = false;
        for (interface, requirement) in self.bound_requirements(module, receiver.ty, caller)? {
            meter.work(1)?;
            let info = &world.interface_info(interface).requirements[requirement];
            if text_eq(meter, &info.name, name)? && receiver.usage.accepts(info.params[0].inout) {
                required = true;
                let symbol = self.requirement_member(interface, requirement)?;
                push_admitting_shell(meter, output, capacity, symbol)?;
            }
        }
        if required {
            return Ok(());
        }
        let caller_bounds = caller.map_or(&[][..], |id| world.fn_info(id).bounds.as_slice());
        let found = world.ufcs_candidates_for_use_in(
            meter,
            module,
            name,
            receiver.ty,
            receiver.usage,
            caller_bounds,
        )?;
        found.use_in(meter, |found| {
            if !found.functions().is_empty() {
                for &id in found.functions() {
                    meter.work(1)?;
                    let symbol = self.function_member(id)?;
                    push_admitting_shell(meter, output, capacity, symbol)?;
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
                    name: copy_prepaid_text(meter, name)?,
                    kind: SymbolKind::Builtin,
                    ty: Some(ty),
                    assignable: false,
                    required,
                    callable: Some(callable),
                    declared_at: None,
                };
                push_admitting_shell(meter, output, capacity, symbol)?;
            }
            meter.poll()
        })
    }

    /// What the caller's bounds let a value of one of its type parameters answer.
    fn bound_requirements(
        &self,
        module: ModuleId,
        receiver: &Ty,
        caller: Option<FnId>,
    ) -> Result<Vec<(InterfaceId, usize)>, CompilerError> {
        let meter = self.meter();
        let world = &self.view.checked.world;
        let mut found = Vec::new();
        let mut capacity = 0;
        if let (Ty::Param(param), Some(caller)) = (receiver, caller) {
            for witness in &world.fn_info(caller).witnesses {
                meter.work(1)?;
                if witness.param != *param
                    || !world.requirements_callable_in(witness.interface, module)
                {
                    continue;
                }
                let info = world.interface_info(witness.interface);
                for (index, requirement) in info.requirements.iter().enumerate() {
                    meter.work(1)?;
                    let receives = requirement
                        .params
                        .first()
                        .is_some_and(|first| first.ty == Ty::Param(info.generics));
                    if receives {
                        push_slot(meter, &mut found, &mut capacity, (witness.interface, index))?;
                    }
                }
            }
        }
        retire_scalar_collection(meter, &found)?;
        Ok(found)
    }

    fn requirement_member(
        &mut self,
        interface: InterfaceId,
        requirement: usize,
    ) -> Result<Symbol, CompilerError> {
        let meter = self.request.control();
        let world = &self.view.checked.world;
        let info = world.interface_info(interface);
        let requirement = &info.requirements[requirement];
        let names = RequirementNames {
            world,
            interface: info,
        };
        let ty = self.show_signature(
            requirement.params.iter().map(|parameter| &parameter.ty),
            &requirement.return_type,
            &names,
        )?;
        let callable = self.requirement_facts(requirement)?;
        let required = self.render_effects(&requirement.declared_effects)?;
        admit_aggregate_owner(meter)?;
        Ok(Symbol {
            name: copy_prepaid_text(meter, &requirement.name)?,
            kind: SymbolKind::Function,
            ty: Some(ty),
            assignable: false,
            required,
            callable: Some(callable),
            declared_at: self.openable(info.module, requirement.name_span)?,
        })
    }

    fn struct_value_ty(&self, id: StructId) -> Result<Ty, CompilerError> {
        let meter = self.meter();
        let info = self.view.checked.world.struct_info(id);
        let args = self.generic_args(info.generics)?;
        let mut fields = Vec::new();
        let mut capacity = 0;
        for (_, field) in &info.fields {
            meter.work(1)?;
            let field = instantiate_owned_ty(meter, field, &args)?;
            push_admitting_shell(meter, &mut fields, &mut capacity, field)?;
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
        let info = self.view.checked.world.enum_info(id);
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
            push_admitting_shell(meter, &mut payload, &mut capacity, ty)?;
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

    fn public_function_symbol(
        &mut self,
        functions: &[FnId],
    ) -> Result<Option<Symbol>, CompilerError> {
        let meter = self.request.control();
        let world = &self.view.checked.world;
        let mut visible = None;
        for id in functions {
            meter.work(1)?;
            if world.fn_info(*id).public {
                visible = Some(*id);
                break;
            }
        }
        let Some(id) = visible else {
            return Ok(None);
        };
        let mut symbol = self.function_member(id)?;
        if functions.len() != 1 {
            let facts = symbol
                .callable
                .take()
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
            crate::api::retirement::retire_callable(meter, &facts)?;
            symbol.callable = Some(self.empty_callable(true, None)?);
        }
        Ok(Some(symbol))
    }

    fn generic_args(&self, count: u32) -> Result<Vec<Ty>, CompilerError> {
        let meter = self.meter();
        let mut args = Vec::new();
        let mut capacity = 0;
        for index in 0..count {
            meter.work(1)?;
            admit_ty_container_owner(meter, 0)?;
            push_admitting_shell(meter, &mut args, &mut capacity, Ty::Var(index))?;
        }
        meter.poll()?;
        Ok(args)
    }

    fn boxed_ty(&self, value: Ty) -> Result<Box<Ty>, CompilerError> {
        let meter = self.meter();
        meter.work(AGGREGATE_RETIREMENT_WORK)?;
        meter.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        crate::compiler_control::allocation::prepare_box(meter).map(|slot| slot.write(value))
    }
}

impl Projection<'_, '_> {
    pub(super) fn function_ty<'params>(
        &self,
        params: impl IntoIterator<Item = &'params Ty>,
        return_type: &Ty,
        row: Row,
    ) -> Result<Ty, CompilerError> {
        let meter = self.meter();
        let mut copied = Vec::new();
        let mut capacity = 0;
        for parameter in params {
            meter.work(1)?;
            let parameter = copy_owned_ty(meter, parameter)?;
            push_admitting_shell(meter, &mut copied, &mut capacity, parameter)?;
        }
        let return_type = copy_owned_ty(meter, return_type)?;
        let return_type = self.boxed_ty(return_type)?;
        admit_ty_vector_owner(meter, &copied)?;
        meter.poll()?;
        Ok(Ty::Fn(copied, return_type, row))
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
    unique_members(request, output, qualifier_key, retire_qualifier_key)
}

pub(in crate::api) fn finish_members(
    request: &CompilerRequest,
    output: Vec<Symbol>,
) -> Result<Vec<Symbol>, CompilerError> {
    unique_members(request, output, member_key, retire_member_key)
}

fn unique_members<K: Eq + Hash>(
    request: &CompilerRequest,
    output: Vec<Symbol>,
    key_of: impl Fn(&dyn Budget, &Symbol) -> Result<K, CompilerError>,
    retire_key: impl Fn(&dyn Budget, &K) -> Result<(), CompilerError>,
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
        |budget, symbol| {
            let key = key_of(budget, &symbol)?;
            budget.lookup(symbol_hash_bytes(budget, &symbol)?)?;
            if seen.contains(&key) {
                retire_key(budget, &key)?;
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
            push_admitting_shell(budget, &mut unique, &mut unique_capacity, symbol)
        },
    )?;
    let key_bytes = symbol_key_bytes(meter, &unique, true)?;
    meter.sort(u64_len(meter, unique.len())?, key_bytes)?;
    unique.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.ty.cmp(&right.ty))
    });
    retire_collection(meter, seen.iter(), seen_capacity != 0, |budget, key| {
        retire_key(budget, key)
    })?;
    drop(seen);
    Ok(unique)
}

fn qualifier_key(budget: &dyn Budget, symbol: &Symbol) -> Result<QualifierKey, CompilerError> {
    let ty = symbol
        .ty
        .as_deref()
        .map(|value| copy_prepaid_text(budget, value))
        .transpose()?;
    Ok((copy_prepaid_text(budget, &symbol.name)?, symbol.kind, ty))
}

fn retire_qualifier_key(budget: &dyn Budget, key: &QualifierKey) -> Result<(), CompilerError> {
    retire_text(budget, &key.0)?;
    if let Some(ty) = &key.2 {
        retire_text(budget, ty)?;
    }
    Ok(())
}

fn member_key(budget: &dyn Budget, symbol: &Symbol) -> Result<MemberKey, CompilerError> {
    let declared_at = match symbol.declared_at.as_ref() {
        Some(location) => Some((
            copy_prepaid_text(budget, &location.file)?,
            location.span.start,
            location.span.end,
        )),
        None => None,
    };
    let effects = copy_selected_texts(budget, symbol.required.iter().map(String::as_str))?;
    let ty = symbol
        .ty
        .as_deref()
        .map(|value| copy_prepaid_text(budget, value))
        .transpose()?;
    Ok((
        copy_prepaid_text(budget, &symbol.name)?,
        symbol.kind,
        ty,
        effects,
        declared_at,
    ))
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
