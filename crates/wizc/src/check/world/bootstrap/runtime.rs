use crate::check::types::Ty;
use crate::check::world::BuiltinSig;
use crate::check::world::builtins::Builtin as B;
use crate::check::world::materialize::{WorldProducer, leaf, nominal, signature, tuple, unary};

use super::{FAULT, FAULT_KIND, FS_ERROR, OPTION, RESULT};

pub(super) fn append<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    options(meter, signatures, capacity)?;
    results(meter, signatures, capacity)?;
    files(meter, signatures, capacity)?;
    host(meter, signatures, capacity)?;
    streams(meter, signatures, capacity)?;
    concurrency(meter, signatures, capacity)?;
    faults(meter, signatures, capacity)?;
    components(meter, signatures, capacity)?;
    Ok(())
}

fn options<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "unwrap",
            1,
            sequence![
                meter;
                nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?
            ],
            leaf(meter, || Ty::Param(0))?,
            B::OptUnwrap
        )?,
        signature(
            meter,
            "unwrap_or",
            1,
            sequence![
                meter;
                nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?,
                leaf(meter, || Ty::Param(0))?
            ],
            leaf(meter, || Ty::Param(0))?,
            B::OptUnwrapOr
        )?,
        signature(
            meter,
            "is_some",
            1,
            sequence![
                meter;
                nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?
            ],
            leaf(meter, || Ty::Bool)?,
            B::OptIsSome
        )?,
        signature(
            meter,
            "is_none",
            1,
            sequence![
                meter;
                nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?
            ],
            leaf(meter, || Ty::Bool)?,
            B::OptIsNone
        )?
    ];
    Ok(())
}

fn results<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "unwrap",
            2,
            sequence![
                meter;
                nominal(
                    meter,
                    RESULT,
                    sequence![meter; leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?],
                    Ty::Enum
                )?
            ],
            leaf(meter, || Ty::Param(0))?,
            B::ResUnwrap
        )?,
        signature(
            meter,
            "unwrap_or",
            2,
            sequence![
                meter;
                nominal(
                    meter,
                    RESULT,
                    sequence![meter; leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?],
                    Ty::Enum
                )?,
                leaf(meter, || Ty::Param(0))?
            ],
            leaf(meter, || Ty::Param(0))?,
            B::ResUnwrapOr
        )?,
        signature(
            meter,
            "is_ok",
            2,
            sequence![
                meter;
                nominal(
                    meter,
                    RESULT,
                    sequence![meter; leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?],
                    Ty::Enum
                )?
            ],
            leaf(meter, || Ty::Bool)?,
            B::ResIsOk
        )?,
        signature(
            meter,
            "is_err",
            2,
            sequence![
                meter;
                nominal(
                    meter,
                    RESULT,
                    sequence![meter; leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?],
                    Ty::Enum
                )?
            ],
            leaf(meter, || Ty::Bool)?,
            B::ResIsErr
        )?
    ];
    Ok(())
}

fn files<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "read_text",
            0,
            sequence![meter; leaf(meter, || Ty::Str)?],
            nominal(
                meter,
                RESULT,
                sequence![
                    meter;
                    leaf(meter, || Ty::Str)?,
                    nominal(meter, FS_ERROR, sequence![meter; ], Ty::Enum)?
                ],
                Ty::Enum
            )?,
            B::FsReadText
        )?,
        signature(
            meter,
            "write_text",
            0,
            sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?],
            nominal(
                meter,
                RESULT,
                sequence![
                    meter;
                    tuple(meter, sequence![meter; ])?,
                    nominal(meter, FS_ERROR, sequence![meter; ], Ty::Enum)?
                ],
                Ty::Enum
            )?,
            B::FsWriteText
        )?,
        signature(
            meter,
            "read_bytes",
            0,
            sequence![meter; leaf(meter, || Ty::Str)?],
            nominal(
                meter,
                RESULT,
                sequence![
                    meter;
                    leaf(meter, || Ty::Bytes)?,
                    nominal(meter, FS_ERROR, sequence![meter; ], Ty::Enum)?
                ],
                Ty::Enum
            )?,
            B::FsReadBytes
        )?,
        signature(
            meter,
            "write_bytes",
            0,
            sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Bytes)?],
            nominal(
                meter,
                RESULT,
                sequence![
                    meter;
                    tuple(meter, sequence![meter; ])?,
                    nominal(meter, FS_ERROR, sequence![meter; ], Ty::Enum)?
                ],
                Ty::Enum
            )?,
            B::FsWriteBytes
        )?,
        signature(
            meter,
            "exists",
            0,
            sequence![meter; leaf(meter, || Ty::Str)?],
            leaf(meter, || Ty::Bool)?,
            B::FsExists
        )?,
        signature(
            meter,
            "list_dir",
            0,
            sequence![meter; leaf(meter, || Ty::Str)?],
            nominal(
                meter,
                RESULT,
                sequence![
                    meter;
                    unary(meter, leaf(meter, || Ty::Str)?, Ty::List)?,
                    nominal(meter, FS_ERROR, sequence![meter; ], Ty::Enum)?
                ],
                Ty::Enum
            )?,
            B::FsListDir
        )?
    ];
    Ok(())
}

fn host<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "args",
            0,
            sequence![meter; ],
            unary(meter, leaf(meter, || Ty::Str)?, Ty::List)?,
            B::EnvArgs
        )?,
        signature(
            meter,
            "var",
            0,
            sequence![meter; leaf(meter, || Ty::Str)?],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Str)?], Ty::Enum)?,
            B::EnvVar
        )?,
        signature(
            meter,
            "read_line",
            0,
            sequence![meter; ],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Str)?], Ty::Enum)?,
            B::IoReadLine
        )?,
        signature(
            meter,
            "eprint",
            0,
            sequence![meter; leaf(meter, || Ty::Str)?],
            tuple(meter, sequence![meter; ])?,
            B::IoEprint
        )?,
        signature(meter, "now_ms", 0, sequence![meter; ], leaf(meter, || Ty::Int)?, B::TimeNowMs)?,
        signature(meter, "monotonic_ms", 0, sequence![meter; ], leaf(meter, || Ty::Int)?, B::TimeMonotonicMs)?,
        signature(
            meter,
            "sleep_ms",
            0,
            sequence![meter; leaf(meter, || Ty::Int)?],
            tuple(meter, sequence![meter; ])?,
            B::TimeSleepMs
        )?,
        signature(
            meter,
            "int",
            0,
            sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?],
            leaf(meter, || Ty::Int)?,
            B::RandomInt
        )?,
        signature(
            meter,
            "float",
            0,
            sequence![meter; ],
            leaf(meter, || Ty::Float)?,
            B::RandomFloat
        )?,
        signature(
            meter,
            "exit",
            0,
            sequence![meter; leaf(meter, || Ty::Int)?],
            leaf(meter, || Ty::Never)?,
            B::Exit
        )?
    ];
    Ok(())
}

fn streams<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "write",
            0,
            sequence![meter; leaf(meter, || Ty::Str)?],
            tuple(meter, sequence![meter; ])?,
            B::IoWrite
        )?,
        signature(
            meter,
            "write_bytes",
            0,
            sequence![meter; leaf(meter, || Ty::Bytes)?],
            tuple(meter, sequence![meter; ])?,
            B::IoWriteBytes
        )?,
        signature(
            meter,
            "flush",
            0,
            sequence![meter; ],
            tuple(meter, sequence![meter; ])?,
            B::IoFlush
        )?,
        signature(
            meter,
            "read_bytes",
            0,
            sequence![meter; leaf(meter, || Ty::Int)?],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Bytes)?], Ty::Enum)?,
            B::IoReadBytes
        )?
    ];
    Ok(())
}

fn concurrency<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "join",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Task)?],
            leaf(meter, || Ty::Param(0))?,
            B::TaskJoin
        )?,
        signature(
            meter,
            "channel",
            1,
            sequence![meter; leaf(meter, || Ty::Int)?],
            unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Chan)?,
            B::ChanNew
        )?,
        signature(
            meter,
            "send",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Chan)?,
                leaf(meter, || Ty::Param(0))?
            ],
            tuple(meter, sequence![meter; ])?,
            B::ChanSend
        )?,
        signature(
            meter,
            "receive",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Chan)?],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?,
            B::ChanReceive
        )?,
        signature(
            meter,
            "close",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Chan)?],
            tuple(meter, sequence![meter; ])?,
            B::ChanClose
        )?
    ];
    Ok(())
}

fn faults<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "kind",
            0,
            sequence![meter; nominal(meter, FAULT, sequence![meter; ], Ty::Struct)?],
            nominal(meter, FAULT_KIND, sequence![meter; ], Ty::Enum)?,
            B::FaultKind
        )?,
        signature(
            meter,
            "message",
            0,
            sequence![meter; nominal(meter, FAULT, sequence![meter; ], Ty::Struct)?],
            leaf(meter, || Ty::Str)?,
            B::FaultMessage
        )?,
        signature(
            meter,
            "summary",
            0,
            sequence![meter; nominal(meter, FAULT, sequence![meter; ], Ty::Struct)?],
            leaf(meter, || Ty::Str)?,
            B::FaultSummary
        )?,
        signature(
            meter,
            "report",
            0,
            sequence![meter; nominal(meter, FAULT, sequence![meter; ], Ty::Struct)?],
            leaf(meter, || Ty::Str)?,
            B::FaultReport
        )?,
        signature(
            meter,
            "site",
            0,
            sequence![meter; nominal(meter, FAULT, sequence![meter; ], Ty::Struct)?],
            leaf(meter, || Ty::Str)?,
            B::FaultSite
        )?,
        signature(
            meter,
            "restarts",
            0,
            sequence![meter; nominal(meter, FAULT, sequence![meter; ], Ty::Struct)?],
            leaf(meter, || Ty::Int)?,
            B::FaultRestarts
        )?,
        signature(
            meter,
            "suppressed",
            0,
            sequence![meter; nominal(meter, FAULT, sequence![meter; ], Ty::Struct)?],
            unary(meter, nominal(meter, FAULT, sequence![meter; ], Ty::Struct)?, Ty::List)?,
            B::FaultSuppressed
        )?,
        signature(
            meter,
            "propagate",
            0,
            sequence![meter; nominal(meter, FAULT, sequence![meter; ], Ty::Struct)?],
            leaf(meter, || Ty::Never)?,
            B::FaultPropagate
        )?
    ];
    Ok(())
}

fn components<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "component_instantiate",
            1,
            sequence![meter; leaf(meter, || Ty::Param(0))?],
            leaf(meter, || Ty::Int)?,
            B::ComponentInstantiate
        )?,
        signature(
            meter,
            "component_call",
            2,
            sequence![meter; leaf(meter, || Ty::Param(0))?],
            leaf(meter, || Ty::Param(1))?,
            B::ComponentCall
        )?,
        signature(
            meter,
            "component_close",
            1,
            sequence![meter; leaf(meter, || Ty::Param(0))?],
            tuple(meter, sequence![meter; ])?,
            B::ComponentClose
        )?,
        signature(
            meter,
            "native_call",
            2,
            sequence![meter; leaf(meter, || Ty::Param(0))?],
            leaf(meter, || Ty::Param(1))?,
            B::NativeCall
        )?,
        signature(
            meter,
            "native_twin",
            1,
            sequence![meter; leaf(meter, || Ty::Param(0))?],
            leaf(meter, || Ty::Bool)?,
            B::NativeTwin
        )?
    ];
    Ok(())
}
