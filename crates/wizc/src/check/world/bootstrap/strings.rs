use crate::check::types::{EnumId, StructId, Ty};
use crate::check::world::BuiltinSig;
use crate::check::world::builtins::Builtin;

use crate::check::world::materialize::{WorldProducer, leaf, nominal, signature, unary};

pub(super) fn append<M: WorldProducer>(
    meter: &M,
    output: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    use Builtin as B;
    let option = EnumId(0);
    let result = EnumId(1);
    let parse_error = EnumId(2);
    let range = StructId(0);
    append_sequence![meter, output, capacity; signature(meter, "len", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Int)?, B::StrLen)?,
signature(meter, "byte_count", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Int)?, B::StrByteCount)?,
signature(meter, "slice", 0, sequence![meter; leaf(meter, || Ty::Str)?, nominal(meter, range, sequence![meter; ], Ty::Struct)?], leaf(meter, || Ty::Str)?, B::StrSlice)?,
signature(meter, "byte_slice", 0, sequence![meter; leaf(meter, || Ty::Str)?, nominal(meter, range, sequence![meter; ], Ty::Struct)?], leaf(meter, || Ty::Str)?, B::StrByteSlice)?,
signature(meter, "chars", 0, sequence![meter; leaf(meter, || Ty::Str)?], unary(meter, leaf(meter, || Ty::Str)?, Ty::List)?, B::StrChars)?,
signature(meter, "code_point", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Int)?, B::StrCodePoint)?,
signature(meter, "character", 0, sequence![meter; leaf(meter, || Ty::Int)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Str)?], Ty::Enum)?, B::IntCharacter)?,
signature(meter, "repeat", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Str)?, B::StrRepeat)?,
signature(meter, "is_ascii_digit", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::StrIsAsciiDigit)?,
signature(meter, "is_ascii_alpha", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::StrIsAsciiAlpha)?,
signature(meter, "is_ascii_alphanumeric", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::StrIsAsciiAlphanumeric)?,
signature(meter, "is_ascii_space", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::StrIsAsciiSpace)?,
signature(meter, "lines", 0, sequence![meter; leaf(meter, || Ty::Str)?], unary(meter, leaf(meter, || Ty::Str)?, Ty::List)?, B::StrLines)?,
signature(meter, "split", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?], unary(meter, leaf(meter, || Ty::Str)?, Ty::List)?, B::StrSplit)?,
signature(meter, "trim", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Str)?, B::StrTrim)?,
signature(meter, "contains", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::StrContains)?,
signature(meter, "starts_with", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::StrStartsWith)?,
signature(meter, "ends_with", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::StrEndsWith)?,
signature(meter, "replace", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Str)?, B::StrReplace)?,
signature(meter, "to_upper", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Str)?, B::StrToUpper)?,
signature(meter, "to_lower", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Str)?, B::StrToLower)?,
signature(meter, "parse_int", 0, sequence![meter; leaf(meter, || Ty::Str)?], nominal(meter, result, sequence![meter; leaf(meter, || Ty::Int)?, nominal(meter, parse_error, sequence![meter; ], Ty::Enum)?], Ty::Enum)?, B::StrParseInt)?,
signature(meter, "parse_float", 0, sequence![meter; leaf(meter, || Ty::Str)?], nominal(meter, result, sequence![meter; leaf(meter, || Ty::Float)?, nominal(meter, parse_error, sequence![meter; ], Ty::Enum)?], Ty::Enum)?, B::StrParseFloat)?];
    Ok(())
}
