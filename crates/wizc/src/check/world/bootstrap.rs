macro_rules! sequence {
    ($meter:expr; $($value:expr),* $(,)?) => {
        sequence![$meter, &mut 0; $($value),*]
    };
    ($meter:expr, $capacity:expr;) => {
        $crate::check::world::bootstrap::materialize::vector($meter)?
    };
    ($meter:expr, $capacity:expr; $($value:expr),+ $(,)?) => {{
        let mut values = $crate::check::world::bootstrap::materialize::vector($meter)?;
        append_sequence![$meter, &mut values, $capacity; $($value),+];
        values
    }};
}

macro_rules! append_sequence {
    ($meter:expr, $values:expr, $capacity:expr; $($value:expr),+ $(,)?) => {{
        let values = $values;
        let capacity = $capacity;
        $(
            $meter.work(1)?;
            $meter.grow(values, capacity, 1)?;
            values.push($value);
        )+
    }};
}

mod builtins;
mod bytes;
mod checked;
mod collections;
pub(super) mod materialize;
mod nominals;
mod numeric;
mod runtime;
mod strings;

use std::collections::HashMap;

use crate::check::effects::Effects;
use crate::check::traits;
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::check::types::{BuiltinId, EnumId, ModuleId, StructId};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::builtins::{Builtin, PRELUDE_ENUMS, STD_EFFECTS, STD_MODULES, is_std_builtin};
use super::functions::FunctionSet;
use super::resources::ResourceShapes;
use super::storage::{ModuleStorage, WorldStorage};
use super::{BuiltinSig, ModuleInfo, TypeDef, ValueDef, World, bootstrap};
use materialize::{BootstrapProducer, dictionary, record, set, text, vector};

const PRELUDE_BUILTINS: &[&str] = &[
    "print",
    "List",
    "Map",
    "Set",
    "Deque",
    "panic",
    "sqrt",
    "abs",
    "min",
    "max",
    "Float",
    "Int",
    "bit_and",
    "bit_or",
    "bit_xor",
    "bit_not",
    "shl",
    "shr",
    "checked_add",
    "checked_sub",
    "checked_mul",
    "checked_div",
    "checked_rem",
    "checked_neg",
    "checked_abs",
    "checked_shl",
    "checked_shr",
    "checked_sqrt",
    "checked_int",
    "Int8",
    "Int16",
    "Int32",
    "Int128",
    "Uint8",
    "Uint16",
    "Uint32",
    "Uint64",
    "Uint128",
    "Float32",
    "Float64",
    "checked_int8",
    "checked_int16",
    "checked_int32",
    "checked_int128",
    "checked_uint8",
    "checked_uint16",
    "checked_uint32",
    "checked_uint64",
    "checked_uint128",
    "checked_float",
    "wrapping_add",
    "wrapping_sub",
    "wrapping_mul",
    "wrapping_div",
    "wrapping_neg",
    "wrapping_abs",
    "saturating_add",
    "saturating_sub",
    "saturating_mul",
    "saturating_div",
    "saturating_neg",
    "saturating_abs",
    "to_bits",
    "from_bits",
    "total_key",
    "count_ones",
    "push",
    "pop",
    "len",
    "contains",
    "map",
    "filter",
    "swap",
    "sort",
    "get",
    "join",
    "contains_key",
    "remove",
    "keys",
    "values",
    "add",
    "union",
    "intersect",
    "difference",
    "push_front",
    "push_back",
    "pop_front",
    "pop_back",
    "front",
    "back",
    "Heap",
    "peek",
    "first_entry",
    "byte_count",
    "slice",
    "byte_slice",
    "chars",
    "code_point",
    "character",
    "concat",
    "index_of",
    "insertion_point",
    "sorted",
    "min",
    "max",
    "repeat",
    "is_ascii_digit",
    "is_ascii_alpha",
    "is_ascii_alphanumeric",
    "is_ascii_space",
    "lines",
    "split",
    "trim",
    "starts_with",
    "ends_with",
    "replace",
    "to_upper",
    "to_lower",
    "parse_int",
    "parse_float",
    "Bytes",
    "to_bytes",
    "encode_utf8",
    "decode_utf8",
    "unwrap",
    "unwrap_or",
    "is_some",
    "is_none",
    "is_ok",
    "is_err",
    "channel",
    "send",
    "receive",
    "close",
    "exit",
];

impl World {
    pub fn new() -> Self {
        ordinary(build(&Ordinary))
    }

    pub(in crate::check) fn new_in(budget: &dyn Budget) -> Result<Self, CompilerError> {
        build(&Controlled(budget))
    }

    pub fn publish_prelude(&mut self, module_id: ModuleId) {
        ordinary(self.publish_prelude_with(&Ordinary, module_id));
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
        let mut published = bootstrap::materialize::vector(meter)?;
        let mut capacity = 0;
        for (name, def) in &self.module(module_id).values {
            meter.work(1)?;
            let ValueDef::Fns(set) = def else { continue };
            if !set.iter().any(|id| self.fn_info(*id).public) {
                continue;
            }
            meter.grow(&mut published, &mut capacity, 1)?;
            published.push(bootstrap::materialize::record(meter, || {
                Ok((
                    bootstrap::materialize::text(meter, name)?,
                    set.copy_with(meter)?,
                ))
            })?);
        }
        self.publish_prelude_entries_with(meter, published)?;
        meter.poll()?;
        self.prelude_module = Some(module_id);
        Ok(())
    }
}

pub(super) fn module<M: Producer>(
    meter: &M,
    builtins: &[BuiltinSig],
    name: &str,
    fns: &[Builtin],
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
    for kind in fns {
        meter.work(1)?;
        let id = id_of(meter, builtins, *kind)?;
        meter.work(1)?;
        let name = builtins[id.0 as usize].name;
        info.storage
            .values
            .insert(meter, &mut info.values, name, || {
                record(meter, || {
                    Ok(ValueDef::Builtins(sequence![meter;
                        record(meter, || Ok(id))?
                    ]))
                })
            })?;
    }
    meter.poll()?;
    Ok(info)
}

fn build<M: BootstrapProducer>(meter: &M) -> Result<World, M::Error> {
    meter.work(1)?;
    meter.nodes(1)?;
    let mut storage = record(meter, || Ok(WorldStorage::default()))?;
    let (structs, enums) = nominals::nominals(meter, &mut storage)?;
    let builtins = builtins::builtins(meter, &mut storage.builtins)?;
    let prelude_values = prelude_values(meter, &builtins, &mut storage)?;
    let modules = modules(meter, &builtins, &mut storage.modules)?;
    debug_assert_eq!(modules.len(), STD_MODULES);
    assert_eq!(enums.len(), PRELUDE_ENUMS);
    let mut effects = Effects::new_with(meter)?;
    for path in STD_EFFECTS {
        meter.work(1)?;
        effects
            .declare_with(meter, path, None)?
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
        json_module: None,
        range: StructId(0),
        caps: StructId(1),
        utf8_error: StructId(2),
        option: EnumId(0),
        result: EnumId(1),
        parse_error: EnumId(2),
        fs_error: EnumId(3),
        desc: EnumId(4),
        resource_shapes: ResourceShapes::empty(meter)?,
        trait_tables: traits::TableCache::unsettled(meter)?,
        storage,
    };
    world.refresh_resource_shapes_with(meter)?;
    meter.poll()?;
    Ok(world)
}

fn id_of<M: Materializer>(
    meter: &M,
    builtins: &[BuiltinSig],
    kind: Builtin,
) -> Result<BuiltinId, M::Error> {
    for (index, builtin) in builtins.iter().enumerate() {
        meter.work(2)?;
        if builtin.kind == kind {
            return Ok(BuiltinId(meter.index(index)?));
        }
    }
    unreachable!("a registered builtin")
}

fn prelude_values<M: Producer>(
    meter: &M,
    builtins: &[BuiltinSig],
    storage: &mut WorldStorage,
) -> Result<HashMap<String, ValueDef>, M::Error> {
    let mut values = dictionary(meter)?;
    for name in PRELUDE_BUILTINS
        .iter()
        .copied()
        .chain(crate::bytes::names())
    {
        meter.work(1)?;
        let ids = ids_of(meter, builtins, name)?;
        meter.work(1)?;
        if ids.is_empty() {
            meter.work(1)?;
            drop(ids);
        } else {
            storage
                .prelude_values
                .insert(meter, &mut values, name, || {
                    record(meter, || Ok(ValueDef::Builtins(ids)))
                })?;
        }
    }
    for (name, id, variant) in [
        ("Some", EnumId(0), 0),
        ("None", EnumId(0), 1),
        ("Ok", EnumId(1), 0),
        ("Err", EnumId(1), 1),
        ("Desc", EnumId(4), 0),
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
    builtins: &[BuiltinSig],
    capacity: &mut u64,
) -> Result<Vec<ModuleInfo>, M::Error> {
    use Builtin as B;
    Ok(sequence![meter, capacity;
        module(meter, builtins, "std", &[], &[])?,
        module(
            meter,
            builtins,
            "fs",
            &[
                B::FsReadText,
                B::FsWriteText,
                B::FsReadBytes,
                B::FsWriteBytes,
                B::FsExists,
                B::FsListDir,
            ],
            &[("Error", TypeDef::Enum(EnumId(3)))],
        )?,
        module(meter, builtins, "env", &[B::EnvArgs, B::EnvVar], &[])?,
        module(meter, builtins, "io", &[B::IoReadLine, B::IoEprint], &[])?,
        module(meter, builtins, "time", &[B::TimeNowMs, B::TimeSleepMs], &[])?,
        module(meter, builtins, "random", &[B::RandomInt, B::RandomFloat], &[])?
    ])
}

fn ids_of<M: Producer>(
    meter: &M,
    builtins: &[BuiltinSig],
    name: &str,
) -> Result<Vec<BuiltinId>, M::Error> {
    let mut ids = vector(meter)?;
    let mut capacity = 0;
    for (index, builtin) in builtins.iter().enumerate() {
        meter.work(1)?;
        if meter.text_eq(builtin.name, name)? {
            meter.work(1)?;
            if !is_std_builtin(builtin.kind) {
                meter.work(1)?;
                meter.nodes(1)?;
                meter.grow(&mut ids, &mut capacity, 1)?;
                meter.prepay_retirement(1)?;
                ids.push(BuiltinId(meter.index(index)?));
            }
        }
    }
    meter.poll()?;
    Ok(ids)
}

#[cfg(test)]
mod tests;
