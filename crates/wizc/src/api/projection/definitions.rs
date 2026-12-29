use std::collections::HashSet;

use crate::api::retirement::charge_collection_retirement_walk;
use crate::api::{Definition, Location, module_id};
use crate::ast;
use crate::check::types::Ty;
use crate::check::world::{TypeDef, ValueDef};
use crate::check::{CallTarget, NameRes, PatRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    COLLECTION_ELEMENT_RETIREMENT_WORK, admit_aggregate_owner, admit_collection_growth,
    append_prepaid_text, copy_prepaid_text, format_prepaid_text, next_len, push_admitting_shell,
    reserve_set, text_eq, u64_len,
};
use wizir::ids::{FnId, ModuleId, StructId};
use wizir::span::Span;

use super::texts::append_and_retire_text;
use super::{
    Projection, pop_slot, push_slot, retire_empty_collection, retire_scalar_collection, retire_ty,
};

impl<'session> Projection<'session, '_> {
    pub(super) fn openable(
        &mut self,
        module: ModuleId,
        span: Span,
    ) -> Result<Option<Location>, CompilerError> {
        let Some(index) = self.view.index_of_module(module) else {
            return Ok(None);
        };
        self.request.control().work(1)?;
        if self.view.modules[index].is_standard() {
            return Ok(None);
        }
        self.locate(index, span).map(Some)
    }

    pub(super) fn field_location(
        &mut self,
        id: StructId,
        field: u32,
    ) -> Result<Option<Location>, CompilerError> {
        let meter = self.request.control();
        let info = self.view.checked.world.struct_info(id);
        let Some(index) = self.view.index_of_module(info.module) else {
            return Ok(None);
        };
        let Some((name, _)) = info.fields.get(field as usize) else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let module = &self.view.modules[index].lowered.module;
        for item in &module.items {
            meter.work(1)?;
            let ast::Item::Struct(definition) = item else {
                continue;
            };
            if !text_eq(meter, &definition.name.text, &info.name)? {
                continue;
            }
            for declared in &definition.fields {
                if text_eq(meter, &declared.name.text, name)? {
                    return self.openable(info.module, declared.name.span);
                }
            }
            return Err(meter.stop_error(CompilerError::Invalidated));
        }
        meter.poll()?;
        Ok(None)
    }

    /// The members a definition shows between braces, and the types they name.
    fn type_members(&mut self, id: TypeDef) -> Result<(String, Vec<TypeDef>), CompilerError> {
        let meter = self.request.control();
        let world = &self.view.checked.world;
        let mut signature = String::new();
        let mut nested = Vec::new();
        let mut nested_capacity = 0;
        let mut capacity = 0;
        append_prepaid_text(meter, &mut signature, &mut capacity, "{\n")?;
        match id {
            TypeDef::Struct(id) => {
                let info = world.struct_info(id);
                for (name, ty) in &info.fields {
                    meter.work(1)?;
                    append_prepaid_text(meter, &mut signature, &mut capacity, "    ")?;
                    append_prepaid_text(meter, &mut signature, &mut capacity, name)?;
                    append_prepaid_text(meter, &mut signature, &mut capacity, ": ")?;
                    let shown = self.show_with_params(ty, &info.generic_names)?;
                    append_and_retire_text(meter, &mut signature, &mut capacity, shown)?;
                    append_prepaid_text(meter, &mut signature, &mut capacity, "\n")?;
                    self.push_referenced_types(ty, &mut nested, &mut nested_capacity)?;
                }
            }
            TypeDef::Enum(id) => {
                let info = world.enum_info(id);
                for (name, payload) in &info.variants {
                    meter.work(1)?;
                    append_prepaid_text(meter, &mut signature, &mut capacity, "    ")?;
                    append_prepaid_text(meter, &mut signature, &mut capacity, name)?;
                    for (index, ty) in payload.iter().enumerate() {
                        let before = if index == 0 { "(" } else { ", " };
                        append_prepaid_text(meter, &mut signature, &mut capacity, before)?;
                        let shown = self.show_with_params(ty, &info.generic_names)?;
                        append_and_retire_text(meter, &mut signature, &mut capacity, shown)?;
                        self.push_referenced_types(ty, &mut nested, &mut nested_capacity)?;
                    }
                    let after = if payload.is_empty() { "\n" } else { ")\n" };
                    append_prepaid_text(meter, &mut signature, &mut capacity, after)?;
                }
            }
        }
        append_prepaid_text(meter, &mut signature, &mut capacity, "}")?;
        Ok((signature, nested))
    }

    pub(super) fn push_type_definitions(
        &mut self,
        observer: ModuleId,
        root: TypeDef,
        output: &mut Vec<Definition>,
        output_capacity: &mut u64,
        seen: &mut HashSet<TypeDef>,
        seen_capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let meter = self.request.control();
        let mut pending = Vec::new();
        let mut pending_capacity = 0;
        push_slot(meter, &mut pending, &mut pending_capacity, root)?;
        while let Some(id) = pop_slot(meter, &mut pending)? {
            meter.work(1)?;
            meter.lookup(4)?;
            if seen.contains(&id) {
                continue;
            }
            let required = next_len(meter, seen.len())?;
            admit_collection_growth(meter, *seen_capacity, required)?;
            meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
            reserve_set(meter, seen, seen_capacity, required)?;
            meter.nodes(1)?;
            meter.work(1)?;
            seen.insert(id);
            let world = &self.view.checked.world;
            let (module, name, name_span, docs, public, opaque) = match id {
                TypeDef::Struct(id) => {
                    let info = world.struct_info(id);
                    (
                        info.module,
                        &info.name,
                        info.name_span,
                        &info.docs,
                        info.public,
                        info.opaque,
                    )
                }
                TypeDef::Enum(id) => {
                    let info = world.enum_info(id);
                    (
                        info.module,
                        &info.name,
                        info.name_span,
                        &info.docs,
                        info.public,
                        info.opaque,
                    )
                }
            };
            if module != observer && !public {
                continue;
            }
            let kind = match id {
                TypeDef::Struct(id) if world.struct_info(id).resource => "resource",
                TypeDef::Struct(_) => "struct",
                TypeDef::Enum(_) => "enum",
            };
            let what = format_prepaid_text(
                meter,
                format_args!("{}{kind} {name}", if opaque { "opaque " } else { "" }),
            )?;
            let (signature, nested) = if module == observer || !opaque {
                self.type_members(id)?
            } else {
                (String::new(), Vec::new())
            };
            let docs = copy_prepaid_text(meter, docs)?;
            let at = self.openable(module, name_span)?;
            admit_aggregate_owner(meter)?;
            push_admitting_shell(
                meter,
                output,
                output_capacity,
                Definition {
                    what,
                    signature,
                    docs,
                    at,
                },
            )?;
            for nested in nested.iter().rev() {
                push_slot(meter, &mut pending, &mut pending_capacity, *nested)?;
            }
            retire_scalar_collection(meter, &nested)?;
        }
        retire_empty_collection(meter, pending_capacity)?;
        meter.poll()
    }

    pub(super) fn definition_at(
        &mut self,
        index: usize,
        offset: u32,
    ) -> Result<Option<Location>, CompilerError> {
        let meter = self.request.control();
        if let Some((id, field, ty)) = self.callable_field_at(index, offset)? {
            let location = self.field_location(id, field)?;
            retire_ty(meter, &ty)?;
            return Ok(location);
        }
        if let Some(target) = self.callee_at(index, offset)?
            && let Some(location) = self.target_location(target)?
        {
            return Ok(Some(location));
        }
        let tables = &self.view.checked.module_tables[index];
        if let Some(expression) = self.expr_at(index, offset)? {
            meter.lookup(4)?;
            if let Some(marked) = tables.marked_names.get(&expression) {
                return self.locate(index, marked.declaration).map(Some);
            }
        }
        if let Some(pattern) = self.pat_at(index, offset)? {
            meter.lookup(4)?;
            let (module, span) = match tables.pattern_resolutions.get(&pattern) {
                Some(PatRes::Variant { enumeration, .. }) => {
                    let info = self.view.checked.world.enum_info(*enumeration);
                    (info.module, info.name_span)
                }
                Some(PatRes::Struct { id, .. }) => {
                    let info = self.view.checked.world.struct_info(*id);
                    (info.module, info.name_span)
                }
                _ => return Ok(None),
            };
            return self.openable(module, span);
        }
        let Some(expression) = self.expr_at(index, offset)? else {
            return Ok(None);
        };
        meter.lookup(4)?;
        let Some(resolution) = tables.name_resolutions.get(&expression) else {
            return Ok(None);
        };
        let result = match resolution {
            NameRes::Local(_) | NameRes::Capture(_) => {
                let expression = self.view.modules[index].lowered.module.expr(expression);
                let ast::ExprKind::Name(name) = &expression.kind else {
                    return Ok(None);
                };
                match self
                    .view
                    .binding_at(self, index, name, expression.span.start)?
                {
                    Some(binding) => Some(self.locate(index, binding.declaration)?),
                    None => None,
                }
            }
            NameRes::Fn(id) => {
                let info = self.view.checked.world.fn_info(*id);
                self.openable(info.module, info.name_span)?
            }
            NameRes::Const(id) => {
                let info = self.view.checked.world.const_info(*id);
                self.openable(info.module, info.name_span)?
            }
            NameRes::StructCtor(id) => {
                let info = self.view.checked.world.struct_info(*id);
                self.openable(info.module, info.name_span)?
            }
            NameRes::Variant(id, _) => {
                let info = self.view.checked.world.enum_info(*id);
                self.openable(info.module, info.name_span)?
            }
            NameRes::Builtin(_) => None,
        };
        meter.poll()?;
        Ok(result)
    }

    fn push_referenced_types(
        &self,
        ty: &Ty,
        output: &mut Vec<TypeDef>,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let meter = self.meter();
        let referenced = self.referenced_types(ty)?;
        for id in &referenced {
            push_slot(meter, output, capacity, *id)?;
        }
        retire_scalar_collection(meter, &referenced)
    }

    pub(super) fn referenced_types(&self, ty: &Ty) -> Result<Vec<TypeDef>, CompilerError> {
        let meter = self.meter();
        let mut output = Vec::new();
        let mut output_capacity = 0;
        let mut pending = Vec::new();
        let mut pending_capacity = 0;
        let mut seen = HashSet::new();
        let mut seen_capacity = 0;
        push_slot(meter, &mut pending, &mut pending_capacity, ty)?;
        while let Some(ty) = pop_slot(meter, &mut pending)? {
            meter.work(1)?;
            match ty {
                Ty::Struct(_, args) | Ty::Enum(_, args) => {
                    let id = match ty {
                        Ty::Struct(id, _) => TypeDef::Struct(*id),
                        Ty::Enum(id, _) => TypeDef::Enum(*id),
                        _ => unreachable!("matched above"),
                    };
                    meter.lookup(4)?;
                    if !seen.contains(&id) {
                        let required = next_len(meter, seen.len())?;
                        admit_collection_growth(meter, seen_capacity, required)?;
                        meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
                        reserve_set(meter, &mut seen, &mut seen_capacity, required)?;
                        meter.nodes(1)?;
                        meter.work(1)?;
                        seen.insert(id);
                        push_slot(meter, &mut output, &mut output_capacity, id)?;
                    }
                    for argument in args.iter().rev() {
                        push_slot(meter, &mut pending, &mut pending_capacity, argument)?;
                    }
                }
                Ty::List(inner)
                | Ty::Set(inner)
                | Ty::Deque(inner)
                | Ty::Heap(inner)
                | Ty::Task(inner)
                | Ty::Chan(inner) => {
                    push_slot(meter, &mut pending, &mut pending_capacity, inner.as_ref())?;
                }
                Ty::Map(key, value) => {
                    push_slot(meter, &mut pending, &mut pending_capacity, value.as_ref())?;
                    push_slot(meter, &mut pending, &mut pending_capacity, key.as_ref())?;
                }
                Ty::Tuple(items) => {
                    for item in items.iter().rev() {
                        push_slot(meter, &mut pending, &mut pending_capacity, item)?;
                    }
                }
                Ty::Fn(params, return_type, _) => {
                    push_slot(
                        meter,
                        &mut pending,
                        &mut pending_capacity,
                        return_type.as_ref(),
                    )?;
                    for parameter in params.iter().rev() {
                        push_slot(meter, &mut pending, &mut pending_capacity, parameter)?;
                    }
                }
                Ty::Error
                | Ty::Never
                | Ty::Int
                | Ty::Float
                | Ty::Fixed(_)
                | Ty::Raw(_)
                | Ty::Bool
                | Ty::Str
                | Ty::Bytes
                | Ty::Param(_)
                | Ty::Var(_) => {}
            }
        }
        retire_empty_collection(meter, pending_capacity)?;
        charge_collection_retirement_walk(meter, seen_capacity, seen.len())?;
        meter.poll()?;
        Ok(output)
    }

    pub(super) fn fn_definition(&mut self, id: FnId) -> Result<Definition, CompilerError> {
        let meter = self.request.control();
        let info = self.view.checked.world.fn_info(id);
        let what = format_prepaid_text(meter, format_args!("fn {}", info.name))?;
        let signature = self.show_fn_signature(info)?;
        let docs = copy_prepaid_text(meter, &info.docs)?;
        let at = self.openable(info.module, info.name_span)?;
        admit_aggregate_owner(meter)?;
        Ok(Definition {
            what,
            signature,
            docs,
            at,
        })
    }

    pub(super) fn visible_value(
        &self,
        index: usize,
        name: &str,
    ) -> Result<Option<&'session ValueDef>, CompilerError> {
        let meter = self.meter();
        let world = &self.view.checked.world;
        meter.lookup(u64_len(meter, name.len())?)?;
        if let Some(definition) = world.module(module_id(index)).values.get(name) {
            return Ok(Some(definition));
        }
        meter.lookup(u64_len(meter, name.len())?)?;
        Ok(world.prelude_values.get(name))
    }

    pub(super) fn named_definition(
        &mut self,
        index: usize,
        name: &str,
    ) -> Result<Option<Definition>, CompilerError> {
        let meter = self.request.control();
        let Some(definition) = self.visible_value(index, name)? else {
            return Ok(None);
        };
        meter.work(1)?;
        let Some(id) = definition
            .sole_fn()
            .or_else(|| definition.fns().first().copied())
        else {
            return Ok(None);
        };
        self.fn_definition(id).map(Some)
    }

    fn target_location(&mut self, target: CallTarget) -> Result<Option<Location>, CompilerError> {
        let world = &self.view.checked.world;
        let (module, span) = match target {
            CallTarget::Fn(id) => {
                let info = world.fn_info(id);
                (info.module, info.name_span)
            }
            CallTarget::StructCtor(id) | CallTarget::StructUpdate(id) => {
                let info = world.struct_info(id);
                (info.module, info.name_span)
            }
            CallTarget::Variant(id, _) => {
                let info = world.enum_info(id);
                (info.module, info.name_span)
            }
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => {
                let info = world.interface_info(interface);
                (
                    info.module,
                    info.requirements[requirement as usize].name_span,
                )
            }
            CallTarget::Builtin(_) | CallTarget::Value => return Ok(None),
        };
        self.openable(module, span)
    }
}
