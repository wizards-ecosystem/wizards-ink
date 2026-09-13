use super::*;

pub(super) fn append<M: BootstrapProducer>(
    meter: &M,
    output: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    use Builtin as B;
    let option = EnumId(0);
    let result = EnumId(1);
    let fs_error = EnumId(3);
    append_sequence![meter, output, capacity; signature(meter, "unwrap", 1, sequence![meter; nominal(meter, option, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?], leaf(meter, || Ty::Param(0))?, B::OptUnwrap, false)?,
signature(meter, "unwrap_or", 1, sequence![meter; nominal(meter, option, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?, leaf(meter, || Ty::Param(0))?], leaf(meter, || Ty::Param(0))?, B::OptUnwrapOr, false)?,
signature(meter, "is_some", 1, sequence![meter; nominal(meter, option, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?], leaf(meter, || Ty::Bool)?, B::OptIsSome, false)?,
signature(meter, "is_none", 1, sequence![meter; nominal(meter, option, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?], leaf(meter, || Ty::Bool)?, B::OptIsNone, false)?,
signature(meter, "unwrap", 2, sequence![meter; nominal(meter, result, sequence![meter; leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?], Ty::Enum)?], leaf(meter, || Ty::Param(0))?, B::ResUnwrap, false)?,
signature(meter, "unwrap_or", 2, sequence![meter; nominal(meter, result, sequence![meter; leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?], Ty::Enum)?, leaf(meter, || Ty::Param(0))?], leaf(meter, || Ty::Param(0))?, B::ResUnwrapOr, false)?,
signature(meter, "is_ok", 2, sequence![meter; nominal(meter, result, sequence![meter; leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?], Ty::Enum)?], leaf(meter, || Ty::Bool)?, B::ResIsOk, false)?,
signature(meter, "is_err", 2, sequence![meter; nominal(meter, result, sequence![meter; leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?], Ty::Enum)?], leaf(meter, || Ty::Bool)?, B::ResIsErr, false)?,
signature(meter, "read_text", 0, sequence![meter; leaf(meter, || Ty::Str)?], nominal(meter, result, sequence![meter; leaf(meter, || Ty::Str)?, nominal(meter, fs_error, sequence![meter; ], Ty::Enum)?], Ty::Enum)?, B::FsReadText, false)?,
signature(meter, "write_text", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?], nominal(meter, result, sequence![meter; tuple(meter, sequence![meter; ])?, nominal(meter, fs_error, sequence![meter; ], Ty::Enum)?], Ty::Enum)?, B::FsWriteText, false)?,
signature(meter, "exists", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::FsExists, false)?,
signature(meter, "list_dir", 0, sequence![meter; leaf(meter, || Ty::Str)?], nominal(meter, result, sequence![meter; unary(meter, leaf(meter, || Ty::Str)?, Ty::List)?, nominal(meter, fs_error, sequence![meter; ], Ty::Enum)?], Ty::Enum)?, B::FsListDir, false)?,
signature(meter, "args", 0, sequence![meter; ], unary(meter, leaf(meter, || Ty::Str)?, Ty::List)?, B::EnvArgs, false)?,
signature(meter, "var", 0, sequence![meter; leaf(meter, || Ty::Str)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Str)?], Ty::Enum)?, B::EnvVar, false)?,
signature(meter, "read_line", 0, sequence![meter; ], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Str)?], Ty::Enum)?, B::IoReadLine, false)?,
signature(meter, "eprint", 0, sequence![meter; leaf(meter, || Ty::Str)?], tuple(meter, sequence![meter; ])?, B::IoEprint, false)?,
signature(meter, "now_ms", 0, sequence![meter; ], leaf(meter, || Ty::Int)?, B::TimeNowMs, false)?,
signature(meter, "sleep_ms", 0, sequence![meter; leaf(meter, || Ty::Int)?], tuple(meter, sequence![meter; ])?, B::TimeSleepMs, false)?,
signature(meter, "int", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Int)?, B::RandomInt, false)?,
signature(meter, "float", 0, sequence![meter; ], leaf(meter, || Ty::Float)?, B::RandomFloat, false)?,
signature(meter, "exit", 0, sequence![meter; leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Never)?, B::Exit, false)?,
signature(meter, "join", 1, sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Task)?], leaf(meter, || Ty::Param(0))?, B::TaskJoin, false)?,
signature(meter, "channel", 1, sequence![meter; leaf(meter, || Ty::Int)?], unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Chan)?, B::ChanNew, false)?,
signature(meter, "send", 1, sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Chan)?, leaf(meter, || Ty::Param(0))?], tuple(meter, sequence![meter; ])?, B::ChanSend, false)?,
signature(meter, "receive", 1, sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Chan)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?, B::ChanReceive, false)?,
signature(meter, "close", 1, sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Chan)?], tuple(meter, sequence![meter; ])?, B::ChanClose, false)?];
    Ok(())
}
