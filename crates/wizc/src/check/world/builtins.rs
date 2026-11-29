use crate::check::traits::Trait;

use super::capabilities::CapOp;
use crate::check::types::materialize::Materializer;
use crate::numeric::{Family, IntOp, Target};

/// The effect of reaching the host without a capability.
pub const AMBIENT: &str = "ambient";

/// Every effect the standard library declares, so a program that imports nothing sees the whole forest.
pub const STD_EFFECTS: &[&str] = &[
    AMBIENT,
    "env",
    "fs.read",
    "fs.write",
    "io",
    "net.connect",
    "net.listen",
    "proc",
    "process",
    "random",
    "secrets",
    "time",
];

/// `std`, then one entry per std module. User modules are numbered after these.
pub const STD_MODULES: usize = 11;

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
    /// `T(x)` and its `checked_` partner, which traps or answers `None` when `to` cannot hold the value ([ADR-0134]).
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
    /// Exact standard output and input ([ADR-0215]).
    IoWrite,
    IoWriteBytes,
    IoFlush,
    IoReadBytes,
    TimeNowMs,
    TimeMonotonicMs,
    TimeSleepMs,
    RandomInt,
    RandomFloat,
    Exit,
    TaskJoin,
    ChanNew,
    ChanSend,
    ChanReceive,
    ChanClose,
    /// The three primitives a component declaration's generated wrappers call ([ADR-0196]).
    ComponentInstantiate,
    ComponentCall,
    ComponentClose,
    /// The two primitives a binding declaration's generated wrappers call ([ADR-0195]).
    NativeCall,
    NativeTwin,
    FaultKind,
    FaultMessage,
    FaultSummary,
    FaultReport,
    FaultSite,
    FaultRestarts,
    FaultSuppressed,
    FaultPropagate,
    Cap(CapOp),
}

impl Builtin {
    /// Whether only a declaration's generated wrappers may call this.
    pub fn is_wrapper_primitive(self) -> bool {
        matches!(
            self,
            Self::ComponentInstantiate
                | Self::ComponentCall
                | Self::ComponentClose
                | Self::NativeCall
                | Self::NativeTwin
        )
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

#[derive(Clone, Copy)]
struct BuiltinMetadata {
    behavior: BuiltinBehavior,
    effects: &'static [&'static str],
    bounds: &'static [(u32, Trait)],
    cleanup_params: &'static [u32],
    normal_cleanup_params: &'static [u32],
}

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

/// The queries whose receiver may hold a resource read it in place.
pub(crate) fn builtin_first_read(kind: Builtin) -> bool {
    use Builtin as B;
    if let B::Cap(op) = kind {
        return op.first_read();
    }
    matches!(
        kind,
        B::ListLen
            | B::DequeLen
            | B::MapLen
            | B::MapContainsKey
            | B::MapKeys
            | B::OptIsSome
            | B::OptIsNone
            | B::ResIsOk
            | B::ResIsErr
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "one match over the closed Builtin, listing every kind so a new one must choose"
)]
pub(crate) fn builtin_first_inout(kind: Builtin) -> bool {
    use Builtin as B;
    match kind {
        B::Cap(op) => op.first_inout(),
        B::ListPush
        | B::ListPop
        | B::ListSwap
        | B::ListSort
        | B::MapRemove
        | B::SetAdd
        | B::SetRemove
        | B::DequePushFront
        | B::DequePushBack
        | B::DequePopFront
        | B::DequePopBack
        | B::HeapPush
        | B::HeapPop
        | B::BytesPush
        | B::BytesNumber(crate::bytes::Operation::Write | crate::bytes::Operation::Push, ..) => {
            true
        }
        B::ListNew
        | B::MapNew
        | B::SetNew
        | B::DequeNew
        | B::Print
        | B::Panic
        | B::FaultKind
        | B::FaultMessage
        | B::FaultSummary
        | B::FaultReport
        | B::FaultSite
        | B::FaultRestarts
        | B::FaultSuppressed
        | B::FaultPropagate
        | B::Sqrt
        | B::AbsInt
        | B::AbsFloat
        | B::MinInt
        | B::MinFloat
        | B::MaxInt
        | B::MaxFloat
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
        | B::ListLen
        | B::ListContains
        | B::ListGet
        | B::ListJoin
        | B::ListConcat
        | B::ListIndexOf
        | B::ListInsertionPoint
        | B::ListSorted
        | B::ListMin
        | B::ListMax
        | B::MapLen
        | B::MapContainsKey
        | B::MapKeys
        | B::MapValues
        | B::MapFirst
        | B::SetLen
        | B::SetContains
        | B::SetUnion
        | B::SetIntersect
        | B::SetDifference
        | B::DequeFront
        | B::DequeBack
        | B::DequeLen
        | B::HeapNew
        | B::HeapPeek
        | B::HeapLen
        | B::StrLen
        | B::StrByteCount
        | B::StrSlice
        | B::StrByteSlice
        | B::StrChars
        | B::StrCodePoint
        | B::IntCharacter
        | B::StrRepeat
        | B::StrIsAsciiDigit
        | B::StrIsAsciiAlpha
        | B::StrIsAsciiAlphanumeric
        | B::StrIsAsciiSpace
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
        | B::BytesNew
        | B::BytesLen
        | B::BytesGet
        | B::BytesConcat
        | B::ListToBytes
        | B::BytesNumber(crate::bytes::Operation::Read, ..)
        | B::StrEncodeUtf8
        | B::BytesDecodeUtf8
        | B::OptUnwrap
        | B::OptUnwrapOr
        | B::OptIsSome
        | B::OptIsNone
        | B::ResUnwrap
        | B::ResUnwrapOr
        | B::ResIsOk
        | B::ResIsErr
        | B::FsReadText
        | B::FsWriteText
        | B::FsReadBytes
        | B::FsWriteBytes
        | B::FsExists
        | B::FsListDir
        | B::EnvArgs
        | B::EnvVar
        | B::IoReadLine
        | B::IoReadBytes
        | B::IoEprint
        | B::IoWrite
        | B::IoWriteBytes
        | B::IoFlush
        | B::TimeNowMs
        | B::TimeMonotonicMs
        | B::TimeSleepMs
        | B::RandomInt
        | B::RandomFloat
        | B::Exit
        | B::TaskJoin
        | B::ChanNew
        | B::ChanSend
        | B::ChanReceive
        | B::ChanClose
        | B::ComponentInstantiate
        | B::ComponentCall
        | B::ComponentClose
        | B::NativeCall
        | B::NativeTwin => false,
    }
}

pub fn builtin_behavior(kind: Builtin) -> BuiltinBehavior {
    builtin_metadata(kind).behavior
}

/// Whether a call may build a heap value or grow storage.
#[expect(
    clippy::too_many_lines,
    reason = "one table over the closed Builtin, listing every kind so a new one must choose"
)]
pub fn builtin_allocates(kind: Builtin) -> bool {
    use Builtin as B;
    match kind {
        B::Convert { checked, .. } => checked,
        B::Integer(family, _) => family == Family::Checked,
        B::BytesNumber(operation, ..) => operation != crate::bytes::Operation::Write,
        B::Cap(op) => !matches!(
            op,
            CapOp::FileRelease
                | CapOp::PipeRelease
                | CapOp::ChildRelease
                | CapOp::ListenerRelease
                | CapOp::SocketRelease
                | CapOp::NetLocalPort
                | CapOp::ProcTakeStdin
                | CapOp::ProcTakeStdout
                | CapOp::ProcTakeStderr
                | CapOp::TimeNow
                | CapOp::TimeMonotonic
                | CapOp::TimeSleep
                | CapOp::RandomInt
                | CapOp::RandomFloat
                | CapOp::IoPrint
                | CapOp::IoEprint
                | CapOp::IoWrite
                | CapOp::IoWriteBytes
                | CapOp::IoFlush
                | CapOp::Revoke
        ),
        B::Panic
        | B::Sqrt
        | B::AbsInt
        | B::AbsFloat
        | B::MinInt
        | B::MinFloat
        | B::MaxInt
        | B::MaxFloat
        | B::ToBits
        | B::FromBits
        | B::TotalKey
        | B::CountOnes
        | B::ListLen
        | B::ListContains
        | B::ListSwap
        | B::ListInsertionPoint
        | B::MapLen
        | B::MapContainsKey
        | B::SetRemove
        | B::SetLen
        | B::SetContains
        | B::DequeLen
        | B::HeapLen
        | B::StrLen
        | B::StrByteCount
        | B::StrContains
        | B::StrStartsWith
        | B::StrEndsWith
        | B::StrCodePoint
        | B::StrIsAsciiDigit
        | B::StrIsAsciiAlpha
        | B::StrIsAsciiAlphanumeric
        | B::StrIsAsciiSpace
        | B::BytesLen
        | B::OptIsSome
        | B::OptIsNone
        | B::ResIsOk
        | B::ResIsErr
        | B::Print
        | B::IoEprint
        | B::IoWrite
        | B::IoWriteBytes
        | B::IoFlush
        | B::FsExists
        | B::TimeNowMs
        | B::TimeMonotonicMs
        | B::TimeSleepMs
        | B::RandomInt
        | B::RandomFloat
        | B::Exit
        | B::FaultRestarts
        | B::FaultPropagate
        | B::ChanClose => false,
        B::ComponentInstantiate
        | B::ComponentCall
        | B::ComponentClose
        | B::NativeCall
        | B::NativeTwin
        | B::ListNew
        | B::MapNew
        | B::SetNew
        | B::DequeNew
        | B::HeapNew
        | B::BytesNew
        | B::CheckedAddFloat
        | B::CheckedSubFloat
        | B::CheckedMulFloat
        | B::CheckedDivFloat
        | B::CheckedRemFloat
        | B::CheckedSqrt
        | B::ListPush
        | B::ListPop
        | B::ListSort
        | B::ListGet
        | B::ListJoin
        | B::ListConcat
        | B::ListIndexOf
        | B::ListSorted
        | B::ListMin
        | B::ListMax
        | B::MapRemove
        | B::MapKeys
        | B::MapValues
        | B::MapFirst
        | B::SetAdd
        | B::SetUnion
        | B::SetIntersect
        | B::SetDifference
        | B::DequePushFront
        | B::DequePushBack
        | B::DequePopFront
        | B::DequePopBack
        | B::DequeFront
        | B::DequeBack
        | B::HeapPush
        | B::HeapPop
        | B::HeapPeek
        | B::StrSlice
        | B::StrByteSlice
        | B::StrChars
        | B::StrLines
        | B::StrSplit
        | B::StrTrim
        | B::StrReplace
        | B::StrToUpper
        | B::StrToLower
        | B::StrParseInt
        | B::StrParseFloat
        | B::BytesGet
        | B::BytesPush
        | B::BytesConcat
        | B::ListToBytes
        | B::StrEncodeUtf8
        | B::BytesDecodeUtf8
        | B::IntCharacter
        | B::StrRepeat
        | B::OptUnwrap
        | B::OptUnwrapOr
        | B::ResUnwrap
        | B::ResUnwrapOr
        | B::FsReadText
        | B::FsWriteText
        | B::FsReadBytes
        | B::FsWriteBytes
        | B::FsListDir
        | B::EnvArgs
        | B::EnvVar
        | B::IoReadLine
        | B::IoReadBytes
        | B::TaskJoin
        | B::ChanNew
        | B::ChanSend
        | B::FaultKind
        | B::FaultMessage
        | B::FaultSummary
        | B::FaultReport
        | B::FaultSite
        | B::FaultSuppressed
        | B::ChanReceive => true,
    }
}

/// The primitive effects a builtin performs, whose names standard modules own.
pub fn builtin_effects(kind: Builtin) -> &'static [&'static str] {
    builtin_metadata(kind).effects
}

/// A call through a function value passes a `read` argument by value, so that call cleans what it may hold.
pub fn builtin_value_cleanup_params(kind: Builtin) -> &'static [u32] {
    use Builtin as B;
    match kind {
        B::ListLen | B::DequeLen | B::OptIsSome | B::OptIsNone => &[0],
        B::MapLen | B::MapContainsKey | B::MapKeys => &[1],
        B::ResIsOk | B::ResIsErr => &[0, 1],
        _ => builtin_cleanup_params(kind),
    }
}

pub fn builtin_cleanup_params(kind: Builtin) -> &'static [u32] {
    builtin_metadata(kind).cleanup_params
}

pub fn builtin_normal_cleanup_params(kind: Builtin) -> &'static [u32] {
    builtin_metadata(kind).normal_cleanup_params
}

/// Bounds a builtin's type parameters carry.
pub fn builtin_bounds(kind: Builtin) -> &'static [(u32, Trait)] {
    builtin_metadata(kind).bounds
}

pub(super) fn is_std_builtin(kind: Builtin) -> bool {
    if let Builtin::Cap(op) = kind {
        return !matches!(
            op,
            CapOp::Delegate
                | CapOp::Receive
                | CapOp::Revocable
                | CapOp::Revoke
                | CapOp::FileRelease
                | CapOp::PipeRelease
                | CapOp::ChildRelease
                | CapOp::ListenerRelease
                | CapOp::SocketRelease
                | CapOp::TestRoot
        );
    }
    matches!(
        kind,
        Builtin::FsReadText
            | Builtin::FsWriteText
            | Builtin::FsReadBytes
            | Builtin::FsWriteBytes
            | Builtin::FsExists
            | Builtin::FsListDir
            | Builtin::EnvArgs
            | Builtin::EnvVar
            | Builtin::IoReadLine
            | Builtin::IoReadBytes
            | Builtin::IoEprint
            | Builtin::IoWrite
            | Builtin::IoWriteBytes
            | Builtin::IoFlush
            | Builtin::TimeNowMs
            | Builtin::TimeMonotonicMs
            | Builtin::TimeSleepMs
            | Builtin::RandomInt
            | Builtin::RandomFloat
            | Builtin::BytesNumber(..)
            | Builtin::Integer(Family::Wrapping | Family::Saturating, _)
            | Builtin::ToBits
            | Builtin::FromBits
            | Builtin::TotalKey
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "one table over the closed Builtin, listing every kind so a new one must choose"
)]
fn builtin_metadata(kind: Builtin) -> BuiltinMetadata {
    use Builtin as B;

    let local = |behavior, bounds, cleanup_params| BuiltinMetadata {
        behavior,
        effects: &[],
        bounds,
        cleanup_params,
        normal_cleanup_params: cleanup_params,
    };
    let pure = |bounds| local(BuiltinBehavior::default(), bounds, &[]);
    let pure_cleanup =
        |bounds, cleanup_params| local(BuiltinBehavior::default(), bounds, cleanup_params);
    let driver = |effects, behavior| BuiltinMetadata {
        behavior,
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
        B::Cap(op) => driver(op.effects(), op.behavior()),
        B::Print | B::IoEprint | B::IoWrite | B::IoWriteBytes | B::IoFlush => {
            driver(&["io"], state)
        }
        B::FsReadText | B::FsReadBytes | B::FsExists | B::FsListDir => {
            driver(&["fs.read"], state_nonportable)
        }
        B::FsWriteText | B::FsWriteBytes => driver(&["fs.write"], state_nonportable),
        B::EnvArgs | B::EnvVar => driver(&["env"], state_nonportable),
        B::IoReadLine | B::IoReadBytes => driver(&["io"], state_suspend),
        B::TimeNowMs | B::TimeMonotonicMs => driver(&["time"], state),
        B::TimeSleepMs => driver(&["time"], state_suspend),
        B::RandomInt | B::RandomFloat => driver(
            &["random"],
            BuiltinBehavior {
                state: true,
                nondeterministic: true,
                ..BuiltinBehavior::default()
            },
        ),
        B::Exit => driver(
            &["proc"],
            BuiltinBehavior {
                terminate: true,
                ..BuiltinBehavior::default()
            },
        ),
        B::TaskJoin => local(
            BuiltinBehavior {
                suspend: true,
                ..BuiltinBehavior::default()
            },
            &[],
            &[0],
        ),
        B::ChanNew => local(state, &[(0, Trait::Transfer)], &[]),
        B::ChanSend | B::ChanReceive => local(state_suspend, &[], &[0]),
        B::ChanClose => local(state, &[], &[]),
        B::ComponentInstantiate
        | B::ComponentCall
        | B::ComponentClose
        | B::NativeCall
        | B::NativeTwin => local(state_nonportable, &[], &[]),
        B::ListSort
        | B::HeapNew
        | B::HeapPush
        | B::HeapPop
        | B::ListSorted
        | B::ListInsertionPoint => pure(&[(0, Trait::Ord)]),
        B::HeapPeek | B::ListMin | B::ListMax => pure(&[(0, Trait::Ord), (0, Trait::Copy)]),
        B::ListGet | B::DequeFront | B::DequeBack => pure(&[(0, Trait::Copy)]),
        B::ListContains | B::ListIndexOf => pure(&[(0, Trait::Eq)]),
        B::MapValues | B::MapFirst => pure(&[(0, Trait::Hash), (0, Trait::Copy), (1, Trait::Copy)]),
        B::MapNew
        | B::MapRemove
        | B::MapLen
        | B::MapContainsKey
        | B::MapKeys
        | B::SetNew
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
        | B::FaultKind
        | B::FaultMessage
        | B::FaultSummary
        | B::FaultReport
        | B::FaultSite
        | B::FaultRestarts
        | B::FaultSuppressed
        | B::FaultPropagate
        | B::Sqrt
        | B::AbsInt
        | B::AbsFloat
        | B::MinInt
        | B::MinFloat
        | B::MaxInt
        | B::MaxFloat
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
        | B::OptUnwrap
        | B::ListLen
        | B::DequeLen
        | B::OptIsSome
        | B::OptIsNone
        | B::ResIsOk
        | B::ResIsErr => pure(&[]),
        B::HeapLen | B::OptUnwrapOr => pure_cleanup(&[], &[0]),
        B::ResUnwrap => BuiltinMetadata {
            normal_cleanup_params: &[],
            ..pure_cleanup(&[], &[1])
        },
        B::ResUnwrapOr => pure_cleanup(&[], &[0, 1]),
    }
}
