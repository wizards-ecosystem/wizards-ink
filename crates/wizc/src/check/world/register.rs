use std::collections::HashSet;

use super::super::infer::TableStorage;
use super::super::transaction::TransferredVec;
use super::super::types::materialize::{Controlled, Ordinary, ordinary};
use super::bootstrap::materialize::{record, text, text_record, tuple, vector};
use super::declarations::{key_of_with, resolve_bounds_after_with, resolve_bounds_with};
use super::policy::Policy;
use super::*;

struct FunctionRegistration<'conformance, D> {
    module_id: ModuleId,
    /// The conformance whose block declares the function: its parameters
    /// and bounds lead the function's own.
    conformance: Option<(ConformanceId, &'conformance ConformanceInfo)>,
    info: &'conformance mut ModuleInfo,
    functions: &'conformance mut Vec<FnInfo>,
    function_capacity: &'conformance mut u64,
    sites: &'conformance mut Vec<((ModuleId, ast::ItemId), FnId)>,
    site_capacity: &'conformance mut u64,
    site_ids: &'conformance mut HashSet<ast::ItemId>,
    site_id_capacity: &'conformance mut u64,
    site_id_hash_work: &'conformance mut usize,
    diagnostics: &'conformance mut D,
}

impl World {
    /// Registers one user module's item names (pass 1: types and value names).
    pub fn register_module(
        &mut self,
        name: &str,
        module: &ast::Module,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> ModuleId {
        ordinary((|| {
            let meter = Ordinary;
            let staged = meter.diagnostic_staging()?;
            self.register_module_with(&meter, name, module, diagnostics, &(), staged)
        })())
    }

    #[cfg(test)]
    pub(crate) fn register_module_in(
        &mut self,
        budget: &dyn Budget,
        name: &str,
        module: &ast::Module,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<ModuleId, CompilerError> {
        let meter = Controlled(budget);
        let staged = meter.diagnostic_staging()?;
        self.register_module_with(&meter, name, module, diagnostics, storage, staged)
    }

    pub(in crate::check) fn register_module_after_naming_in(
        &mut self,
        budget: &dyn Budget,
        name: &str,
        module: &ast::Module,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
        staged: TransferredVec<Diagnostic>,
    ) -> Result<ModuleId, CompilerError> {
        self.register_module_with(
            &Controlled(budget),
            name,
            module,
            diagnostics,
            storage,
            staged,
        )
    }

    fn register_module_with<M: Policy>(
        &mut self,
        meter: &M,
        name: &str,
        module: &ast::Module,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
        staged_diagnostics: M::DiagnosticStaging,
    ) -> Result<ModuleId, M::Error> {
        let mut staged_diagnostics = Some(staged_diagnostics);
        let result = self.register_module_staged_with(
            meter,
            name,
            module,
            diagnostics,
            storage,
            &mut staged_diagnostics,
        );
        match (result, staged_diagnostics) {
            (result @ Ok(_), None) | (result @ Err(_), None) => result,
            (Ok(_), Some(_)) => unreachable!("a registered module retained diagnostic staging"),
            (Err(error), Some(staged)) => meter.finish_diagnostic_staging(staged, Err(error)),
        }
    }

    fn register_module_staged_with<M: Policy>(
        &mut self,
        meter: &M,
        name: &str,
        module: &ast::Module,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
        diagnostic_staging: &mut Option<M::DiagnosticStaging>,
    ) -> Result<ModuleId, M::Error> {
        let staged_diagnostics = diagnostic_staging
            .as_mut()
            .expect("module diagnostic staging");
        meter.work(1)?;
        let module_id = ModuleId(meter.index(self.modules.len())?);
        let mut info = bootstrap::module(meter, &[], name, &[], &[])?;
        let mut staged_structs = vector(meter)?;
        let mut structs_capacity = 0;
        let mut staged_enums = vector(meter)?;
        let mut enums_capacity = 0;
        let mut staged_fns = vector(meter)?;
        let mut fns_capacity = 0;
        let mut staged_fn_sites = vector(meter)?;
        let mut fn_sites_capacity = 0;
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        let mut staged_site_ids = HashSet::new();
        let mut site_ids_capacity = 0;
        let mut site_ids_hash_work = 0;
        let mut staged_consts = vector(meter)?;
        let mut consts_capacity = 0;
        let mut staged_tests = vector(meter)?;
        let mut tests_capacity = 0;
        let mut staged_interfaces = vector(meter)?;
        let mut interfaces_capacity = 0;
        let mut staged_conformances: Vec<ConformanceInfo> = vector(meter)?;
        let mut conformances_capacity = 0;
        let mut staged_effects = effects::EffectDeclarations::new_for(meter)?;
        for (index, item) in module.written_items().iter().enumerate() {
            meter.work(1)?;
            match item {
                ast::Item::Struct(def) => {
                    if !check_type_name(meter, &def.name, &info, staged_diagnostics)? {
                        continue;
                    }
                    let id = StructId(
                        meter.index(meter.add(self.structs.len(), staged_structs.len())?)?,
                    );
                    let value = record(meter, || {
                        Ok(StructInfo {
                            module: module_id,
                            name: text(meter, &def.name.text)?,
                            name_span: def.name.span,
                            docs: text(meter, &def.docs)?,
                            generics: meter.index(def.generics.len())?,
                            generic_names: generic_names(meter, &def.generics)?,
                            bounds: resolve_bounds_with(meter, module, &def.generics)?,
                            fields: vector(meter)?,
                            is_pub: def.is_pub,
                            is_opaque: def.is_opaque,
                            is_resource: def.is_resource,
                            close: None,
                            span: def.span,
                        })
                    })?;
                    let key = key_of_with(meter, &def.name)?;
                    meter.work(1)?;
                    info.storage
                        .types
                        .insert(meter, &mut info.types, &key, || {
                            record(meter, || Ok(TypeDef::Struct(id)))
                        })?;
                    meter.work(1)?;
                    drop(key);
                    push_staged(meter, &mut staged_structs, &mut structs_capacity, value)?;
                }
                ast::Item::Enum(def) => {
                    if !check_type_name(meter, &def.name, &info, staged_diagnostics)? {
                        continue;
                    }
                    let id = EnumId(meter.index(meter.add(self.enums.len(), staged_enums.len())?)?);
                    let value = record(meter, || {
                        Ok(EnumInfo {
                            module: module_id,
                            name: text(meter, &def.name.text)?,
                            name_span: def.name.span,
                            docs: text(meter, &def.docs)?,
                            generics: meter.index(def.generics.len())?,
                            generic_names: generic_names(meter, &def.generics)?,
                            bounds: resolve_bounds_with(meter, module, &def.generics)?,
                            variants: vector(meter)?,
                            labels: vector(meter)?,
                            is_pub: def.is_pub,
                            is_opaque: def.is_opaque,
                            span: def.span,
                        })
                    })?;
                    let key = key_of_with(meter, &def.name)?;
                    meter.work(1)?;
                    info.storage
                        .types
                        .insert(meter, &mut info.types, &key, || {
                            record(meter, || Ok(TypeDef::Enum(id)))
                        })?;
                    meter.work(1)?;
                    drop(key);
                    push_staged(meter, &mut staged_enums, &mut enums_capacity, value)?;
                }
                ast::Item::Fn(def) => {
                    let mut conformance = None;
                    if let Some(item) = def.conformance {
                        for (position, info) in staged_conformances.iter().enumerate() {
                            meter.work(1)?;
                            if info.item == item {
                                let id = ConformanceId(
                                    meter.index(meter.add(self.conformances.len(), position)?)?,
                                );
                                conformance = Some((id, info));
                                break;
                            }
                        }
                    }
                    // A name may carry several functions; whether they can be
                    // told apart is a question about their first parameters,
                    // and those are not lowered yet. `check_overloads` asks it
                    // once signatures exist.
                    self.register_function(
                        meter,
                        module,
                        def,
                        FunctionRegistration {
                            module_id,
                            conformance,
                            info: &mut info,
                            functions: &mut staged_fns,
                            function_capacity: &mut fns_capacity,
                            sites: &mut staged_fn_sites,
                            site_capacity: &mut fn_sites_capacity,
                            site_ids: &mut staged_site_ids,
                            site_id_capacity: &mut site_ids_capacity,
                            site_id_hash_work: &mut site_ids_hash_work,
                            diagnostics: staged_diagnostics,
                        },
                    )?;
                }
                ast::Item::Const(def) => {
                    let key = key_of_with(meter, &def.name)?;
                    meter.work(meter.add(key.len(), 1)?)?;
                    if info.values.contains_key(&key) {
                        meter.staged_diagnostic(
                            staged_diagnostics,
                            "duplicate-name",
                            def.name.span,
                            format_args!("`{}` is already defined in this module", def.name.text),
                        )?;
                        meter.work(1)?;
                        drop(key);
                        continue;
                    }
                    let id =
                        ConstId(meter.index(meter.add(self.consts.len(), staged_consts.len())?)?);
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
                    info.storage
                        .values
                        .insert(meter, &mut info.values, &key, || {
                            record(meter, || Ok(ValueDef::Const(id)))
                        })?;
                    meter.work(1)?;
                    drop(key);
                    push_staged(meter, &mut staged_consts, &mut consts_capacity, value)?;
                }
                ast::Item::Effect(def) => {
                    declare_effect(
                        meter,
                        &self.effects,
                        &mut staged_effects,
                        module_id,
                        def,
                        staged_diagnostics,
                    )?;
                }
                ast::Item::Test(def) => {
                    let value = record(meter, || {
                        Ok(TestInfo {
                            module: module_id,
                            name: text(meter, &def.name)?,
                            body: def.body,
                            span: def.span,
                        })
                    })?;
                    push_staged(meter, &mut staged_tests, &mut tests_capacity, value)?;
                }
                ast::Item::Import(_) => {}
                ast::Item::Interface(def) => {
                    if !check_interface_name(meter, &def.name, &info, staged_diagnostics)? {
                        continue;
                    }
                    let id = InterfaceId(
                        meter.index(meter.add(self.interfaces.len(), staged_interfaces.len())?)?,
                    );
                    let value =
                        interface_record(meter, module_id, module, def, staged_diagnostics)?;
                    let key = key_of_with(meter, &def.name)?;
                    meter.work(1)?;
                    info.storage
                        .interfaces
                        .insert(meter, &mut info.interfaces, &key, || {
                            record(meter, || Ok(id))
                        })?;
                    meter.work(1)?;
                    drop(key);
                    push_staged(
                        meter,
                        &mut staged_interfaces,
                        &mut interfaces_capacity,
                        value,
                    )?;
                }
                ast::Item::Conform(def) => {
                    let start = def
                        .target
                        .first()
                        .map_or(def.span.start, |name| name.span.start);
                    let end = module.ty(def.interface).span.end.max(start);
                    let value = record(meter, || {
                        Ok(ConformanceInfo {
                            module: module_id,
                            item: meter.index(index)?,
                            span: Span::new(start, end),
                            generics: meter.index(def.generics.len())?,
                            generic_names: generic_names(meter, &def.generics)?,
                            bounds: resolve_bounds_with(meter, module, &def.generics)?,
                            witnesses: vector(meter)?,
                            head: None,
                            interface: None,
                            args: vector(meter)?,
                            implementations: vector(meter)?,
                            derived: false,
                        })
                    })?;
                    push_staged(
                        meter,
                        &mut staged_conformances,
                        &mut conformances_capacity,
                        value,
                    )?;
                }
            }
        }

        let mut modules_capacity = self.storage.modules;
        meter.grow(&mut self.modules, &mut modules_capacity, 1)?;
        let mut world_structs_capacity = self.storage.structs;
        prepare_append(
            meter,
            &mut self.structs,
            &mut world_structs_capacity,
            staged_structs.len(),
        )?;
        let mut world_enums_capacity = self.storage.enums;
        prepare_append(
            meter,
            &mut self.enums,
            &mut world_enums_capacity,
            staged_enums.len(),
        )?;
        let mut world_fns_capacity = self.storage.fns;
        prepare_append(
            meter,
            &mut self.fns,
            &mut world_fns_capacity,
            staged_fns.len(),
        )?;
        let mut world_consts_capacity = self.storage.consts;
        prepare_append(
            meter,
            &mut self.consts,
            &mut world_consts_capacity,
            staged_consts.len(),
        )?;
        let mut world_tests_capacity = self.storage.tests;
        prepare_append(
            meter,
            &mut self.tests,
            &mut world_tests_capacity,
            staged_tests.len(),
        )?;
        let mut world_interfaces_capacity = self.storage.interfaces;
        prepare_append(
            meter,
            &mut self.interfaces,
            &mut world_interfaces_capacity,
            staged_interfaces.len(),
        )?;
        let mut world_conformances_capacity = self.storage.conformances;
        prepare_append(
            meter,
            &mut self.conformances,
            &mut world_conformances_capacity,
            staged_conformances.len(),
        )?;
        let prepared_sites =
            self.storage
                .fn_sites
                .prepare(meter, &mut self.fn_sites, &staged_fn_sites)?;
        staged_effects.prepare(&mut self.effects, meter)?;
        prepare_transfer_and_staging_retirement(meter, &staged_structs)?;
        prepare_transfer_and_staging_retirement(meter, &staged_enums)?;
        prepare_transfer_and_staging_retirement(meter, &staged_fns)?;
        prepare_transfer_and_staging_retirement(meter, &staged_fn_sites)?;
        prepare_set_retirement(meter, &staged_site_ids)?;
        prepare_transfer_and_staging_retirement(meter, &staged_consts)?;
        prepare_transfer_and_staging_retirement(meter, &staged_tests)?;
        prepare_transfer_and_staging_retirement(meter, &staged_interfaces)?;
        prepare_transfer_and_staging_retirement(meter, &staged_conformances)?;
        meter.work(1)?;
        let prepared_trait_tables = self.prepare_unsettle_trait_tables_with(meter)?;
        let staged_diagnostics = diagnostic_staging
            .take()
            .expect("prepared module diagnostic staging");
        let prepared_diagnostics =
            meter.prepare_diagnostics(diagnostics, storage, staged_diagnostics)?;
        meter.commit_diagnostics(prepared_diagnostics)?;

        self.commit_unsettle_trait_tables(prepared_trait_tables);
        staged_effects.commit(&mut self.effects);
        self.structs.append(&mut staged_structs);
        self.enums.append(&mut staged_enums);
        self.fns.append(&mut staged_fns);
        self.consts.append(&mut staged_consts);
        self.tests.append(&mut staged_tests);
        self.interfaces.append(&mut staged_interfaces);
        self.conformances.append(&mut staged_conformances);
        self.storage
            .fn_sites
            .commit(&mut self.fn_sites, &mut staged_fn_sites, prepared_sites);
        self.storage.modules = modules_capacity;
        self.storage.structs = world_structs_capacity;
        self.storage.enums = world_enums_capacity;
        self.storage.fns = world_fns_capacity;
        self.storage.consts = world_consts_capacity;
        self.storage.tests = world_tests_capacity;
        self.storage.interfaces = world_interfaces_capacity;
        self.storage.conformances = world_conformances_capacity;
        self.modules.push(info);
        Ok(module_id)
    }

    fn register_function<M: Policy>(
        &mut self,
        meter: &M,
        module: &ast::Module,
        def: &ast::FnDef,
        registration: FunctionRegistration<'_, M::DiagnosticStaging>,
    ) -> Result<(), M::Error> {
        let FunctionRegistration {
            module_id,
            conformance,
            info,
            functions,
            function_capacity,
            sites,
            site_capacity,
            site_ids,
            site_id_capacity,
            site_id_hash_work,
            diagnostics,
        } = registration;
        let key = key_of_with(meter, &def.name)?;
        meter.work(meter.add(key.len(), 1)?)?;
        if info
            .values
            .get(&key)
            .is_some_and(|def| !matches!(def, ValueDef::Fns(_)))
        {
            meter.staged_diagnostic(
                diagnostics,
                "duplicate-name",
                def.name.span,
                format_args!(
                    "`{}` is already defined in this module, and not as a function",
                    def.name.text
                ),
            )?;
            meter.work(1)?;
            drop(key);
            return Ok(());
        }
        let id = FnId(meter.index(meter.add(self.fns.len(), functions.len())?)?);
        let (leading_names, leading_bounds): (&[String], &[TraitSet]) = match conformance {
            Some((_, info)) => (&info.generic_names, &info.bounds),
            None => (&[], &[]),
        };
        let value = record(meter, || {
            Ok(FnInfo {
                module: module_id,
                site: def.site,
                name: text(meter, &def.name.text)?,
                name_span: def.name.span,
                docs: text(meter, &def.docs)?,
                generics: meter.index(meter.add(leading_names.len(), def.generics.len())?)?,
                generic_names: generic_names_after(meter, leading_names, &def.generics)?,
                bounds: resolve_bounds_after_with(meter, module, leading_bounds, &def.generics)?,
                witnesses: vector(meter)?,
                conformance: conformance.map(|(id, _)| id),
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
        let site = (module_id, def.site);
        insert_staged_site(
            meter,
            site_ids,
            site_id_capacity,
            site_id_hash_work,
            def.site,
        )?;
        let site_entry = record(meter, || Ok((site, id)))?;
        push_staged(meter, sites, site_capacity, site_entry)?;
        meter.work(1)?;
        // `std.json`'s conformances are codecs, reached only through their
        // conformances: several of them share each requirement's signature.
        if conformance.is_some() && self.json_module == Some(module_id) {
            drop(key);
            push_staged(meter, functions, function_capacity, value)?;
            return Ok(());
        }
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
        meter.work(1)?;
        drop(key);
        push_staged(meter, functions, function_capacity, value)?;
        Ok(())
    }
}

fn check_type_name<M: Policy>(
    meter: &M,
    name: &ast::Name,
    info: &ModuleInfo,
    diagnostics: &mut M::DiagnosticStaging,
) -> Result<bool, M::Error> {
    for reserved in RESERVED_TYPE_NAMES {
        meter.work(1)?;
        if meter.text_eq(&name.text, reserved)? {
            meter.staged_diagnostic(
                diagnostics,
                "reserved-type-name",
                name.span,
                format_args!("`{}` is a built-in type name", name.text),
            )?;
            return Ok(false);
        }
    }
    meter.work(meter.add(name.text.len(), 1)?)?;
    if info.types.contains_key(&name.text) {
        meter.staged_diagnostic(
            diagnostics,
            "duplicate-name",
            name.span,
            format_args!("type `{}` is already defined in this module", name.text),
        )?;
        return Ok(false);
    }
    meter.work(meter.add(name.text.len(), 1)?)?;
    if info.interfaces.contains_key(&name.text) {
        meter.staged_diagnostic(
            diagnostics,
            "duplicate-name",
            name.span,
            format_args!(
                "interface `{}` is already defined in this module",
                name.text
            ),
        )?;
        return Ok(false);
    }
    Ok(true)
}

fn generic_names<M: Policy>(
    meter: &M,
    generics: &[ast::GenericParam],
) -> Result<Vec<String>, M::Error> {
    generic_names_after(meter, &[], generics)
}

fn push_staged<M: Policy, T>(
    meter: &M,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), M::Error> {
    meter.work(1)?;
    meter.grow(values, capacity, 1)?;
    values.push(value);
    Ok(())
}

fn declare_effect<M: Policy>(
    meter: &M,
    base: &Effects,
    effects: &mut effects::EffectDeclarations,
    module: ModuleId,
    def: &ast::EffectDef,
    diagnostics: &mut M::DiagnosticStaging,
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
    let outcome = effects.declare_for(base, meter, &path, (module, def.is_pub))?;
    meter.work(1)?;
    if outcome.is_none() {
        meter.staged_diagnostic(
            diagnostics,
            "duplicate-effect",
            def.span,
            format_args!("effect `{path}` is already declared"),
        )?;
    }
    meter.work(1)?;
    drop(path);
    Ok(())
}

/// An interface never takes a derived trait's name, so `T: Ord` always means
/// the trait.
fn check_interface_name<M: Policy>(
    meter: &M,
    name: &ast::Name,
    info: &ModuleInfo,
    diagnostics: &mut M::DiagnosticStaging,
) -> Result<bool, M::Error> {
    if meter.parse_trait(&name.text)?.is_some() {
        meter.staged_diagnostic(
            diagnostics,
            "reserved-interface-name",
            name.span,
            format_args!(
                "`{}` is a derived trait, so no interface takes its name: a bound `T: {}` always means the trait",
                name.text, name.text
            ),
        )?;
        return Ok(false);
    }
    check_type_name(meter, name, info, diagnostics)
}

/// An interface as registration knows it: its requirements' signatures are
/// lowered with the module's, once imports resolve.
fn interface_record<M: Policy>(
    meter: &M,
    module_id: ModuleId,
    module: &ast::Module,
    def: &ast::InterfaceDef,
    diagnostics: &mut M::DiagnosticStaging,
) -> Result<InterfaceInfo, M::Error> {
    let mut requirements: Vec<RequirementInfo> = vector(meter)?;
    let mut capacity = 0;
    for requirement in &def.requirements {
        meter.work(1)?;
        let mut repeated = false;
        if !requirement.name.text.is_empty() {
            for earlier in &requirements {
                meter.work(1)?;
                if meter.text_eq(&earlier.name, &requirement.name.text)? {
                    repeated = true;
                    break;
                }
            }
        }
        if repeated {
            meter.staged_diagnostic(
                diagnostics,
                "duplicate-name",
                requirement.name.span,
                format_args!(
                    "requirement `{}` is already declared in this interface",
                    requirement.name.text
                ),
            )?;
            continue;
        }
        let value = record(meter, || {
            Ok(RequirementInfo {
                name: text(meter, &requirement.name.text)?,
                name_span: requirement.name.span,
                docs: text(meter, &requirement.docs)?,
                params: vector(meter)?,
                ret: tuple(meter, vector(meter)?)?,
                declared_effects: EffectSet::new_for(meter)?,
                uses_span: requirement.uses.as_ref().map(|clause| clause.span),
                effect_params: vector(meter)?,
                span: requirement.span,
            })
        })?;
        push_staged(meter, &mut requirements, &mut capacity, value)?;
    }
    record(meter, || {
        Ok(InterfaceInfo {
            module: module_id,
            name: text(meter, &def.name.text)?,
            name_span: def.name.span,
            docs: text(meter, &def.docs)?,
            generics: meter.index(def.generics.len())?,
            generic_names: generic_names(meter, &def.generics)?,
            bounds: resolve_bounds_with(meter, module, &def.generics)?,
            requirements,
            is_pub: def.is_pub,
            span: def.span,
        })
    })
}

fn prepare_append<M: Policy, T>(
    meter: &M,
    target: &mut Vec<T>,
    capacity: &mut u64,
    additional: usize,
) -> Result<(), M::Error> {
    meter.grow(target, capacity, additional)
}

fn prepare_transfer_and_staging_retirement<M: Policy, T>(
    meter: &M,
    values: &[T],
) -> Result<(), M::Error> {
    meter.work(values.len())?;
    meter.work(1)
}

fn prepare_set_retirement<M: Policy, T>(meter: &M, values: &HashSet<T>) -> Result<(), M::Error> {
    meter.work(1)?;
    meter.work(values.len())
}

/// `leading` followed by the names `generics` declare.
fn generic_names_after<M: Policy>(
    meter: &M,
    leading: &[String],
    generics: &[ast::GenericParam],
) -> Result<Vec<String>, M::Error> {
    let mut names = vector(meter)?;
    let mut capacity = 0;
    for name in leading {
        meter.work(1)?;
        meter.grow(&mut names, &mut capacity, 1)?;
        names.push(text_record(meter, name)?);
    }
    for generic in generics {
        meter.work(1)?;
        meter.grow(&mut names, &mut capacity, 1)?;
        names.push(text_record(meter, &generic.name.text)?);
    }
    Ok(names)
}

fn insert_staged_site<M: Policy>(
    meter: &M,
    sites: &mut HashSet<ast::ItemId>,
    capacity: &mut u64,
    hash_work: &mut usize,
    site: ast::ItemId,
) -> Result<(), M::Error> {
    meter.work(1)?;
    let key_work = match site {
        ast::ItemId::Main => 1,
        ast::ItemId::Item(_) => 5,
    };
    meter.work(meter.add(key_work, 1)?)?;
    meter.nodes(1)?;
    let required = meter.add(sites.len(), 1)?;
    if required as u128 > u128::from(*capacity) {
        meter.work(*hash_work)?;
    }
    meter.grow_set(sites, capacity, 1)?;
    meter.prepay_retirement(1)?;
    assert!(sites.insert(site), "a prepared function site");
    *hash_work = meter.add(*hash_work, key_work)?;
    Ok(())
}

#[cfg(test)]
mod tests;
