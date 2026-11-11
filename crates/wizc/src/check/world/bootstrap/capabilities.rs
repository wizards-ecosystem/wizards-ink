use crate::check::traits::TraitSet;
use crate::check::types::{ModuleId, StructId, Ty};
use crate::check::world::builtins::Builtin;
use crate::check::world::materialize::{
    WorldProducer, leaf, nominal, record, signature, text, text_record, tuple, unary,
};
use crate::check::world::{
    BuiltinSig, CLOCK, CONSOLE, CapOp, DELEGATED, DENIAL, DIR, ENFORCER, EnumInfo, FILE, METADATA,
    REVOKER, SECRET, SECRETS_SOURCE, SOURCE, StructInfo, VARS,
};
use crate::span::Span;

use super::{FS_ERROR, OPTION, RESULT, UTF8_ERROR};

const FS: u32 = 1;
const ENV: u32 = 2;
const IO: u32 = 3;
const TIME: u32 = 4;
const RANDOM: u32 = 5;
const SECRETS: u32 = 8;

fn field<M: WorldProducer>(meter: &M, name: &str, ty: Ty) -> Result<(String, Ty), M::Error> {
    record(meter, || Ok((text(meter, name)?, ty)))
}

fn nominal_struct<M: WorldProducer>(
    meter: &M,
    module: u32,
    name: &str,
    docs: &str,
    shape: Shape,
    fields: Vec<(String, Ty)>,
) -> Result<StructInfo, M::Error> {
    let generic = shape.generic;
    record(meter, || {
        Ok(StructInfo {
            module: ModuleId(module),
            name: text(meter, name)?,
            name_span: Span::new(0, 0),
            docs: text(meter, docs)?,
            generics: u32::from(generic),
            generic_names: if generic {
                sequence![meter; text_record(meter, "T")?]
            } else {
                sequence![meter; ]
            },
            bounds: if generic {
                sequence![meter; record(meter, || Ok(TraitSet::new()))?]
            } else {
                sequence![meter; ]
            },
            fields,
            public: true,
            opaque: shape.opaque,
            resource: shape.resource,
            task_bound: false,
            close: None,
            span: Span::new(0, 0),
        })
    })
}

#[derive(Clone, Copy)]
struct Shape {
    opaque: bool,
    resource: bool,
    generic: bool,
}

const VALUE: Shape = Shape {
    opaque: true,
    resource: false,
    generic: false,
};
const RESOURCE: Shape = Shape {
    opaque: true,
    resource: true,
    generic: false,
};
const RECORD: Shape = Shape {
    opaque: false,
    resource: false,
    generic: false,
};

fn int<M: WorldProducer>(meter: &M) -> Result<Ty, M::Error> {
    leaf(meter, || Ty::Int)
}

fn str_ty<M: WorldProducer>(meter: &M) -> Result<Ty, M::Error> {
    leaf(meter, || Ty::Str)
}

fn boolean<M: WorldProducer>(meter: &M) -> Result<Ty, M::Error> {
    leaf(meter, || Ty::Bool)
}

fn bytes<M: WorldProducer>(meter: &M) -> Result<Ty, M::Error> {
    leaf(meter, || Ty::Bytes)
}

fn unit<M: WorldProducer>(meter: &M) -> Result<Ty, M::Error> {
    tuple(meter, sequence![meter; ])
}

fn list_of<M: WorldProducer>(meter: &M, element: Ty) -> Result<Ty, M::Error> {
    unary(meter, element, Ty::List)
}

fn strukt<M: WorldProducer>(meter: &M, id: StructId) -> Result<Ty, M::Error> {
    nominal(meter, id, sequence![meter; ], Ty::Struct)
}

fn delegated<M: WorldProducer>(meter: &M, inner: Ty) -> Result<Ty, M::Error> {
    nominal(meter, DELEGATED, sequence![meter; inner], Ty::Struct)
}

fn caps<M: WorldProducer>(meter: &M) -> Result<Ty, M::Error> {
    strukt(meter, super::CAPS)
}

fn utf8_result<M: WorldProducer>(meter: &M) -> Result<Ty, M::Error> {
    nominal(
        meter,
        RESULT,
        sequence![meter; str_ty(meter)?, strukt(meter, UTF8_ERROR)?],
        Ty::Enum,
    )
}

fn fs_result<M: WorldProducer>(meter: &M, ok: Ty) -> Result<Ty, M::Error> {
    nominal(
        meter,
        RESULT,
        sequence![meter; ok, nominal(meter, FS_ERROR, sequence![meter; ], Ty::Enum)?],
        Ty::Enum,
    )
}

#[expect(clippy::too_many_lines, reason = "one record per capability nominal")]
pub(super) fn structs<M: WorldProducer>(meter: &M) -> Result<Vec<StructInfo>, M::Error> {
    let handle = |meter: &M| -> Result<Vec<(String, Ty)>, M::Error> {
        Ok(sequence![
            meter;
            field(meter, "handle", int(meter)?)?,
            field(meter, "rights", int(meter)?)?,
            field(meter, "chain", list_of(meter, int(meter)?)?)?
        ])
    };
    Ok(sequence![
        meter;
        nominal_struct(
            meter,
            FS,
            "Dir",
            "A directory and what lies beneath it, read-only or read-write.",
            VALUE,
            handle(meter)?
        )?,
        nominal_struct(
            meter,
            FS,
            "File",
            "A file opened through a directory, closed exactly once.",
            RESOURCE,
            handle(meter)?
        )?,
        nominal_struct(
            meter,
            FS,
            "Metadata",
            "What `fs.stat` found: the kind, size, modification time and the identity of the opened object.",
            RECORD,
            sequence![
                meter;
                field(meter, "is_dir", boolean(meter)?)?,
                field(meter, "size", int(meter)?)?,
                field(meter, "modified_ms", int(meter)?)?,
                field(meter, "identity", str_ty(meter)?)?
            ]
        )?,
        nominal_struct(
            meter,
            ENV,
            "Vars",
            "The environment variables a capability may read.",
            VALUE,
            sequence![
                meter;
                field(meter, "names", list_of(meter, str_ty(meter)?)?)?,
                field(meter, "restricted", boolean(meter)?)?
            ]
        )?,
        nominal_struct(
            meter,
            TIME,
            "Clock",
            "The right to read the clock and to sleep.",
            VALUE,
            sequence![meter; ]
        )?,
        nominal_struct(
            meter,
            RANDOM,
            "Source",
            "The right to draw random numbers.",
            VALUE,
            sequence![meter; ]
        )?,
        nominal_struct(
            meter,
            IO,
            "Console",
            "The right to use the standard streams the host passed.",
            VALUE,
            sequence![meter; ]
        )?,
        nominal_struct(
            meter,
            0,
            "Denial",
            "Why a capability refused an operation.",
            RECORD,
            sequence![
                meter;
                field(meter, "operation", str_ty(meter)?)?,
                field(meter, "required", str_ty(meter)?)?,
                field(meter, "granted", str_ty(meter)?)?,
                field(meter, "enforcer", nominal(meter, ENFORCER, sequence![meter; ], Ty::Enum)?)?
            ]
        )?,
        nominal_struct(
            meter,
            0,
            "Delegated",
            "A capability on its way to another task: `receive` unwraps it.",
            Shape {
                generic: true,
                ..VALUE
            },
            sequence![meter; field(meter, "value", leaf(meter, || Ty::Param(0))?)?]
        )?,
        nominal_struct(
            meter,
            0,
            "Revoker",
            "The right to revoke a capability; closing it revokes.",
            RESOURCE,
            sequence![meter; field(meter, "id", int(meter)?)?]
        )?,
        nominal_struct(
            meter,
            SECRETS,
            "Source",
            "The right to mint secrets.",
            VALUE,
            sequence![meter; ]
        )?,
        nominal_struct(
            meter,
            SECRETS,
            "Secret",
            "Bytes that render as `<redacted>`, cannot be compared with `==` and are zeroed when freed.",
            VALUE,
            sequence![meter; ]
        )?
    ])
}

pub(super) fn enforcer<M: WorldProducer>(meter: &M) -> Result<EnumInfo, M::Error> {
    let variant = |name: &str| -> Result<(String, Vec<Ty>), M::Error> {
        record(meter, || Ok((text(meter, name)?, sequence![meter; ])))
    };
    record(meter, || {
        Ok(EnumInfo {
            module: ModuleId(0),
            name: text(meter, "Enforcer")?,
            name_span: Span::new(0, 0),
            docs: text(meter, "What stopped an operation.")?,
            generics: 0,
            generic_names: sequence![meter; ],
            bounds: sequence![meter; ],
            span: Span::new(0, 0),
            variants: sequence![
                meter;
                variant("LanguageCheck")?,
                variant("HostEnforcement")?,
                variant("ComponentIsolation")?,
                variant("TrustedNative")?,
                variant("Unsupported")?
            ],
            labels: sequence![meter; ],
            public: true,
            opaque: false,
        })
    })
}

pub(super) fn denied_variant<M: WorldProducer>(meter: &M) -> Result<(String, Vec<Ty>), M::Error> {
    record(meter, || {
        Ok((
            text(meter, "Denied")?,
            sequence![meter; strukt(meter, DENIAL)?],
        ))
    })
}

fn sig<M: WorldProducer>(
    meter: &M,
    name: &'static str,
    params: Vec<Ty>,
    ret: Ty,
    op: CapOp,
) -> Result<BuiltinSig, M::Error> {
    signature(meter, name, 0, params, ret, Builtin::Cap(op))
}

pub(super) fn append<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    use CapOp as C;
    append_sequence![
        meter,
        signatures,
        capacity;
        sig(meter, "read_only", sequence![meter; caps(meter)?, str_ty(meter)?], fs_result(meter, strukt(meter, DIR)?)?, C::OpenDir { write: false })?,
        sig(meter, "read_only", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, strukt(meter, DIR)?)?, C::OpenDir { write: false })?,
        sig(meter, "read_write", sequence![meter; caps(meter)?, str_ty(meter)?], fs_result(meter, strukt(meter, DIR)?)?, C::OpenDir { write: true })?,
        sig(meter, "read_write", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, strukt(meter, DIR)?)?, C::OpenDir { write: true })?,
        sig(meter, "read_text", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, str_ty(meter)?)?, C::ReadText)?,
        sig(meter, "write_text", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?, str_ty(meter)?], fs_result(meter, unit(meter)?)?, C::WriteText)?,
        sig(meter, "read_bytes", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, bytes(meter)?)?, C::ReadBytes)?,
        sig(meter, "write_bytes", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?, bytes(meter)?], fs_result(meter, unit(meter)?)?, C::WriteBytes)?,
        sig(meter, "exists", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, boolean(meter)?)?, C::Exists)?,
        sig(meter, "list_dir", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, list_of(meter, str_ty(meter)?)?)?, C::ListDir)?,
        sig(meter, "stat", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, strukt(meter, METADATA)?)?, C::Stat)?,
        sig(meter, "mkdir_all", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, unit(meter)?)?, C::MkdirAll)?,
        sig(meter, "remove_file", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, unit(meter)?)?, C::RemoveFile)?,
        sig(meter, "remove_dir_all", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, unit(meter)?)?, C::RemoveDirAll)?,
        sig(meter, "rename_replace", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?, str_ty(meter)?], fs_result(meter, unit(meter)?)?, C::RenameReplace)?,
        sig(meter, "open_read", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, strukt(meter, FILE)?)?, C::OpenRead)?,
        sig(meter, "open_write", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, strukt(meter, FILE)?)?, C::OpenWrite)?,
        sig(meter, "open_append", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, strukt(meter, FILE)?)?, C::OpenAppend)?,
        sig(meter, "create_new", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, strukt(meter, FILE)?)?, C::CreateNew)?,
        sig(meter, "create_private", sequence![meter; strukt(meter, DIR)?, str_ty(meter)?], fs_result(meter, strukt(meter, FILE)?)?, C::CreatePrivate)?,
        sig(meter, "read", sequence![meter; strukt(meter, FILE)?, int(meter)?], fs_result(meter, bytes(meter)?)?, C::FileRead)?,
        sig(meter, "write", sequence![meter; strukt(meter, FILE)?, bytes(meter)?], fs_result(meter, int(meter)?)?, C::FileWrite)?,
        sig(meter, "sync", sequence![meter; strukt(meter, FILE)?], fs_result(meter, unit(meter)?)?, C::FileSync)?,
        sig(meter, "try_lock_exclusive", sequence![meter; strukt(meter, FILE)?], fs_result(meter, boolean(meter)?)?, C::TryLock)?,
        sig(meter, "%release", sequence![meter; strukt(meter, FILE)?], unit(meter)?, C::FileRelease)?,
        sig(meter, "vars", sequence![meter; caps(meter)?], strukt(meter, VARS)?, C::EnvVars)?,
        sig(meter, "only", sequence![meter; strukt(meter, VARS)?, list_of(meter, str_ty(meter)?)?], strukt(meter, VARS)?, C::EnvOnly)?,
        sig(meter, "get", sequence![meter; strukt(meter, VARS)?, str_ty(meter)?], nominal(meter, OPTION, sequence![meter; str_ty(meter)?], Ty::Enum)?, C::EnvGet)?,
        sig(meter, "names", sequence![meter; strukt(meter, VARS)?], list_of(meter, str_ty(meter)?)?, C::EnvNames)?,
        sig(meter, "clock", sequence![meter; caps(meter)?], strukt(meter, CLOCK)?, C::TimeClock)?,
        sig(meter, "now_ms", sequence![meter; strukt(meter, CLOCK)?], int(meter)?, C::TimeNow)?,
        sig(meter, "sleep_ms", sequence![meter; strukt(meter, CLOCK)?, int(meter)?], unit(meter)?, C::TimeSleep)?,
        sig(meter, "source", sequence![meter; caps(meter)?], strukt(meter, SOURCE)?, C::RandomSource)?,
        sig(meter, "int", sequence![meter; strukt(meter, SOURCE)?, int(meter)?, int(meter)?], int(meter)?, C::RandomInt)?,
        sig(meter, "float", sequence![meter; strukt(meter, SOURCE)?], leaf(meter, || Ty::Float)?, C::RandomFloat)?,
        sig(meter, "source", sequence![meter; caps(meter)?], strukt(meter, SECRETS_SOURCE)?, C::SecretsSource)?,
        sig(meter, "token", sequence![meter; int(meter)?], strukt(meter, SECRET)?, C::SecretToken { source: false })?,
        sig(meter, "token", sequence![meter; strukt(meter, SECRETS_SOURCE)?, int(meter)?], strukt(meter, SECRET)?, C::SecretToken { source: true })?,
        sig(meter, "bytes", sequence![meter; int(meter)?], strukt(meter, SECRET)?, C::SecretBytes { source: false })?,
        sig(meter, "bytes", sequence![meter; strukt(meter, SECRETS_SOURCE)?, int(meter)?], strukt(meter, SECRET)?, C::SecretBytes { source: true })?,
        sig(meter, "int", sequence![meter; int(meter)?, int(meter)?], int(meter)?, C::SecretInt { source: false })?,
        sig(meter, "int", sequence![meter; strukt(meter, SECRETS_SOURCE)?, int(meter)?, int(meter)?], int(meter)?, C::SecretInt { source: true })?,
        sig(meter, "wrap", sequence![meter; str_ty(meter)?], strukt(meter, SECRET)?, C::SecretWrap)?,
        sig(meter, "wrap_bytes", sequence![meter; bytes(meter)?], strukt(meter, SECRET)?, C::SecretWrapBytes)?,
        sig(meter, "equal", sequence![meter; strukt(meter, SECRET)?, strukt(meter, SECRET)?], boolean(meter)?, C::SecretEqual)?,
        sig(meter, "expose", sequence![meter; strukt(meter, SECRET)?], utf8_result(meter)?, C::SecretExpose)?,
        sig(meter, "expose_bytes", sequence![meter; strukt(meter, SECRET)?], bytes(meter)?, C::SecretExposeBytes)?,
        sig(meter, "console", sequence![meter; caps(meter)?], strukt(meter, CONSOLE)?, C::IoConsole)?,
        sig(meter, "print", sequence![meter; strukt(meter, CONSOLE)?, str_ty(meter)?], unit(meter)?, C::IoPrint)?,
        sig(meter, "eprint", sequence![meter; strukt(meter, CONSOLE)?, str_ty(meter)?], unit(meter)?, C::IoEprint)?,
        sig(meter, "read_line", sequence![meter; strukt(meter, CONSOLE)?], nominal(meter, OPTION, sequence![meter; str_ty(meter)?], Ty::Enum)?, C::IoReadLine)?,
        sig(meter, "%test_root", sequence![meter; ], caps(meter)?, C::TestRoot)?,
        sig(meter, "revocable", sequence![meter; strukt(meter, DIR)?], tuple(meter, sequence![meter; strukt(meter, DIR)?, strukt(meter, REVOKER)?])?, C::Revocable)?,
        sig(meter, "%revoke", sequence![meter; strukt(meter, REVOKER)?], unit(meter)?, C::Revoke)?,
        sig(meter, "delegate", sequence![meter; caps(meter)?], delegated(meter, caps(meter)?)?, C::Delegate)?,
        sig(meter, "delegate", sequence![meter; strukt(meter, DIR)?], delegated(meter, strukt(meter, DIR)?)?, C::Delegate)?,
        sig(meter, "delegate", sequence![meter; strukt(meter, VARS)?], delegated(meter, strukt(meter, VARS)?)?, C::Delegate)?,
        sig(meter, "delegate", sequence![meter; strukt(meter, CLOCK)?], delegated(meter, strukt(meter, CLOCK)?)?, C::Delegate)?,
        sig(meter, "delegate", sequence![meter; strukt(meter, SOURCE)?], delegated(meter, strukt(meter, SOURCE)?)?, C::Delegate)?,
        sig(meter, "delegate", sequence![meter; strukt(meter, CONSOLE)?], delegated(meter, strukt(meter, CONSOLE)?)?, C::Delegate)?,
        sig(meter, "delegate", sequence![meter; strukt(meter, SECRETS_SOURCE)?], delegated(meter, strukt(meter, SECRETS_SOURCE)?)?, C::Delegate)?,
        sig(meter, "receive", sequence![meter; delegated(meter, caps(meter)?)?], caps(meter)?, C::Receive)?,
        sig(meter, "receive", sequence![meter; delegated(meter, strukt(meter, DIR)?)?], strukt(meter, DIR)?, C::Receive)?,
        sig(meter, "receive", sequence![meter; delegated(meter, strukt(meter, VARS)?)?], strukt(meter, VARS)?, C::Receive)?,
        sig(meter, "receive", sequence![meter; delegated(meter, strukt(meter, CLOCK)?)?], strukt(meter, CLOCK)?, C::Receive)?,
        sig(meter, "receive", sequence![meter; delegated(meter, strukt(meter, SOURCE)?)?], strukt(meter, SOURCE)?, C::Receive)?,
        sig(meter, "receive", sequence![meter; delegated(meter, strukt(meter, CONSOLE)?)?], strukt(meter, CONSOLE)?, C::Receive)?,
        sig(meter, "receive", sequence![meter; delegated(meter, strukt(meter, SECRETS_SOURCE)?)?], strukt(meter, SECRETS_SOURCE)?, C::Receive)?
    ];
    Ok(())
}
