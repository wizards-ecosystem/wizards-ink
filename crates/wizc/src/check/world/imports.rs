use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::ast;
use crate::check::infer::TableStorage;
use crate::check::traits::RESERVED_NAME;
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::Diagnostic;
use crate::naming::NameClass;
use crate::span::Span;

use super::builtins::is_reserved_type_name;
use super::materialize::record;
use super::policy::DeclarationPolicy;
use super::{InterfaceId, ModuleId, ModuleInfo, STD_MODULES, TypeDef, World};

/// Every module `import std.<module>` can name: the built-in ones, then the ones written in Wizzy.
struct StdModuleNames<'world>(&'world [ModuleInfo]);

impl fmt::Display for StdModuleNames<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let built_in = self.0.iter().map(|module| module.name.as_str());
        let written = crate::standard::MODULES
            .iter()
            .map(|source| source.imported_name());
        for (index, name) in built_in.chain(written).enumerate() {
            if index > 0 {
                formatter.write_str(", ")?;
            }
            formatter.write_str(name)?;
        }
        Ok(())
    }
}

/// The module names an import can reach: the importing module's package and the program's modules by name.
struct Modules<'names> {
    owner: &'names str,
    by_name: &'names HashMap<String, ModuleId>,
    packages: Option<&'names crate::package::Packages>,
}

#[derive(Clone, Copy)]
enum ImportTarget {
    Module(ModuleId),
    Type(TypeDef),
    Interface(InterfaceId),
}

struct Declared<'names> {
    names: HashSet<&'names str>,
    capacity: u64,
    key_bytes: usize,
}

impl<'names> Declared<'names> {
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

    fn insert<M: Producer>(&mut self, meter: &M, name: &'names str) -> Result<bool, M::Error> {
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

    pub(in crate::check) fn resolve_imports_in(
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

    /// The prelude names `fs.File`, the process resources and the network resources without an import edge, since the standard source's own references are not the program's.
    pub(in crate::check) fn bind_prelude_std_in(
        &mut self,
        budget: &dyn Budget,
        prelude: ModuleId,
    ) -> Result<(), CompilerError> {
        let meter = &Controlled(budget);
        for name in ["fs", "process", "net"] {
            let Some(module) = self.std_module_id_with(meter, name)? else {
                continue;
            };
            let info = &mut self.modules[prelude.0 as usize];
            info.storage
                .imports
                .insert(meter, &mut info.imports, name, || {
                    record(meter, || Ok(module))
                })?;
        }
        Ok(())
    }

    pub fn std_module_id(&self, name: &str) -> Option<ModuleId> {
        ordinary(self.std_module_id_with(&Ordinary, name))
    }

    pub fn declared_type(&self, module: ModuleId, name: &str) -> Option<TypeDef> {
        ordinary(self.declared_type_with(&Ordinary, module, name))
    }

    pub fn type_is_pub(&self, def: TypeDef) -> bool {
        ordinary(self.type_is_pub_with(&Ordinary, def))
    }

    fn resolve_imports_with<M: DeclarationPolicy>(
        &mut self,
        meter: &M,
        module_id: ModuleId,
        module: &ast::Module,
        user_modules: &HashMap<String, ModuleId>,
        diagnostics: &mut Vec<Diagnostic>,
        bank: &M::Diagnostics,
    ) -> Result<(), M::Error> {
        let mut declared = Declared::new(meter)?;
        let owner = crate::package::owner_of(&self.modules[module_id.0 as usize].name).to_string();
        let packages = self.packages.clone();
        for item in module.written_items() {
            meter.work(1)?;
            let ast::Item::Import(import) = item else {
                continue;
            };
            meter.work(1)?;
            let Some(binding) = import.bound_name() else {
                continue;
            };
            meter.work(1)?;
            let alias = binding.text.as_str();
            if !declared.insert(meter, alias)? {
                meter.diagnostic(
                    diagnostics,
                    bank,
                    "duplicate-import",
                    binding.span,
                    format_args!(
                        "another import already binds `{alias}`: give one of them its own name with `as`"
                    ),
                )?;
                continue;
            }
            meter.work(1)?;
            let info = &self.modules[module_id.0 as usize];
            let collision = import_name_taken(meter, info, alias)?;
            if collision {
                meter.diagnostic(
                    diagnostics,
                    bank,
                    "import-name-taken",
                    binding.span,
                    format_args!(
                        "this module declares `{alias}`, so the import cannot bind it: give the import its own name with `as`"
                    ),
                )?;
                continue;
            }
            let modules = Modules {
                owner: &owner,
                by_name: user_modules,
                packages: packages.as_deref(),
            };
            let target = self.import_target_with(meter, import, &modules, diagnostics, bank)?;
            meter.work(1)?;
            let info = &mut self.modules[module_id.0 as usize];
            bind_import(meter, info, alias, binding.span, target, diagnostics, bank)?;
        }
        declared.prepare_drop(meter)?;
        meter.poll()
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

    fn type_is_pub_with<M: Materializer>(&self, meter: &M, def: TypeDef) -> Result<bool, M::Error> {
        meter.work(1)?;
        let result = match def {
            TypeDef::Struct(id) => self.struct_info(id).public,
            TypeDef::Enum(id) => self.enum_info(id).public,
        };
        meter.poll()?;
        Ok(result)
    }

    fn import_target_with<M: DeclarationPolicy>(
        &self,
        meter: &M,
        import: &ast::Import,
        modules: &Modules<'_>,
        diagnostics: &mut Vec<Diagnostic>,
        bank: &M::Diagnostics,
    ) -> Result<Option<ImportTarget>, M::Error> {
        meter.work(1)?;
        let (module_path, type_name) = match import.path.split_last() {
            Some((last, prefix))
                if !prefix.is_empty()
                    && meter.is_canonical(&last.text, NameClass::UpperCamel)?
                    && !matches!(prefix, [root] if meter.text_eq(&root.text, "std")?) =>
            {
                (prefix, Some(last.text.as_str()))
            }
            _ => (&import.path[..], None),
        };
        let Some(id) =
            self.import_module_id(meter, module_path, import, modules, diagnostics, bank)?
        else {
            return Ok(None);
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
            && self.interface_info(interface).public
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

    fn import_module_id<M: DeclarationPolicy>(
        &self,
        meter: &M,
        module_path: &[ast::Name],
        import: &ast::Import,
        modules: &Modules<'_>,
        diagnostics: &mut Vec<Diagnostic>,
        bank: &M::Diagnostics,
    ) -> Result<Option<ModuleId>, M::Error> {
        let mut report = |message: fmt::Arguments<'_>| {
            meter.diagnostic(diagnostics, bank, "unknown-module", import.span, message)
        };
        match module_path {
            [root, name] if meter.text_eq(&root.text, "std")? => {
                let name = &name.text;
                if let Some(id) = self.std_module_id_with(meter, name)? {
                    return Ok(Some(id));
                }
                let mut written = false;
                for (source, loaded) in crate::standard::MODULES.iter().zip(self.standard_modules) {
                    if meter.text_eq(name, source.imported_name())? {
                        if loaded.is_some() {
                            return Ok(loaded);
                        }
                        written = true;
                    }
                }
                if written {
                    report(format_args!(
                        "`std.{name}` was not loaded with this program: a program's loader adds the standard modules its imports name"
                    ))?;
                } else {
                    report(format_args!(
                        "`std.{name}` does not exist: std has {}",
                        StdModuleNames(&self.modules[1..STD_MODULES])
                    ))?;
                }
                Ok(None)
            }
            [name] => {
                let name = &name.text;
                meter.work(meter.add(1, name.len())?)?;
                let Some(id) = modules
                    .by_name
                    .get(&crate::package::qualify(modules.owner, name))
                else {
                    report(format_args!(
                        "cannot find module `{name}`: expected `{name}.wzi` in this project"
                    ))?;
                    return Ok(None);
                };
                meter.work(1)?;
                Ok(Some(*id))
            }
            [package, name] => {
                let (package, name) = (&package.text, &name.text);
                meter.work(meter.add(1, package.len() + name.len())?)?;
                let label = match modules.packages {
                    None => package.as_str(),
                    Some(packages) => {
                        let declared = packages
                            .scope(modules.owner)
                            .and_then(|scope| scope.dependency(package));
                        let Some(label) = declared else {
                            report(format_args!(
                                "`{package}` is not a dependency of {}: name it under `[dependencies]` in `wzi.toml`",
                                if modules.owner.is_empty() {
                                    "this package"
                                } else {
                                    modules.owner
                                }
                            ))?;
                            return Ok(None);
                        };
                        label
                    }
                };
                let Some(id) = modules.by_name.get(&crate::package::qualify(label, name)) else {
                    report(format_args!(
                        "cannot find module `{name}` in the dependency `{package}`: a dependency's modules are the files of its `src/`"
                    ))?;
                    return Ok(None);
                };
                meter.work(1)?;
                Ok(Some(*id))
            }
            _ => {
                report(format_args!(
                    "imports are `import std.<module>`, `import <module>`, `import <dependency>.<module>`, or any of them followed by `.<Type>`"
                ))?;
                Ok(None)
            }
        }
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
}

fn import_name_taken<M: DeclarationPolicy>(
    meter: &M,
    info: &ModuleInfo,
    alias: &str,
) -> Result<bool, M::Error> {
    meter.work(meter.add(1, alias.len())?)?;
    Ok(if info.values.contains_key(alias) {
        true
    } else {
        meter.work(meter.add(1, alias.len())?)?;
        if info.types.contains_key(alias) {
            true
        } else {
            meter.work(meter.add(1, alias.len())?)?;
            info.interfaces.contains_key(alias)
        }
    })
}

fn bind_import<M: DeclarationPolicy>(
    meter: &M,
    info: &mut ModuleInfo,
    alias: &str,
    span: Span,
    target: Option<ImportTarget>,
    diagnostics: &mut Vec<Diagnostic>,
    bank: &M::Diagnostics,
) -> Result<(), M::Error> {
    match target {
        None => {
            info.storage
                .marked_imports
                .insert(meter, &mut info.marked_imports, alias)?;
        }
        Some(ImportTarget::Module(id)) => {
            meter.work(meter.add(1, alias.len())?)?;
            assert!(
                !info.imports.contains_key(alias),
                "an import binding was overwritten"
            );
            info.storage
                .imports
                .insert(meter, &mut info.imports, alias, || record(meter, || Ok(id)))?;
        }
        Some(ImportTarget::Type(_) | ImportTarget::Interface(_))
            if is_reserved_type_name(meter, alias)? =>
        {
            meter.diagnostic(
                diagnostics,
                bank,
                "reserved-type-name",
                span,
                format_args!(
                    "`{alias}` is a built-in type name, so the import cannot bind it: give the import its own name with `as`"
                ),
            )?;
        }
        Some(ImportTarget::Type(def)) => {
            info.storage
                .types
                .insert(meter, &mut info.types, alias, || record(meter, || Ok(def)))?;
        }
        Some(ImportTarget::Interface(_)) if alias == RESERVED_NAME => {
            meter.diagnostic(
                diagnostics,
                bank,
                "reserved-interface-name",
                span,
                format_args!(
                    "`{RESERVED_NAME}` is reserved for `Shared` and graph domains, so no interface takes its name, imported or declared"
                ),
            )?;
        }
        Some(ImportTarget::Interface(_)) if meter.parse_trait(alias)?.is_some() => {
            meter.diagnostic(
                        diagnostics,
                        bank,
                        "reserved-interface-name",
                        span,
                        format_args!(
                            "`{alias}` is a derived trait, so no interface takes its name, imported or declared: a bound `T: {alias}` always means the trait"
                        ),
                    )?;
        }
        Some(ImportTarget::Interface(id)) => {
            info.storage
                .interfaces
                .insert(meter, &mut info.interfaces, alias, || {
                    record(meter, || Ok(id))
                })?;
        }
    }
    Ok(())
}
