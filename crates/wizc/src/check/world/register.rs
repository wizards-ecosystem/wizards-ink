use std::collections::HashSet;

use crate::ast;
use crate::check::effects::{self, EffectSet, Effects};
use crate::check::infer::TableStorage;
use crate::check::traits::{RESERVED_NAME, TraitSet};
use crate::check::transaction::TransferredVec;
use crate::check::types::materialize::Controlled;
use crate::check::types::{ConformanceId, InterfaceId};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::Diagnostic;
use wizir::ids::{ConstId, EnumId, FnId, ModuleId, StructId};
use wizir::span::Span;

use super::bootstrap;
use super::builtins::is_reserved_type_name;
use super::conformances::{ConformanceInfo, InterfaceInfo, RequirementInfo};
use super::declarations::{key_of_with, resolve_bounds_after_with, resolve_bounds_with};
use super::functions::FunctionSet;
use super::materialize::{record, set, text, text_record, tuple, vector};
use super::policy::DeclarationPolicy;
use super::storage::SiteStorage;
use super::{
    ConstInfo, EnumInfo, FnInfo, ModuleInfo, StructInfo, TestInfo, TypeDef, ValueDef, World,
};

struct FunctionRegistration<'conformance, D> {
    module_id: ModuleId,
    /// The conformance whose block declares the function: its parameters and bounds lead the function's own.
    conformance: Option<(ConformanceId, &'conformance ConformanceInfo)>,
    info: &'conformance mut ModuleInfo,
    functions: &'conformance mut Vec<FnInfo>,
    function_capacity: &'conformance mut u64,
    sites: &'conformance mut Vec<((ModuleId, wizir::ids::ItemId), FnId)>,
    site_capacity: &'conformance mut u64,
    site_ids: &'conformance mut HashSet<wizir::ids::ItemId>,
    site_id_capacity: &'conformance mut u64,
    site_id_hash_work: &'conformance mut usize,
    diagnostics: &'conformance mut D,
}

struct StagedModule {
    effects: effects::EffectDeclarations,
    conformances: Vec<ConformanceInfo>,
    conformances_capacity: u64,
    interfaces: Vec<InterfaceInfo>,
    interfaces_capacity: u64,
    tests: Vec<TestInfo>,
    tests_capacity: u64,
    consts: Vec<ConstInfo>,
    consts_capacity: u64,
    site_ids: HashSet<wizir::ids::ItemId>,
    site_ids_capacity: u64,
    site_ids_hash_work: usize,
    fn_sites: Vec<((ModuleId, wizir::ids::ItemId), FnId)>,
    fn_sites_capacity: u64,
    fns: Vec<FnInfo>,
    fns_capacity: u64,
    enums: Vec<EnumInfo>,
    enums_capacity: u64,
    structs: Vec<StructInfo>,
    structs_capacity: u64,
    info: ModuleInfo,
}

impl StagedModule {
    fn new<M: DeclarationPolicy>(meter: &M, name: &str) -> Result<Self, M::Error> {
        Ok(Self {
            info: bootstrap::module(meter, &[], name, &[])?,
            structs: vector(meter)?,
            structs_capacity: 0,
            enums: vector(meter)?,
            enums_capacity: 0,
            fns: vector(meter)?,
            fns_capacity: 0,
            fn_sites: vector(meter)?,
            fn_sites_capacity: 0,
            site_ids: set(meter)?,
            site_ids_capacity: 0,
            site_ids_hash_work: 0,
            consts: vector(meter)?,
            consts_capacity: 0,
            tests: vector(meter)?,
            tests_capacity: 0,
            interfaces: vector(meter)?,
            interfaces_capacity: 0,
            conformances: vector(meter)?,
            conformances_capacity: 0,
            effects: effects::EffectDeclarations::new_with(meter)?,
        })
    }
}

/// Sorts `values` by `place`, keeping the order of equals, and returns each old index's new one.
fn renumber<T>(values: &mut [T], place: impl Fn(&T) -> usize) -> Vec<u32> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by_key(|&old| place(&values[old]));
    let mut moved = vec![0; values.len()];
    for (new, old) in order.into_iter().enumerate() {
        moved[old] = new as u32;
    }
    values.sort_by_key(place);
    moved
}

struct WorldCapacities {
    modules: u64,
    structs: u64,
    enums: u64,
    fns: u64,
    consts: u64,
    tests: u64,
    interfaces: u64,
    conformances: u64,
}

impl World {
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

    /// Numbers a session's declarations in the order its entries brought them in, the prelude's first, so a later entry
    /// moves no id a kept value holds. It runs while only names and functions hold one.
    pub(in crate::check) fn number_session_in(
        &mut self,
        budget: &dyn Budget,
        modules: &[(String, &ast::Module)],
    ) -> Result<(), CompilerError> {
        let hosts = wizir::language::std_modules();
        let mut imported = vec![0; modules.len()];
        for (index, item) in modules[0].1.registered_items().iter().enumerate() {
            budget.work(1)?;
            let mut pending: Vec<_> = self.standard_import(item).into_iter().collect();
            while let Some(module) = pending.pop() {
                let at = module.0 as usize - hosts;
                if imported[at] != 0 {
                    continue;
                }
                imported[at] = index + 1;
                for item in modules[at].1.registered_items() {
                    budget.work(1)?;
                    pending.extend(self.standard_import(item));
                }
            }
        }
        let place = |module: ModuleId, item: u32| match (module.0 as usize).checked_sub(hosts) {
            None => 0,
            Some(0) => item as usize + 1,
            Some(at) => imported[at],
        };
        budget.work(
            4 * (self.structs.len()
                + self.enums.len()
                + self.interfaces.len()
                + self.conformances.len()
                + self.fns.len()) as u64,
        )?;
        let structs = renumber(&mut self.structs, |info| {
            place(info.module, info.item.unwrap_or(0))
        });
        let enums = renumber(&mut self.enums, |info| {
            place(info.module, info.item.unwrap_or(0))
        });
        let interfaces = renumber(&mut self.interfaces, |info| place(info.module, info.item));
        let conformances = renumber(&mut self.conformances, |info| place(info.module, info.item));
        for module in &mut self.modules {
            for def in module.types.values_mut() {
                match def {
                    TypeDef::Struct(id) => id.0 = structs[id.0 as usize],
                    TypeDef::Enum(id) => id.0 = enums[id.0 as usize],
                }
            }
            for id in module.interfaces.values_mut() {
                id.0 = interfaces[id.0 as usize];
            }
        }
        for id in self
            .fns
            .iter_mut()
            .filter_map(|info| info.conformance.as_mut())
        {
            id.0 = conformances[id.0 as usize];
        }
        budget.poll()
    }

    /// The standard module written in Wizzy that `item` imports.
    fn standard_import(&self, item: &ast::Item) -> Option<ModuleId> {
        let ast::Item::Import(import) = item else {
            return None;
        };
        let [root, name, ..] = import.path.as_slice() else {
            return None;
        };
        let at = crate::standard::MODULES
            .iter()
            .position(|source| source.imported_name() == name.text)?;
        (root.text == "std").then_some(self.standard_modules[at]?)
    }

    fn register_module_with<M: DeclarationPolicy>(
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
            (result, None) => result,
            (Ok(_), Some(_)) => unreachable!("a registered module retained diagnostic staging"),
            (Err(error), Some(staged)) => meter.finish_diagnostic_staging(staged, Err(error)),
        }
    }

    fn register_module_staged_with<M: DeclarationPolicy>(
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
        let mut staged = StagedModule::new(meter, name)?;
        for (index, item) in module.registered_items().iter().enumerate() {
            meter.work(1)?;
            match item {
                ast::Item::Struct(def) => {
                    self.stage_struct(
                        meter,
                        module_id,
                        (module, index),
                        def,
                        &mut staged,
                        staged_diagnostics,
                    )?;
                }
                ast::Item::Enum(def) => {
                    self.stage_enum(
                        meter,
                        module_id,
                        (module, index),
                        def,
                        &mut staged,
                        staged_diagnostics,
                    )?;
                }
                ast::Item::Fn(def) => {
                    self.stage_function(
                        meter,
                        module_id,
                        module,
                        def,
                        &mut staged,
                        staged_diagnostics,
                    )?;
                }
                ast::Item::Const(def) => {
                    self.stage_const(
                        meter,
                        (module_id, index),
                        def,
                        &mut staged,
                        staged_diagnostics,
                    )?;
                }
                ast::Item::Effect(def) => {
                    declare_effect(
                        meter,
                        &self.effects,
                        &mut staged.effects,
                        module_id,
                        def,
                        staged_diagnostics,
                    )?;
                }
                ast::Item::Test(def) => stage_test(meter, module_id, def, &mut staged)?,
                ast::Item::Import(_) => {}
                ast::Item::Foreign(def) => stage_foreign(meter, module, def, staged_diagnostics)?,
                ast::Item::Interface(def) => {
                    self.stage_interface(
                        meter,
                        module_id,
                        (module, index),
                        def,
                        &mut staged,
                        staged_diagnostics,
                    )?;
                }
                ast::Item::Conform(def) => {
                    stage_conformance(meter, module_id, module, index, def, &mut staged)?;
                }
            }
        }
        let capacities = self.reserve_for_staged(meter, &staged)?;
        let prepared_sites =
            self.storage
                .fn_sites
                .prepare(meter, &mut self.fn_sites, &staged.fn_sites)?;
        staged.effects.prepare(meter, &mut self.effects)?;
        prepare_staged_retirement(meter, &staged)?;
        meter.work(1)?;
        let prepared_trait_tables = self.prepare_unsettle_trait_tables_with(meter)?;
        let staged_diagnostics = diagnostic_staging
            .take()
            .expect("prepared module diagnostic staging");
        let prepared_diagnostics =
            meter.prepare_diagnostics(diagnostics, storage, staged_diagnostics)?;
        meter.commit_diagnostics(prepared_diagnostics)?;

        self.commit_unsettle_trait_tables(prepared_trait_tables);
        self.commit_staged_module(staged, &capacities, prepared_sites);
        Ok(module_id)
    }

    fn stage_struct<M: DeclarationPolicy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        (module, index): (&ast::Module, usize),
        def: &ast::StructDef,
        staged: &mut StagedModule,
        diagnostics: &mut M::DiagnosticStaging,
    ) -> Result<(), M::Error> {
        let info = &mut staged.info;
        if !check_type_name(meter, &def.name, info, diagnostics)? {
            return Ok(());
        }
        let id = StructId(meter.index(meter.add(self.structs.len(), staged.structs.len())?)?);
        let transfers = module.transfers(index, &def.name.text);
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
                public: def.public,
                opaque: def.opaque,
                resource: def.resource,
                task_bound: def.resource && module.wrapped_by(index).is_some() && !transfers,
                generated: module.is_generated_item(index),
                sealed: super::Sealed {
                    transfer: transfers,
                    ..super::Sealed::NONE
                },
                close: None,
                span: def.span,
                item: Some(meter.index(index)?),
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
        push_staged(
            meter,
            &mut staged.structs,
            &mut staged.structs_capacity,
            value,
        )?;
        Ok(())
    }

    fn stage_enum<M: DeclarationPolicy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        (module, index): (&ast::Module, usize),
        def: &ast::EnumDef,
        staged: &mut StagedModule,
        diagnostics: &mut M::DiagnosticStaging,
    ) -> Result<(), M::Error> {
        let info = &mut staged.info;
        if !check_type_name(meter, &def.name, info, diagnostics)? {
            return Ok(());
        }
        let id = EnumId(meter.index(meter.add(self.enums.len(), staged.enums.len())?)?);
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
                public: def.public,
                opaque: def.opaque,
                span: def.span,
                item: Some(meter.index(index)?),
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
        push_staged(meter, &mut staged.enums, &mut staged.enums_capacity, value)?;
        Ok(())
    }

    fn stage_function<M: DeclarationPolicy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        module: &ast::Module,
        def: &ast::FnDef,
        staged: &mut StagedModule,
        diagnostics: &mut M::DiagnosticStaging,
    ) -> Result<(), M::Error> {
        let mut conformance = None;
        if let Some(item) = def.conformance {
            for (position, info) in staged.conformances.iter().enumerate() {
                meter.work(1)?;
                if info.item == item {
                    let id =
                        ConformanceId(meter.index(meter.add(self.conformances.len(), position)?)?);
                    conformance = Some((id, info));
                    break;
                }
            }
        }
        // `check_overloads` tells a name's several functions apart once signatures exist.
        self.register_function(
            meter,
            module,
            def,
            FunctionRegistration {
                module_id,
                conformance,
                info: &mut staged.info,
                functions: &mut staged.fns,
                function_capacity: &mut staged.fns_capacity,
                sites: &mut staged.fn_sites,
                site_capacity: &mut staged.fn_sites_capacity,
                site_ids: &mut staged.site_ids,
                site_id_capacity: &mut staged.site_ids_capacity,
                site_id_hash_work: &mut staged.site_ids_hash_work,
                diagnostics,
            },
        )
    }

    fn stage_const<M: DeclarationPolicy>(
        &self,
        meter: &M,
        (module_id, index): (ModuleId, usize),
        def: &ast::ConstDef,
        staged: &mut StagedModule,
        diagnostics: &mut M::DiagnosticStaging,
    ) -> Result<(), M::Error> {
        let info = &mut staged.info;
        let key = key_of_with(meter, &def.name)?;
        meter.work(meter.add(key.len(), 1)?)?;
        if info.values.contains_key(&key) {
            meter.staged_diagnostic(
                diagnostics,
                "duplicate-name",
                def.name.span,
                format_args!("`{}` is already defined in this module", def.name.text),
            )?;
            meter.work(1)?;
            drop(key);
            return Ok(());
        }
        let id = ConstId(meter.index(meter.add(self.consts.len(), staged.consts.len())?)?);
        let value = record(meter, || {
            Ok(ConstInfo {
                module: module_id,
                name: text(meter, &def.name.text)?,
                name_span: def.name.span,
                docs: text(meter, &def.docs)?,
                annotation: None,
                value: def.value,
                public: def.public,
                span: def.span,
                item: meter.index(index)?,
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
        push_staged(
            meter,
            &mut staged.consts,
            &mut staged.consts_capacity,
            value,
        )?;
        Ok(())
    }

    fn stage_interface<M: DeclarationPolicy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        (module, index): (&ast::Module, usize),
        def: &ast::InterfaceDef,
        staged: &mut StagedModule,
        diagnostics: &mut M::DiagnosticStaging,
    ) -> Result<(), M::Error> {
        let info = &mut staged.info;
        if !check_interface_name(meter, &def.name, info, diagnostics)? {
            return Ok(());
        }
        let id =
            InterfaceId(meter.index(meter.add(self.interfaces.len(), staged.interfaces.len())?)?);
        let value = interface_record(meter, module_id, (module, index), def, diagnostics)?;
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
            &mut staged.interfaces,
            &mut staged.interfaces_capacity,
            value,
        )?;
        Ok(())
    }

    fn reserve_for_staged<M: DeclarationPolicy>(
        &mut self,
        meter: &M,
        staged: &StagedModule,
    ) -> Result<WorldCapacities, M::Error> {
        let mut capacities = WorldCapacities {
            modules: self.storage.modules,
            structs: self.storage.structs,
            enums: self.storage.enums,
            fns: self.storage.fns,
            consts: self.storage.consts,
            tests: self.storage.tests,
            interfaces: self.storage.interfaces,
            conformances: self.storage.conformances,
        };
        meter.grow(&mut self.modules, &mut capacities.modules, 1)?;
        meter.grow(
            &mut self.structs,
            &mut capacities.structs,
            staged.structs.len(),
        )?;
        meter.grow(&mut self.enums, &mut capacities.enums, staged.enums.len())?;
        meter.grow(&mut self.fns, &mut capacities.fns, staged.fns.len())?;
        meter.grow(
            &mut self.consts,
            &mut capacities.consts,
            staged.consts.len(),
        )?;
        meter.grow(&mut self.tests, &mut capacities.tests, staged.tests.len())?;
        meter.grow(
            &mut self.interfaces,
            &mut capacities.interfaces,
            staged.interfaces.len(),
        )?;
        meter.grow(
            &mut self.conformances,
            &mut capacities.conformances,
            staged.conformances.len(),
        )?;
        Ok(capacities)
    }

    fn commit_staged_module(
        &mut self,
        mut staged: StagedModule,
        capacities: &WorldCapacities,
        prepared_sites: SiteStorage,
    ) {
        staged.effects.commit(&mut self.effects);
        self.structs.append(&mut staged.structs);
        self.enums.append(&mut staged.enums);
        self.fns.append(&mut staged.fns);
        self.consts.append(&mut staged.consts);
        self.tests.append(&mut staged.tests);
        self.interfaces.append(&mut staged.interfaces);
        self.conformances.append(&mut staged.conformances);
        self.storage
            .fn_sites
            .commit(&mut self.fn_sites, &mut staged.fn_sites, prepared_sites);
        self.storage.modules = capacities.modules;
        self.storage.structs = capacities.structs;
        self.storage.enums = capacities.enums;
        self.storage.fns = capacities.fns;
        self.storage.consts = capacities.consts;
        self.storage.tests = capacities.tests;
        self.storage.interfaces = capacities.interfaces;
        self.storage.conformances = capacities.conformances;
        self.modules.push(staged.info);
    }

    fn register_function<M: DeclarationPolicy>(
        &self,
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
        let value = unsigned_fn_info(meter, module, def, module_id, conformance)?;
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
        // `std.json`'s conformance functions share each requirement's signature and are reached only through their conformances.
        if conformance.is_some() && self.json_module == Some(module_id) {
            drop(key);
            push_staged(meter, functions, function_capacity, value)?;
            return Ok(());
        }
        meter.work(meter.add(key.len(), 1)?)?;
        match info.values.get_mut(&key) {
            Some(ValueDef::Fns(set)) => set.push_with(meter, || id)?,
            _ => {
                info.storage
                    .values
                    .insert(meter, &mut info.values, &key, || {
                        record(meter, || {
                            let mut set = FunctionSet::new_with(meter)?;
                            set.push_with(meter, || id)?;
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

fn stage_foreign<M: DeclarationPolicy>(
    meter: &M,
    module: &ast::Module,
    def: &ast::ForeignDef,
    diagnostics: &mut M::DiagnosticStaging,
) -> Result<(), M::Error> {
    meter.work(foreign_work(def))?;
    for finding in crate::foreign::contract::validate(def, module) {
        meter.staged_diagnostic(
            diagnostics,
            finding.code,
            finding.span,
            format_args!("{}", finding.message),
        )?;
    }
    Ok(())
}

fn foreign_work(def: &ast::ForeignDef) -> usize {
    fn size(member: &ast::ForeignMember) -> usize {
        1 + member.params.len()
            + member.clauses.len()
            + member.methods.iter().map(size).sum::<usize>()
    }
    8 * (1 + def.clauses.len() + def.members.iter().map(size).sum::<usize>())
}

fn declare_effect<M: DeclarationPolicy>(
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
    let outcome = effects.declare_with(meter, base, &path, (module, def.public))?;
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

fn stage_test<M: DeclarationPolicy>(
    meter: &M,
    module_id: ModuleId,
    def: &ast::TestDef,
    staged: &mut StagedModule,
) -> Result<(), M::Error> {
    let value = record(meter, || {
        Ok(TestInfo {
            module: module_id,
            name: text(meter, &def.name)?,
            body: def.body,
            span: def.span,
        })
    })?;
    push_staged(meter, &mut staged.tests, &mut staged.tests_capacity, value)
}

fn stage_conformance<M: DeclarationPolicy>(
    meter: &M,
    module_id: ModuleId,
    module: &ast::Module,
    index: usize,
    def: &ast::ConformDef,
    staged: &mut StagedModule,
) -> Result<(), M::Error> {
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
            bounds: resolve_bounds_after_with(meter, module, &[], &def.generics)?,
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
        &mut staged.conformances,
        &mut staged.conformances_capacity,
        value,
    )
}

fn prepare_staged_retirement<M: DeclarationPolicy>(
    meter: &M,
    staged: &StagedModule,
) -> Result<(), M::Error> {
    prepare_transfer_and_staging_retirement(meter, &staged.structs)?;
    prepare_transfer_and_staging_retirement(meter, &staged.enums)?;
    prepare_transfer_and_staging_retirement(meter, &staged.fns)?;
    prepare_transfer_and_staging_retirement(meter, &staged.fn_sites)?;
    prepare_set_retirement(meter, &staged.site_ids)?;
    prepare_transfer_and_staging_retirement(meter, &staged.consts)?;
    prepare_transfer_and_staging_retirement(meter, &staged.tests)?;
    prepare_transfer_and_staging_retirement(meter, &staged.interfaces)?;
    prepare_transfer_and_staging_retirement(meter, &staged.conformances)
}

fn check_type_name<M: DeclarationPolicy>(
    meter: &M,
    name: &ast::Name,
    info: &ModuleInfo,
    diagnostics: &mut M::DiagnosticStaging,
) -> Result<bool, M::Error> {
    if is_reserved_type_name(meter, &name.text)? {
        meter.staged_diagnostic(
            diagnostics,
            "reserved-type-name",
            name.span,
            format_args!("`{}` is a built-in type name", name.text),
        )?;
        return Ok(false);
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

fn generic_names<M: DeclarationPolicy>(
    meter: &M,
    generics: &[ast::GenericParam],
) -> Result<Vec<String>, M::Error> {
    generic_names_after(meter, &[], generics)
}

fn push_staged<M: DeclarationPolicy, T>(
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

/// An interface never takes a derived trait's name, so `T: Ord` always means the trait.
fn check_interface_name<M: DeclarationPolicy>(
    meter: &M,
    name: &ast::Name,
    info: &ModuleInfo,
    diagnostics: &mut M::DiagnosticStaging,
) -> Result<bool, M::Error> {
    if name.text == RESERVED_NAME {
        meter.staged_diagnostic(
            diagnostics,
            "reserved-interface-name",
            name.span,
            format_args!(
                "`{RESERVED_NAME}` is reserved for `Shared` and graph domains, so no interface takes its name"
            ),
        )?;
        return Ok(false);
    }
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

/// An interface as registration knows it: its requirements' signatures are lowered once imports resolve.
fn interface_record<M: DeclarationPolicy>(
    meter: &M,
    module_id: ModuleId,
    (module, index): (&ast::Module, usize),
    def: &ast::InterfaceDef,
    diagnostics: &mut M::DiagnosticStaging,
) -> Result<InterfaceInfo, M::Error> {
    let mut requirements: Vec<RequirementInfo> = vector(meter)?;
    let mut capacity = 0;
    for (position, requirement) in def.requirements.iter().enumerate() {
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
                return_type: tuple(meter, vector(meter)?)?,
                declared_effects: EffectSet::new_with(meter)?,
                uses_span: requirement.uses.as_ref().map(|clause| clause.span),
                effect_params: vector(meter)?,
                span: requirement.span,
                position: meter.index(position)?,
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
            public: def.public,
            span: def.span,
            item: meter.index(index)?,
        })
    })
}

fn unsigned_fn_info<M: DeclarationPolicy>(
    meter: &M,
    module: &ast::Module,
    def: &ast::FnDef,
    module_id: ModuleId,
    conformance: Option<(ConformanceId, &ConformanceInfo)>,
) -> Result<FnInfo, M::Error> {
    let (leading_names, leading_bounds): (&[String], &[TraitSet]) = match conformance {
        Some((_, info)) => (&info.generic_names, &info.bounds),
        None => (&[], &[]),
    };
    record(meter, || {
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
            return_type: tuple(meter, vector(meter)?)?,
            declared_effects: EffectSet::new_with(meter)?,
            uses_span: def.uses.as_ref().map(|clause| clause.span),
            signature_end: def.signature_end,
            effect_params: vector(meter)?,
            body: def.body,
            public: def.public,
            span: def.span,
        })
    })
}

fn insert_staged_site<M: DeclarationPolicy>(
    meter: &M,
    sites: &mut HashSet<wizir::ids::ItemId>,
    capacity: &mut u64,
    hash_work: &mut usize,
    site: wizir::ids::ItemId,
) -> Result<(), M::Error> {
    meter.work(1)?;
    let key_work = match site {
        wizir::ids::ItemId::Main => 1,
        wizir::ids::ItemId::Item(_) => 5,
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

fn prepare_transfer_and_staging_retirement<M: DeclarationPolicy, T>(
    meter: &M,
    values: &[T],
) -> Result<(), M::Error> {
    meter.work(values.len())?;
    meter.work(1)
}

fn prepare_set_retirement<M: DeclarationPolicy, T>(
    meter: &M,
    values: &HashSet<T>,
) -> Result<(), M::Error> {
    meter.work(1)?;
    meter.work(values.len())
}

/// `leading` followed by the names `generics` declare.
fn generic_names_after<M: DeclarationPolicy>(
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
