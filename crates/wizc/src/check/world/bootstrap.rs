use std::collections::HashMap;

use wizir::prelude::{
    CAPS, DESC, FAULT, FAULT_KIND, FS_ERROR, OPTION, PARSE_ERROR, RANGE, RESULT, STD_MODULE_NAMES,
    UTF8_ERROR,
};

use crate::check::effects::Effects;
use crate::check::traits::{self, TraitSet};
use crate::check::types::materialize::{Controlled, Ordinary, Producer, ordinary};
use crate::check::types::{BuiltinId, FnId, ModuleId, StructId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;

use super::builtins::PRELUDE_ENUMS;
use super::functions::FunctionSet;
use super::language::{self, FunctionEntry, functions};
use super::materialize::{WorldProducer, dictionary, record, set, text, vector};
use super::shapes::{Reach, Shapes, UnboundedShapes};
use super::storage::{MapStorage, ModuleStorage, WorldStorage};
use super::{
    CHILD, CLOCK, COMMAND, CONSOLE, DIR, FILE, FS_KIND, HOST, IDENTITY, LISTENER, LIVENESS,
    METADATA, NET_ERROR, PIPE, PROCESS_ERROR, RUNNER, SECRETS_SOURCE, SOCKET, SOURCE, STATUS,
    STDIO, VARS,
};
use super::{Close, Domains, EnumInfo, ModuleInfo, StructInfo, TypeDef, ValueDef, World};

impl World {
    pub fn new() -> Self {
        ordinary(build(&Ordinary))
    }

    pub(in crate::check) fn new_in(budget: &dyn Budget) -> Result<Self, CompilerError> {
        build(&Controlled(budget))
    }

    pub(in crate::check) fn publish_prelude_in(
        &mut self,
        budget: &dyn Budget,
        module_id: ModuleId,
    ) -> Result<(), CompilerError> {
        self.publish_prelude_with(&Controlled(budget), module_id)
    }

    pub(super) fn publish_prelude_entries_with<M: Producer>(
        &mut self,
        meter: &M,
        mut published: Vec<(String, FunctionSet)>,
    ) -> Result<(), M::Error> {
        let mut key_bytes = 0;
        for (name, _) in &published {
            meter.work(1)?;
            key_bytes = meter.add(key_bytes, name.len())?;
        }
        meter.sort(published.len(), key_bytes)?;
        meter.poll()?;
        published.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        meter.poll()?;
        meter.work(1)?;
        for (name, set) in published {
            meter.work(2)?;
            self.storage
                .prelude_fns
                .insert(meter, &mut self.prelude_fns, &name, || Ok(set))?;
        }
        meter.poll()
    }

    fn publish_prelude_with<M: Producer>(
        &mut self,
        meter: &M,
        module_id: ModuleId,
    ) -> Result<(), M::Error> {
        let mut published = vector(meter)?;
        let mut capacity = 0;
        for (name, def) in &self.module(module_id).values {
            meter.work(1)?;
            let ValueDef::Fns(set) = def else { continue };
            if !set.iter().any(|id| self.fn_info(*id).public) {
                continue;
            }
            meter.grow(&mut published, &mut capacity, 1)?;
            published.push(record(meter, || {
                Ok((text(meter, name)?, set.copy_with(meter)?))
            })?);
        }
        self.publish_prelude_entries_with(meter, published)?;
        meter.poll()?;
        self.prelude_module = Some(module_id);
        self.bind_prelude_names_with(meter, module_id)
    }

    fn bind_prelude_names_with<M: Producer>(
        &mut self,
        meter: &M,
        prelude: ModuleId,
    ) -> Result<(), M::Error> {
        let declared = |name: &str| match self.declared_type(prelude, name) {
            Some(TypeDef::Struct(id)) => Some(id),
            _ => None,
        };
        let stride = declared("Stride");
        let restart = declared("Restart");
        let mut reversal = None;
        for (index, info) in self.fns.iter().enumerate() {
            meter.work(1)?;
            if info.module == prelude
                && info.name == "reversed"
                && matches!(&info.params[..], [param] if matches!(param.ty, Ty::Struct(range, _) if range == self.range))
            {
                reversal = Some(FnId(meter.index(index)?));
            }
        }
        self.stride = stride;
        self.restart = restart;
        self.range_reversal = reversal;
        self.domains = self.bind_domains(meter, prelude)?;
        Ok(())
    }

    /// Outside the prelude a domain type keeps the traits its representation gives it, which the
    /// solver asks before any signature is lowered.
    pub(in crate::check) fn seal_domains_in(
        &mut self,
        budget: &dyn Budget,
        prelude: ModuleId,
    ) -> Result<(), CompilerError> {
        for (name, domain) in [
            ("Handle", false),
            ("Link", false),
            ("Arena", true),
            ("Graph", true),
        ] {
            budget.work(1)?;
            if let Some(TypeDef::Struct(id)) = self.declared_type(prelude, name) {
                let sealed = &mut self.structs[id.0 as usize].sealed;
                sealed.structural = true;
                sealed.domain = domain;
            }
        }
        Ok(())
    }

    fn bind_domains<M: Producer>(
        &self,
        meter: &M,
        prelude: ModuleId,
    ) -> Result<Option<Domains>, M::Error> {
        let declared = |name: &str| match self.declared_type(prelude, name) {
            Some(TypeDef::Struct(id)) => Some(id),
            _ => None,
        };
        let field = |id: StructId, name: &str| {
            let fields = &self.struct_info(id).fields;
            let at = fields.iter().position(|(field, _)| field == name)?;
            u32::try_from(at).ok()
        };
        let mut functions = [
            ("arena", None),
            ("graph", None),
            ("slot_of", None),
            ("link_slot_of", None),
            ("entries", None),
        ];
        for (index, info) in self.fns.iter().enumerate() {
            meter.work(1)?;
            if info.module != prelude {
                continue;
            }
            for (name, found) in &mut functions {
                if info.name == *name {
                    *found = Some(FnId(meter.index(index)?));
                }
            }
        }
        let [arena_new, graph_new, slot_of, link_slot_of, entries] =
            functions.map(|(_, found)| found);
        let bound = (|| {
            let (arena, graph) = (declared("Arena")?, declared("Graph")?);
            Some(Domains {
                handle: declared("Handle")?,
                link: declared("Link")?,
                arena,
                graph,
                arena_new: arena_new?,
                graph_new: graph_new?,
                slot_of: slot_of?,
                link_slot_of: link_slot_of?,
                entries: entries?,
                tag: field(arena, "tag")?,
                marks: field(arena, "marks")?,
                values: field(arena, "values")?,
                nodes: field(graph, "nodes")?,
                links: field(graph, "links")?,
            })
        })();
        Ok(bound)
    }
}

pub(super) fn module<M: Producer>(
    meter: &M,
    builtins: &[FunctionEntry],
    name: &str,
    types: &[(&str, TypeDef)],
) -> Result<ModuleInfo, M::Error> {
    let mut info = record(meter, || {
        Ok(ModuleInfo {
            name: text(meter, name)?,
            types: dictionary(meter)?,
            values: dictionary(meter)?,
            variants: dictionary(meter)?,
            imports: dictionary(meter)?,
            marked_imports: set(meter)?,
            interfaces: dictionary(meter)?,
            storage: record(meter, || Ok(ModuleStorage::default()))?,
        })
    })?;
    for (name, ty) in types {
        meter.work(1)?;
        info.storage
            .types
            .insert(meter, &mut info.types, name, || record(meter, || Ok(*ty)))?;
    }
    for (index, builtin) in builtins.iter().enumerate() {
        meter.work(1)?;
        if builtin.written.module == Some(name) {
            publish(
                meter,
                &mut info.storage.values,
                &mut info.values,
                &builtin.written.name,
                index,
            )?;
        }
    }
    meter.poll()?;
    Ok(info)
}

fn publish<M: Producer>(
    meter: &M,
    storage: &mut MapStorage,
    values: &mut HashMap<String, ValueDef>,
    name: &str,
    index: usize,
) -> Result<(), M::Error> {
    let id = BuiltinId(meter.index(index)?);
    meter.nodes(1)?;
    meter.prepay_retirement(1)?;
    if let Some(ValueDef::Builtins(earlier)) = values.get_mut(name) {
        meter.grow(earlier, &mut 0, 1)?;
        earlier.push(id);
        return Ok(());
    }
    storage.insert(meter, values, name, || {
        record(meter, || {
            let mut ids = vector(meter)?;
            meter.grow(&mut ids, &mut 0, 1)?;
            ids.push(id);
            Ok(ValueDef::Builtins(ids))
        })
    })
}

fn build<M: WorldProducer>(meter: &M) -> Result<World, M::Error> {
    meter.work(1)?;
    meter.nodes(1)?;
    let mut storage = record(meter, || Ok(WorldStorage::default()))?;
    let (mut structs, enums) = nominals(meter, &mut storage)?;
    let builtins = functions();
    register_closes(meter, builtins, &mut structs)?;
    let prelude_values = prelude_values(meter, builtins, &mut storage)?;
    let modules = modules(meter, builtins, &mut storage.modules)?;
    assert_eq!(enums.len(), PRELUDE_ENUMS);
    let mut effects = Effects::new_with(meter)?;
    for effect in wizir::language::effects() {
        meter.work(1)?;
        effects
            .declare_with(meter, effect.path, None)?
            .expect("a standard effect");
    }
    meter.prepay_retirement(1)?;
    let mut world = World {
        effects,
        modules,
        structs,
        enums,
        fns: vector(meter)?,
        fn_sites: dictionary(meter)?,
        consts: vector(meter)?,
        tests: vector(meter)?,
        interfaces: vector(meter)?,
        conformances: vector(meter)?,
        builtins,
        prelude_values,
        prelude_fns: dictionary(meter)?,
        prelude_module: None,
        standard_modules: [None; crate::standard::MODULE_COUNT],
        json_module: None,
        stride: None,
        restart: None,
        range_reversal: None,
        domains: None,
        packages: None,
        range: RANGE,
        caps: CAPS,
        utf8_error: UTF8_ERROR,
        fault: FAULT,
        option: OPTION,
        result: RESULT,
        parse_error: PARSE_ERROR,
        fs_error: FS_ERROR,
        desc: DESC,
        fault_kind: FAULT_KIND,
        resource_shapes: Shapes::empty(Reach::Resource, meter)?,
        capability_shapes: Shapes::empty(Reach::Capability, meter)?,
        function_shapes: Shapes::empty(Reach::Function, meter)?,
        unbounded_shapes: UnboundedShapes::empty(meter)?,
        holds: super::holds::Holds::default(),
        trait_tables: traits::TableCache::unsettled(meter)?,
        storage,
    };
    world.refresh_shapes_and_trait_tables_with(meter)?;
    meter.poll()?;
    Ok(world)
}

/// The compiler-owned and host types of the language source, copied into the world.
fn nominals<M: WorldProducer>(
    meter: &M,
    storage: &mut WorldStorage,
) -> Result<(Vec<StructInfo>, Vec<EnumInfo>), M::Error> {
    let declared = language::compiler_owned();
    let mut structs = vector(meter)?;
    for info in &declared.structs {
        meter.work(1)?;
        meter.grow(&mut structs, &mut storage.structs, 1)?;
        let copied = record(meter, || {
            Ok(StructInfo {
                module: info.module,
                name: text(meter, &info.name)?,
                name_span: info.name_span,
                docs: text(meter, &info.docs)?,
                generics: info.generics,
                generic_names: texts(meter, &info.generic_names)?,
                bounds: unbounded(meter, info.generic_names.len())?,
                fields: members(meter, &info.fields, |ty| ty.copy_with(meter))?,
                public: info.public,
                opaque: info.opaque,
                resource: info.resource,
                task_bound: info.task_bound,
                generated: info.generated,
                sealed: info.sealed,
                close: None,
                span: info.span,
                item: info.item,
            })
        })?;
        structs.push(copied);
    }
    let mut enums = vector(meter)?;
    for info in &declared.enums {
        meter.work(1)?;
        meter.grow(&mut enums, &mut storage.enums, 1)?;
        let copied = record(meter, || {
            Ok(EnumInfo {
                module: info.module,
                name: text(meter, &info.name)?,
                name_span: info.name_span,
                docs: text(meter, &info.docs)?,
                generics: info.generics,
                generic_names: texts(meter, &info.generic_names)?,
                bounds: unbounded(meter, info.generic_names.len())?,
                span: info.span,
                item: info.item,
                variants: members(meter, &info.variants, |payload| {
                    let mut tys = vector(meter)?;
                    for ty in payload {
                        meter.work(1)?;
                        meter.grow(&mut tys, &mut 0, 1)?;
                        tys.push(ty.copy_with(meter)?);
                    }
                    Ok(tys)
                })?,
                labels: vector(meter)?,
                public: info.public,
                opaque: info.opaque,
            })
        })?;
        enums.push(copied);
    }
    meter.poll()?;
    Ok((structs, enums))
}

fn texts<M: Producer>(meter: &M, values: &[String]) -> Result<Vec<String>, M::Error> {
    let mut copied = vector(meter)?;
    for value in values {
        meter.work(1)?;
        meter.grow(&mut copied, &mut 0, 1)?;
        copied.push(text(meter, value)?);
    }
    Ok(copied)
}

fn unbounded<M: Producer>(meter: &M, count: usize) -> Result<Vec<TraitSet>, M::Error> {
    let mut bounds = vector(meter)?;
    for _ in 0..count {
        meter.work(1)?;
        meter.grow(&mut bounds, &mut 0, 1)?;
        bounds.push(record(meter, || Ok(TraitSet::new()))?);
    }
    Ok(bounds)
}

fn members<M: Producer, T>(
    meter: &M,
    values: &[(String, T)],
    copy: impl Fn(&T) -> Result<T, M::Error>,
) -> Result<Vec<(String, T)>, M::Error> {
    let mut copied = vector(meter)?;
    for (name, value) in values {
        meter.work(1)?;
        meter.grow(&mut copied, &mut 0, 1)?;
        let member = record(meter, || Ok((text(meter, name)?, copy(value)?)))?;
        copied.push(member);
    }
    Ok(copied)
}

fn register_closes<M: Producer>(
    meter: &M,
    builtins: &'static [FunctionEntry],
    structs: &mut [StructInfo],
) -> Result<(), M::Error> {
    for (index, builtin) in builtins.iter().enumerate() {
        meter.work(1)?;
        if builtin.written.name != "close" {
            continue;
        }
        let [Ty::Struct(id, _)] = builtin.row().params.as_slice() else {
            continue;
        };
        let info = &mut structs[id.0 as usize];
        if info.resource {
            info.close = Some(Close::Builtin(BuiltinId(meter.index(index)?)));
        }
    }
    meter.poll()
}

fn prelude_values<M: Producer>(
    meter: &M,
    builtins: &[FunctionEntry],
    storage: &mut WorldStorage,
) -> Result<HashMap<String, ValueDef>, M::Error> {
    let mut values = dictionary(meter)?;
    for (index, builtin) in builtins.iter().enumerate() {
        meter.work(1)?;
        if builtin.written.module.is_none() {
            publish(
                meter,
                &mut storage.prelude_values,
                &mut values,
                &builtin.written.name,
                index,
            )?;
        }
    }
    for (name, id, variant) in [
        ("Some", OPTION, 0),
        ("None", OPTION, 1),
        ("Ok", RESULT, 0),
        ("Err", RESULT, 1),
        ("Desc", DESC, 0),
    ] {
        meter.work(1)?;
        storage
            .prelude_values
            .insert(meter, &mut values, name, || {
                record(meter, || Ok(ValueDef::Variant(id, variant)))
            })?;
    }
    meter.poll()?;
    Ok(values)
}

fn modules<M: Producer>(
    meter: &M,
    builtins: &[FunctionEntry],
    capacity: &mut u64,
) -> Result<Vec<ModuleInfo>, M::Error> {
    let mut modules = vector(meter)?;
    for name in STD_MODULE_NAMES {
        meter.work(1)?;
        meter.grow(&mut modules, capacity, 1)?;
        modules.push(module(meter, builtins, name, module_types(name))?);
    }
    Ok(modules)
}

fn module_types(name: &str) -> &'static [(&'static str, TypeDef)] {
    match name {
        "fs" => &[
            ("Error", TypeDef::Enum(FS_ERROR)),
            ("Dir", TypeDef::Struct(DIR)),
            ("File", TypeDef::Struct(FILE)),
            ("Metadata", TypeDef::Struct(METADATA)),
            ("Kind", TypeDef::Enum(FS_KIND)),
        ],
        "env" => &[("Vars", TypeDef::Struct(VARS))],
        "io" => &[("Console", TypeDef::Struct(CONSOLE))],
        "time" => &[("Clock", TypeDef::Struct(CLOCK))],
        "random" => &[("Source", TypeDef::Struct(SOURCE))],
        "process" => &[
            ("Runner", TypeDef::Struct(RUNNER)),
            ("Command", TypeDef::Struct(COMMAND)),
            ("Child", TypeDef::Struct(CHILD)),
            ("Pipe", TypeDef::Struct(PIPE)),
            ("Identity", TypeDef::Struct(IDENTITY)),
            ("Stdio", TypeDef::Enum(STDIO)),
            ("Status", TypeDef::Enum(STATUS)),
            ("Liveness", TypeDef::Enum(LIVENESS)),
            ("Error", TypeDef::Enum(PROCESS_ERROR)),
        ],
        "secrets" => &[("Source", TypeDef::Struct(SECRETS_SOURCE))],
        "net" => &[
            ("Host", TypeDef::Struct(HOST)),
            ("Listener", TypeDef::Struct(LISTENER)),
            ("Socket", TypeDef::Struct(SOCKET)),
            ("Error", TypeDef::Enum(NET_ERROR)),
        ],
        _ => &[],
    }
}
