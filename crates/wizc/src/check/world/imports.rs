use std::collections::{HashMap, HashSet};

use crate::ast;
use crate::check::infer::TableStorage;
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::diagnostics::Diagnostic;
use crate::naming::NameClass;

use super::policy::Policy;
use super::{InterfaceId, ModuleId, STD_MODULES, TypeDef, World};

#[cfg(test)]
mod tests;

enum ImportTarget {
    Module(ModuleId),
    Type(TypeDef),
    Interface(InterfaceId),
}

struct Declared<'a> {
    names: HashSet<&'a str>,
    capacity: u64,
    key_bytes: usize,
}

impl<'a> Declared<'a> {
    fn new<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        let declared = Self {
            names: HashSet::new(),
            capacity: 0,
            key_bytes: 0,
        };
        meter.poll()?;
        Ok(declared)
    }

    fn insert<M: Producer>(&mut self, meter: &M, name: &'a str) -> Result<bool, M::Error> {
        meter.work(meter.add(1, name.len())?)?;
        if self.names.contains(name) {
            meter.poll()?;
            return Ok(false);
        }
        let required = meter.add(self.names.len(), 1)?;
        let key_bytes = meter.add(self.key_bytes, name.len())?;
        meter.nodes(1)?;
        if required as u64 > self.capacity {
            meter.work(self.key_bytes)?;
        }
        meter.grow_set(&mut self.names, &mut self.capacity, 1)?;
        meter.prepay_retirement(1)?;
        meter.work(meter.add(1, name.len())?)?;
        meter.work(1)?;
        meter.poll()?;
        self.names.insert(name);
        self.key_bytes = key_bytes;
        Ok(true)
    }

    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.work(self.names.len())?;
        meter.work(meter.add(1, self.names.len())?)?;
        meter.poll()
    }
}

impl World {
    pub fn resolve_imports(
        &mut self,
        module_id: ModuleId,
        module: &ast::Module,
        user_modules: &HashMap<String, ModuleId>,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        ordinary(self.resolve_imports_with(
            &Ordinary,
            module_id,
            module,
            user_modules,
            diagnostics,
            &(),
        ));
    }

    pub(crate) fn resolve_imports_in(
        &mut self,
        budget: &dyn Budget,
        module_id: ModuleId,
        module: &ast::Module,
        user_modules: &HashMap<String, ModuleId>,
        diagnostics: &mut Vec<Diagnostic>,
        bank: &TableStorage,
    ) -> Result<(), CompilerError> {
        self.resolve_imports_with(
            &Controlled(budget),
            module_id,
            module,
            user_modules,
            diagnostics,
            bank,
        )
    }

    fn resolve_imports_with<M: Policy>(
        &mut self,
        meter: &M,
        module_id: ModuleId,
        module: &ast::Module,
        user_modules: &HashMap<String, ModuleId>,
        diagnostics: &mut Vec<Diagnostic>,
        bank: &M::Diagnostics,
    ) -> Result<(), M::Error> {
        let mut declared = Declared::new(meter)?;
        for item in &module.items {
            meter.work(1)?;
            let ast::Item::Import(import) = item else {
                continue;
            };
            meter.work(1)?;
            let written = import.bound_name();
            let marked = written.is_none();
            let binding = if marked {
                meter.work(1)?;
                import.recovered_name()
            } else {
                written
            };
            let Some(binding) = binding else { continue };
            meter.work(1)?;
            let alias = binding.text.as_str();
            if !marked && !declared.insert(meter, alias)? {
                meter.diagnostic(
                    diagnostics,
                    bank,
                    "duplicate-name",
                    binding.span,
                    format_args!("import binding `{alias}` is already declared in this module"),
                )?;
                continue;
            }
            meter.work(1)?;
            let info = &self.modules[module_id.0 as usize];
            meter.work(meter.add(1, alias.len())?)?;
            let collision = if info.values.contains_key(alias) {
                true
            } else {
                meter.work(meter.add(1, alias.len())?)?;
                if info.types.contains_key(alias) {
                    true
                } else {
                    meter.work(meter.add(1, alias.len())?)?;
                    info.interfaces.contains_key(alias)
                }
            };
            if collision {
                if !marked {
                    meter.diagnostic(
                        diagnostics,
                        bank,
                        "duplicate-name",
                        binding.span,
                        format_args!("`{alias}` is already defined in this module"),
                    )?;
                }
                continue;
            }
            let target = self.import_target_with(meter, import, user_modules, diagnostics, bank)?;
            meter.work(1)?;
            let info = &mut self.modules[module_id.0 as usize];
            match (marked, target) {
                (true, Some(ImportTarget::Module(id))) => {
                    info.storage.marked_imports.insert(
                        meter,
                        &mut info.marked_imports,
                        alias,
                        || {
                            meter.work(2)?;
                            meter.nodes(2)?;
                            meter.prepay_retirement(2)?;
                            Ok(Some(id))
                        },
                    )?;
                }
                (true, _) => {
                    info.storage.marked_imports.insert(
                        meter,
                        &mut info.marked_imports,
                        alias,
                        || {
                            meter.work(1)?;
                            meter.nodes(1)?;
                            meter.prepay_retirement(1)?;
                            Ok(None)
                        },
                    )?;
                }
                (false, Some(ImportTarget::Module(id))) => {
                    meter.work(meter.add(1, alias.len())?)?;
                    assert!(
                        !info.imports.contains_key(alias),
                        "an import binding was overwritten"
                    );
                    info.storage
                        .imports
                        .insert(meter, &mut info.imports, alias, || {
                            meter.work(1)?;
                            meter.nodes(1)?;
                            meter.prepay_retirement(1)?;
                            Ok(id)
                        })?;
                }
                (false, Some(ImportTarget::Type(def))) => {
                    info.storage
                        .types
                        .insert(meter, &mut info.types, alias, || {
                            meter.work(1)?;
                            meter.nodes(1)?;
                            meter.prepay_retirement(1)?;
                            Ok(def)
                        })?;
                }
                (false, Some(ImportTarget::Interface(_)))
                    if meter.parse_trait(alias)?.is_some() =>
                {
                    meter.diagnostic(
                        diagnostics,
                        bank,
                        "reserved-interface-name",
                        binding.span,
                        format_args!(
                            "`{alias}` is a derived trait, so no interface takes its name, imported or declared: a bound `T: {alias}` always means the trait"
                        ),
                    )?;
                }
                (false, Some(ImportTarget::Interface(id))) => {
                    info.storage
                        .interfaces
                        .insert(meter, &mut info.interfaces, alias, || {
                            meter.work(1)?;
                            meter.nodes(1)?;
                            meter.prepay_retirement(1)?;
                            Ok(id)
                        })?;
                }
                (false, None) => {}
            }
        }
        declared.prepare_drop(meter)?;
        meter.poll()
    }

    fn import_target_with<M: Policy>(
        &self,
        meter: &M,
        import: &ast::Import,
        user_modules: &HashMap<String, ModuleId>,
        diagnostics: &mut Vec<Diagnostic>,
        bank: &M::Diagnostics,
    ) -> Result<Option<ImportTarget>, M::Error> {
        meter.work(1)?;
        let (module_path, type_name) = match import.path.split_last() {
            Some((last, prefix))
                if !prefix.is_empty()
                    && meter.is_canonical(&last.text, NameClass::UpperCamel)? =>
            {
                (prefix, Some(last.text.as_str()))
            }
            _ => (&import.path[..], None),
        };
        let id = match module_path {
            [root, name] if meter.text_eq(&root.text, "std")? => {
                match self.std_module_id_with(meter, &name.text)? {
                    Some(id) => id,
                    None => {
                        let name = &name.text;
                        meter.diagnostic(
                            diagnostics,
                            bank,
                            "unknown-module",
                            import.span,
                            format_args!("`std.{name}` does not exist yet \u{2014} std has fs, env, io, time, random"),
                        )?;
                        return Ok(None);
                    }
                }
            }
            [name] => {
                let name = &name.text;
                meter.work(meter.add(1, name.len())?)?;
                match user_modules.get(name) {
                    Some(id) => {
                        meter.work(1)?;
                        *id
                    }
                    None => {
                        meter.diagnostic(
                            diagnostics,
                            bank,
                            "unknown-module",
                            import.span,
                            format_args!("cannot find module `{name}` \u{2014} expected `{name}.wzi` in this project"),
                        )?;
                        return Ok(None);
                    }
                }
            }
            _ => {
                meter.diagnostic(
                    diagnostics,
                    bank,
                    "unknown-module",
                    import.span,
                    format_args!("imports are `import std.<module> as <name>`, `import <project_module> as <name>`, or either followed by `.<Type>`"),
                )?;
                return Ok(None);
            }
        };
        let Some(type_name) = type_name else {
            meter.poll()?;
            return Ok(Some(ImportTarget::Module(id)));
        };
        let found = self.declared_type_with(meter, id, type_name)?;
        if let Some(def) = found
            && self.type_is_pub_with(meter, def)?
        {
            meter.poll()?;
            return Ok(Some(ImportTarget::Type(def)));
        }
        let interface = if found.is_none() {
            self.declared_interface_with(meter, id, type_name)?
        } else {
            None
        };
        if let Some(interface) = interface
            && self.interface_info(interface).is_pub
        {
            meter.poll()?;
            return Ok(Some(ImportTarget::Interface(interface)));
        }
        meter.work(1)?;
        let module_name = &self.modules[id.0 as usize].name;
        if found.is_some() || interface.is_some() {
            meter.diagnostic(
                diagnostics,
                bank,
                "unknown-type",
                import.span,
                format_args!("`{type_name}` is not `pub` in `{module_name}`"),
            )?;
        } else {
            meter.diagnostic(
                diagnostics,
                bank,
                "unknown-type",
                import.span,
                format_args!("`{module_name}` has no type or interface `{type_name}`"),
            )?;
        }
        Ok(None)
    }

    pub fn std_module_id(&self, name: &str) -> Option<ModuleId> {
        ordinary(self.std_module_id_with(&Ordinary, name))
    }

    fn std_module_id_with<M: Materializer>(
        &self,
        meter: &M,
        name: &str,
    ) -> Result<Option<ModuleId>, M::Error> {
        meter.work(1)?;
        for (index, info) in self.modules[..STD_MODULES].iter().enumerate() {
            meter.work(1)?;
            if meter.text_eq(&info.name, name)? && !meter.text_eq(name, "std")? {
                meter.work(1)?;
                meter.poll()?;
                return Ok(Some(ModuleId(meter.index(index)?)));
            }
        }
        meter.poll()?;
        Ok(None)
    }

    pub fn declared_type(&self, module: ModuleId, name: &str) -> Option<TypeDef> {
        ordinary(self.declared_type_with(&Ordinary, module, name))
    }

    fn declared_type_with<M: Materializer>(
        &self,
        meter: &M,
        module: ModuleId,
        name: &str,
    ) -> Result<Option<TypeDef>, M::Error> {
        meter.work(1)?;
        let info = self.module(module);
        meter.work(meter.add(1, name.len())?)?;
        let Some(def) = info.types.get(name) else {
            meter.poll()?;
            return Ok(None);
        };
        meter.work(1)?;
        let def = *def;
        meter.work(1)?;
        let owner = match def {
            TypeDef::Struct(id) => self.struct_info(id).module,
            TypeDef::Enum(id) => self.enum_info(id).module,
        };
        meter.work(1)?;
        let result = (owner == module).then_some(def);
        meter.poll()?;
        Ok(result)
    }

    /// The interface `module` itself declares under `name`.
    fn declared_interface_with<M: Materializer>(
        &self,
        meter: &M,
        module: ModuleId,
        name: &str,
    ) -> Result<Option<InterfaceId>, M::Error> {
        meter.work(meter.add(1, name.len())?)?;
        let found = self
            .module(module)
            .interfaces
            .get(name)
            .copied()
            .filter(|id| self.interface_info(*id).module == module);
        meter.poll()?;
        Ok(found)
    }

    pub fn type_is_pub(&self, def: TypeDef) -> bool {
        ordinary(self.type_is_pub_with(&Ordinary, def))
    }

    fn type_is_pub_with<M: Materializer>(&self, meter: &M, def: TypeDef) -> Result<bool, M::Error> {
        meter.work(1)?;
        let result = match def {
            TypeDef::Struct(id) => self.struct_info(id).is_pub,
            TypeDef::Enum(id) => self.enum_info(id).is_pub,
        };
        meter.poll()?;
        Ok(result)
    }
}
