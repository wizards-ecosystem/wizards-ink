use super::*;

pub(super) fn append<M: BootstrapProducer>(
    meter: &M,
    output: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    use Builtin as B;

    append_sequence![meter, output, capacity; signature(meter, "List", 1, sequence![meter; ], unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?, B::ListNew, false)?,
signature(meter, "Map", 2, sequence![meter; ], map(meter, leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?)?, B::MapNew, false)?,
signature(meter, "Set", 1, sequence![meter; ], unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?, B::SetNew, false)?,
signature(meter, "Deque", 1, sequence![meter; ], unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Deque)?, B::DequeNew, false)?,
signature(meter, "print", 0, sequence![meter; leaf(meter, || Ty::Str)?], tuple(meter, sequence![meter; ])?, B::Print, false)?,
signature(meter, "panic", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Never)?, B::Panic, false)?,
signature(meter, "sqrt", 0, sequence![meter; leaf(meter, || Ty::Float)?], leaf(meter, || Ty::Float)?, B::Sqrt, false)?,
signature(meter, "abs", 0, sequence![meter; leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Int)?, B::AbsInt, false)?,
signature(meter, "abs", 0, sequence![meter; leaf(meter, || Ty::Float)?], leaf(meter, || Ty::Float)?, B::AbsFloat, false)?,
signature(meter, "min", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Int)?, B::MinInt, false)?,
signature(meter, "min", 0, sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?], leaf(meter, || Ty::Float)?, B::MinFloat, false)?,
signature(meter, "max", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Int)?, B::MaxInt, false)?,
signature(meter, "max", 0, sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?], leaf(meter, || Ty::Float)?, B::MaxFloat, false)?,
signature(meter, "Float", 0, sequence![meter; leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Float)?, B::FloatOf, false)?,
signature(meter, "Int", 0, sequence![meter; leaf(meter, || Ty::Float)?], leaf(meter, || Ty::Int)?, B::IntOf, false)?,
signature(meter, "bit_and", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Int)?, B::BitAnd, false)?,
signature(meter, "bit_or", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Int)?, B::BitOr, false)?,
signature(meter, "bit_xor", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Int)?, B::BitXor, false)?,
signature(meter, "bit_not", 0, sequence![meter; leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Int)?, B::BitNot, false)?,
signature(meter, "shl", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Int)?, B::Shl, false)?,
signature(meter, "shr", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Int)?, B::Shr, false)?];
    Ok(())
}

pub(super) fn builtins<M: BootstrapProducer>(
    meter: &M,
    capacity: &mut u64,
) -> Result<Vec<BuiltinSig>, M::Error> {
    let mut output = vector(meter)?;
    append(meter, &mut output, capacity)?;
    checked::append(meter, &mut output, capacity)?;
    collections::append(meter, &mut output, capacity)?;
    strings::append(meter, &mut output, capacity)?;
    runtime::append(meter, &mut output, capacity)?;
    meter.poll()?;
    Ok(output)
}
