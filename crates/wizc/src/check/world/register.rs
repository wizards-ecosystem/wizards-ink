use super::super::infer::TableStorage;
use super::super::types::materialize::{Controlled, Ordinary, ordinary};
use super::bootstrap::materialize::{record, text, tuple, vector};
use super::declarations::{key_of_with, resolve_bounds_with};
use super::policy::Policy;
use super::*;

#[cfg(test)]
mod tests;

impl World {
    /// Registers one user module's item names (pass 1: types and value names).
    pub fn register_module(
        &mut self,
        name: &str,
        module: &ast::Module,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> ModuleId {
        ordinary(self.register_module_with(&Ordinary, name, module, diagnostics, &()))
    }

    pub(crate) fn register_module_in(
        &mut self,
        budget: &dyn Budget,
        name: &str,
        module: &ast::Module,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<ModuleId, CompilerError> {
        self.register_module_with(&Controlled(budget), name, module, diagnostics, storage)
    }

    fn register_module_with<M: Policy>(
        &mut self,
        meter: &M,
        name: &str,
        module: &ast::Module,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
    ) -> Result<ModuleId, M::Error> {
        self.trait_tables.unsettle();
        meter.work(1)?;
        let module_id = ModuleId(meter.index(self.modules.len())?);
        meter.grow(&mut self.modules, &mut self.storage.modules, 1)?;
        let mut info = bootstrap::module(meter, &[], name, &[], &[])?;
        for item in &module.items {
            meter.work(1)?;
            match item {
                ast::Item::Struct(def) => {
                    if !check_type_name(meter, &def.name, &info, diagnostics, storage)? {
                        continue;
                    }
                    let id = StructId(meter.index(self.structs.len())?);
                    let value = record(meter, || {
                        Ok(StructInfo {
                            module: module_id,
                            name: text(meter, &def.name.text)?,
                            name_span: def.name.span,
                            docs: text(meter, &def.docs)?,
                            generics: meter.index(def.generics.len())?,
                            generic_names: generic_names(meter, &def.generics)?,
                            bounds: resolve_bounds_with(
                                meter,
                                &def.generics,
                                diagnostics,
                                storage,
                            )?,
                            fields: vector(meter)?,
                            is_pub: def.is_pub,
                            is_opaque: def.is_opaque,
                            is_resource: def.is_resource,
                            close: None,
                            span: def.span,
                        })
                    })?;
                    meter.work(1)?;
                    meter.grow(&mut self.structs, &mut self.storage.structs, 1)?;
                    let key = key_of_with(meter, &def.name)?;
                    meter.work(1)?;
                    info.storage
                        .types
                        .insert(meter, &mut info.types, &key, || {
                            record(meter, || Ok(TypeDef::Struct(id)))
                        })?;
                    drop(key);
                    self.structs.push(value);
                }
                ast::Item::Enum(def) => {
                    if !check_type_name(meter, &def.name, &info, diagnostics, storage)? {
                        continue;
                    }
                    let id = EnumId(meter.index(self.enums.len())?);
                    let value = record(meter, || {
                        Ok(EnumInfo {
                            module: module_id,
                            name: text(meter, &def.name.text)?,
                            name_span: def.name.span,
                            docs: text(meter, &def.docs)?,
                            generics: meter.index(def.generics.len())?,
                            generic_names: generic_names(meter, &def.generics)?,
                            bounds: resolve_bounds_with(
                                meter,
                                &def.generics,
                                diagnostics,
                                storage,
                            )?,
                            variants: vector(meter)?,
                            is_pub: def.is_pub,
                            is_opaque: def.is_opaque,
                            span: def.span,
                        })
                    })?;
                    meter.work(1)?;
                    meter.grow(&mut self.enums, &mut self.storage.enums, 1)?;
                    let key = key_of_with(meter, &def.name)?;
                    meter.work(1)?;
                    info.storage
                        .types
                        .insert(meter, &mut info.types, &key, || {
                            record(meter, || Ok(TypeDef::Enum(id)))
                        })?;
                    drop(key);
                    self.enums.push(value);
                }
                ast::Item::Fn(def) => {
                    // A name may carry several functions; whether they can be
                    // told apart is a question about their first parameters,
                    // and those are not lowered yet. `check_overloads` asks it
                    // once signatures exist.
                    self.register_function(meter, module_id, def, &mut info, diagnostics, storage)?;
                }
                ast::Item::Const(def) => {
                    let key = key_of_with(meter, &def.name)?;
                    meter.work(meter.add(key.len(), 1)?)?;
                    if info.values.contains_key(&key) {
                        meter.diagnostic(
                            diagnostics,
                            storage,
                            "duplicate-name",
                            def.name.span,
                            || {
                                meter.format(format_args!(
                                    "`{}` is already defined in this module",
                                    def.name.text
                                ))
                            },
                        )?;
                        meter.work(1)?;
                        drop(key);
                        continue;
                    }
                    let id = ConstId(meter.index(self.consts.len())?);
                    let value = record(meter, || {
                        Ok(ConstInfo {
                            module: module_id,
                            name: text(meter, &def.name.text)?,
                            name_span: def.name.span,
                            docs: text(meter, &def.docs)?,
                            annotation: None,
                            value: def.value,
                            is_pub: def.is_pub,
                            span: def.span,
                        })
                    })?;
                    meter.work(1)?;
                    meter.grow(&mut self.consts, &mut self.storage.consts, 1)?;
                    meter.work(1)?;
                    info.storage
                        .values
                        .insert(meter, &mut info.values, &key, || {
                            record(meter, || Ok(ValueDef::Const(id)))
                        })?;
                    drop(key);
                    self.consts.push(value);
                }
                ast::Item::Effect(def) => {
                    declare_effect(
                        meter,
                        &mut self.effects,
                        module_id,
                        def,
                        diagnostics,
                        storage,
                    )?;
                }
                ast::Item::Test(def) => {
                    meter.work(1)?;
                    meter.grow(&mut self.tests, &mut self.storage.tests, 1)?;
                    let value = record(meter, || {
                        Ok(TestInfo {
                            module: module_id,
                            name: text(meter, &def.name)?,
                            body: def.body,
                            span: def.span,
                        })
                    })?;
                    meter.poll()?;
                    self.tests.push(value);
                }
                ast::Item::Import(_) => {}
            }
        }
        meter.work(1)?;
        meter.poll()?;
        self.modules.push(info);
        Ok(module_id)
    }

    fn register_function<M: Policy>(
        &mut self,
        meter: &M,
        module_id: ModuleId,
        def: &ast::FnDef,
        info: &mut ModuleInfo,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
    ) -> Result<(), M::Error> {
        let key = key_of_with(meter, &def.name)?;
        meter.work(meter.add(key.len(), 1)?)?;
        if info
            .values
            .get(&key)
            .is_some_and(|def| !matches!(def, ValueDef::Fns(_)))
        {
            meter.diagnostic(
                diagnostics,
                storage,
                "duplicate-name",
                def.name.span,
                || {
                    meter.format(format_args!(
                        "`{}` is already defined in this module, and not as a function",
                        def.name.text
                    ))
                },
            )?;
            meter.work(1)?;
            drop(key);
            return Ok(());
        }
        let id = FnId(meter.index(self.fns.len())?);
        let value = record(meter, || {
            Ok(FnInfo {
                module: module_id,
                site: def.site,
                name: text(meter, &def.name.text)?,
                name_span: def.name.span,
                docs: text(meter, &def.docs)?,
                generics: meter.index(def.generics.len())?,
                generic_names: generic_names(meter, &def.generics)?,
                bounds: resolve_bounds_with(meter, &def.generics, diagnostics, storage)?,
                params: vector(meter)?,
                ret: tuple(meter, vector(meter)?)?,
                declared_effects: EffectSet::new_for(meter)?,
                uses_span: def.uses.as_ref().map(|clause| clause.span),
                sig_end: def.sig_end,
                effect_params: vector(meter)?,
                body: def.body,
                is_pub: def.is_pub,
                span: def.span,
            })
        })?;
        meter.work(1)?;
        meter.grow(&mut self.fns, &mut self.storage.fns, 1)?;
        let site = (module_id, def.site);
        let site_work = self
            .storage
            .fn_sites
            .prepare(meter, &mut self.fn_sites, site)?;
        meter.work(1)?;
        meter.work(meter.add(key.len(), 1)?)?;
        match info.values.get_mut(&key) {
            Some(ValueDef::Fns(set)) => set.push_for(meter, || id)?,
            _ => {
                info.storage
                    .values
                    .insert(meter, &mut info.values, &key, || {
                        record(meter, || {
                            let mut set = FunctionSet::new_for(meter)?;
                            set.push_for(meter, || id)?;
                            Ok(ValueDef::Fns(set))
                        })
                    })?;
            }
        }
        drop(key);
        self.storage
            .fn_sites
            .insert(&mut self.fn_sites, site, id, site_work);
        self.fns.push(value);
        Ok(())
    }
}

fn generic_names<M: Policy>(
    meter: &M,
    generics: &[ast::GenericParam],
) -> Result<Vec<String>, M::Error> {
    let mut names = vector(meter)?;
    let mut capacity = 0;
    for generic in generics {
        meter.work(1)?;
        meter.grow(&mut names, &mut capacity, 1)?;
        names.push(record(meter, || text(meter, &generic.name.text))?);
    }
    Ok(names)
}

fn check_type_name<M: Policy>(
    meter: &M,
    name: &ast::Name,
    info: &ModuleInfo,
    diagnostics: &mut Vec<Diagnostic>,
    storage: &M::Diagnostics,
) -> Result<bool, M::Error> {
    for reserved in RESERVED_TYPE_NAMES {
        meter.work(1)?;
        if meter.text_eq(&name.text, reserved)? {
            meter.diagnostic(
                diagnostics,
                storage,
                "reserved-type-name",
                name.span,
                || meter.format(format_args!("`{}` is a built-in type name", name.text)),
            )?;
            return Ok(false);
        }
    }
    meter.work(meter.add(name.text.len(), 1)?)?;
    if info.types.contains_key(&name.text) {
        meter.diagnostic(diagnostics, storage, "duplicate-name", name.span, || {
            meter.format(format_args!(
                "type `{}` is already defined in this module",
                name.text
            ))
        })?;
        return Ok(false);
    }
    Ok(true)
}

fn declare_effect<M: Policy>(
    meter: &M,
    effects: &mut Effects,
    module: ModuleId,
    def: &ast::EffectDef,
    diagnostics: &mut Vec<Diagnostic>,
    storage: &M::Diagnostics,
) -> Result<(), M::Error> {
    meter.work(1)?;
    if def.path.is_empty() {
        return Ok(());
    }
    let mut path = record(meter, || Ok(String::new()))?;
    let mut capacity = 0;
    for (index, name) in def.path.iter().enumerate() {
        meter.work(2)?;
        if index != 0 {
            meter.append(&mut path, &mut capacity, ".")?;
        }
        meter.append(&mut path, &mut capacity, &name.text)?;
    }
    let outcome = effects.declare_for(meter, &path, Some((module, def.is_pub)))?;
    meter.work(1)?;
    if outcome.is_none() {
        meter.diagnostic(diagnostics, storage, "duplicate-effect", def.span, || {
            meter.format(format_args!("effect `{path}` is already declared"))
        })?;
    }
    meter.work(1)?;
    drop(path);
    Ok(())
}
