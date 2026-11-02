use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hasher};
use std::sync::Arc;

use crate::check::transaction::retire::{self, Retirement};
use crate::check::types::{ConstId, InterfaceId, ModuleId};
use crate::check::world::{ReceiverUse, TypeDef, ValueDef};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    RetirementPermit, append_text, hash_text, reserve_map, reserve_next, reserve_vec, text_eq,
};

use super::identity::{DefinitionKeys, Identity, owned_text};
use super::outline::Outline;

pub(in crate::check) enum Lookup {
    Value {
        module: ModuleId,
        name: String,
    },
    PatternName {
        module: ModuleId,
        name: String,
    },
    Qualifier {
        module: ModuleId,
        name: String,
        member: String,
    },
    Receiver {
        module: ModuleId,
        name: String,
        receiver_use: ReceiverUse,
    },
    Type {
        module: ModuleId,
        path: Vec<String>,
    },
    Effect {
        module: ModuleId,
        path: Vec<String>,
    },
    Interface(InterfaceId),
    ConstantSignature(ConstId),
    Suggestions {
        module: ModuleId,
    },
}

impl Lookup {
    fn stabilize(
        self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
    ) -> Result<StableLookup, CompilerError> {
        let module_name = |module: ModuleId| {
            budget.lookup(1)?;
            let info = world
                .modules
                .get(module.0 as usize)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            owned_text(budget, &info.name)
        };
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        budget.work(1)?;
        budget.poll()?;
        Ok(match self {
            Self::Value { module, name } => {
                let module = module_name(module)?;
                owner
                    .create(|| StableLookup::Value { module, name })
                    .into_inner()
            }
            Self::PatternName { module, name } => {
                let module = module_name(module)?;
                owner
                    .create(|| StableLookup::PatternName { module, name })
                    .into_inner()
            }
            Self::Qualifier {
                module,
                name,
                member,
            } => {
                let module = module_name(module)?;
                owner
                    .create(|| StableLookup::Qualifier {
                        module,
                        name,
                        member,
                    })
                    .into_inner()
            }
            Self::Receiver {
                module,
                name,
                receiver_use,
            } => {
                let module = module_name(module)?;
                owner
                    .create(|| StableLookup::Receiver {
                        module,
                        name,
                        receiver_use,
                    })
                    .into_inner()
            }
            Self::Type { module, path } => {
                let module = module_name(module)?;
                owner
                    .create(|| StableLookup::Type { module, path })
                    .into_inner()
            }
            Self::Effect { module, path } => {
                let module = module_name(module)?;
                owner
                    .create(|| StableLookup::Effect { module, path })
                    .into_inner()
            }
            Self::Interface(id) => {
                budget.lookup(1)?;
                let key = keys
                    .interfaces
                    .get(id.0 as usize)
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                let key = Identity::share(budget, key)?;
                owner.create(|| StableLookup::Interface(key)).into_inner()
            }
            Self::ConstantSignature(id) => {
                budget.lookup(1)?;
                let key = keys
                    .constants
                    .get(id.0 as usize)
                    .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                let key = Identity::share(budget, key)?;
                owner
                    .create(|| StableLookup::ConstantSignature(key))
                    .into_inner()
            }
            Self::Suggestions { module } => {
                let module = module_name(module)?;
                owner
                    .create(|| StableLookup::Suggestions { module })
                    .into_inner()
            }
        })
    }
}

impl Retirement for Lookup {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        match self {
            Self::Value { name, .. }
            | Self::PatternName { name, .. }
            | Self::Receiver { name, .. } => retire::record(budget, [name]),
            Self::Qualifier { name, member, .. } => retire::record(budget, [name, member]),
            Self::Type { path, .. } | Self::Effect { path, .. } => retire::record(budget, [path]),
            Self::Interface(_) | Self::ConstantSignature(_) | Self::Suggestions { .. } => {
                retire::record(budget, [])
            }
        }
    }
}

pub(in crate::check) struct LookupRecorder {
    values: RefCell<Vec<Lookup>>,
    capacity: Cell<u64>,
}

impl LookupRecorder {
    pub(in crate::check) fn constant_signature(
        &self,
        budget: &dyn Budget,
        id: ConstId,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        self.push(
            budget,
            owner.create(|| Lookup::ConstantSignature(id)).into_inner(),
        )
    }

    pub(super) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(2)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let values = retire::admit(budget, 1, Vec::new)?;
        Ok(owner
            .create(|| Self {
                values: RefCell::new(values),
                capacity: Cell::new(0),
            })
            .into_inner())
    }

    pub(in crate::check) fn value(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        name: &str,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let name = owned_text(budget, name)?;
        self.push(
            budget,
            owner.create(|| Lookup::Value { module, name }).into_inner(),
        )
    }

    pub(in crate::check) fn pattern_name(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        name: &str,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let name = owned_text(budget, name)?;
        self.push(
            budget,
            owner
                .create(|| Lookup::PatternName { module, name })
                .into_inner(),
        )
    }

    pub(in crate::check) fn qualifier(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        name: &str,
        member: &str,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let name = owned_text(budget, name)?;
        let member = owned_text(budget, member)?;
        self.push(
            budget,
            owner
                .create(|| Lookup::Qualifier {
                    module,
                    name,
                    member,
                })
                .into_inner(),
        )
    }

    pub(in crate::check) fn receiver(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        name: &str,
        receiver_use: ReceiverUse,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let name = owned_text(budget, name)?;
        self.push(
            budget,
            owner
                .create(|| Lookup::Receiver {
                    module,
                    name,
                    receiver_use,
                })
                .into_inner(),
        )
    }

    pub(in crate::check) fn interface(
        &self,
        budget: &dyn Budget,
        interface: InterfaceId,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        self.push(
            budget,
            retire::admit(budget, 1, || Lookup::Interface(interface))?,
        )
    }

    pub(in crate::check) fn type_tree(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        ast: &crate::ast::Module,
        root: crate::ast::TypeId,
        generics: &[String],
    ) -> Result<(), CompilerError> {
        let mut pending = retire::admit(budget, 1, Vec::new)?;
        let mut capacity = 0;
        let outcome = (|| {
            let mut append = |values: &mut Vec<_>, id| {
                reserve_next(budget, values, &mut capacity)?;
                budget.nodes(1)?;
                values.push(retire::admit(budget, 1, || id)?);
                Ok::<_, CompilerError>(())
            };
            append(&mut pending, &root)?;
            let mut cursor = 0;
            while cursor < pending.len() {
                budget.work(1)?;
                budget.poll()?;
                let id = *pending[cursor];
                cursor += 1;
                match &ast.ty(id).kind {
                    crate::ast::TypeRefKind::Missing => {}
                    crate::ast::TypeRefKind::Path { segments, args } => {
                        if !names_generic(budget, segments, generics)? {
                            self.type_path(budget, module, segments)?;
                        }
                        for arg in args {
                            append(&mut pending, arg)?;
                        }
                    }
                    crate::ast::TypeRefKind::Tuple(items) => {
                        for item in items {
                            append(&mut pending, item)?;
                        }
                    }
                    crate::ast::TypeRefKind::Optional(inner) => append(&mut pending, inner)?,
                    crate::ast::TypeRefKind::Fn {
                        params,
                        return_type,
                        uses,
                    } => {
                        for param in params {
                            append(&mut pending, param)?;
                        }
                        if let Some(return_type) = return_type {
                            append(&mut pending, return_type)?;
                        }
                        self.effect_paths(budget, module, uses.as_ref())?;
                    }
                }
            }
            Ok(())
        })();
        retire::finish(budget, pending, outcome)
    }

    pub(in crate::check) fn suggestions(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        self.push(
            budget,
            retire::admit(budget, 1, || Lookup::Suggestions { module })?,
        )
    }

    pub(in crate::check) fn finish(
        self,
        budget: &dyn Budget,
    ) -> Result<Vec<Lookup>, CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        Ok(self.values.into_inner())
    }

    fn push(&self, budget: &dyn Budget, value: Lookup) -> Result<(), CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        let mut values = self.values.borrow_mut();
        let mut capacity = self.capacity.get();
        reserve_next(budget, &mut values, &mut capacity)?;
        self.capacity.set(capacity);
        values.push(value);
        Ok(())
    }

    fn type_path(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        path: &[crate::ast::Name],
    ) -> Result<(), CompilerError> {
        self.path_lookup(budget, path, |path| Lookup::Type { module, path })
    }

    fn effect_paths(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        uses: Option<&crate::ast::UsesClause>,
    ) -> Result<(), CompilerError> {
        for effect in uses.iter().flat_map(|uses| &uses.effects) {
            self.path_lookup(budget, &effect.segments, |path| Lookup::Effect {
                module,
                path,
            })?;
        }
        Ok(())
    }

    fn path_lookup(
        &self,
        budget: &dyn Budget,
        names: &[crate::ast::Name],
        lookup: impl FnOnce(Vec<String>) -> Lookup,
    ) -> Result<(), CompilerError> {
        budget.nodes(2)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let mut path = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut path, &mut 0, names.len())?;
        for name in names {
            budget.work(1)?;
            path.push(owned_text(budget, &name.text)?);
        }
        self.push(budget, owner.create(|| lookup(path)).into_inner())
    }
}

pub(super) enum StableLookup {
    Value {
        module: String,
        name: String,
    },
    PatternName {
        module: String,
        name: String,
    },
    Qualifier {
        module: String,
        name: String,
        member: String,
    },
    Receiver {
        module: String,
        name: String,
        receiver_use: ReceiverUse,
    },
    Type {
        module: String,
        path: Vec<String>,
    },
    Effect {
        module: String,
        path: Vec<String>,
    },
    Interface(Arc<Identity>),
    ConstantSignature(Arc<Identity>),
    Suggestions {
        module: String,
    },
}

impl StableLookup {
    pub(super) fn snapshot(
        &self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        catalog: &super::outline::Catalog,
    ) -> Result<Outline, CompilerError> {
        let keys = &catalog.keys;
        let mut outline = Outline::new(budget)?;
        let module_name = match self {
            Self::Value { module, .. }
            | Self::PatternName { module, .. }
            | Self::Qualifier { module, .. }
            | Self::Receiver { module, .. }
            | Self::Type { module, .. }
            | Self::Effect { module, .. }
            | Self::Suggestions { module } => Some(module.as_str()),
            Self::Interface(_) | Self::ConstantSignature(_) => None,
        };
        let module = match module_name {
            Some(name) => {
                let Some(module) = Self::module(budget, world, name)? else {
                    outline.scalar(budget, 0)?;
                    return Ok(outline);
                };
                outline.scalar(budget, 1)?;
                Some(module)
            }
            None => None,
        };
        match self {
            Self::Value { name, .. } => Self::value_namespace(
                budget,
                &mut outline,
                world,
                keys,
                module.expect("value module"),
                name,
            )?,
            Self::PatternName { name, .. } => Self::pattern_name(
                budget,
                &mut outline,
                world,
                keys,
                module.expect("pattern module"),
                name,
            )?,
            Self::Qualifier { name, member, .. } => {
                let module = module.expect("qualifier module");
                Self::value_namespace(budget, &mut outline, world, keys, module, name)?;
                outline.text(budget, member)?;
                budget.lookup(name.len() as u64)?;
                Self::type_fact(
                    budget,
                    &mut outline,
                    keys,
                    world.module(module).types.get(name),
                )?;
            }
            Self::Receiver {
                name, receiver_use, ..
            } => Self::receiver_candidates(
                budget,
                &mut outline,
                world,
                keys,
                module.expect("receiver module"),
                name,
                *receiver_use,
            )?,
            Self::Interface(key) => {
                Self::interface_conformances(budget, &mut outline, world, catalog, key)?;
            }
            Self::ConstantSignature(key) => {
                let Some(version) = catalog.find(budget, key)? else {
                    outline.scalar(budget, 0)?;
                    return Ok(outline);
                };
                let signature =
                    Outline::constant_signature(budget, world, keys, version.index as usize)?;
                retire::finish(budget, outline, Ok(()))?;
                return Ok(signature);
            }
            Self::Type { path, .. } => {
                Self::type_path(
                    budget,
                    &mut outline,
                    world,
                    keys,
                    module.expect("type module"),
                    path,
                )?;
            }
            Self::Effect { path, .. } => {
                Self::effect_path(budget, &mut outline, world, module, path)?;
            }
            Self::Suggestions { .. } => Self::suggestions(
                budget,
                &mut outline,
                world,
                keys,
                module.expect("suggestion module"),
            )?,
        }
        budget.poll()?;
        Ok(outline)
    }

    fn module(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        name: &str,
    ) -> Result<Option<ModuleId>, CompilerError> {
        for (index, info) in world.modules.iter().enumerate() {
            budget.work(1)?;
            if text_eq(budget, &info.name, name)? {
                return Ok(Some(ModuleId(
                    u32::try_from(index).map_err(|_| budget.overflow_error())?,
                )));
            }
        }
        Ok(None)
    }

    fn value_namespace(
        budget: &dyn Budget,
        outline: &mut Outline,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        module: ModuleId,
        name: &str,
    ) -> Result<(), CompilerError> {
        let info = world.module(module);
        budget.lookup(name.len() as u64)?;
        let own = info.values.get(name);
        Self::value_fact(budget, outline, keys, own)?;
        budget.lookup(name.len() as u64)?;
        match world.prelude_fns.get(name) {
            Some(functions) => {
                outline.scalar(budget, 1)?;
                outline.scalar(
                    budget,
                    u64::try_from(functions.len()).map_err(|_| budget.overflow_error())?,
                )?;
                for id in functions {
                    outline.definition(budget, &keys.functions[id.0 as usize])?;
                }
            }
            None => outline.scalar(budget, 0)?,
        }
        budget.lookup(name.len() as u64)?;
        Self::value_fact(budget, outline, keys, world.prelude_values.get(name))?;
        if own.is_some() {
            return Ok(());
        }
        budget.lookup(name.len() as u64)?;
        match info.imports.get(name) {
            Some(id) => {
                outline.scalar(budget, 1)?;
                outline.definition(budget, &keys.modules[id.0 as usize])?;
                return Ok(());
            }
            None => outline.scalar(budget, 0)?,
        }
        budget.lookup(name.len() as u64)?;
        if info.marked_imports.contains(name) {
            outline.scalar(budget, 1)?;
            return Ok(());
        }
        outline.scalar(budget, 0)?;
        Self::variant_facts(budget, outline, world, keys, module, name)?;
        budget.lookup(name.len() as u64)?;
        Self::type_fact(budget, outline, keys, info.types.get(name))?;
        budget.work(1)?;
        match world.prelude_enum(name) {
            Some(id) => {
                outline.scalar(budget, 1)?;
                outline.definition(budget, &keys.enums[id.0 as usize])?;
            }
            None => outline.scalar(budget, 0)?,
        }
        Ok(())
    }

    fn pattern_name(
        budget: &dyn Budget,
        outline: &mut Outline,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        module: ModuleId,
        name: &str,
    ) -> Result<(), CompilerError> {
        budget.lookup(name.len() as u64)?;
        outline.scalar(
            budget,
            u64::from(world.module(module).values.contains_key(name)),
        )?;
        budget.lookup(name.len() as u64)?;
        match world.module(module).imports.get(name) {
            Some(id) => {
                outline.scalar(budget, 1)?;
                outline.definition(budget, &keys.modules[id.0 as usize])?;
            }
            None => outline.scalar(budget, 0)?,
        }
        Self::variant_facts(budget, outline, world, keys, module, name)?;
        budget.lookup(name.len() as u64)?;
        Self::value_fact(budget, outline, keys, world.prelude_values.get(name))?;
        budget.lookup(name.len() as u64)?;
        Self::type_fact(budget, outline, keys, world.module(module).types.get(name))
    }

    fn type_fact(
        budget: &dyn Budget,
        outline: &mut Outline,
        keys: &DefinitionKeys,
        definition: Option<&TypeDef>,
    ) -> Result<(), CompilerError> {
        match definition {
            Some(TypeDef::Struct(id)) => {
                outline.scalar(budget, 1)?;
                outline.definition(budget, &keys.structs[id.0 as usize])
            }
            Some(TypeDef::Enum(id)) => {
                outline.scalar(budget, 2)?;
                outline.definition(budget, &keys.enums[id.0 as usize])
            }
            None => outline.scalar(budget, 0),
        }
    }

    fn receiver_candidates(
        budget: &dyn Budget,
        outline: &mut Outline,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        module: ModuleId,
        name: &str,
        receiver_use: ReceiverUse,
    ) -> Result<(), CompilerError> {
        outline.scalar(
            budget,
            match receiver_use {
                ReceiverUse::Any => 0,
                ReceiverUse::Read => 1,
                ReceiverUse::Inout => 2,
            },
        )?;
        let candidates = world.ufcs_candidate_pool_in(budget, module, name)?;
        let outcome = (|| {
            outline.scalar(
                budget,
                u64::try_from(candidates.functions().len()).map_err(|_| budget.overflow_error())?,
            )?;
            for id in candidates.functions() {
                outline.definition(budget, &keys.functions[id.0 as usize])?;
            }
            outline.scalar(
                budget,
                u64::try_from(candidates.builtins().len()).map_err(|_| budget.overflow_error())?,
            )?;
            for id in candidates.builtins() {
                outline.scalar(budget, u64::from(id.0))?;
            }
            Ok(())
        })();
        retire::finish(budget, candidates, outcome)
    }

    fn interface_conformances(
        budget: &dyn Budget,
        outline: &mut Outline,
        world: &crate::check::world::World,
        catalog: &super::outline::Catalog,
        key: &Arc<Identity>,
    ) -> Result<(), CompilerError> {
        let Some(version) = catalog.find(budget, key)? else {
            return outline.scalar(budget, 0);
        };
        outline.scalar(budget, 1)?;
        outline.definition(budget, &version.key)?;
        for (index, conformance) in world.conformances.iter().enumerate() {
            budget.work(1)?;
            if conformance
                .interface
                .is_some_and(|id| id.0 == version.index)
            {
                outline.definition(budget, &catalog.keys.conformances[index])?;
            }
        }
        Ok(())
    }

    fn type_path(
        budget: &dyn Budget,
        outline: &mut Outline,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        module: ModuleId,
        path: &[String],
    ) -> Result<(), CompilerError> {
        let mut current = module;
        for (index, segment) in path.iter().enumerate() {
            budget.lookup(segment.len() as u64)?;
            let info = world.module(current);
            if index + 1 == path.len() {
                Self::type_fact(budget, outline, keys, info.types.get(segment))?;
                budget.lookup(segment.len() as u64)?;
                match info.interfaces.get(segment) {
                    Some(id) => outline.definition(budget, &keys.interfaces[id.0 as usize])?,
                    None => outline.scalar(budget, 0)?,
                }
                budget.lookup(segment.len() as u64)?;
                outline.scalar(budget, u64::from(info.marked_imports.contains(segment)))?;
            } else {
                let Some(next) = info.imports.get(segment) else {
                    outline.scalar(budget, 0)?;
                    budget.lookup(segment.len() as u64)?;
                    outline.scalar(budget, u64::from(info.marked_imports.contains(segment)))?;
                    break;
                };
                current = *next;
                outline.definition(budget, &keys.modules[current.0 as usize])?;
            }
        }
        Ok(())
    }

    fn effect_path(
        budget: &dyn Budget,
        outline: &mut Outline,
        world: &crate::check::world::World,
        module: Option<ModuleId>,
        path: &[String],
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        let mut text = retire::admit(budget, 1, String::new)?;
        let mut capacity = 0;
        let outcome = (|| {
            for (index, segment) in path.iter().enumerate() {
                if index > 0 {
                    append_text(budget, &mut text, &mut capacity, ".")?;
                }
                append_text(budget, &mut text, &mut capacity, segment)?;
            }
            let effect = world.effects.lookup_with(
                &crate::check::types::materialize::Controlled(budget),
                module,
                &text,
            )?;
            match effect {
                Some(effect) => {
                    outline.scalar(budget, 1)?;
                    outline.effect(budget, world, effect)
                }
                None => outline.scalar(budget, 0),
            }
        })();
        retire::finish(budget, text, outcome)
    }

    fn suggestions(
        budget: &dyn Budget,
        outline: &mut Outline,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        module: ModuleId,
    ) -> Result<(), CompilerError> {
        let info = world.module(module);
        for values in [&info.values, &world.prelude_values] {
            with_sorted_entries(budget, values, |entries| {
                outline.scalar(
                    budget,
                    u64::try_from(entries.len()).map_err(|_| budget.overflow_error())?,
                )?;
                for (name, definition) in entries {
                    outline.text(budget, name)?;
                    Self::value_fact(budget, outline, keys, Some(definition))?;
                }
                Ok(())
            })?;
        }
        with_sorted_entries(budget, &info.types, |entries| {
            outline.scalar(
                budget,
                u64::try_from(entries.len()).map_err(|_| budget.overflow_error())?,
            )?;
            for (name, definition) in entries {
                outline.text(budget, name)?;
                Self::type_fact(budget, outline, keys, Some(definition))?;
            }
            Ok(())
        })?;
        with_sorted_entries(budget, &world.prelude_fns, |entries| {
            for (name, functions) in entries {
                outline.text(budget, name)?;
                for id in *functions {
                    outline.definition(budget, &keys.functions[id.0 as usize])?;
                }
            }
            Ok(())
        })?;
        with_sorted_entries(budget, &info.variants, |entries| {
            for (name, variants) in entries {
                outline.text(budget, name)?;
                for (id, index) in *variants {
                    outline.definition(budget, &keys.enums[id.0 as usize])?;
                    outline.scalar(budget, u64::from(*index))?;
                }
            }
            Ok(())
        })
    }

    fn value_fact(
        budget: &dyn Budget,
        outline: &mut Outline,
        keys: &DefinitionKeys,
        definition: Option<&ValueDef>,
    ) -> Result<(), CompilerError> {
        match definition {
            None => outline.scalar(budget, 0),
            Some(ValueDef::Fns(functions)) => {
                outline.scalar(budget, 1)?;
                outline.scalar(
                    budget,
                    u64::try_from(functions.len()).map_err(|_| budget.overflow_error())?,
                )?;
                for function in functions {
                    outline.definition(budget, &keys.functions[function.0 as usize])?;
                }
                Ok(())
            }
            Some(ValueDef::Const(id)) => {
                outline.scalar(budget, 2)?;
                outline.definition(budget, &keys.constants[id.0 as usize])
            }
            Some(ValueDef::Builtins(builtins)) => {
                outline.scalar(budget, 3)?;
                outline.scalar(
                    budget,
                    u64::try_from(builtins.len()).map_err(|_| budget.overflow_error())?,
                )?;
                for builtin in builtins {
                    outline.scalar(budget, u64::from(builtin.0))?;
                }
                Ok(())
            }
            Some(ValueDef::Variant(id, variant)) => {
                outline.scalar(budget, 4)?;
                outline.definition(budget, &keys.enums[id.0 as usize])?;
                outline.scalar(budget, u64::from(*variant))
            }
        }
    }

    fn variant_facts(
        budget: &dyn Budget,
        outline: &mut Outline,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        module: ModuleId,
        name: &str,
    ) -> Result<(), CompilerError> {
        let info = world.module(module);
        budget.lookup(name.len() as u64)?;
        match info.variants.get(name) {
            Some(variants) => {
                outline.scalar(
                    budget,
                    u64::try_from(variants.len()).map_err(|_| budget.overflow_error())?,
                )?;
                for (id, index) in variants {
                    outline.definition(budget, &keys.enums[id.0 as usize])?;
                    outline.scalar(budget, u64::from(*index))?;
                }
            }
            None => outline.scalar(budget, 0)?,
        }
        let types = sorted_entries(budget, &info.types)?;
        let outcome = (|| {
            for (_, definition) in &types {
                budget.work(1)?;
                if let TypeDef::Enum(id) = definition {
                    let enumeration = world.enum_info(*id);
                    if enumeration.module != module && !enumeration.opaque {
                        outline.definition(budget, &keys.enums[id.0 as usize])?;
                    }
                }
            }
            Ok(())
        })();
        retire::finish(budget, types, outcome)
    }

    fn fingerprint(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        let mut state = DefaultHasher::new();
        budget.work(2)?;
        match self {
            Self::Value { module, name } => {
                state.write_u8(0);
                hash_text(budget, &mut state, module)?;
                hash_text(budget, &mut state, name)?;
            }
            Self::Qualifier {
                module,
                name,
                member,
            } => {
                state.write_u8(1);
                hash_text(budget, &mut state, module)?;
                hash_text(budget, &mut state, name)?;
                hash_text(budget, &mut state, member)?;
            }
            Self::Receiver {
                module,
                name,
                receiver_use,
            } => {
                state.write_u8(2);
                hash_text(budget, &mut state, module)?;
                hash_text(budget, &mut state, name)?;
                state.write_u8(match receiver_use {
                    ReceiverUse::Any => 0,
                    ReceiverUse::Read => 1,
                    ReceiverUse::Inout => 2,
                });
            }
            Self::Type { module, path } | Self::Effect { module, path } => {
                state.write_u8(if matches!(self, Self::Type { .. }) {
                    3
                } else {
                    4
                });
                hash_text(budget, &mut state, module)?;
                for part in path {
                    hash_text(budget, &mut state, part)?;
                }
            }
            Self::Interface(key) => {
                state.write_u8(5);
                state.write_u64(key.fingerprint);
            }
            Self::ConstantSignature(key) => {
                state.write_u8(6);
                state.write_u64(key.fingerprint);
            }
            Self::Suggestions { module } => {
                state.write_u8(7);
                hash_text(budget, &mut state, module)?;
            }
            Self::PatternName { module, name } => {
                state.write_u8(8);
                hash_text(budget, &mut state, module)?;
                hash_text(budget, &mut state, name)?;
            }
        }
        budget.poll()?;
        Ok(state.finish())
    }

    fn same(&self, budget: &dyn Budget, other: &Self) -> Result<bool, CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        let path_same = |left: &[String], right: &[String]| -> Result<bool, CompilerError> {
            if left.len() != right.len() {
                return Ok(false);
            }
            for (left, right) in left.iter().zip(right) {
                if !text_eq(budget, left, right)? {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        Ok(match (self, other) {
            (
                Self::Value {
                    module: left_module,
                    name: left_name,
                },
                Self::Value {
                    module: right_module,
                    name: right_name,
                },
            )
            | (
                Self::PatternName {
                    module: left_module,
                    name: left_name,
                },
                Self::PatternName {
                    module: right_module,
                    name: right_name,
                },
            ) => {
                text_eq(budget, left_module, right_module)?
                    && text_eq(budget, left_name, right_name)?
            }
            (
                Self::Qualifier {
                    module: left_module,
                    name: left_name,
                    member: left_member,
                },
                Self::Qualifier {
                    module: right_module,
                    name: right_name,
                    member: right_member,
                },
            ) => {
                text_eq(budget, left_module, right_module)?
                    && text_eq(budget, left_name, right_name)?
                    && text_eq(budget, left_member, right_member)?
            }
            (
                Self::Receiver {
                    module: left_module,
                    name: left_name,
                    receiver_use: left_use,
                },
                Self::Receiver {
                    module: right_module,
                    name: right_name,
                    receiver_use: right_use,
                },
            ) => {
                left_use == right_use
                    && text_eq(budget, left_module, right_module)?
                    && text_eq(budget, left_name, right_name)?
            }
            (
                Self::Type {
                    module: left_module,
                    path: left_path,
                },
                Self::Type {
                    module: right_module,
                    path: right_path,
                },
            )
            | (
                Self::Effect {
                    module: left_module,
                    path: left_path,
                },
                Self::Effect {
                    module: right_module,
                    path: right_path,
                },
            ) => text_eq(budget, left_module, right_module)? && path_same(left_path, right_path)?,
            (Self::Interface(left), Self::Interface(right))
            | (Self::ConstantSignature(left), Self::ConstantSignature(right)) => {
                left.same(budget, right)?
            }
            (Self::Suggestions { module: left }, Self::Suggestions { module: right }) => {
                text_eq(budget, left, right)?
            }
            _ => false,
        })
    }

    fn copy_in(&self, budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let path_copy = |path: &[String]| {
            budget.nodes(1)?;
            let mut copied = retire::admit(budget, 1, Vec::new)?;
            reserve_vec(budget, &mut copied, &mut 0, path.len())?;
            for part in path {
                copied.push(owned_text(budget, part)?);
            }
            Ok::<_, CompilerError>(copied)
        };
        let copied = match self {
            Self::Value { module, name } => Self::Value {
                module: owned_text(budget, module)?,
                name: owned_text(budget, name)?,
            },
            Self::PatternName { module, name } => Self::PatternName {
                module: owned_text(budget, module)?,
                name: owned_text(budget, name)?,
            },
            Self::Qualifier {
                module,
                name,
                member,
            } => Self::Qualifier {
                module: owned_text(budget, module)?,
                name: owned_text(budget, name)?,
                member: owned_text(budget, member)?,
            },
            Self::Receiver {
                module,
                name,
                receiver_use,
            } => Self::Receiver {
                module: owned_text(budget, module)?,
                name: owned_text(budget, name)?,
                receiver_use: *receiver_use,
            },
            Self::Type { module, path } => Self::Type {
                module: owned_text(budget, module)?,
                path: path_copy(path)?,
            },
            Self::Effect { module, path } => Self::Effect {
                module: owned_text(budget, module)?,
                path: path_copy(path)?,
            },
            Self::Interface(key) => Self::Interface(Identity::share(budget, key)?),
            Self::ConstantSignature(key) => Self::ConstantSignature(Identity::share(budget, key)?),
            Self::Suggestions { module } => Self::Suggestions {
                module: owned_text(budget, module)?,
            },
        };
        budget.poll()?;
        Ok(owner.create(|| copied).into_inner())
    }
}

impl Retirement for StableLookup {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        match self {
            Self::Value { module, name }
            | Self::PatternName { module, name }
            | Self::Receiver { module, name, .. } => retire::record(budget, [module, name]),
            Self::Qualifier {
                module,
                name,
                member,
            } => retire::record(budget, [module, name, member]),
            Self::Type { module, path } | Self::Effect { module, path } => {
                retire::record(budget, [module, path])
            }
            Self::Interface(key) | Self::ConstantSignature(key) => retire::record(budget, [key]),
            Self::Suggestions { module } => retire::record(budget, [module]),
        }
    }
}

struct LookupEvaluation {
    key: StableLookup,
    outline: Arc<Outline>,
}

impl Retirement for LookupEvaluation {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.key as &dyn Retirement, &self.outline])
    }
}

pub(super) struct Evaluations {
    lookups: Vec<LookupEvaluation>,
    buckets: HashMap<u64, (Vec<usize>, u64)>,
    versions: HashMap<usize, (Arc<super::outline::Version>, bool)>,
    lookup_capacity: u64,
    bucket_capacity: u64,
    version_capacity: u64,
}

impl Evaluations {
    #[cfg(test)]
    pub(super) fn sizes(&self) -> (usize, usize) {
        (self.lookups.len(), self.versions.len())
    }

    pub(super) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(4)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let lookups = retire::admit(budget, 1, Vec::new)?;
        let buckets = retire::admit(budget, 1, HashMap::new)?;
        let versions = retire::admit(budget, 1, HashMap::new)?;
        Ok(owner
            .create(|| Self {
                lookups,
                buckets,
                versions,
                lookup_capacity: 0,
                bucket_capacity: 0,
                version_capacity: 0,
            })
            .into_inner())
    }

    pub(super) fn snapshot_hashed<'evaluations>(
        &'evaluations mut self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        catalog: &super::outline::Catalog,
        key: &StableLookup,
        hash: u64,
    ) -> Result<&'evaluations Arc<Outline>, CompilerError> {
        budget.lookup(8)?;
        if let Some((bucket, _)) = self.buckets.get(&hash) {
            for &index in bucket {
                budget.work(1)?;
                if self.lookups[index].key.same(budget, key)? {
                    return Ok(&self.lookups[index].outline);
                }
            }
        }
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let key_copy = key.copy_in(budget)?;
        let outline = key.snapshot(budget, world, catalog)?.freeze(budget)?;
        let evaluation = owner
            .create(|| LookupEvaluation {
                key: key_copy,
                outline,
            })
            .into_inner();
        let needed = self
            .lookups
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.lookups, &mut self.lookup_capacity, needed)?;
        let index = self.lookups.len();
        budget.lookup(8)?;
        if !self.buckets.contains_key(&hash) {
            let needed = self
                .buckets
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_map(budget, &mut self.buckets, &mut self.bucket_capacity, needed)?;
            budget.nodes(3)?;
            let pair = RetirementPermit::new(budget, 2)?;
            let bucket = RetirementPermit::new(budget, 2)?;
            let values = retire::admit(budget, 1, Vec::new)?;
            let values = bucket.create(|| (values, 0)).into_inner();
            let (key, value) = pair.create(|| (hash, values)).into_inner();
            self.buckets.insert(key, value);
        }
        budget.lookup(8)?;
        let (bucket, capacity) = self.buckets.get_mut(&hash).expect("prepared lookup bucket");
        reserve_next(budget, bucket, capacity)?;
        budget.nodes(1)?;
        let index_owner = retire::admit(budget, 1, || index)?;
        budget.poll()?;
        bucket.push(index_owner);
        self.lookups.push(evaluation);
        Ok(&self.lookups[index].outline)
    }

    pub(super) fn version(
        &mut self,
        budget: &dyn Budget,
        catalog: &super::outline::Catalog,
        previous: &Arc<super::outline::Version>,
    ) -> Result<bool, CompilerError> {
        let address = Arc::as_ptr(previous) as usize;
        budget.lookup(8)?;
        if let Some((_, valid)) = self.versions.get(&address) {
            budget.poll()?;
            return Ok(*valid);
        }
        let valid = match catalog.find(budget, &previous.key)? {
            Some(current) => previous.outline.same(budget, &current.outline)?,
            None => false,
        };
        let needed = self
            .versions
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_map(
            budget,
            &mut self.versions,
            &mut self.version_capacity,
            needed,
        )?;
        budget.nodes(3)?;
        let pair = RetirementPermit::new(budget, 2)?;
        let value = RetirementPermit::new(budget, 2)?;
        let previous = super::outline::Version::share(budget, previous)?;
        let value = value.create(|| (previous, valid)).into_inner();
        budget.poll()?;
        let (key, value) = pair.create(|| (address, value)).into_inner();
        self.versions.insert(key, value);
        Ok(valid)
    }

    fn snapshot<'evaluations>(
        &'evaluations mut self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        catalog: &super::outline::Catalog,
        key: &StableLookup,
    ) -> Result<&'evaluations Arc<Outline>, CompilerError> {
        let hash = key.fingerprint(budget)?;
        self.snapshot_hashed(budget, world, catalog, key, hash)
    }
}

impl Retirement for Evaluations {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.lookups as &dyn Retirement,
                &self.buckets,
                &self.versions,
            ],
        )
    }
}

pub(super) struct Dependencies {
    lookups: Vec<(StableLookup, Arc<Outline>)>,
    versions: Vec<Arc<super::outline::Version>>,
    namespace: Option<std::sync::Weak<crate::check::world::World>>,
}

impl Dependencies {
    pub(super) fn retained_owners(
        &self,
        budget: &dyn Budget,
        counts: &mut super::RetainedSemanticOwners,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        if self.namespace.is_some() {
            super::count_owner(budget, &mut counts.namespace_anchors)?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn lookup_owner(&self, index: usize) -> &Arc<Outline> {
        &self.lookups[index].1
    }

    #[cfg(test)]
    pub(super) fn namespace_owner(&self) -> Option<&std::sync::Weak<crate::check::world::World>> {
        self.namespace.as_ref()
    }

    pub(super) fn capture(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        catalog: &super::outline::Catalog,
        mut events: Vec<Lookup>,
        additional: &[&Arc<Identity>],
    ) -> Result<Option<Self>, CompilerError> {
        budget.nodes(2)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let mut lookups = retire::admit(budget, 1, Vec::new)?;
        let mut capacity = 0;
        reserve_vec(budget, &mut lookups, &mut capacity, events.len())?;
        let outcome = (|| {
            for event in events.drain(..) {
                budget.work(1)?;
                let lookup = event.stabilize(budget, world, &catalog.keys)?;
                let snapshot = catalog.with_evaluations(budget, |evaluations| {
                    let snapshot = evaluations.snapshot(budget, world, catalog, &lookup)?;
                    Outline::share(budget, snapshot)
                })?;
                budget.nodes(1)?;
                lookups.push(retire::admit(budget, 1, || (lookup, snapshot))?);
            }
            Ok(())
        })();
        retire::finish(budget, events, outcome)?;
        budget.nodes(1)?;
        let mut outlines = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut outlines, &mut 0, lookups.len())?;
        for (_, outline) in &lookups {
            budget.nodes(1)?;
            outlines.push(retire::admit(budget, 1, || outline.as_ref())?);
        }
        let versions = catalog.dependency_closure(budget, &outlines, additional);
        let accepted = match versions {
            Ok(Some(versions)) => {
                retire::finish(budget, outlines, Ok(()))?;
                let namespace = catalog.share_namespace(budget, world)?;
                budget.poll()?;
                return Ok(Some(
                    owner
                        .create(|| Self {
                            lookups,
                            versions,
                            namespace,
                        })
                        .into_inner(),
                ));
            }
            Ok(None) => Ok(()),
            Err(error) => Err(error),
        };
        retire::finish(budget, outlines, accepted)?;
        retire::finish(budget, lookups, Ok(()))?;
        budget.work(1)?;
        budget.poll()?;
        Ok(None)
    }

    pub(super) fn valid(
        &self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        catalog: &super::outline::Catalog,
    ) -> Result<bool, CompilerError> {
        let same_namespace = catalog.same_namespace(budget, world, self.namespace.as_ref())?;
        catalog.with_evaluations(budget, |evaluations| {
            if !same_namespace {
                for (lookup, previous) in &self.lookups {
                    budget.work(1)?;
                    budget.poll()?;
                    let current = evaluations.snapshot(budget, world, catalog, lookup)?;
                    if !previous.same(budget, current)? {
                        return Ok(false);
                    }
                }
            }
            for previous in &self.versions {
                budget.work(1)?;
                budget.poll()?;
                if !evaluations.version(budget, catalog, previous)? {
                    return Ok(false);
                }
            }
            Ok(true)
        })
    }
}

impl Retirement for Dependencies {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.lookups as &dyn Retirement,
                &self.versions,
                &self.namespace,
            ],
        )
    }
}

fn names_generic(
    budget: &dyn Budget,
    segments: &[crate::ast::Name],
    generics: &[String],
) -> Result<bool, CompilerError> {
    if segments.len() != 1 {
        return Ok(false);
    }
    for name in generics {
        if text_eq(budget, name, &segments[0].text)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn with_sorted_entries<V>(
    budget: &dyn Budget,
    values: &std::collections::HashMap<String, V>,
    write: impl FnOnce(&[(&str, &V)]) -> Result<(), CompilerError>,
) -> Result<(), CompilerError> {
    let entries = sorted_entries(budget, values)?;
    let outcome = write(&entries);
    retire::finish(budget, entries, outcome)
}

fn sorted_entries<'values, V>(
    budget: &dyn Budget,
    values: &'values std::collections::HashMap<String, V>,
) -> Result<Vec<(&'values str, &'values V)>, CompilerError> {
    budget.nodes(1)?;
    let mut entries = retire::admit(budget, 1, Vec::new)?;
    reserve_vec(budget, &mut entries, &mut 0, values.len())?;
    let mut bytes = 0_u64;
    for (name, value) in values {
        budget.work(1)?;
        bytes = bytes
            .checked_add(u64::try_from(name.len()).map_err(|_| budget.overflow_error())?)
            .ok_or_else(|| budget.overflow_error())?;
        budget.nodes(1)?;
        entries.push(retire::admit(budget, 3, || (name.as_str(), value))?);
    }
    budget.sort(
        u64::try_from(entries.len()).map_err(|_| budget.overflow_error())?,
        bytes,
    )?;
    entries.sort_by(|left, right| left.0.cmp(right.0));
    budget.poll()?;
    Ok(entries)
}
