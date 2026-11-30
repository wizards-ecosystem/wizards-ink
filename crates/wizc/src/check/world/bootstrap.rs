macro_rules! sequence {
    ($meter:expr; $($value:expr),* $(,)?) => {
        sequence![$meter, &mut 0; $($value),*]
    };
    ($meter:expr, $capacity:expr;) => {
        $crate::check::world::materialize::vector($meter)?
    };
    ($meter:expr, $capacity:expr; $($value:expr),+ $(,)?) => {{
        let mut values = $crate::check::world::materialize::vector($meter)?;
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
mod capabilities;
mod checked;
mod collections;
mod nominals;
mod numeric;
mod runtime;
mod strings;

use std::collections::HashMap;

use crate::check::effects::Effects;
use crate::check::traits;
use crate::check::types::materialize::{Controlled, Ordinary, Producer, ordinary};
use crate::check::types::{BuiltinId, EnumId, FnId, ModuleId, StructId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::numeric::{Family, IntOp};

use super::builtins::{Builtin, PRELUDE_ENUMS, STD_EFFECTS, STD_MODULES, is_std_builtin};
use super::functions::FunctionSet;
use super::materialize::{WorldProducer, dictionary, record, set, text, vector};
use super::shapes::{Reach, Shapes, UnboundedShapes};
use super::storage::{ModuleStorage, WorldStorage};
use super::{BuiltinSig, Close, ModuleInfo, StructInfo, TypeDef, ValueDef, World};
use super::{
    CHILD, CLOCK, COMMAND, CONSOLE, CapOp, DIR, FILE, HOST, IDENTITY, LISTENER, LIVENESS, METADATA,
    NET_ERROR, PIPE, PROCESS_ERROR, RUNNER, SECRETS_SOURCE, SOCKET, SOURCE, STATUS, STDIO, VARS,
};

pub(super) const RANGE: StructId = StructId(0);
pub(super) const CAPS: StructId = StructId(1);
pub(super) const UTF8_ERROR: StructId = StructId(2);
pub(super) const FAULT: StructId = StructId(3);
pub(super) const FAULT_KIND: EnumId = EnumId(5);
pub(super) const OPTION: EnumId = EnumId(0);
pub(super) const RESULT: EnumId = EnumId(1);
pub(super) const PARSE_ERROR: EnumId = EnumId(2);
const FS_ERROR: EnumId = EnumId(3);
pub(super) const DESC: EnumId = EnumId(4);

const PRELUDE_BUILTINS: &[&str] = &[
    "%test_root",
    "delegate",
    "receive",
    "revocable",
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
    "checked_add",
    "checked_sub",
    "checked_mul",
    "checked_div",
    "checked_rem",
    "checked_neg",
    "checked_abs",
    "checked_shl",
    "checked_shr",
    "checked_pow",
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
    "component_instantiate",
    "component_call",
    "component_close",
    "native_call",
    "native_twin",
    "kind",
    "message",
    "summary",
    "report",
    "site",
    "restarts",
    "suppressed",
    "propagate",
];

const NUM_BUILTINS: [Builtin; 17] = [
    Builtin::Integer(Family::Wrapping, IntOp::Add),
    Builtin::Integer(Family::Wrapping, IntOp::Sub),
    Builtin::Integer(Family::Wrapping, IntOp::Mul),
    Builtin::Integer(Family::Wrapping, IntOp::Div),
    Builtin::Integer(Family::Wrapping, IntOp::Neg),
    Builtin::Integer(Family::Wrapping, IntOp::Abs),
    Builtin::Integer(Family::Wrapping, IntOp::Pow),
    Builtin::Integer(Family::Saturating, IntOp::Add),
    Builtin::Integer(Family::Saturating, IntOp::Sub),
    Builtin::Integer(Family::Saturating, IntOp::Mul),
    Builtin::Integer(Family::Saturating, IntOp::Div),
    Builtin::Integer(Family::Saturating, IntOp::Neg),
    Builtin::Integer(Family::Saturating, IntOp::Abs),
    Builtin::Integer(Family::Saturating, IntOp::Pow),
    Builtin::ToBits,
    Builtin::FromBits,
    Builtin::TotalKey,
];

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
        let mut ids = ids_of_kind(meter, builtins, *kind)?;
        meter.work(1)?;
        let name = builtins[ids[0].0 as usize].name;
        if let Some(ValueDef::Builtins(earlier)) = info.values.get_mut(name) {
            meter.grow(earlier, &mut 0, ids.len())?;
            earlier.append(&mut ids);
            continue;
        }
        info.storage
            .values
            .insert(meter, &mut info.values, name, || {
                record(meter, || Ok(ValueDef::Builtins(ids)))
            })?;
    }
    meter.poll()?;
    Ok(info)
}

fn build<M: WorldProducer>(meter: &M) -> Result<World, M::Error> {
    meter.work(1)?;
    meter.nodes(1)?;
    let mut storage = record(meter, || Ok(WorldStorage::default()))?;
    let (mut structs, enums) = nominals::nominals(meter, &mut storage)?;
    let builtins = builtins::builtins(meter, &mut storage.builtins)?;
    register_closes(meter, &builtins, &mut structs)?;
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
        standard_modules: [None; crate::standard::MODULE_COUNT],
        json_module: None,
        stride: None,
        restart: None,
        range_reversal: None,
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
        unbounded_shapes: UnboundedShapes::default(),
        trait_tables: traits::TableCache::unsettled(meter)?,
        storage,
    };
    world.refresh_shapes_and_trait_tables_with(meter)?;
    meter.poll()?;
    Ok(world)
}

fn register_closes<M: Producer>(
    meter: &M,
    builtins: &[BuiltinSig],
    structs: &mut [StructInfo],
) -> Result<(), M::Error> {
    for (index, builtin) in builtins.iter().enumerate() {
        meter.work(1)?;
        if builtin.name != "close" {
            continue;
        }
        let [Ty::Struct(id, _)] = builtin.params.as_slice() else {
            continue;
        };
        let info = &mut structs[id.0 as usize];
        if info.resource {
            info.close = Some(Close::Builtin(BuiltinId(meter.index(index)?)));
        }
    }
    meter.poll()
}

fn ids_of_kind<M: Producer>(
    meter: &M,
    builtins: &[BuiltinSig],
    kind: Builtin,
) -> Result<Vec<BuiltinId>, M::Error> {
    let mut ids = vector(meter)?;
    let mut capacity = 0;
    for (index, builtin) in builtins.iter().enumerate() {
        meter.work(2)?;
        if builtin.kind == kind {
            meter.nodes(1)?;
            meter.grow(&mut ids, &mut capacity, 1)?;
            meter.prepay_retirement(1)?;
            ids.push(BuiltinId(meter.index(index)?));
        }
    }
    Ok(ids)
}

fn encoded_number_kinds<M: Producer>(
    meter: &M,
    builtins: &[BuiltinSig],
) -> Result<Vec<Builtin>, M::Error> {
    let mut kinds = vector(meter)?;
    let mut capacity = 0;
    for builtin in builtins {
        meter.work(1)?;
        if matches!(builtin.kind, Builtin::BytesNumber(..)) {
            meter.grow(&mut kinds, &mut capacity, 1)?;
            kinds.push(builtin.kind);
        }
    }
    Ok(kinds)
}

fn prelude_values<M: Producer>(
    meter: &M,
    builtins: &[BuiltinSig],
    storage: &mut WorldStorage,
) -> Result<HashMap<String, ValueDef>, M::Error> {
    let mut values = dictionary(meter)?;
    for name in PRELUDE_BUILTINS.iter().copied() {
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

#[expect(clippy::too_many_lines, reason = "one entry per standard module")]
fn modules<M: Producer>(
    meter: &M,
    builtins: &[BuiltinSig],
    capacity: &mut u64,
) -> Result<Vec<ModuleInfo>, M::Error> {
    use Builtin as B;
    use CapOp as C;
    let encoded = encoded_number_kinds(meter, builtins)?;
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
                B::Cap(C::OpenDir { write: false }),
                B::Cap(C::OpenDir { write: true }),
                B::Cap(C::ReadText),
                B::Cap(C::WriteText),
                B::Cap(C::ReadBytes),
                B::Cap(C::WriteBytes),
                B::Cap(C::Exists),
                B::Cap(C::ListDir),
                B::Cap(C::Stat),
                B::Cap(C::MkdirAll),
                B::Cap(C::RemoveFile),
                B::Cap(C::RemoveDirAll),
                B::Cap(C::RenameReplace),
                B::Cap(C::OpenRead),
                B::Cap(C::OpenWrite),
                B::Cap(C::OpenAppend),
                B::Cap(C::CreateNew),
                B::Cap(C::CreatePrivate),
                B::Cap(C::FileRead),
                B::Cap(C::FileWrite),
                B::Cap(C::FileSync),
                B::Cap(C::TryLock),
            ],
            &[
                ("Error", TypeDef::Enum(FS_ERROR)),
                ("Dir", TypeDef::Struct(DIR)),
                ("File", TypeDef::Struct(FILE)),
                ("Metadata", TypeDef::Struct(METADATA)),
            ],
        )?,
        module(
            meter,
            builtins,
            "env",
            &[
                B::EnvArgs,
                B::EnvVar,
                B::Cap(C::EnvVars),
                B::Cap(C::EnvOnly),
                B::Cap(C::EnvGet),
                B::Cap(C::EnvNames),
            ],
            &[("Vars", TypeDef::Struct(VARS))],
        )?,
        module(
            meter,
            builtins,
            "io",
            &[
                B::IoReadLine,
                B::IoEprint,
                B::IoWrite,
                B::IoWriteBytes,
                B::IoFlush,
                B::IoReadBytes,
                B::Cap(C::IoConsole),
                B::Cap(C::IoPrint),
                B::Cap(C::IoEprint),
                B::Cap(C::IoReadLine),
                B::Cap(C::IoWrite),
                B::Cap(C::IoWriteBytes),
                B::Cap(C::IoFlush),
                B::Cap(C::IoReadBytes),
            ],
            &[("Console", TypeDef::Struct(CONSOLE))],
        )?,
        module(
            meter,
            builtins,
            "time",
            &[
                B::TimeNowMs,
                B::TimeMonotonicMs,
                B::TimeSleepMs,
                B::Cap(C::TimeClock),
                B::Cap(C::TimeNow),
                B::Cap(C::TimeMonotonic),
                B::Cap(C::TimeSleep),
            ],
            &[("Clock", TypeDef::Struct(CLOCK))],
        )?,
        module(
            meter,
            builtins,
            "random",
            &[
                B::RandomInt,
                B::RandomFloat,
                B::Cap(C::RandomSource),
                B::Cap(C::RandomInt),
                B::Cap(C::RandomFloat),
            ],
            &[("Source", TypeDef::Struct(SOURCE))],
        )?,
        module(meter, builtins, "bytes", &encoded, &[])?,
        module(meter, builtins, "num", &NUM_BUILTINS, &[])?,
        module(
            meter,
            builtins,
            "process",
            &[
                B::Cap(C::ProcRunner),
                B::Cap(C::ProcSpawn),
                B::Cap(C::ProcTakeStdin),
                B::Cap(C::ProcTakeStdout),
                B::Cap(C::ProcTakeStderr),
                B::Cap(C::ProcRead),
                B::Cap(C::ProcWrite),
                B::Cap(C::ProcWait),
                B::Cap(C::ProcIdentity),
                B::Cap(C::ProcLiveness),
                B::Cap(C::ProcTerminate),
            ],
            &[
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
        )?,
        module(
            meter,
            builtins,
            "secrets",
            &[
                B::Cap(C::SecretsSource),
                B::Cap(C::SecretToken { source: false }),
                B::Cap(C::SecretToken { source: true }),
                B::Cap(C::SecretBytes { source: false }),
                B::Cap(C::SecretBytes { source: true }),
                B::Cap(C::SecretInt { source: false }),
                B::Cap(C::SecretInt { source: true }),
                B::Cap(C::SecretWrap),
                B::Cap(C::SecretWrapBytes),
                B::Cap(C::SecretEqual),
                B::Cap(C::SecretExpose),
                B::Cap(C::SecretExposeBytes),
            ],
            &[("Source", TypeDef::Struct(SECRETS_SOURCE))],
        )?,
        module(
            meter,
            builtins,
            "net",
            &[
                B::Cap(C::NetHost),
                B::Cap(C::NetName),
                B::Cap(C::NetConnect),
                B::Cap(C::NetListen),
                B::Cap(C::NetAccept),
                B::Cap(C::NetLocalPort),
                B::Cap(C::NetRead),
                B::Cap(C::NetWrite),
                B::Cap(C::NetShutdown),
            ],
            &[
                ("Host", TypeDef::Struct(HOST)),
                ("Listener", TypeDef::Struct(LISTENER)),
                ("Socket", TypeDef::Struct(SOCKET)),
                ("Error", TypeDef::Enum(NET_ERROR)),
            ],
        )?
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
