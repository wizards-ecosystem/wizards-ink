use std::collections::HashSet;

use crate::api::retirement::charge_collection_retirement_walk;
use crate::api::retirement::retire_definition;
use crate::api::{Fit, HoleAt, HoleContext, Symbol, SymbolKind, module_id};
use crate::check::types::{Row, Ty};
use crate::check::world::ValueDef;
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    admit_aggregate_owner, copy_prepaid_text, push_admitting_shell, u64_len,
};
use wizir::ids::FnId;

use super::callables::copy_callable_facts;
use super::texts::{copy_selected_texts, fit_name, insert_text, retire_string_set};
use super::{
    Projection, admit_ty_container_owner, admit_ty_vector_owner, copy_owned_ty,
    retire_scalar_collection, retire_ty, type_retirement_work,
};

impl Projection<'_, '_> {
    pub(super) fn describe_hole(
        &mut self,
        index: usize,
        hole: &crate::check::Hole,
    ) -> Result<HoleAt, CompilerError> {
        let meter = self.request.control();
        let offset = hole.span.start;
        let allowed_effects = self.allowed_effects_at(index, offset)?.unwrap_or_default();
        let in_scope = self.symbols_at(index, offset)?;
        let enclosing = self.fn_at(index, offset)?;
        let fits = self.rank_fits(index, &hole.ty, &in_scope, &allowed_effects, enclosing)?;
        let at = self.locate(index, hole.span)?;
        let expected = self.hole_text(hole)?;
        admit_aggregate_owner(meter)?;
        meter.poll()?;
        Ok(HoleAt {
            at,
            expected,
            allowed_effects,
            in_scope,
            fits,
        })
    }

    /// The expected type of the hole at `offset`, without ranking its fits.
    pub(in crate::api) fn hole_type_at(
        &mut self,
        file: &str,
        offset: u32,
    ) -> Result<Option<String>, CompilerError> {
        let meter = self.request.control();
        let Some(index) = self.index_of(file)? else {
            return Ok(None);
        };
        for hole in &self.view.checked.module_tables[index].holes {
            meter.work(1)?;
            if hole.span.start <= offset && offset <= hole.span.end {
                return self.hole_text(hole).map(Some);
            }
        }
        meter.poll()?;
        Ok(None)
    }

    pub(in crate::api) fn hole_at(
        &mut self,
        file: &str,
        offset: u32,
    ) -> Result<Option<(HoleAt, Ty)>, CompilerError> {
        let meter = self.request.control();
        let Some(index) = self.index_of(file)? else {
            return Ok(None);
        };
        let mut found = None;
        for hole in &self.view.checked.module_tables[index].holes {
            meter.work(1)?;
            if hole.span.start <= offset && offset <= hole.span.end {
                found = Some(hole);
                break;
            }
        }
        let Some(hole) = found else {
            meter.poll()?;
            return Ok(None);
        };
        let ty = copy_owned_ty(meter, &hole.ty)?;
        let described = self.describe_hole(index, hole)?;
        meter.poll()?;
        Ok(Some((described, ty)))
    }

    fn rank_fits(
        &self,
        index: usize,
        expected: &Ty,
        in_scope: &[Symbol],
        allowed: &[String],
        enclosing: Option<FnId>,
    ) -> Result<Vec<Fit>, CompilerError> {
        use crate::check::hole_fits::{Candidate, HoleFits, Kind};

        let meter = self.meter();
        let itself = enclosing.map(|id| self.view.checked.world.fn_info(id).name.as_str());
        let mut ranked = HoleFits::new_in(meter, expected, allowed, itself)?;
        for (candidate, symbol) in in_scope.iter().enumerate() {
            meter.work(1)?;
            if symbol.ty.is_none() || !ranked.accepts_in(meter, &symbol.name, &symbol.required)? {
                continue;
            }
            let Some(ty) = self.lookup_ty(index, symbol)? else {
                continue;
            };
            let retirement = type_retirement_work(meter, &ty, None)?;
            ranked.consider_in(
                meter,
                &Candidate {
                    index: candidate,
                    name: &symbol.name,
                    ty,
                    effects: &symbol.required,
                },
            )?;
            meter.work(retirement)?;
        }
        let choices = ranked.finish_in(meter)?;
        let mut choices = crate::check::hole_fits::prepare_choice_text_transfer(meter, choices)?;
        let mut output = Vec::new();
        let mut capacity = 0;
        while choices.len() != 0 {
            meter.work(1)?;
            let choice = choices
                .next()
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
            let Some(symbol) = in_scope.get(choice.candidate) else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            let Some(ty) = symbol.ty.as_deref() else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            admit_aggregate_owner(meter)?;
            let fit = Fit {
                text: choice.text,
                kind: match choice.kind {
                    Kind::Exact => "exact",
                    Kind::Refine => "refine",
                },
                ty: copy_prepaid_text(meter, ty)?,
                required: copy_selected_texts(meter, symbol.required.iter().map(String::as_str))?,
                callable: symbol
                    .callable
                    .as_ref()
                    .map(|facts| copy_callable_facts(meter, facts))
                    .transpose()?,
            };
            push_admitting_shell(meter, &mut output, &mut capacity, fit)?;
        }
        drop(choices);
        meter.poll()?;
        Ok(output)
    }

    fn hole_text(&self, hole: &crate::check::Hole) -> Result<String, CompilerError> {
        copy_prepaid_text(self.meter(), hole.expected.as_deref().unwrap_or("_"))
    }

    fn lookup_ty(&self, index: usize, symbol: &Symbol) -> Result<Option<Ty>, CompilerError> {
        match symbol.kind {
            SymbolKind::Binding | SymbolKind::Parameter => self.binding_symbol_ty(symbol),
            SymbolKind::Function => self.function_symbol_ty(index, symbol),
            SymbolKind::Constant => self.constant_symbol_ty(index, symbol),
            SymbolKind::Variant => self.variant_symbol_ty(index, symbol),
            SymbolKind::Builtin | SymbolKind::Struct | SymbolKind::Enum | SymbolKind::Module => {
                self.meter().poll()?;
                Ok(None)
            }
        }
    }

    fn binding_symbol_ty(&self, symbol: &Symbol) -> Result<Option<Ty>, CompilerError> {
        let meter = self.meter();
        let Some(at) = symbol.declared_at.as_ref() else {
            return Ok(None);
        };
        let Some(module) = self.index_of(&at.file)? else {
            return Ok(None);
        };
        let mut found = None;
        for binding in &self.view.checked.module_tables[module].bindings {
            meter.work(1)?;
            if binding.declaration == at.span {
                found = Some(copy_owned_ty(meter, &binding.ty)?);
                break;
            }
        }
        meter.poll()?;
        Ok(found)
    }

    fn function_symbol_ty(
        &self,
        index: usize,
        symbol: &Symbol,
    ) -> Result<Option<Ty>, CompilerError> {
        let meter = self.meter();
        let world = &self.view.checked.world;
        let module = world.module(module_id(index));
        let name = symbol.name.as_str();
        let key_bytes = u64_len(meter, name.len())?;
        meter.lookup(key_bytes)?;
        let functions = match module.values.get(name) {
            Some(ValueDef::Fns(functions)) => Some(functions),
            Some(_) => None,
            None => {
                meter.lookup(key_bytes)?;
                if module.imports.contains_key(name) {
                    None
                } else {
                    meter.lookup(key_bytes)?;
                    if let Some(ValueDef::Fns(functions)) = world.prelude_values.get(name) {
                        Some(functions)
                    } else {
                        meter.lookup(key_bytes)?;
                        world.prelude_fns.get(name)
                    }
                }
            }
        };
        meter.work(1)?;
        let found = match functions.and_then(|functions| functions.first()) {
            Some(id) => {
                let function = world.fn_info(*id);
                Some(self.function_ty(
                    function.params.iter().map(|parameter| &parameter.ty),
                    &function.return_type,
                    Row::Uses(world.declared_row_in(meter, &function.declared_effects)?),
                )?)
            }
            None => None,
        };
        meter.poll()?;
        Ok(found)
    }

    fn constant_symbol_ty(
        &self,
        index: usize,
        symbol: &Symbol,
    ) -> Result<Option<Ty>, CompilerError> {
        let meter = self.meter();
        let found = match self.visible_value(index, &symbol.name)? {
            Some(ValueDef::Const(id)) => {
                meter.work(1)?;
                let Some(ty) = self.view.checked.const_tys.get(id.0 as usize) else {
                    return Err(meter.stop_error(CompilerError::Invalidated));
                };
                Some(copy_owned_ty(meter, ty)?)
            }
            _ => None,
        };
        meter.poll()?;
        Ok(found)
    }

    fn variant_symbol_ty(
        &self,
        index: usize,
        symbol: &Symbol,
    ) -> Result<Option<Ty>, CompilerError> {
        let meter = self.meter();
        let world = &self.view.checked.world;
        let Some((id, variant)) = self.bare_variant(module_id(index), &symbol.name)? else {
            return Ok(None);
        };
        let info = world.enum_info(id);
        let mut args = Vec::new();
        let mut args_capacity = 0;
        for parameter in 0..info.generics {
            meter.work(1)?;
            admit_ty_container_owner(meter, 0)?;
            push_admitting_shell(meter, &mut args, &mut args_capacity, Ty::Param(parameter))?;
        }
        admit_ty_vector_owner(meter, &args)?;
        let result = Ty::Enum(id, args);
        meter.work(1)?;
        let Some((_, payload)) = info.variants.get(variant as usize) else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let found = if payload.is_empty() {
            result
        } else {
            let function = self.function_ty(payload, &result, Row::free())?;
            retire_ty(meter, &result)?;
            function
        };
        meter.poll()?;
        Ok(Some(found))
    }
}

impl Projection<'_, '_> {
    pub(super) fn context_at(
        &mut self,
        file: &str,
        offset: u32,
        revision: u64,
    ) -> Result<Option<HoleContext>, CompilerError> {
        let meter = self.request.control();
        let Some(index) = self.index_of(file)? else {
            return Ok(None);
        };
        let Some((hole, ty)) = self.hole_at(file, offset)? else {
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
            push_admitting_shell(meter, &mut related, &mut related_capacity, definition)?;
        }
        charge_collection_retirement_walk(meter, seen_types_capacity, seen_types.len())?;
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
}
