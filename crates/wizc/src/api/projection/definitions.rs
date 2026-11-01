use std::collections::HashSet;

use crate::api::positions::{Columns, Index};
use crate::api::retirement::retire_definition;
use crate::api::{Definition, HoleContext, Location, module_id};
use crate::ast;
use crate::check::types::{FnId, ModuleId, StructId, Ty, WithParams};
use crate::check::{CallTarget, NameRes, PatRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{
    Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, admit_aggregate_owner, admit_collection_growth,
    append_owned_text, copy_owned_text, format_owned_text, push_prepaid, reserve_set,
    retire_collection, text_eq, u64_len,
};
use crate::span::Span;

use super::texts::{append_temporary_text, fit_name, insert_text, retire_string_set};
use super::{
    Projection, pop_slot, push_slot, retire_hash_set_structure, retire_scalar_collection, retire_ty,
};

impl Projection<'_, '_> {
    pub(in crate::api) fn locate(
        &mut self,
        index: usize,
        span: Span,
    ) -> Result<Location, CompilerError> {
        let meter = self.request.control();
        meter.work(1)?;
        if span.start > span.end {
            return Err(meter.stop_error(CompilerError::Invalidated));
        }
        let (start, end) = if let Some(indices) = self.session.indices {
            let admitted = indices
                .get(index)
                .ok_or_else(|| self.request.fail(CompilerError::Invalidated))?;
            self.admit_program()?;
            let start = admitted
                .positions
                .at(meter, span.start, Columns::Scalar)?
                .ok_or_else(|| self.request.fail(CompilerError::Invalidated))?;
            let end = admitted
                .positions
                .at(meter, span.end, Columns::Scalar)?
                .ok_or_else(|| self.request.fail(CompilerError::Invalidated))?;
            (start, end)
        } else {
            let mut found = None;
            for (slot, (module, _)) in self.positions.iter().enumerate() {
                meter.work(1)?;
                if *module == index {
                    found = Some(slot);
                    break;
                }
            }
            let slot = match found {
                Some(slot) => slot,
                None => {
                    meter.work(1)?;
                    let source = self
                        .session
                        .modules
                        .get(index)
                        .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?
                        .source
                        .as_str();
                    let positions = Index::new(meter, source)?;
                    let slot = self.positions.len();
                    push_prepaid(
                        meter,
                        &mut self.positions,
                        &mut self.positions_capacity,
                        (index, positions),
                    )?;
                    slot
                }
            };
            {
                let positions = &self.positions[slot].1;
                let start = positions
                    .at(meter, span.start, Columns::Scalar)?
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                let end = positions
                    .at(meter, span.end, Columns::Scalar)?
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                (start, end)
            }
        };
        admit_aggregate_owner(meter)?;
        let file = copy_owned_text(meter, &self.session.modules[index].path)?;
        meter.poll()?;
        Ok(Location {
            file,
            span,
            start,
            end,
        })
    }

    pub(super) fn openable(
        &mut self,
        module: ModuleId,
        span: Span,
    ) -> Result<Option<Location>, CompilerError> {
        let Some(index) = self.session.module_index(module) else {
            return Ok(None);
        };
        self.request.control().work(1)?;
        if self.session.modules[index].is_standard() {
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
        let info = self.session.checked.world.struct_info(id);
        let Some(index) = self.session.module_index(info.module) else {
            return Ok(None);
        };
        let module = &self.session.modules[index].lowered.module;
        for item in &module.items {
            meter.work(1)?;
            let ast::Item::Struct(definition) = item else {
                continue;
            };
            if !text_eq(meter, &definition.name.text, &info.name)? {
                continue;
            }
            meter.work(1)?;
            let Some(field) = definition.fields.get(field as usize) else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            return self.locate(index, field.name.span).map(Some);
        }
        meter.poll()?;
        Ok(None)
    }

    pub(super) fn push_type_definitions(
        &mut self,
        observer: ModuleId,
        root: StructId,
        output: &mut Vec<Definition>,
        output_capacity: &mut u64,
        seen: &mut HashSet<u32>,
        seen_capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let meter = self.request.control();
        let mut pending = Vec::new();
        let mut pending_capacity = 0;
        push_slot(meter, &mut pending, &mut pending_capacity, root)?;
        while let Some(id) = pop_slot(meter, &mut pending)? {
            meter.work(1)?;
            meter.lookup(4)?;
            if seen.contains(&id.0) {
                continue;
            }
            let required = seen
                .len()
                .checked_add(1)
                .ok_or_else(|| meter.overflow_error())?;
            admit_collection_growth(meter, *seen_capacity, required)?;
            meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
            reserve_set(meter, seen, seen_capacity, required)?;
            meter.nodes(1)?;
            meter.work(1)?;
            seen.insert(id.0);
            let info = self.session.checked.world.struct_info(id);
            let sealed = info.opaque && info.module != observer;
            let what = format_owned_text(
                meter,
                format_args!(
                    "{}{} {}",
                    if info.opaque { "opaque " } else { "" },
                    if info.resource { "resource" } else { "struct" },
                    info.name
                ),
            )?;
            let mut signature = String::new();
            let mut signature_capacity = 0;
            let mut nested = Vec::new();
            let mut nested_capacity = 0;
            if !sealed {
                append_owned_text(meter, &mut signature, &mut signature_capacity, "{\n")?;
                for (index, (name, ty)) in info.fields.iter().enumerate() {
                    meter.work(1)?;
                    if index != 0 {
                        append_owned_text(meter, &mut signature, &mut signature_capacity, "\n")?;
                    }
                    append_owned_text(meter, &mut signature, &mut signature_capacity, "    ")?;
                    append_owned_text(meter, &mut signature, &mut signature_capacity, name)?;
                    append_owned_text(meter, &mut signature, &mut signature_capacity, ": ")?;
                    let shown = self.show(ty)?;
                    append_temporary_text(meter, &mut signature, &mut signature_capacity, shown)?;
                    let referenced = self.referenced_types(ty)?;
                    for nested_id in &referenced {
                        push_slot(meter, &mut nested, &mut nested_capacity, *nested_id)?;
                    }
                    retire_scalar_collection(meter, &referenced)?;
                }
                append_owned_text(meter, &mut signature, &mut signature_capacity, "\n}")?;
            }
            let docs = copy_owned_text(meter, &info.docs)?;
            let at = self.openable(info.module, info.name_span)?;
            admit_aggregate_owner(meter)?;
            push_prepaid(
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
        retire_collection(
            meter,
            std::iter::empty::<()>(),
            pending_capacity != 0,
            |_, _| Ok(()),
        )?;
        meter.poll()
    }

    pub(super) fn written_context(
        &mut self,
        file: &str,
        offset: u32,
        revision: u64,
    ) -> Result<Option<HoleContext>, CompilerError> {
        let meter = self.request.control();
        let Some(index) = self.index_of(file)? else {
            return Ok(None);
        };
        let Some((hole, ty)) = self.written_hole(file, offset)? else {
            return Ok(None);
        };
        let enclosing = match self.fn_at(index, offset)? {
            Some(id) => Some(self.fn_definition(id)?),
            None => None,
        };
        let mut related = Vec::new();
        let mut related_capacity = 0;
        let mut seen_types = HashSet::new();
        let mut seen_types_capacity = 0;
        let referenced = self.referenced_types(&ty)?;
        for id in &referenced {
            meter.work(1)?;
            self.push_type_definitions(
                module_id(index),
                *id,
                &mut related,
                &mut related_capacity,
                &mut seen_types,
                &mut seen_types_capacity,
            )?;
        }
        retire_scalar_collection(meter, &referenced)?;
        let mut seen = HashSet::new();
        let mut seen_capacity = 0;
        for definition in &related {
            meter.work(1)?;
            insert_text(meter, &mut seen, &mut seen_capacity, &definition.what)?;
        }
        for fit in &hole.fits {
            meter.work(1)?;
            let name = fit_name(meter, &fit.text)?;
            let Some(definition) = self.named_definition(index, name)? else {
                continue;
            };
            meter.lookup(u64_len(meter, definition.what.len())?)?;
            if seen.contains(&definition.what) {
                retire_definition(meter, &definition)?;
                continue;
            }
            insert_text(meter, &mut seen, &mut seen_capacity, &definition.what)?;
            push_prepaid(meter, &mut related, &mut related_capacity, definition)?;
        }
        retire_hash_set_structure(meter, seen_types_capacity, seen_types.len())?;
        drop(seen_types);
        retire_string_set(meter, &seen, seen_capacity)?;
        drop(seen);
        retire_ty(meter, &ty)?;
        let facts = self.position_facts(index, hole.at.span.start)?;
        admit_aggregate_owner(meter)?;
        meter.poll()?;
        Ok(Some(HoleContext {
            hole,
            enclosing,
            related,
            revision,
            authority: facts.authority,
            cleanup: facts.cleanup,
            ownership: facts.ownership,
            suspension: facts.suspension,
        }))
    }

    pub(super) fn target_location(
        &mut self,
        target: CallTarget,
    ) -> Result<Option<Location>, CompilerError> {
        let world = &self.session.checked.world;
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
        let tables = &self.session.checked.module_tables[index];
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
                    let info = self.session.checked.world.enum_info(*enumeration);
                    (info.module, info.name_span)
                }
                Some(PatRes::Struct { id, .. }) => {
                    let info = self.session.checked.world.struct_info(*id);
                    (info.module, info.name_span)
                }
                _ => return Ok(None),
            };
            let Some(module) = self.session.module_index(module) else {
                return Ok(None);
            };
            return self.locate(module, span).map(Some);
        }
        let Some(expression) = self.expr_at(index, offset)? else {
            return Ok(None);
        };
        meter.lookup(4)?;
        let Some(resolution) = tables.name_resolutions.get(&expression) else {
            return Ok(None);
        };
        let result = match resolution {
            NameRes::Local(_) => {
                let ast::ExprKind::Name(name) = &self.session.modules[index]
                    .lowered
                    .module
                    .expr(expression)
                    .kind
                else {
                    return Ok(None);
                };
                let mut span = None;
                for binding in &tables.bindings {
                    meter.work(1)?;
                    if text_eq(meter, &binding.name, name)?
                        && binding.declaration.start <= offset
                        && binding.over.end >= offset
                    {
                        span = Some(binding.declaration);
                    }
                }
                match span {
                    Some(span) => Some(self.locate(index, span)?),
                    None => None,
                }
            }
            NameRes::Fn(id) => {
                let info = self.session.checked.world.fn_info(*id);
                self.openable(info.module, info.name_span)?
            }
            NameRes::Const(id) => {
                let info = self.session.checked.world.const_info(*id);
                self.openable(info.module, info.name_span)?
            }
            NameRes::StructCtor(id) => {
                let info = self.session.checked.world.struct_info(*id);
                self.openable(info.module, info.name_span)?
            }
            NameRes::Variant(id, _) => {
                let info = self.session.checked.world.enum_info(*id);
                self.openable(info.module, info.name_span)?
            }
            NameRes::Capture(_) | NameRes::Builtin(_) => None,
        };
        meter.poll()?;
        Ok(result)
    }

    fn referenced_types(&self, ty: &Ty) -> Result<Vec<StructId>, CompilerError> {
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
                Ty::Struct(id, args) => {
                    meter.lookup(4)?;
                    if !seen.contains(&id.0) {
                        let required = seen
                            .len()
                            .checked_add(1)
                            .ok_or_else(|| meter.overflow_error())?;
                        admit_collection_growth(meter, seen_capacity, required)?;
                        meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
                        reserve_set(meter, &mut seen, &mut seen_capacity, required)?;
                        meter.nodes(1)?;
                        meter.work(1)?;
                        seen.insert(id.0);
                        push_slot(meter, &mut output, &mut output_capacity, *id)?;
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
                Ty::Tuple(items) | Ty::Enum(_, items) => {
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
        retire_collection(
            meter,
            std::iter::empty::<()>(),
            pending_capacity != 0,
            |_, _| Ok(()),
        )?;
        retire_hash_set_structure(meter, seen_capacity, seen.len())?;
        meter.poll()?;
        Ok(output)
    }

    fn fn_definition(&mut self, id: FnId) -> Result<Definition, CompilerError> {
        let meter = self.request.control();
        let info = self.session.checked.world.fn_info(id);
        let names = WithParams {
            names: &self.session.checked.world,
            params: &info.generic_names,
        };
        let what = format_owned_text(meter, format_args!("fn {}", info.name))?;
        let signature = self.show_signature(
            info.params.iter().map(|parameter| &parameter.ty),
            &info.return_type,
            &names,
        )?;
        let docs = copy_owned_text(meter, &info.docs)?;
        let at = self.openable(info.module, info.name_span)?;
        admit_aggregate_owner(meter)?;
        Ok(Definition {
            what,
            signature,
            docs,
            at,
        })
    }

    fn named_definition(
        &mut self,
        index: usize,
        name: &str,
    ) -> Result<Option<Definition>, CompilerError> {
        let meter = self.request.control();
        let world = &self.session.checked.world;
        let module = world.module(module_id(index));
        meter.lookup(u64_len(meter, name.len())?)?;
        let definition = match module.values.get(name) {
            Some(definition) => definition,
            None => {
                meter.lookup(u64_len(meter, name.len())?)?;
                let Some(definition) = world.prelude_values.get(name) else {
                    return Ok(None);
                };
                definition
            }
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
}
