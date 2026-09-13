use super::*;

pub(super) fn append<M: BootstrapProducer>(
    meter: &M,
    output: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    use Builtin as B;
    let option = EnumId(0);
    append_sequence![meter, output, capacity; signature(meter, "checked_add", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Int)?], Ty::Enum)?, B::CheckedAddInt, false)?,
signature(meter, "checked_add", 0, sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Float)?], Ty::Enum)?, B::CheckedAddFloat, false)?,
signature(meter, "checked_sub", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Int)?], Ty::Enum)?, B::CheckedSubInt, false)?,
signature(meter, "checked_sub", 0, sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Float)?], Ty::Enum)?, B::CheckedSubFloat, false)?,
signature(meter, "checked_mul", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Int)?], Ty::Enum)?, B::CheckedMulInt, false)?,
signature(meter, "checked_mul", 0, sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Float)?], Ty::Enum)?, B::CheckedMulFloat, false)?,
signature(meter, "checked_div", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Int)?], Ty::Enum)?, B::CheckedDivInt, false)?,
signature(meter, "checked_div", 0, sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Float)?], Ty::Enum)?, B::CheckedDivFloat, false)?,
signature(meter, "checked_rem", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Int)?], Ty::Enum)?, B::CheckedRemInt, false)?,
signature(meter, "checked_rem", 0, sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Float)?], Ty::Enum)?, B::CheckedRemFloat, false)?,
signature(meter, "checked_neg", 0, sequence![meter; leaf(meter, || Ty::Int)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Int)?], Ty::Enum)?, B::CheckedNegInt, false)?,
signature(meter, "checked_abs", 0, sequence![meter; leaf(meter, || Ty::Int)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Int)?], Ty::Enum)?, B::CheckedAbsInt, false)?,
signature(meter, "checked_shl", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Int)?], Ty::Enum)?, B::CheckedShl, false)?,
signature(meter, "checked_shr", 0, sequence![meter; leaf(meter, || Ty::Int)?, leaf(meter, || Ty::Int)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Int)?], Ty::Enum)?, B::CheckedShr, false)?,
signature(meter, "checked_sqrt", 0, sequence![meter; leaf(meter, || Ty::Float)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Float)?], Ty::Enum)?, B::CheckedSqrt, false)?,
signature(meter, "checked_int", 0, sequence![meter; leaf(meter, || Ty::Float)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Int)?], Ty::Enum)?, B::CheckedIntOf, false)?];
    Ok(())
}
