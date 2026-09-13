use super::*;

pub(super) fn append<M: BootstrapProducer>(
    meter: &M,
    output: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    use Builtin as B;
    let option = EnumId(0);
    let result = EnumId(1);
    let parse_error = EnumId(2);
    let range = StructId(0);
    append_sequence![meter, output, capacity; signature(meter, "len", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Int)?, B::StrLen, false)?,
signature(meter, "byte_count", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Int)?, B::StrByteCount, false)?,
signature(meter, "slice", 0, sequence![meter; leaf(meter, || Ty::Str)?, nominal(meter, range, sequence![meter; ], Ty::Struct)?], leaf(meter, || Ty::Str)?, B::StrSlice, false)?,
signature(meter, "byte_slice", 0, sequence![meter; leaf(meter, || Ty::Str)?, nominal(meter, range, sequence![meter; ], Ty::Struct)?], leaf(meter, || Ty::Str)?, B::StrByteSlice, false)?,
signature(meter, "chars", 0, sequence![meter; leaf(meter, || Ty::Str)?], unary(meter, leaf(meter, || Ty::Str)?, Ty::List)?, B::StrChars, false)?,
signature(meter, "code_point", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Int)?, B::StrCodePoint, false)?,
signature(meter, "character", 0, sequence![meter; leaf(meter, || Ty::Int)?], nominal(meter, option, sequence![meter; leaf(meter, || Ty::Str)?], Ty::Enum)?, B::IntCharacter, false)?,
signature(meter, "repeat", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Int)?], leaf(meter, || Ty::Str)?, B::StrRepeat, false)?,
signature(meter, "is_ascii_digit", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::StrIsAsciiDigit, false)?,
signature(meter, "is_ascii_alpha", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::StrIsAsciiAlpha, false)?,
signature(meter, "is_ascii_alphanumeric", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::StrIsAsciiAlphanumeric, false)?,
signature(meter, "is_ascii_space", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::StrIsAsciiSpace, false)?,
signature(meter, "lines", 0, sequence![meter; leaf(meter, || Ty::Str)?], unary(meter, leaf(meter, || Ty::Str)?, Ty::List)?, B::StrLines, false)?,
signature(meter, "split", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?], unary(meter, leaf(meter, || Ty::Str)?, Ty::List)?, B::StrSplit, false)?,
signature(meter, "trim", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Str)?, B::StrTrim, false)?,
signature(meter, "contains", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::StrContains, false)?,
signature(meter, "starts_with", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::StrStartsWith, false)?,
signature(meter, "ends_with", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Bool)?, B::StrEndsWith, false)?,
signature(meter, "replace", 0, sequence![meter; leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?, leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Str)?, B::StrReplace, false)?,
signature(meter, "to_upper", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Str)?, B::StrToUpper, false)?,
signature(meter, "to_lower", 0, sequence![meter; leaf(meter, || Ty::Str)?], leaf(meter, || Ty::Str)?, B::StrToLower, false)?,
signature(meter, "parse_int", 0, sequence![meter; leaf(meter, || Ty::Str)?], nominal(meter, result, sequence![meter; leaf(meter, || Ty::Int)?, nominal(meter, parse_error, sequence![meter; ], Ty::Enum)?], Ty::Enum)?, B::StrParseInt, false)?,
signature(meter, "parse_float", 0, sequence![meter; leaf(meter, || Ty::Str)?], nominal(meter, result, sequence![meter; leaf(meter, || Ty::Float)?, nominal(meter, parse_error, sequence![meter; ], Ty::Enum)?], Ty::Enum)?, B::StrParseFloat, false)?];
    Ok(())
}
