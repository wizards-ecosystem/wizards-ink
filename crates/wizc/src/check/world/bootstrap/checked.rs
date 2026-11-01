use crate::check::types::{EnumId, Ty};
use crate::check::world::BuiltinSig;
use crate::check::world::builtins::Builtin;

use crate::check::world::materialize::{WorldProducer, leaf, nominal, signature};

pub(super) fn append<M: WorldProducer>(
    meter: &M,
    output: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    use Builtin as B;
    let option = EnumId(0);
    append_sequence![meter, output, capacity; signature(meter, "checked_add", 0, sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Float)?], Ty::Enum)?, B::CheckedAddFloat)?,
signature(meter, "checked_sub", 0, sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Float)?], Ty::Enum)?, B::CheckedSubFloat)?,
signature(meter, "checked_mul", 0, sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Float)?], Ty::Enum)?, B::CheckedMulFloat)?,
signature(meter, "checked_div", 0, sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Float)?], Ty::Enum)?, B::CheckedDivFloat)?,
signature(meter, "checked_rem", 0, sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Float)?], Ty::Enum)?, B::CheckedRemFloat)?,
signature(meter, "checked_sqrt", 0, sequence![meter; leaf(meter, || Ty::Float)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Float)?], Ty::Enum)?, B::CheckedSqrt)?];
    Ok(())
}
