use crate::check::types::Ty;
use crate::check::world::BuiltinSig;
use crate::check::world::builtins::Builtin;

use crate::check::world::materialize::{WorldProducer, leaf, nominal, signature};

use super::OPTION;

pub(super) fn append<M: WorldProducer>(
    meter: &M,
    output: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    use Builtin as B;
    append_sequence![
        meter,
        output,
        capacity;
        float_binary(meter, "checked_add", B::CheckedAddFloat)?,
        float_binary(meter, "checked_sub", B::CheckedSubFloat)?,
        float_binary(meter, "checked_mul", B::CheckedMulFloat)?,
        float_binary(meter, "checked_div", B::CheckedDivFloat)?,
        float_binary(meter, "checked_rem", B::CheckedRemFloat)?,
        signature(
            meter,
            "checked_sqrt",
            0,
            sequence![meter; leaf(meter, || Ty::Float)?],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Float)?], Ty::Enum)?,
            B::CheckedSqrt
        )?
    ];
    Ok(())
}

fn float_binary<M: WorldProducer>(
    meter: &M,
    name: &'static str,
    kind: Builtin,
) -> Result<BuiltinSig, M::Error> {
    signature(
        meter,
        name,
        0,
        sequence![meter; leaf(meter, || Ty::Float)?, leaf(meter, || Ty::Float)?],
        nominal(
            meter,
            OPTION,
            sequence![meter; leaf(meter, || Ty::Float)?],
            Ty::Enum,
        )?,
        kind,
    )
}
