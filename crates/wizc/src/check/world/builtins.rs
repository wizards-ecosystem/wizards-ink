use crate::check::traits::Trait;
use crate::numeric::{Family, IntOp, Target};

/// Interpreter dispatch tag: one per builtin implementation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Builtin {
    ListNew,
    MapNew,
    SetNew,
    DequeNew,
    Print,
    Panic,
    Sqrt,
    AbsInt,
    AbsFloat,
    MinInt,
    MinFloat,
    MaxInt,
    MaxFloat,
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    Shl,
    Shr,
    /// `T(x)` and its `checked_` partner: a conversion into `to` from the
    /// argument's domain, which traps or answers `None` when `to` cannot hold
    /// the value ([ADR-0134]).
    Convert {
        to: Target,
        checked: bool,
    },
    /// One integer operation of an overflow family, at the argument's domain.
    Integer(Family, IntOp),
    /// The bits of a raw float, its inverse, and its IEEE total-order key.
    ToBits,
    FromBits,
    TotalKey,
    /// The set bits of an integer of any width, as an `Int`.
    CountOnes,
    CheckedAddFloat,
    CheckedSubFloat,
    CheckedMulFloat,
    CheckedDivFloat,
    CheckedRemFloat,
    CheckedSqrt,
    ListPush,
    ListPop,
    ListLen,
    ListContains,
    ListSwap,
    ListSort,
    ListGet,
    ListJoin,
    ListConcat,
    ListIndexOf,
    ListInsertionPoint,
    ListSorted,
    ListMin,
    ListMax,
    MapLen,
    MapContainsKey,
    MapRemove,
    MapKeys,
    MapValues,
    MapFirst,
    SetAdd,
    SetRemove,
    SetLen,
    SetContains,
    SetUnion,
    SetIntersect,
    SetDifference,
    DequePushFront,
    DequePushBack,
    DequePopFront,
    DequePopBack,
    DequeFront,
    DequeBack,
    DequeLen,
    HeapNew,
    HeapPush,
    HeapPop,
    HeapPeek,
    HeapLen,
    StrLen,
    StrByteCount,
    StrSlice,
    StrByteSlice,
    StrChars,
    StrLines,
    StrSplit,
    StrTrim,
    StrContains,
    StrStartsWith,
    StrEndsWith,
    StrReplace,
    StrToUpper,
    StrToLower,
    StrParseInt,
    StrParseFloat,
    BytesNew,
    BytesLen,
    BytesGet,
    BytesPush,
    BytesConcat,
    ListToBytes,
    /// A number encoded at an offset in one byte order ([ADR-0134]).
    BytesNumber(crate::bytes::Operation, Target, crate::bytes::Endian),
    StrEncodeUtf8,
    BytesDecodeUtf8,
    StrCodePoint,
    IntCharacter,
    StrRepeat,
    StrIsAsciiDigit,
    StrIsAsciiAlpha,
    StrIsAsciiAlphanumeric,
    StrIsAsciiSpace,
    OptUnwrap,
    OptUnwrapOr,
    OptIsSome,
    OptIsNone,
    ResUnwrap,
    ResUnwrapOr,
    ResIsOk,
    ResIsErr,
    FsReadText,
    FsWriteText,
    FsReadBytes,
    FsWriteBytes,
    FsExists,
    FsListDir,
    EnvArgs,
    EnvVar,
    IoReadLine,
    IoEprint,
    TimeNowMs,
    TimeSleepMs,
    RandomInt,
    RandomFloat,
    Exit,
    TaskJoin,
    ChanNew,
    ChanSend,
    ChanReceive,
    ChanClose,
}

/// The queries whose receiver may hold a resource read it in place.
pub(crate) fn builtin_first_read(kind: Builtin) -> bool {
    use Builtin::*;
    matches!(
        kind,
        ListLen
            | DequeLen
            | MapLen
            | MapContainsKey
            | MapKeys
            | OptIsSome
            | OptIsNone
            | ResIsOk
            | ResIsErr
    )
}

pub(crate) fn builtin_first_inout(kind: Builtin) -> bool {
    use Builtin::*;
    match kind {
        ListPush
        | ListPop
        | ListSwap
        | ListSort
        | MapRemove
        | SetAdd
        | SetRemove
        | DequePushFront
        | DequePushBack
        | DequePopFront
        | DequePopBack
        | HeapPush
        | HeapPop
        | BytesPush
        | BytesNumber(crate::bytes::Operation::Write | crate::bytes::Operation::Push, ..) => true,
        ListNew
        | MapNew
        | SetNew
        | DequeNew
        | Print
        | Panic
        | Sqrt
        | AbsInt
        | AbsFloat
        | MinInt
        | MinFloat
        | MaxInt
        | MaxFloat
        | BitAnd
        | BitOr
        | BitXor
        | BitNot
        | Shl
        | Shr
        | Convert { .. }
        | Integer(..)
        | ToBits
        | FromBits
        | TotalKey
        | CountOnes
        | CheckedAddFloat
        | CheckedSubFloat
        | CheckedMulFloat
        | CheckedDivFloat
        | CheckedRemFloat
        | CheckedSqrt
        | ListLen
        | ListContains
        | ListGet
        | ListJoin
        | ListConcat
        | ListIndexOf
        | ListInsertionPoint
        | ListSorted
        | ListMin
        | ListMax
        | MapLen
        | MapContainsKey
        | MapKeys
        | MapValues
        | MapFirst
        | SetLen
        | SetContains
        | SetUnion
        | SetIntersect
        | SetDifference
        | DequeFront
        | DequeBack
        | DequeLen
        | HeapNew
        | HeapPeek
        | HeapLen
        | StrLen
        | StrByteCount
        | StrSlice
        | StrByteSlice
        | StrChars
        | StrCodePoint
        | IntCharacter
        | StrRepeat
        | StrIsAsciiDigit
        | StrIsAsciiAlpha
        | StrIsAsciiAlphanumeric
        | StrIsAsciiSpace
        | StrLines
        | StrSplit
        | StrTrim
        | StrContains
        | StrStartsWith
        | StrEndsWith
        | StrReplace
        | StrToUpper
        | StrToLower
        | StrParseInt
        | StrParseFloat
        | BytesNew
        | BytesLen
        | BytesGet
        | BytesConcat
        | ListToBytes
        | BytesNumber(crate::bytes::Operation::Read, ..)
        | StrEncodeUtf8
        | BytesDecodeUtf8
        | OptUnwrap
        | OptUnwrapOr
        | OptIsSome
        | OptIsNone
        | ResUnwrap
        | ResUnwrapOr
        | ResIsOk
        | ResIsErr
        | FsReadText
        | FsWriteText
        | FsReadBytes
        | FsWriteBytes
        | FsExists
        | FsListDir
        | EnvArgs
        | EnvVar
        | IoReadLine
        | IoEprint
        | TimeNowMs
        | TimeSleepMs
        | RandomInt
        | RandomFloat
        | Exit
        | TaskJoin
        | ChanNew
        | ChanSend
        | ChanReceive
        | ChanClose => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct BuiltinBehavior {
    pub state: bool,
    pub suspend: bool,
    pub nondeterministic: bool,
    pub terminate: bool,
    pub nonportable: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeterminismRequirement {
    Allowed,
    OneDriverOwner,
    OneChannelSender,
    OneChannelReceiver,
    Forbidden,
}

#[derive(Clone, Copy)]
struct BuiltinMetadata {
    behavior: BuiltinBehavior,
    determinism: DeterminismRequirement,
    crosses_driver: bool,
    effects: &'static [&'static str],
    bounds: &'static [(u32, Trait)],
    cleanup_params: &'static [u32],
    normal_cleanup_params: &'static [u32],
}

fn builtin_metadata(kind: Builtin) -> BuiltinMetadata {
    use Builtin as B;
    use DeterminismRequirement as D;

    let pure = |bounds| BuiltinMetadata {
        behavior: BuiltinBehavior::default(),
        determinism: D::Allowed,
        crosses_driver: false,
        effects: &[],
        bounds,
        cleanup_params: &[],
        normal_cleanup_params: &[],
    };
    let pure_cleanup = |bounds, cleanup_params| BuiltinMetadata {
        behavior: BuiltinBehavior::default(),
        determinism: D::Allowed,
        crosses_driver: false,
        effects: &[],
        bounds,
        cleanup_params,
        normal_cleanup_params: cleanup_params,
    };
    let pure_panic_cleanup = |bounds, cleanup_params| BuiltinMetadata {
        behavior: BuiltinBehavior::default(),
        determinism: D::Allowed,
        crosses_driver: false,
        effects: &[],
        bounds,
        cleanup_params,
        normal_cleanup_params: &[],
    };
    let driver = |effects, behavior, determinism| BuiltinMetadata {
        behavior,
        determinism,
        crosses_driver: true,
        effects,
        bounds: &[],
        cleanup_params: &[],
        normal_cleanup_params: &[],
    };
    let state = BuiltinBehavior {
        state: true,
        ..BuiltinBehavior::default()
    };
    let state_suspend = BuiltinBehavior {
        state: true,
        suspend: true,
        ..BuiltinBehavior::default()
    };
    let state_nonportable = BuiltinBehavior {
        state: true,
        nonportable: true,
        ..BuiltinBehavior::default()
    };

    match kind {
        B::Print => driver(&["io"], state, D::OneDriverOwner),
        B::FsReadText | B::FsReadBytes | B::FsExists | B::FsListDir => {
            driver(&["fs.read"], state_nonportable, D::OneDriverOwner)
        }
        B::FsWriteText | B::FsWriteBytes => {
            driver(&["fs.write"], state_nonportable, D::OneDriverOwner)
        }
        B::EnvArgs | B::EnvVar => driver(&["env"], state_nonportable, D::OneDriverOwner),
        B::IoReadLine => driver(&["io"], state_suspend, D::OneDriverOwner),
        B::IoEprint => driver(&["io"], state, D::OneDriverOwner),
        B::TimeNowMs => driver(&["time"], state, D::Forbidden),
        B::TimeSleepMs => driver(&["time"], state_suspend, D::Forbidden),
        B::RandomInt | B::RandomFloat => driver(
            &["random"],
            BuiltinBehavior {
                state: true,
                nondeterministic: true,
                ..BuiltinBehavior::default()
            },
            D::Forbidden,
        ),
        B::Exit => driver(
            &["proc"],
            BuiltinBehavior {
                terminate: true,
                ..BuiltinBehavior::default()
            },
            D::Forbidden,
        ),
        B::TaskJoin => BuiltinMetadata {
            behavior: BuiltinBehavior {
                suspend: true,
                ..BuiltinBehavior::default()
            },
            determinism: D::Allowed,
            crosses_driver: false,
            effects: &[],
            bounds: &[],
            cleanup_params: &[0],
            normal_cleanup_params: &[0],
        },
        B::ChanNew => BuiltinMetadata {
            behavior: state,
            determinism: D::Allowed,
            crosses_driver: false,
            effects: &[],
            bounds: &[(0, Trait::Transfer)],
            cleanup_params: &[],
            normal_cleanup_params: &[],
        },
        B::ChanSend => BuiltinMetadata {
            behavior: state_suspend,
            determinism: D::OneChannelSender,
            crosses_driver: false,
            effects: &[],
            bounds: &[],
            cleanup_params: &[0],
            normal_cleanup_params: &[0],
        },
        B::ChanReceive => BuiltinMetadata {
            behavior: state_suspend,
            determinism: D::OneChannelReceiver,
            crosses_driver: false,
            effects: &[],
            bounds: &[],
            cleanup_params: &[0],
            normal_cleanup_params: &[0],
        },
        B::ChanClose => BuiltinMetadata {
            behavior: state,
            determinism: D::OneChannelSender,
            crosses_driver: false,
            effects: &[],
            bounds: &[],
            cleanup_params: &[],
            normal_cleanup_params: &[],
        },
        B::ListSort => pure(&[(0, Trait::Ord)]),
        B::HeapPeek => pure(&[(0, Trait::Ord), (0, Trait::Copy)]),
        B::HeapNew | B::HeapPush | B::HeapPop => pure(&[(0, Trait::Ord)]),
        B::ListGet | B::DequeFront | B::DequeBack => pure(&[(0, Trait::Copy)]),
        B::ListMin | B::ListMax => pure(&[(0, Trait::Ord), (0, Trait::Copy)]),
        B::ListSorted | B::ListInsertionPoint => pure(&[(0, Trait::Ord)]),
        B::ListContains | B::ListIndexOf => pure(&[(0, Trait::Eq)]),
        B::MapNew | B::MapRemove => pure(&[(0, Trait::Hash), (0, Trait::Copy)]),
        B::MapLen | B::MapContainsKey | B::MapKeys => pure(&[(0, Trait::Hash), (0, Trait::Copy)]),
        B::MapValues | B::MapFirst => pure(&[(0, Trait::Hash), (0, Trait::Copy), (1, Trait::Copy)]),
        B::SetNew
        | B::SetAdd
        | B::SetRemove
        | B::SetLen
        | B::SetContains
        | B::SetUnion
        | B::SetIntersect
        | B::SetDifference => pure(&[(0, Trait::Hash), (0, Trait::Copy)]),
        B::ListNew
        | B::DequeNew
        | B::Panic
        | B::Sqrt
        | B::AbsInt
        | B::AbsFloat
        | B::MinInt
        | B::MinFloat
        | B::MaxInt
        | B::MaxFloat
        | B::BitAnd
        | B::BitOr
        | B::BitXor
        | B::BitNot
        | B::Shl
        | B::Shr
        | B::Convert { .. }
        | B::Integer(..)
        | B::ToBits
        | B::FromBits
        | B::TotalKey
        | B::CountOnes
        | B::CheckedAddFloat
        | B::CheckedSubFloat
        | B::CheckedMulFloat
        | B::CheckedDivFloat
        | B::CheckedRemFloat
        | B::CheckedSqrt
        | B::ListPush
        | B::ListPop
        | B::ListSwap
        | B::ListJoin
        | B::ListConcat
        | B::StrRepeat
        | B::StrIsAsciiDigit
        | B::StrIsAsciiAlpha
        | B::StrIsAsciiAlphanumeric
        | B::StrIsAsciiSpace
        | B::DequePushFront
        | B::DequePushBack
        | B::DequePopFront
        | B::DequePopBack
        | B::StrLen
        | B::StrByteCount
        | B::StrSlice
        | B::StrByteSlice
        | B::StrChars
        | B::StrLines
        | B::StrSplit
        | B::StrTrim
        | B::StrContains
        | B::StrStartsWith
        | B::StrEndsWith
        | B::StrReplace
        | B::StrToUpper
        | B::StrToLower
        | B::StrParseInt
        | B::StrParseFloat
        | B::StrCodePoint
        | B::IntCharacter
        | B::BytesNew
        | B::BytesLen
        | B::BytesGet
        | B::BytesPush
        | B::BytesConcat
        | B::ListToBytes
        | B::BytesNumber(..)
        | B::StrEncodeUtf8
        | B::BytesDecodeUtf8
        | B::OptUnwrap => pure(&[]),
        B::ListLen | B::DequeLen | B::OptIsSome | B::OptIsNone | B::ResIsOk | B::ResIsErr => {
            pure(&[])
        }
        B::HeapLen | B::OptUnwrapOr => pure_cleanup(&[], &[0]),
        B::ResUnwrap => pure_panic_cleanup(&[], &[1]),
        B::ResUnwrapOr => pure_cleanup(&[], &[0, 1]),
    }
}

pub fn builtin_behavior(kind: Builtin) -> BuiltinBehavior {
    builtin_metadata(kind).behavior
}

pub fn builtin_determinism(kind: Builtin) -> DeterminismRequirement {
    builtin_metadata(kind).determinism
}

pub fn builtin_crosses_driver(kind: Builtin) -> bool {
    builtin_metadata(kind).crosses_driver
}

/// The primitive effects a builtin performs. Standard modules own these names.
pub fn builtin_effects(kind: Builtin) -> &'static [&'static str] {
    builtin_metadata(kind).effects
}

pub fn builtin_cleanup_params(kind: Builtin) -> &'static [u32] {
    builtin_metadata(kind).cleanup_params
}

/// A call through a function value passes a `read` argument by value, so that
/// call cleans what the argument may hold.
pub fn builtin_value_cleanup_params(kind: Builtin) -> &'static [u32] {
    use Builtin as B;
    match kind {
        B::ListLen | B::DequeLen | B::OptIsSome | B::OptIsNone => &[0],
        B::MapLen | B::MapContainsKey | B::MapKeys => &[1],
        B::ResIsOk | B::ResIsErr => &[0, 1],
        _ => builtin_cleanup_params(kind),
    }
}

pub fn builtin_normal_cleanup_params(kind: Builtin) -> &'static [u32] {
    builtin_metadata(kind).normal_cleanup_params
}

/// Bounds a builtin's type parameters carry: `sort` needs an order, `contains`
/// needs equality. Everything else is what every type supports.
pub fn builtin_bounds(kind: Builtin) -> &'static [(u32, Trait)] {
    builtin_metadata(kind).bounds
}

/// Every effect the standard library declares, so that a program that imports
/// nothing still sees a complete effect forest.
pub const STD_EFFECTS: &[&str] = &["env", "fs.read", "fs.write", "io", "proc", "random", "time"];

/// `std`, then one entry per std module. User modules are numbered after these.
pub const STD_MODULES: usize = 6;

/// The compiler-owned enums, which lead `World::enums`. Program enums are
/// numbered after these.
pub const PRELUDE_ENUMS: usize = 5;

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
    "Task",
    "Channel",
    "Range",
    "Caps",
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
    "Task",
    "Channel",
    "Caps",
];

pub(super) fn is_std_builtin(kind: Builtin) -> bool {
    matches!(
        kind,
        Builtin::FsReadText
            | Builtin::FsWriteText
            | Builtin::FsReadBytes
            | Builtin::FsWriteBytes
            | Builtin::FsExists
            | Builtin::FsListDir
            | Builtin::EnvArgs
            | Builtin::IoReadLine
            | Builtin::IoEprint
    )
}
