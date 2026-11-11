use std::hash::{DefaultHasher, Hasher};
use std::sync::Arc;

use crate::ast::{Item, ItemId};
use crate::check::transaction::retire::{self, Retirement};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    RetirementPermit, copy_text, hash_text, reserve_vec, text_eq,
};
use crate::compiler_control::{CompilerError, LOGICAL_SLOT_BYTES};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::check) enum Kind {
    Module,
    Function,
    Constant,
    Test,
    Struct,
    Enum,
    Interface,
    Conformance,
    Effect,
}

pub(in crate::check) struct Identity {
    pub(super) fingerprint: u64,
    pub(super) kind: Kind,
    pub(super) module: String,
    pub(super) name: String,
    owner: String,
    dispatch: String,
}

impl Identity {
    pub(super) fn new_in(
        budget: &dyn Budget,
        kind: Kind,
        module: &str,
        name: &str,
        owner: &str,
        dispatch: &str,
    ) -> Result<Arc<Self>, CompilerError> {
        let mut state = DefaultHasher::new();
        budget.work(1)?;
        state.write_u8(kind as u8);
        for text in [module, name, owner, dispatch] {
            hash_text(budget, &mut state, text)?;
        }
        budget.work(1)?;
        let fingerprint = state.finish();
        budget.nodes(2)?;
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let record = RetirementPermit::new(budget, 1)?;
        let handle = RetirementPermit::new(budget, 2)?;
        let module = owned_text(budget, module)?;
        let name = owned_text(budget, name)?;
        let owner = owned_text(budget, owner)?;
        let dispatch = owned_text(budget, dispatch)?;
        budget.poll()?;
        let identity = record
            .create(|| Self {
                fingerprint,
                kind,
                module,
                name,
                owner,
                dispatch,
            })
            .into_inner();
        Ok(handle.create(|| Arc::new(identity)).into_inner())
    }

    pub(in crate::check) fn same(
        &self,
        budget: &dyn Budget,
        other: &Self,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        if std::ptr::eq(self, other) {
            return Ok(true);
        }
        if self.kind != other.kind || self.fingerprint != other.fingerprint {
            return Ok(false);
        }
        for (left, right) in [
            (&self.module, &other.module),
            (&self.name, &other.name),
            (&self.owner, &other.owner),
            (&self.dispatch, &other.dispatch),
        ] {
            if !text_eq(budget, left, right)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn share(
        budget: &dyn Budget,
        identity: &Arc<Self>,
    ) -> Result<Arc<Self>, CompilerError> {
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let owner = RetirementPermit::new(budget, 2)?;
        budget.poll()?;
        Ok(owner.create(|| Arc::clone(identity)).into_inner())
    }
}

impl Retirement for Identity {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [&self.module, &self.name, &self.owner, &self.dispatch],
        )
    }
}

pub(crate) struct SourceModule<'ast> {
    pub(in crate::check) ast: &'ast crate::ast::Module,
    pub(in crate::check) text: &'ast str,
}

impl Retirement for SourceModule<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.ast, &self.text])
    }
}

struct KeyNames<'names> {
    budget: &'names dyn Budget,
    world: &'names crate::check::world::World,
    sources: &'names [SourceModule<'names>],
}

impl<'names> KeyNames<'names> {
    fn source(
        &self,
        module: crate::check::types::ModuleId,
    ) -> Result<&'names SourceModule<'names>, CompilerError> {
        let budget = self.budget;
        budget.lookup(1)?;
        let index = (module.0 as usize)
            .checked_sub(crate::check::world::STD_MODULES)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        self.sources
            .get(index)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
    }

    fn module_name(
        &self,
        module: crate::check::types::ModuleId,
    ) -> Result<&'names str, CompilerError> {
        let budget = self.budget;
        budget.lookup(1)?;
        self.world
            .modules
            .get(module.0 as usize)
            .map(|module| module.name.as_str())
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
    }

    fn keys(
        &self,
        count: usize,
        mut name: impl FnMut(usize) -> Result<Arc<Identity>, CompilerError>,
    ) -> Result<Vec<Arc<Identity>>, CompilerError> {
        let budget = self.budget;
        budget.nodes(1)?;
        let mut values = retire::admit(budget, 1, Vec::new)?;
        let mut capacity = 0;
        reserve_vec(budget, &mut values, &mut capacity, count)?;
        for index in 0..count {
            budget.work(1)?;
            values.push(name(index)?);
        }
        Ok(values)
    }

    fn named(
        &self,
        kind: Kind,
        module: crate::check::types::ModuleId,
        name: &str,
    ) -> Result<Arc<Identity>, CompilerError> {
        Identity::new_in(self.budget, kind, self.module_name(module)?, name, "", "")
    }

    fn effect(&self, index: usize) -> Result<Arc<Identity>, CompilerError> {
        let budget = self.budget;
        let effects = &self.world.effects;
        budget.lookup(4)?;
        let id = crate::check::effects::EffectId(
            u32::try_from(index).map_err(|_| budget.overflow_error())?,
        );
        let module = match effects.declaration_owner(id) {
            Some((module, _)) => self.module_name(module)?,
            None => "",
        };
        Identity::new_in(budget, Kind::Effect, module, effects.path(id), "", "")
    }

    fn function(&self, index: usize) -> Result<Arc<Identity>, CompilerError> {
        let budget = self.budget;
        let world = self.world;
        let info = &world.fns[index];
        let source = self.source(info.module)?;
        let definition = match info.site {
            ItemId::Main => None,
            ItemId::Item(index) => {
                budget.lookup(1)?;
                match source.ast.items.get(index as usize) {
                    Some(Item::Fn(definition)) => Some(definition),
                    _ => None,
                }
            }
        };
        // A derived codec's or a wrapper's signature is not program text: its block and name identify it.
        let dispatch = match definition.and_then(|definition| definition.params.first()) {
            Some(_) if world.is_derived(crate::check::types::FnId(index as u32)) => "",
            Some(param) if source.ast.is_derived_span(source.ast.ty(param.ty).span) => "",
            Some(param) => source_slice(budget, source.text, source.ast.ty(param.ty).span)?,
            None => "",
        };
        let owner = match info.conformance {
            Some(id) => {
                budget.lookup(1)?;
                source_slice(budget, source.text, world.conformances[id.0 as usize].span)?
            }
            None => "",
        };
        Identity::new_in(
            budget,
            Kind::Function,
            self.module_name(info.module)?,
            &info.name,
            owner,
            dispatch,
        )
    }
}

pub(in crate::check) struct DefinitionKeys {
    pub(super) modules: Vec<Arc<Identity>>,
    pub(in crate::check) functions: Vec<Arc<Identity>>,
    pub(in crate::check) constants: Vec<Arc<Identity>>,
    pub(super) tests: Vec<Arc<Identity>>,
    pub(in crate::check) structs: Vec<Arc<Identity>>,
    pub(in crate::check) enums: Vec<Arc<Identity>>,
    pub(in crate::check) interfaces: Vec<Arc<Identity>>,
    pub(in crate::check) conformances: Vec<Arc<Identity>>,
    pub(in crate::check) effects: Vec<Arc<Identity>>,
}

impl DefinitionKeys {
    pub(super) fn new_in(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        sources: &[SourceModule<'_>],
    ) -> Result<Self, CompilerError> {
        let names = KeyNames {
            budget,
            world,
            sources,
        };
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let modules = names.keys(world.modules.len(), |index| {
            Identity::new_in(budget, Kind::Module, &world.modules[index].name, "", "", "")
        })?;
        let effects = names.keys(world.effects.len(), |index| names.effect(index))?;
        let structs = names.keys(world.structs.len(), |index| {
            let info = &world.structs[index];
            names.named(Kind::Struct, info.module, &info.name)
        })?;
        let enums = names.keys(world.enums.len(), |index| {
            let info = &world.enums[index];
            names.named(Kind::Enum, info.module, &info.name)
        })?;
        let interfaces = names.keys(world.interfaces.len(), |index| {
            let info = &world.interfaces[index];
            names.named(Kind::Interface, info.module, &info.name)
        })?;
        let conformances = names.keys(world.conformances.len(), |index| {
            let info = &world.conformances[index];
            let owner = source_slice(budget, names.source(info.module)?.text, info.span)?;
            Identity::new_in(
                budget,
                Kind::Conformance,
                names.module_name(info.module)?,
                "",
                owner,
                "",
            )
        })?;
        let functions = names.keys(world.fns.len(), |index| names.function(index))?;
        let constants = names.keys(world.consts.len(), |index| {
            let info = &world.consts[index];
            names.named(Kind::Constant, info.module, &info.name)
        })?;
        let tests = names.keys(world.tests.len(), |index| {
            let info = &world.tests[index];
            names.named(Kind::Test, info.module, &info.name)
        })?;
        budget.poll()?;
        Ok(owner
            .create(|| Self {
                modules,
                functions,
                constants,
                tests,
                structs,
                enums,
                interfaces,
                conformances,
                effects,
            })
            .into_inner())
    }
}

impl Retirement for DefinitionKeys {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.modules,
                &self.functions,
                &self.constants,
                &self.tests,
                &self.structs,
                &self.enums,
                &self.interfaces,
                &self.conformances,
                &self.effects,
            ],
        )
    }
}

pub(super) struct Mappings<T: Copy + retire::FixedRetirement + Retirement> {
    values: std::cell::RefCell<Option<MappingValues<T>>>,
}

impl<T: Copy + retire::FixedRetirement + Retirement> Mappings<T> {
    pub(super) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(2)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let entries = retire::admit(budget, 1, std::collections::HashMap::new)?;
        Ok(owner
            .create(|| Self {
                values: std::cell::RefCell::new(Some(MappingValues {
                    entries,
                    capacity: 0,
                })),
            })
            .into_inner())
    }

    pub(super) fn resolve(
        &self,
        budget: &dyn Budget,
        key: &Arc<Identity>,
        find: impl FnOnce() -> Result<Option<T>, CompilerError>,
    ) -> Result<Option<T>, CompilerError> {
        let value = self.values.borrow_mut().take();
        let Some(value) = value else {
            return Err(budget.stop_error(CompilerError::Invalidated));
        };
        let mut lease = MappingLease {
            owner: self,
            value: Some(value),
        };
        let values = lease.value.as_mut().expect("detached mapping owner");
        let address = Arc::as_ptr(key) as usize;
        budget.lookup(8)?;
        if let Some((_, result)) = values.entries.get(&address) {
            budget.poll()?;
            return Ok(*result);
        }
        let result = find()?;
        let needed = values
            .entries
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        crate::compiler_control::materialize::reserve_map(
            budget,
            &mut values.entries,
            &mut values.capacity,
            needed,
        )?;
        budget.nodes(3)?;
        let pair = RetirementPermit::new(budget, 2)?;
        let result_work = if result.is_some() {
            T::RETIREMENT_WORK
        } else {
            0
        };
        let value_work = retire::add(budget, 2, result_work)?;
        let value = RetirementPermit::new(budget, value_work)?;
        let key = Identity::share(budget, key)?;
        let value = value.create(|| (key, result)).into_inner();
        budget.poll()?;
        let (address, value) = pair.create(|| (address, value)).into_inner();
        values.entries.insert(address, value);
        Ok(result)
    }
}

impl<T: Copy + retire::FixedRetirement + Retirement> Retirement for Mappings<T> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        let value = self.values.borrow_mut().take();
        let lease = MappingLease { owner: self, value };
        match lease.value.as_ref() {
            Some(values) => retire::record(budget, [&values.entries]),
            None => Err(budget.stop_error(CompilerError::Invalidated)),
        }
    }
}

struct MappingValues<T: Copy + retire::FixedRetirement + Retirement> {
    entries: std::collections::HashMap<usize, (Arc<Identity>, Option<T>)>,
    capacity: u64,
}

struct MappingLease<'owner, T: Copy + retire::FixedRetirement + Retirement> {
    owner: &'owner Mappings<T>,
    value: Option<MappingValues<T>>,
}

impl<T: Copy + retire::FixedRetirement + Retirement> Drop for MappingLease<'_, T> {
    fn drop(&mut self) {
        *self.owner.values.borrow_mut() = self.value.take();
    }
}

impl Retirement for Arc<Identity> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

pub(super) fn owned_text(budget: &dyn Budget, value: &str) -> Result<String, CompilerError> {
    budget.nodes(1)?;
    let owner = RetirementPermit::new(budget, 1)?;
    let value = copy_text(budget, value)?;
    Ok(owner.create(|| value).into_inner())
}

pub(super) fn source_slice<'text>(
    budget: &dyn Budget,
    text: &'text str,
    span: crate::span::Span,
) -> Result<&'text str, CompilerError> {
    budget.work(1)?;
    text.get(span.start as usize..span.end as usize)
        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
}
