use crate::check::types::{EnumId, Ty};
use crate::check::world::BuiltinSig;
use crate::check::world::builtins::Builtin;

use crate::check::world::materialize::{WorldProducer, leaf, nominal, signature, tuple, unary};

pub(super) fn append<M: WorldProducer>(
    meter: &M,
    output: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    use Builtin as B;
    let option = EnumId(0);
    let result = EnumId(1);
    let fs_error = EnumId(3);
    append_sequence![meter, output, capacity; signature(meter, "unwrap", 1, sequence![meter; nominal(meter, option, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?], leaf(meter, || Ty::Param(0))?, B::OptUnwrap)?,
signature(meter, "unwrap_or", 1, sequence![meter; nominal(meter, option, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?, leaf(meter, || Ty::Param(0))?], leaf(meter, || Ty::Param(0))?, B::OptUnwrapOr)?,
signature(meter, "is_some", 1, sequence![meter; nominal(meter, option, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?], leaf(meter, || Ty::Bool)?, B::OptIsSome)?,
signature(meter, "is_none", 1, sequence![meter; nominal(meter, option, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?], leaf(meter, || Ty::Bool)?, B::OptIsNone)?,
signature(meter, "unwrap", 2, sequence![meter; nominal(meter, result, sequence![meter; leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?], Ty::Enum)?], leaf(meter, || Ty::Param(0))?, B::ResUnwrap)?,
signature(meter, "unwrap_or", 2, sequence![meter; nominal(meter, result, sequence![meter; leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?], Ty::Enum)?, leaf(meter, || Ty::Param(0))?], leaf(meter, || Ty::Param(0))?, B::ResUnwrapOr)?,
signature(meter, "is_ok", 2, sequence![meter; nominal(meter, result, sequence![meter; leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?], Ty::Enum)?], leaf(meter, || Ty::Bool)?, B::ResIsOk)?,
signature(meter, "is_err", 2, sequence![meter; nominal(meter, result, sequence![meter; leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?], Ty::Enum)?], leaf(meter, || Ty::Bool)?, B::ResIsErr)?,
signature(meter, "read_text", 0, sequence![meter; leaf(meter, || Ty::Str)?], nominal(meter, result, sequence![meter; leaf(meter, || Ty::Str)?, nominal(meter, fs_error, sequence![meter; ], Ty::Enum)?], Ty::Enum)?, B::FsReadText)?,
signature(meter, "write_text", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?], nominal(meter, result, sequence![meter; tuple(meter, sequence![meter; ])?, nominal(meter, fs_error, sequence![meter; ], Ty::Enum)?], Ty::Enum)?, B::FsWriteText)?,
signature(meter, "read_bytes", 0, sequence![meter; leaf(meter, || Ty::Str)?], nominal(meter, result, sequence![meter; leaf(meter, || Ty::Bytes)?, nominal(meter, fs_error, sequence![meter; ], Ty::Enum)?], Ty::Enum)?, B::FsReadBytes)?,
signature(meter, "write_bytes", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Bytes)?], nominal(meter, result, sequence![meter; tuple(meter, sequence![meter; ])?, nominal(meter, fs_error, sequence![meter; ], Ty::Enum)?], Ty::Enum)?, B::FsWriteBytes)?,
signature(meter, "exists", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::FsExists)?,
signature(meter, "list_dir", 0, sequence![meter; leaf(meter, || Ty::Str)?], nominal(meter, result, sequence![meter; unary(meter, leaf(meter, || Ty::Str)?, Ty::List)?, nominal(meter, fs_error, sequence![meter; ], Ty::Enum)?], Ty::Enum)?, B::FsListDir)?,
signature(meter, "args", 0, sequence![meter; ], unary(meter, leaf(meter, || Ty::Str)?, Ty::List)?, B::EnvArgs)?,
signature(meter, "var", 0, sequence![meter; leaf(meter, || Ty::Str)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Str)?], Ty::Enum)?, B::EnvVar)?,
signature(meter, "read_line", 0, sequence![meter; ], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Str)?], Ty::Enum)?, B::IoReadLine)?,
signature(meter, "eprint", 0, sequence![meter; leaf(meter, || Ty::Str)?], tuple(meter, sequence![meter; ])?, B::IoEprint)?,
signature(meter, "now_ms", 0, sequence![meter; ], leaf(meter, || Ty::Int)?, B::TimeNowMs)?,
signature(meter, "sleep_ms", 0, sequence![meter; leaf(meter, || Ty::Int)?], tuple(meter, sequence![meter; ])?, B::TimeSleepMs)?,
signature(meter, "int", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Int)?, B::RandomInt)?,
signature(meter, "float", 0, sequence![meter; ], leaf(meter, || Ty::Float)?, B::RandomFloat)?,
signature(meter, "exit", 0, sequence![meter; leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Never)?, B::Exit)?,
signature(meter, "join", 1, sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Task)?], leaf(meter, || Ty::Param(0))?, B::TaskJoin)?,
signature(meter, "channel", 1, sequence![meter; leaf(meter, || Ty::Int)?], unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Chan)?, B::ChanNew)?,
signature(meter, "send", 1, sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Chan)?, leaf(meter, || Ty::Param(0))?], tuple(meter, sequence![meter; ])?, B::ChanSend)?,
signature(meter, "receive", 1, sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Chan)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?, B::ChanReceive)?,
signature(meter, "close", 1, sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Chan)?], tuple(meter, sequence![meter; ])?, B::ChanClose)?];
    Ok(())
}
