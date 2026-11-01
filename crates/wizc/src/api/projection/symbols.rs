use std::collections::HashSet;

use crate::api::retirement::retire_symbol;
use crate::api::{Symbol, SymbolKind, module_id};
use crate::check::types::{EnumId, FnId, ModuleId, WithParams};
use crate::check::world::{TypeDef, ValueDef};
use crate::compiler_control::materialize::{
    Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, admit_aggregate_owner, admit_collection_growth,
    copy_owned_text, push_prepaid, reserve_set, retire_collection, retire_text, text_eq, u64_len,
};
use crate::compiler_control::{CompilerError, CompilerRequest};

use super::texts::{copy_selected_texts, retire_string_set};
use super::{Projection, push_slot, retire_scalar_collection};

impl Projection<'_, '_> {
    pub(in crate::api) fn variant_symbol(
        &mut self,
        name: &str,
        id: EnumId,
        variant: u32,
    ) -> Result<Symbol, CompilerError> {
        let meter = self.request.control();
        let info = self.session.checked.world.enum_info(id);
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
            name: copy_owned_text(meter, name)?,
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
        let world = &self.session.checked.world;
        let (kind, ty, mut effects) = match definition {
            ValueDef::Fns(functions) if !functions.is_empty() => {
                meter.work(1)?;
                let id = functions[0];
                let info = world.fn_info(id);
                let names = WithParams {
                    names: world,
                    params: &info.generic_names,
                };
                (
                    SymbolKind::Function,
                    Some(self.show_signature(
                        info.params.iter().map(|parameter| &parameter.ty),
                        &info.return_type,
                        &names,
                    )?),
                    self.render_effects(&info.declared_effects)?,
                )
            }
            ValueDef::Fns(_) => (SymbolKind::Function, None, Vec::new()),
            ValueDef::Const(id) => (
                SymbolKind::Constant,
                Some({
                    meter.work(1)?;
                    let ty = self
                        .session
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
            ValueDef::Fns(_) => Some(self.empty_callable(true, None)?),
            ValueDef::Builtins(ids) if ids.len() == 1 => {
                let facts = self.builtin_facts(ids[0])?;
                effects = copy_selected_texts(meter, facts.inferred.iter().map(String::as_str))?;
                Some(facts)
            }
            ValueDef::Builtins(_) => Some(self.empty_callable(true, None)?),
            ValueDef::Const(id) => {
                let ty = self
                    .session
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
            name: copy_owned_text(meter, name)?,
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
        let world = &self.session.checked.world;
        let (kind, module, span) = match definition {
            TypeDef::Struct(id) => {
                let info = world.struct_info(id);
                (SymbolKind::Struct, info.module, info.span)
            }
            TypeDef::Enum(id) => {
                let info = world.enum_info(id);
                (SymbolKind::Enum, info.module, info.span)
            }
        };
        let declared_at = self.openable(module, span)?;
        admit_aggregate_owner(meter)?;
        Ok(Symbol {
            name: copy_owned_text(meter, name)?,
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
        let info = self.session.checked.world.fn_info(id);
        let names = WithParams {
            names: &self.session.checked.world,
            params: &info.generic_names,
        };
        let ty = self.show_signature(
            info.params.iter().map(|parameter| &parameter.ty),
            &info.return_type,
            &names,
        )?;
        let effects = self.render_effects(&info.declared_effects)?;
        let callable = self.function_facts(id)?;
        let declared_at = self.openable(info.module, info.name_span)?;
        admit_aggregate_owner(meter)?;
        Ok(Symbol {
            name: copy_owned_text(meter, &info.name)?,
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
        for binding in &self.session.checked.module_tables[index].bindings {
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
        let info = self.session.checked.world.module(module);
        for (name, definition) in &info.values {
            meter.work(1)?;
            if crate::check::world::is_anonymous(name) {
                continue;
            }
            let symbol = self.value_symbol(name, definition)?;
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)?;
        }

        self.push_variant_symbols(module, &mut output, &mut output_capacity)?;
        for (name, definition) in &self.session.checked.world.prelude_values {
            meter.work(1)?;
            if matches!(definition, ValueDef::Variant(_, _)) {
                continue;
            }
            let symbol = self.value_symbol(name, definition)?;
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)?;
        }
        for (name, functions) in &self.session.checked.world.prelude_fns {
            meter.work(1)?;
            let symbol = self.function_value_symbol(name, functions)?;
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)?;
        }
        for (name, definition) in &info.types {
            meter.work(1)?;
            if crate::check::world::is_anonymous(name) {
                continue;
            }
            let symbol = self.type_symbol(name, *definition)?;
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)?;
        }
        for name in crate::check::world::RESERVED_TYPE_NAMES {
            meter.work(1)?;
            let kind = if matches!(*name, "Option" | "Result" | "ParseError" | "Desc") {
                SymbolKind::Enum
            } else {
                SymbolKind::Struct
            };
            let symbol = named_symbol(meter, name, kind)?;
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)?;
        }
        for name in info.imports.keys() {
            meter.work(1)?;
            let symbol = named_symbol(meter, name, SymbolKind::Module)?;
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)?;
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
        let tables = &self.session.checked.module_tables[index];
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

        for binding in &visible {
            meter.work(1)?;
            let callable = self.type_callable(&binding.ty)?;
            let ty = self.show(&binding.ty)?;
            let declared_at = self.locate(index, binding.declaration)?;
            admit_aggregate_owner(meter)?;
            let symbol = Symbol {
                name: copy_owned_text(meter, &binding.name)?,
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
            push_prepaid(meter, output, output_capacity, symbol)?;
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
        let info = self.session.checked.world.module(module);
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
        for (name, definition) in &self.session.checked.world.prelude_values {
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
        variant_names.sort();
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
            push_prepaid(meter, output, output_capacity, symbol)?;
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
                name: copy_owned_text(meter, name)?,
                kind: SymbolKind::Function,
                ty: None,
                assignable: false,
                required: Vec::new(),
                callable: Some(self.empty_callable(true, None)?),
                declared_at: None,
            });
        };
        let meter = self.request.control();
        let info = self.session.checked.world.fn_info(id);
        let names = WithParams {
            names: &self.session.checked.world,
            params: &info.generic_names,
        };
        let ty = self.show_signature(
            info.params.iter().map(|parameter| &parameter.ty),
            &info.return_type,
            &names,
        )?;
        let effects = self.render_effects(&info.declared_effects)?;
        let callable = if functions.len() == 1 {
            self.function_facts(id)?
        } else {
            self.empty_callable(true, None)?
        };
        admit_aggregate_owner(meter)?;
        Ok(Symbol {
            name: copy_owned_text(meter, name)?,
            kind: SymbolKind::Function,
            ty: Some(ty),
            assignable: false,
            required: effects,
            callable: Some(callable),
            declared_at: None,
        })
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
            let key = (copy_owned_text(budget, &symbol.name)?, symbol.kind);
            if seen.contains(&key) {
                retire_text(budget, &key.0)?;
                retire_symbol(budget, &symbol)?;
                return Ok(());
            }
            let required = seen
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            admit_collection_growth(budget, seen_capacity, required)?;
            budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
            reserve_set(budget, &mut seen, &mut seen_capacity, required)?;
            budget.nodes(1)?;
            budget.work(1)?;
            seen.insert(key);
            push_prepaid(budget, &mut output, &mut output_capacity, symbol)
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
    push_prepaid(request.control(), output, capacity, symbol)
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
        let key = copy_owned_text(budget, &symbol.name)?;
        budget.lookup(u64_len(budget, key.len())?)?;
        if variant_names.contains(&key) {
            retire_text(budget, &key)?;
            continue;
        }
        let required = variant_names
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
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
                push_prepaid(budget, &mut filtered, &mut capacity, symbol)?;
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
        name: copy_owned_text(budget, name)?,
        kind,
        ty: None,
        assignable: false,
        required: Vec::new(),
        callable: None,
        declared_at: None,
    })
}
