use crate::check::traits::TraitSet;
use crate::check::types::{ModuleId, StructId, Ty};
use crate::check::world::materialize::{
    WorldProducer, leaf, nominal, record, text, text_record, tuple, unary,
};
use crate::check::world::{DENIAL, ENFORCER, EnumInfo, STDIO, Sealed, StructInfo};
use crate::span::Span;

const FS: u32 = 1;
const ENV: u32 = 2;
const IO: u32 = 3;
const TIME: u32 = 4;
const RANDOM: u32 = 5;
const PROCESS: u32 = 8;
const SECRETS: u32 = 9;
const NET: u32 = 10;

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
                sequence![meter; text_record(meter, "C")?]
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
            generated: false,
            sealed: shape.sealed,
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
    sealed: Sealed,
}

const VALUE: Shape = Shape {
    opaque: true,
    resource: false,
    generic: false,
    sealed: Sealed::NONE,
};
const RESOURCE: Shape = Shape {
    opaque: true,
    resource: true,
    generic: false,
    sealed: Sealed::NONE,
};
/// A resource that may move to another task.
const MOVED: Shape = Shape {
    sealed: Sealed::TRANSFER,
    ..RESOURCE
};
const RECORD: Shape = Shape {
    opaque: false,
    resource: false,
    generic: false,
    sealed: Sealed::NONE,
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

fn list_of<M: WorldProducer>(meter: &M, element: Ty) -> Result<Ty, M::Error> {
    unary(meter, element, Ty::List)
}

fn strukt<M: WorldProducer>(meter: &M, id: StructId) -> Result<Ty, M::Error> {
    nominal(meter, id, sequence![meter; ], Ty::Struct)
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
            MOVED,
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
                sealed: Sealed {
                    affine: true,
                    ..Sealed::TRANSFER
                },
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
            PROCESS,
            "Runner",
            "The right to start child processes, with every executable it may start or none for any.",
            VALUE,
            sequence![
                meter;
                field(meter, "exes", list_of(meter, str_ty(meter)?)?)?,
                field(meter, "restricted", boolean(meter)?)?,
                field(meter, "id", int(meter)?)?
            ]
        )?,
        nominal_struct(
            meter,
            PROCESS,
            "Command",
            "What to start: the executable, the argument vector, the working directory, the whole environment and the three streams.",
            RECORD,
            sequence![
                meter;
                field(meter, "exe", str_ty(meter)?)?,
                field(meter, "argv", list_of(meter, str_ty(meter)?)?)?,
                field(meter, "cwd", str_ty(meter)?)?,
                field(
                    meter,
                    "env",
                    list_of(meter, tuple(meter, sequence![meter; str_ty(meter)?, str_ty(meter)?])?)?
                )?,
                field(meter, "stdin", nominal(meter, STDIO, sequence![meter; ], Ty::Enum)?)?,
                field(meter, "stdout", nominal(meter, STDIO, sequence![meter; ], Ty::Enum)?)?,
                field(meter, "stderr", nominal(meter, STDIO, sequence![meter; ], Ty::Enum)?)?
            ]
        )?,
        nominal_struct(
            meter,
            PROCESS,
            "Child",
            "A running child process; closing it ends it and everything it started.",
            MOVED,
            sequence![
                meter;
                field(meter, "handle", int(meter)?)?,
                field(meter, "stdin", int(meter)?)?,
                field(meter, "stdout", int(meter)?)?,
                field(meter, "stderr", int(meter)?)?
            ]
        )?,
        nominal_struct(
            meter,
            PROCESS,
            "Pipe",
            "One end of a child's stream, closed exactly once.",
            MOVED,
            sequence![meter; field(meter, "handle", int(meter)?)?]
        )?,
        nominal_struct(
            meter,
            PROCESS,
            "Identity",
            "A child named by its process number, its start time and a platform token, so a reused number is not mistaken for it.",
            RECORD,
            sequence![
                meter;
                field(meter, "pid", int(meter)?)?,
                field(meter, "start", int(meter)?)?,
                field(meter, "token", str_ty(meter)?)?
            ]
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
            Shape {
                sealed: Sealed {
                    show: true,
                    ..Sealed::TRANSFER
                },
                ..VALUE
            },
            sequence![meter; ]
        )?,
        nominal_struct(
            meter,
            NET,
            "Host",
            "A name or literal address, with the rights and the port the launch allowed; it never resolves.",
            VALUE,
            sequence![
                meter;
                field(meter, "name", str_ty(meter)?)?,
                field(meter, "rights", int(meter)?)?,
                field(meter, "chain", list_of(meter, int(meter)?)?)?,
                field(
                    meter,
                    "ports",
                    tuple(
                        meter,
                        sequence![
                            meter;
                            list_of(meter, int(meter)?)?,
                            list_of(meter, int(meter)?)?
                        ]
                    )?
                )?
            ]
        )?,
        nominal_struct(
            meter,
            NET,
            "Listener",
            "A bound socket that accepts connections, closed exactly once.",
            MOVED,
            sequence![
                meter;
                field(meter, "handle", int(meter)?)?,
                field(meter, "port", int(meter)?)?,
                field(meter, "chain", list_of(meter, int(meter)?)?)?
            ]
        )?,
        nominal_struct(
            meter,
            NET,
            "Socket",
            "One connection, closed exactly once.",
            MOVED,
            sequence![
                meter;
                field(meter, "handle", int(meter)?)?,
                field(meter, "chain", list_of(meter, int(meter)?)?)?
            ]
        )?
    ])
}

fn variant<M: WorldProducer>(
    meter: &M,
    name: &str,
    payload: Vec<Ty>,
) -> Result<(String, Vec<Ty>), M::Error> {
    record(meter, || Ok((text(meter, name)?, payload)))
}

fn module_enum<M: WorldProducer>(
    meter: &M,
    module: u32,
    name: &str,
    docs: &str,
    variants: Vec<(String, Vec<Ty>)>,
) -> Result<EnumInfo, M::Error> {
    record(meter, || {
        Ok(EnumInfo {
            module: ModuleId(module),
            name: text(meter, name)?,
            name_span: Span::new(0, 0),
            docs: text(meter, docs)?,
            generics: 0,
            generic_names: sequence![meter; ],
            bounds: sequence![meter; ],
            span: Span::new(0, 0),
            variants,
            labels: sequence![meter; ],
            public: true,
            opaque: false,
        })
    })
}

pub(super) fn module_enums<M: WorldProducer>(meter: &M) -> Result<Vec<EnumInfo>, M::Error> {
    Ok(sequence![
        meter;
        module_enum(
            meter,
            PROCESS,
            "Stdio",
            "What a child does with one of its streams.",
            sequence![
                meter;
                variant(meter, "Inherit", sequence![meter; ])?,
                variant(meter, "Piped", sequence![meter; ])?,
                variant(meter, "Null", sequence![meter; ])?
            ]
        )?,
        module_enum(
            meter,
            PROCESS,
            "Status",
            "How a child ended: with an exit code or by a signal.",
            sequence![
                meter;
                variant(meter, "Exited", sequence![meter; int(meter)?])?,
                variant(meter, "Signaled", sequence![meter; int(meter)?])?
            ]
        )?,
        module_enum(
            meter,
            PROCESS,
            "Liveness",
            "Whether the process an identity names is still that process.",
            sequence![
                meter;
                variant(meter, "Live", sequence![meter; ])?,
                variant(meter, "Gone", sequence![meter; ])?,
                variant(meter, "Mismatched", sequence![meter; ])?,
                variant(meter, "Unavailable", sequence![meter; ])?
            ]
        )?,
        module_enum(
            meter,
            PROCESS,
            "Error",
            "Why a process call did not work.",
            sequence![
                meter;
                variant(meter, "NotFound", sequence![meter; str_ty(meter)?])?,
                variant(meter, "PermissionDenied", sequence![meter; str_ty(meter)?])?,
                variant(meter, "Other", sequence![meter; str_ty(meter)?])?,
                variant(meter, "Failed", sequence![meter; int(meter)?])?,
                denied_variant(meter)?,
                variant(meter, "Unsupported", sequence![meter; str_ty(meter)?])?
            ]
        )?,
        module_enum(
            meter,
            NET,
            "Error",
            "Why a network call did not work.",
            sequence![
                meter;
                variant(meter, "Invalid", sequence![meter; str_ty(meter)?])?,
                variant(meter, "NotFound", sequence![meter; str_ty(meter)?])?,
                variant(meter, "Refused", sequence![meter; str_ty(meter)?])?,
                variant(meter, "TimedOut", sequence![meter; str_ty(meter)?])?,
                variant(meter, "Other", sequence![meter; str_ty(meter)?])?,
                denied_variant(meter)?
            ]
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
