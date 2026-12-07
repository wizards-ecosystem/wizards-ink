use crate::check::types::materialize::Materializer;

/// The compiler-owned enums, which lead `World::enums`.
pub const PRELUDE_ENUMS: usize = 12;

pub const RESERVED_TYPE_NAMES: &[&str] = &[
    "Int",
    "Float",
    "Int8",
    "Int16",
    "Int32",
    "Int64",
    "Int128",
    "Uint8",
    "Uint16",
    "Uint32",
    "Uint64",
    "Uint128",
    "Byte",
    "Float32",
    "Float64",
    "Bool",
    "String",
    "Bytes",
    "List",
    "Map",
    "Set",
    "Deque",
    "Heap",
    "Option",
    "Result",
    "ParseError",
    "Utf8Error",
    "Desc",
    "FaultKind",
    "Task",
    "Channel",
    "Range",
    "Caps",
    "Fault",
    "Secret",
    "Denial",
    "Delegated",
    "Revoker",
    "Enforcer",
    "Never",
];

pub const PRELUDE_TYPE_NAMES: &[&str] = &[
    "Int",
    "Float",
    "Int8",
    "Int16",
    "Int32",
    "Int64",
    "Int128",
    "Uint8",
    "Uint16",
    "Uint32",
    "Uint64",
    "Uint128",
    "Byte",
    "Float32",
    "Float64",
    "Bool",
    "String",
    "Bytes",
    "Range",
    "List",
    "Map",
    "Set",
    "Deque",
    "Heap",
    "Option",
    "Result",
    "ParseError",
    "Utf8Error",
    "Desc",
    "FaultKind",
    "Task",
    "Channel",
    "Caps",
    "Fault",
    "Denial",
    "Delegated",
    "Revoker",
    "Enforcer",
    "Secret",
];

pub(super) fn is_reserved_type_name<M: Materializer>(
    meter: &M,
    name: &str,
) -> Result<bool, M::Error> {
    for reserved in RESERVED_TYPE_NAMES {
        meter.work(1)?;
        if meter.text_eq(name, reserved)? {
            return Ok(true);
        }
    }
    Ok(false)
}
