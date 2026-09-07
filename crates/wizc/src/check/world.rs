mod bootstrap;
mod declarations;
mod effect_resources;
mod functions;
mod imports;
mod overlap;
mod policy;
mod receiver;
mod register;
mod resources;
mod storage;
#[cfg(test)]
mod tests;
mod type_lowering;

pub use declarations::key_of;
pub use functions::FunctionSet;
use overlap::overlaps;
use resources::ResourceShapes;
use storage::{ModuleStorage, WorldStorage};

use std::collections::HashMap;

use crate::ast;
use std::collections::BTreeSet;

use crate::check::effects::{self, EffectSet, Effects};
use crate::check::traits::{self, Trait, TraitSet};
use crate::check::transaction::retire::Retirement;
use crate::check::types::*;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::diagnostics::{Applicability, Diagnostic};
use crate::span::Span;

pub struct World {
    pub effects: Effects,
    pub modules: Vec<ModuleInfo>,
    pub structs: Vec<StructInfo>,
    pub enums: Vec<EnumInfo>,
    pub fns: Vec<FnInfo>,
    fn_sites: HashMap<(ModuleId, ast::ItemId), FnId>,
    pub consts: Vec<ConstInfo>,
    pub tests: Vec<TestInfo>,
    pub builtins: Vec<BuiltinSig>,
    pub prelude_values: HashMap<String, ValueDef>,
    /// What the prelude module itself defines, beside the builtins in
    /// `prelude_values`. Two shelves because a `ValueDef` is either builtins or
    /// functions, and a name could one day be both: no name is today, so
    /// merging them would mean inventing a variant for a case that does not
    /// exist.
    pub prelude_fns: HashMap<String, FunctionSet>,
    /// The prelude's own module, which is part of every program and part of
    /// nobody's program: tools report on what was written, not on this.
    pub prelude_module: Option<ModuleId>,
    pub range: StructId,
    pub caps: StructId,
    pub option: EnumId,
    pub result: EnumId,
    pub parse_error: EnumId,
    pub fs_error: EnumId,
    pub desc: EnumId,
    resource_shapes: ResourceShapes,
    trait_tables: traits::TableCache,
    storage: WorldStorage,
}

pub struct ModuleInfo {
    pub name: String,
    pub types: HashMap<String, TypeDef>,
    pub values: HashMap<String, ValueDef>,
    pub variants: HashMap<String, Vec<(EnumId, u32)>>,
    pub imports: HashMap<String, ModuleId>,
    /// Names an invalid import would have bound, kept apart so nothing reading
    /// `imports` can mistake one for a binding ([ADR-0119]).
    pub marked_imports: HashMap<String, Option<ModuleId>>,
    storage: ModuleStorage,
}

impl std::fmt::Debug for World {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output
            .debug_struct("World")
            .field("effects", &self.effects)
            .field("modules", &self.modules)
            .field("structs", &self.structs)
            .field("enums", &self.enums)
            .field("fns", &self.fns)
            .field("fn_sites", &self.fn_sites)
            .field("consts", &self.consts)
            .field("tests", &self.tests)
            .field("builtins", &self.builtins)
            .field("prelude_values", &self.prelude_values)
            .field("prelude_fns", &self.prelude_fns)
            .field("prelude_module", &self.prelude_module)
            .field("range", &self.range)
            .field("caps", &self.caps)
            .field("option", &self.option)
            .field("result", &self.result)
            .field("parse_error", &self.parse_error)
            .field("fs_error", &self.fs_error)
            .field("desc", &self.desc)
            .field("resource_shapes", &self.resource_shapes)
            .finish()
    }
}

impl std::fmt::Debug for ModuleInfo {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output
            .debug_struct("ModuleInfo")
            .field("name", &self.name)
            .field("types", &self.types)
            .field("values", &self.values)
            .field("variants", &self.variants)
            .field("imports", &self.imports)
            .field("marked_imports", &self.marked_imports)
            .finish()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TypeDef {
    Struct(StructId),
    Enum(EnumId),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ValueDef {
    /// One name, one or more functions, resolved on the first argument's
    /// type ([ADR-0037](../../../../docs/decisions/0037-surface-forks.md) §2).
    Fns(FunctionSet),
    Const(ConstId),
    Builtins(Vec<BuiltinId>),
    Variant(EnumId, u32),
}

impl ValueDef {
    /// The function this name means, when it means exactly one.
    ///
    /// A name that carries several is resolved on its first argument, which
    /// only a call site can do: every other caller wants the sole one.
    pub fn sole_fn(&self) -> Option<FnId> {
        match self {
            ValueDef::Fns(set) if set.len() == 1 => Some(set[0]),
            _ => None,
        }
    }

    pub fn fns(&self) -> &[FnId] {
        match self {
            ValueDef::Fns(set) => set,
            _ => &[],
        }
    }
}

#[derive(Debug)]
pub struct StructInfo {
    pub module: ModuleId,
    pub name: String,
    /// Where the name itself is written, which is where a jump should land.
    pub name_span: Span,
    /// The `///` lines written above it.
    pub docs: String,
    pub generics: u32,
    pub generic_names: Vec<String>,
    /// One entry per type parameter: the traits it is bounded by, closed under
    /// implication.
    pub bounds: Vec<TraitSet>,
    pub fields: Vec<(String, Ty)>,
    pub is_pub: bool,
    pub is_opaque: bool,
    /// Declared `resource`: linear, non-copyable, must be consumed
    /// ([crate::check::linear]).
    pub is_resource: bool,
    /// The `close` a resource is abandoned to when a path leaves without
    /// consuming it.
    pub close: Option<FnId>,
    pub span: Span,
}

#[derive(Debug)]
pub struct EnumInfo {
    pub module: ModuleId,
    pub name: String,
    /// Where the name itself is written, which is where a jump should land.
    pub name_span: Span,
    /// The `///` lines written above it.
    pub docs: String,
    pub generics: u32,
    pub generic_names: Vec<String>,
    pub bounds: Vec<TraitSet>,
    pub variants: Vec<(String, Vec<Ty>)>,
    pub is_pub: bool,
    pub is_opaque: bool,
    pub span: Span,
}

impl EnumInfo {
    pub fn variant(&self, name: &str) -> Option<u32> {
        self.variants
            .iter()
            .position(|(v, _)| v == name)
            .map(|i| i as u32)
    }
}

#[derive(Debug)]
pub struct FnInfo {
    pub module: ModuleId,
    pub site: ast::ItemId,
    pub name: String,
    /// Where the name itself is written, which is where a jump should land.
    pub name_span: Span,
    /// The `///` lines written above it.
    pub docs: String,
    pub generics: u32,
    /// What the author called them, in order: the IR uses indices, and a
    /// diagnostic that says `T0` is one the author cannot read.
    pub generic_names: Vec<String>,
    pub bounds: Vec<TraitSet>,
    pub params: Vec<ParamSig>,
    pub ret: Ty,
    /// What the `uses` clause claims, resolved. A bare signature claims nothing.
    pub declared_effects: EffectSet,
    pub uses_span: Option<Span>,
    /// Where a machine-written `uses` clause is inserted or replaced from.
    pub sig_end: u32,
    /// Parameters of function type: bare `fn` in parameter position is
    /// effect-polymorphic, so whatever is passed carries its effects to us.
    pub effect_params: Vec<u32>,
    pub body: ast::ExprId,
    pub is_pub: bool,
    pub span: Span,
}

#[derive(Debug)]
pub struct ParamSig {
    pub label: Option<String>,
    pub pattern: ast::PatId,
    pub inout: bool,
    pub ty: Ty,
    pub default: Option<ast::ExprId>,
    pub span: Span,
    /// Whether a closure written here can outlive the call
    /// ([escape](super::escape)). Only a `fn`-typed parameter is ever asked.
    pub nonescaping: bool,
}

#[derive(Debug)]
pub struct ConstInfo {
    pub module: ModuleId,
    pub name: String,
    /// Where the name itself is written, which is where a jump should land.
    pub name_span: Span,
    /// The `///` lines written above it.
    pub docs: String,
    pub annotation: Option<Ty>,
    pub value: ast::ExprId,
    pub is_pub: bool,
    pub span: Span,
}

#[derive(Debug)]
pub struct TestInfo {
    pub module: ModuleId,
    pub name: String,
    pub body: ast::ExprId,
    pub span: Span,
}

#[derive(Debug)]
pub(crate) enum SignatureTypeCheck {
    MapKey {
        key: Ty,
        bounds: Vec<TraitSet>,
        names: Vec<String>,
        span: Span,
    },
    SetElement {
        element: Ty,
        bounds: Vec<TraitSet>,
        names: Vec<String>,
        span: Span,
    },
    Bound {
        arg: Ty,
        wanted: Trait,
        outer: Vec<TraitSet>,
        owner: String,
        span: Span,
    },
}

enum TypeCheckMode<'a> {
    Immediate,
    Deferred(&'a mut Vec<SignatureTypeCheck>),
}

#[derive(Clone, Copy)]
struct TypeLoweringScope<'a> {
    module_id: ModuleId,
    module: &'a ast::Module,
    generics: &'a [String],
    bounds: &'a [TraitSet],
}

#[derive(Clone, Copy)]
struct TypeBoundScope<'a> {
    module_id: ModuleId,
    bounds: &'a [TraitSet],
}

#[derive(Debug)]
pub struct BuiltinSig {
    pub name: &'static str,
    pub generics: u32,
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub first_inout: bool,
    pub kind: Builtin,
}

#[derive(Clone, Debug, Default)]
pub struct UfcsCandidates {
    pub functions: Vec<FnId>,
    pub builtins: Vec<BuiltinId>,
    rejected_functions: Vec<FnId>,
    rejected_builtins: Vec<BuiltinId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiverUse {
    Any,
    Read,
    Inout,
}

impl ReceiverUse {
    fn accepts(self, inout: bool) -> bool {
        match self {
            Self::Any => true,
            Self::Read => !inout,
            Self::Inout => inout,
        }
    }
}

impl UfcsCandidates {
    pub fn is_empty(&self) -> bool {
        self.functions.is_empty() && self.builtins.is_empty()
    }

    pub fn for_checking(mut self) -> Self {
        if self.is_empty() {
            self.functions = std::mem::take(&mut self.rejected_functions);
            self.builtins = std::mem::take(&mut self.rejected_builtins);
        }
        self
    }

    fn has_receiver_match(&self) -> bool {
        !self.functions.is_empty()
            || !self.builtins.is_empty()
            || !self.rejected_functions.is_empty()
            || !self.rejected_builtins.is_empty()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReceiverViability {
    Mismatch,
    MissingBound,
    Viable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReceiverCandidateScope {
    Direct,
    Dot,
}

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
    FloatOf,
    IntOf,
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    Shl,
    Shr,
    CheckedAddInt,
    CheckedAddFloat,
    CheckedSubInt,
    CheckedSubFloat,
    CheckedMulInt,
    CheckedMulFloat,
    CheckedDivInt,
    CheckedDivFloat,
    CheckedRemInt,
    CheckedRemFloat,
    CheckedNegInt,
    CheckedAbsInt,
    CheckedShl,
    CheckedShr,
    CheckedSqrt,
    CheckedIntOf,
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

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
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
        B::FsReadText | B::FsExists | B::FsListDir => {
            driver(&["fs.read"], state_nonportable, D::OneDriverOwner)
        }
        B::FsWriteText => driver(&["fs.write"], state_nonportable, D::OneDriverOwner),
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
            cleanup_params: &[],
            normal_cleanup_params: &[],
        },
        B::ChanNew => BuiltinMetadata {
            behavior: state,
            determinism: D::Allowed,
            crosses_driver: false,
            effects: &[],
            bounds: &[(0, Trait::Data)],
            cleanup_params: &[],
            normal_cleanup_params: &[],
        },
        B::ChanSend => BuiltinMetadata {
            behavior: state_suspend,
            determinism: D::OneChannelSender,
            crosses_driver: false,
            effects: &[],
            bounds: &[],
            cleanup_params: &[],
            normal_cleanup_params: &[],
        },
        B::ChanReceive => BuiltinMetadata {
            behavior: state_suspend,
            determinism: D::OneChannelReceiver,
            crosses_driver: false,
            effects: &[],
            bounds: &[],
            cleanup_params: &[],
            normal_cleanup_params: &[],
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
        B::MapLen | B::MapContainsKey | B::MapKeys => {
            pure_cleanup(&[(0, Trait::Hash), (0, Trait::Copy)], &[1])
        }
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
        | B::FloatOf
        | B::IntOf
        | B::BitAnd
        | B::BitOr
        | B::BitXor
        | B::BitNot
        | B::Shl
        | B::Shr
        | B::CheckedAddInt
        | B::CheckedAddFloat
        | B::CheckedSubInt
        | B::CheckedSubFloat
        | B::CheckedMulInt
        | B::CheckedMulFloat
        | B::CheckedDivInt
        | B::CheckedDivFloat
        | B::CheckedRemInt
        | B::CheckedRemFloat
        | B::CheckedNegInt
        | B::CheckedAbsInt
        | B::CheckedShl
        | B::CheckedShr
        | B::CheckedSqrt
        | B::CheckedIntOf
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
        | B::OptUnwrap => pure(&[]),
        B::ListLen | B::DequeLen | B::HeapLen | B::OptUnwrapOr | B::OptIsSome | B::OptIsNone => {
            pure_cleanup(&[], &[0])
        }
        B::ResUnwrap => pure_panic_cleanup(&[], &[1]),
        B::ResUnwrapOr | B::ResIsOk | B::ResIsErr => pure_cleanup(&[], &[0, 1]),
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
    "Bool",
    "String",
    "List",
    "Map",
    "Set",
    "Deque",
    "Heap",
    "Option",
    "Result",
    "ParseError",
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
    "Bool",
    "String",
    "Range",
    "List",
    "Map",
    "Set",
    "Deque",
    "Heap",
    "Option",
    "Result",
    "ParseError",
    "Desc",
    "Task",
    "Channel",
    "Caps",
];

impl TypeNames for World {
    fn struct_name(&self, id: StructId) -> &str {
        &self.structs[id.0 as usize].name
    }

    fn enum_name(&self, id: EnumId) -> &str {
        &self.enums[id.0 as usize].name
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    /// Whether this type is a resource: linear, non-copyable, must be
    /// consumed ([crate::check::linear]).
    pub fn is_resource(&self, ty: &Ty) -> bool {
        self.resource_of(ty).is_some()
    }

    /// The resource this type *is*, if it is one.
    pub fn resource_of(&self, ty: &Ty) -> Option<StructId> {
        match ty {
            Ty::Struct(id, _) if self.struct_info(*id).is_resource => Some(*id),
            _ => None,
        }
    }

    pub fn is_linear(&self, from: ModuleId, ty: &Ty, bounds: &[TraitSet]) -> bool {
        !traits::holds_from_ordinary(self, from, ty, Trait::Copy, bounds)
    }

    pub(crate) fn trait_table_entries(&self) -> usize {
        self.trait_tables.entries()
    }

    pub(in crate::check) fn trait_tables(&self) -> &traits::TableCache {
        &self.trait_tables
    }

    pub(crate) fn is_linear_in(
        &self,
        budget: &dyn Budget,
        from: ModuleId,
        ty: &Ty,
        bounds: &[TraitSet],
    ) -> Result<bool, CompilerError> {
        Ok(!traits::holds_from_in(
            budget,
            self,
            from,
            ty,
            Trait::Copy,
            bounds,
        )?)
    }

    pub fn struct_info(&self, id: StructId) -> &StructInfo {
        &self.structs[id.0 as usize]
    }

    pub fn enum_info(&self, id: EnumId) -> &EnumInfo {
        &self.enums[id.0 as usize]
    }

    pub fn struct_value_type(&self, id: StructId, args: &[Ty]) -> Ty {
        let info = self.struct_info(id);
        let fields = info
            .fields
            .iter()
            .map(|(_, ty)| ty.instantiate(args))
            .collect();
        Ty::Fn(fields, Box::new(Ty::Struct(id, args.to_vec())))
    }

    pub fn variant_value_type(&self, id: EnumId, variant: u32, args: &[Ty]) -> Ty {
        let info = self.enum_info(id);
        let result = Ty::Enum(id, args.to_vec());
        let payload: Vec<_> = info.variants[variant as usize]
            .1
            .iter()
            .map(|ty| ty.instantiate(args))
            .collect();
        if payload.is_empty() {
            result
        } else {
            Ty::Fn(payload, Box::new(result))
        }
    }

    pub fn fn_info(&self, id: FnId) -> &FnInfo {
        &self.fns[id.0 as usize]
    }

    pub fn fn_id(&self, module: ModuleId, site: ast::ItemId) -> FnId {
        self.fn_sites[&(module, site)]
    }

    pub fn const_info(&self, id: ConstId) -> &ConstInfo {
        &self.consts[id.0 as usize]
    }

    pub fn builtin(&self, id: BuiltinId) -> &BuiltinSig {
        &self.builtins[id.0 as usize]
    }

    pub fn module(&self, id: ModuleId) -> &ModuleInfo {
        &self.modules[id.0 as usize]
    }

    /// Searches only the compiler-owned block: this answers on every
    /// `Name.member`. `fs.Error` is in that block but belongs to `fs`.
    pub fn prelude_enum(&self, name: &str) -> Option<EnumId> {
        self.enums[..PRELUDE_ENUMS]
            .iter()
            .position(|info| info.module == ModuleId(0) && info.name == name)
            .map(|index| EnumId(index as u32))
    }

    pub fn field_type_qualifier(&self, module: ModuleId, name: &str) -> Option<TypeDef> {
        let module = self.module(module);
        if let Some(def) = module.types.get(name) {
            return Some(*def);
        }
        if module.values.contains_key(name) || module.imports.contains_key(name) {
            return None;
        }
        self.prelude_enum(name).map(TypeDef::Enum)
    }

    pub fn field_type_qualifier_for_member(
        &self,
        module: ModuleId,
        type_name: &str,
        member: &str,
    ) -> Option<TypeDef> {
        let def = self.field_type_qualifier(module, type_name)?;
        let TypeDef::Enum(id) = def else {
            return None;
        };
        if self.enum_info(id).variant(member).is_some() {
            return Some(def);
        }
        self.bare_variants(module, type_name)
            .is_empty()
            .then_some(def)
    }

    pub fn builtin_param_bounds(&self, id: BuiltinId) -> Vec<TraitSet> {
        let sig = self.builtin(id);
        let mut out = vec![TraitSet::new(); sig.generics as usize];
        for &(index, wanted) in builtin_bounds(sig.kind) {
            if let Some(slot) = out.get_mut(index as usize) {
                slot.extend(traits::close([wanted]));
            }
        }
        out
    }

    pub fn ufcs_names(&self, module: ModuleId, receiver: &Ty) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        names.extend(
            self.module(module)
                .values
                .iter()
                .filter(|(_, def)| !def.fns().is_empty())
                .map(|(name, _)| name.clone()),
        );
        if let Some(home) = self.receiver_home_module(receiver)
            && home != module
        {
            names.extend(
                self.module(home)
                    .values
                    .iter()
                    .filter(|(_, def)| def.fns().iter().any(|id| self.fn_info(*id).is_pub))
                    .map(|(name, _)| name.clone()),
            );
        }
        names.extend(self.prelude_fns.keys().cloned());
        names.extend(
            self.prelude_values
                .iter()
                .filter(|(_, def)| matches!(def, ValueDef::Builtins(set) if !set.is_empty()))
                .map(|(name, _)| name.clone()),
        );
        names
    }

    fn receiver_home_module(&self, receiver: &Ty) -> Option<ModuleId> {
        match receiver {
            Ty::Struct(id, _) => Some(self.struct_info(*id).module),
            Ty::Enum(id, _) => Some(self.enum_info(*id).module),
            _ => None,
        }
    }

    pub fn bare_variants(&self, module: ModuleId, name: &str) -> Vec<(EnumId, u32)> {
        let mut found = self.modules[module.0 as usize]
            .variants
            .get(name)
            .cloned()
            .unwrap_or_default();
        // An enum imported by name is in scope the way a local one is
        // ([ADR-0093]); its own module's variants are already above.
        for def in self.modules[module.0 as usize].types.values() {
            let TypeDef::Enum(id) = def else { continue };
            let info = self.enum_info(*id);
            if info.module == module || info.is_opaque {
                continue;
            }
            if let Some(index) = info.variants.iter().position(|(n, _)| n == name) {
                found.push((*id, index as u32));
            }
        }
        if let Some(ValueDef::Variant(enm, variant)) = self.prelude_values.get(name) {
            let info = self.enum_info(*enm);
            if !info.is_opaque || info.module == module {
                found.push((*enm, *variant));
            }
        }
        found.sort_by(|(left_enum, left_variant), (right_enum, right_variant)| {
            self.enum_info(*left_enum)
                .name
                .cmp(&self.enum_info(*right_enum).name)
                .then_with(|| left_variant.cmp(right_variant))
        });
        found.dedup();
        found
    }

    pub fn option_of(&self, ty: Ty) -> Ty {
        Ty::Enum(self.option, vec![ty])
    }

    pub fn result_of(&self, ok: Ty, err: Ty) -> Ty {
        Ty::Enum(self.result, vec![ok, err])
    }

    /// Lowers signatures (pass 3): field types, variant payloads, fn params and returns.
    /// Every resource needs a `close(r: T)` in the module that declares it:
    /// it is what a `return`, a failing `try`, or a `break` abandons the value
    /// to, and there is no sensible default for a thing the world holds once.
    ///
    /// One name is one function per module, so `close` also means one resource
    /// per module. That is a real restriction, and the diagnostic says so
    /// rather than suggesting a definition the language would reject.
    pub fn resolve_resource_cleanups(&mut self, diagnostics: &mut [Vec<Diagnostic>]) {
        for index in 0..self.structs.len() {
            if !self.structs[index].is_resource {
                continue;
            }
            let id = StructId(index as u32);
            let info = &self.structs[index];
            let (module, span, name, is_pub) =
                (info.module, info.span, info.name.clone(), info.is_pub);
            // A module may declare several resources, so `close` is several
            // functions; this resource's is the one that takes it by value.
            let named = self
                .module(module)
                .values
                .get("close")
                .map(|def| def.fns())
                .unwrap_or_default()
                .iter()
                .copied()
                .find(|fn_id| {
                    let info = self.fn_info(*fn_id);
                    info.params.len() == 1
                        && !info.params[0].inout
                        && matches!(info.params[0].ty, Ty::Struct(got, _) if got == id)
                });
            let takes_it = named.is_some();
            if takes_it {
                self.structs[index].close = named;
                if is_pub && !self.fn_info(named.expect("a close")).is_pub {
                    let slot = module.0 as usize - STD_MODULES;
                    diagnostics[slot].push(
                        Diagnostic::error(
                            "resource-close-private",
                            self.fn_info(named.expect("a close")).span,
                            format!("`{name}` is `pub`, so its `close` has to be too"),
                        )
                        .with_fixit(
                            "another module can hold this resource, and needs a way to end it",
                            Vec::new(),
                            Applicability::MaybeIncorrect,
                        ),
                    );
                }
                continue;
            }

            let slot = module.0 as usize - STD_MODULES;
            // A module may hold as many resources as it likes; what this
            // one lacks is a `close` that takes *it*.
            let others = self
                .module(module)
                .values
                .get("close")
                .map(|def| def.fns().len())
                .unwrap_or(0);
            let (message, help) = if others > 0 {
                (
                    format!("no `close` in this module takes a `{name}`"),
                    format!(
                        "write `fn close(r: {name})`: one parameter, by value; a name carries one `close` per resource"
                    ),
                )
            } else {
                (
                    format!("`{name}` is a resource, so this module needs a `close`"),
                    format!(
                        "write `fn close(r: {name})`: a `return` or a failing `try` abandons the value to it"
                    ),
                )
            };
            diagnostics[slot].push(
                Diagnostic::error("resource-without-close", span, message).with_fixit(
                    help,
                    Vec::new(),
                    Applicability::MaybeIncorrect,
                ),
            );
        }
    }

    /// An ordinary opaque type publicly promises `Copy` without exposing its
    /// representation. Make that promise true where the representation is
    /// known instead of letting opacity hide a linear component.
    pub fn validate_opaque_copy_contracts(&self, diagnostics: &mut [Vec<Diagnostic>]) {
        let mut report = |module: ModuleId, span: Span, name: &str| {
            diagnostics[module.0 as usize - STD_MODULES].push(
                Diagnostic::error(
                    "opaque-copy-contract",
                    span,
                    format!(
                        "ordinary opaque type `{name}` promises `Copy`, but its hidden representation is not copyable"
                    ),
                )
                .with_fixit(
                    "represent linear state with an `opaque resource` and public operations",
                    Vec::new(),
                    Applicability::MaybeIncorrect,
                ),
            );
        };

        for (index, info) in self.structs.iter().enumerate() {
            if !info.is_pub || !info.is_opaque || info.is_resource {
                continue;
            }
            let args = (0..info.generics).map(Ty::Param).collect();
            let ty = Ty::Struct(StructId(index as u32), args);
            if !traits::holds_from_ordinary(self, info.module, &ty, Trait::Copy, &info.bounds) {
                report(info.module, info.name_span, &info.name);
            }
        }
        for (index, info) in self.enums.iter().enumerate() {
            if !info.is_pub || !info.is_opaque {
                continue;
            }
            let args = (0..info.generics).map(Ty::Param).collect();
            let ty = Ty::Enum(EnumId(index as u32), args);
            if !traits::holds_from_ordinary(self, info.module, &ty, Trait::Copy, &info.bounds) {
                report(info.module, info.name_span, &info.name);
            }
        }
    }

    /// A `pub` item may not name a private type in its signature.
    pub fn check_public_signatures(&self, module_id: ModuleId, diagnostics: &mut Vec<Diagnostic>) {
        let module = self.module(module_id);
        let mut report = |ty: &Ty, span: Span, what: &str| {
            let mut hidden = Vec::new();
            self.private_types_in(module_id, ty, &mut hidden);
            for name in hidden {
                diagnostics.push(Diagnostic::error(
                    "private-in-public",
                    span,
                    format!(
                        "`{name}` is private to this module, so it cannot appear in {what}: \
                         mark `{name}` `pub`, or keep this out of the module's surface"
                    ),
                ));
            }
        };
        for def in module.values.values() {
            match def {
                ValueDef::Fns(ids) => {
                    for &id in ids {
                        let info = self.fn_info(id);
                        if !info.is_pub {
                            continue;
                        }
                        let what = format!("the signature of `pub fn {}`", info.name);
                        for param in &info.params {
                            report(&param.ty, param.span, &what);
                        }
                        report(&info.ret, info.span, &what);
                    }
                }
                ValueDef::Const(id) => {
                    let info = self.const_info(*id);
                    if let (true, Some(ty)) = (info.is_pub, info.annotation.as_ref()) {
                        report(
                            ty,
                            info.span,
                            &format!("the type of `pub let {}`", info.name),
                        );
                    }
                }
                _ => {}
            }
        }
        for def in module.types.values() {
            match *def {
                TypeDef::Struct(id) => {
                    let info = self.struct_info(id);
                    if !info.is_pub || info.is_opaque {
                        continue;
                    }
                    let what = format!("the fields of `pub struct {}`", info.name);
                    for (_, ty) in &info.fields {
                        report(ty, info.span, &what);
                    }
                }
                TypeDef::Enum(id) => {
                    let info = self.enum_info(id);
                    if !info.is_pub || info.is_opaque {
                        continue;
                    }
                    let what = format!("the payloads of `pub enum {}`", info.name);
                    for (_, payload) in &info.variants {
                        for ty in payload {
                            report(ty, info.span, &what);
                        }
                    }
                }
            }
        }
    }

    fn private_types_in(&self, module_id: ModuleId, ty: &Ty, out: &mut Vec<String>) {
        let mut pending = vec![ty];
        while let Some(ty) = pending.pop() {
            let info = match ty {
                Ty::Struct(id, _) => {
                    let info = self.struct_info(*id);
                    Some((info.module, info.is_pub, &info.name))
                }
                Ty::Enum(id, _) => {
                    let info = self.enum_info(*id);
                    Some((info.module, info.is_pub, &info.name))
                }
                _ => None,
            };
            if let Some((module, is_pub, name)) = info
                && module == module_id
                && !is_pub
                && !out.contains(name)
            {
                out.push(name.clone());
            }
            pending.extend(ty.children().rev());
        }
    }

    pub fn check_overloads(&self, module_id: ModuleId, diagnostics: &mut Vec<Diagnostic>) {
        for def in self.module(module_id).values.values() {
            let set = def.fns();
            if set.len() < 2 {
                continue;
            }
            for (at, later) in set.iter().enumerate().skip(1) {
                for earlier in &set[..at] {
                    let (a, b) = (&self.fns[earlier.0 as usize], &self.fns[later.0 as usize]);
                    let clash = match (a.params.first(), b.params.first()) {
                        (Some(x), Some(y)) => overlaps(&x.ty, &y.ty),
                        _ => true,
                    };
                    if !clash {
                        continue;
                    }
                    let (why, other) = match (a.params.first(), b.params.first()) {
                        (Some(x), Some(y)) => (
                            format!(
                                "`{}` already takes a first parameter this one could also match",
                                b.name
                            ),
                            {
                                let shown = |ty: &Ty, names: &[String]| {
                                    display(
                                        ty,
                                        &crate::check::types::WithParams {
                                            names: self,
                                            params: names,
                                        },
                                    )
                                };
                                let mine = shown(&x.ty, &a.generic_names);
                                let theirs = shown(&y.ty, &b.generic_names);
                                if mine == theirs {
                                    format!("this one takes {mine} too")
                                } else {
                                    format!("this one takes {mine}, which {theirs} also matches")
                                }
                            },
                        ),
                        _ => (
                            format!("`{}` is already defined, and takes no parameters", b.name),
                            "this one: a name carries several functions only when a first parameter tells them apart".to_string(),
                        ),
                    };
                    let mut diagnostic = Diagnostic::error("duplicate-name", b.name_span, why)
                        .with_fixit(
                            "two functions share a name only when no single argument fits both",
                            Vec::new(),
                            crate::diagnostics::Applicability::MaybeIncorrect,
                        );
                    diagnostic.labels.push(crate::diagnostics::Label {
                        span: a.name_span,
                        message: other,
                    });
                    diagnostics.push(diagnostic);
                }
            }
        }
    }

    /// Publishes the prelude module's public functions, so they are in scope
    /// everywhere without an import: the same standing as `Some` or `print`.
    pub fn is_prelude(&self, module: ModuleId) -> bool {
        self.prelude_module == Some(module)
    }

    pub fn publish_prelude(&mut self, module_id: ModuleId) {
        self.prelude_module = Some(module_id);
        let published: Vec<(String, ValueDef)> = self
            .module(module_id)
            .values
            .iter()
            .filter(|(_, def)| {
                matches!(def, ValueDef::Fns(set) if set.iter().any(|id| self.fn_info(*id).is_pub))
            })
            .map(|(name, def)| (name.clone(), def.clone()))
            .collect();
        for (name, def) in published {
            if let ValueDef::Fns(set) = def {
                self.prelude_fns.insert(name, set);
            }
        }
    }

    pub(crate) fn lower_signatures(
        &mut self,
        budget: &dyn Budget,
        module_id: ModuleId,
        module: &ast::Module,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Result<Vec<SignatureTypeCheck>, CompilerError> {
        let mut checks = Vec::new();
        self.trait_tables.unsettle();
        for item in &module.items {
            match item {
                ast::Item::Struct(def) => {
                    let Some(TypeDef::Struct(id)) = self.modules[module_id.0 as usize]
                        .types
                        .get(&key_of(&def.name))
                        .copied()
                    else {
                        continue;
                    };
                    if self.structs[id.0 as usize].span != def.span {
                        continue;
                    }
                    let generics: Vec<String> =
                        def.generics.iter().map(|g| g.name.text.clone()).collect();
                    let bounds = self.structs[id.0 as usize].bounds.clone();
                    let scope = TypeLoweringScope {
                        module_id,
                        module,
                        generics: &generics,
                        bounds: &bounds,
                    };
                    let mut fields = Vec::new();
                    for field in &def.fields {
                        if fields.iter().any(|(n, _)| n == &field.name.text) {
                            diagnostics.push(Diagnostic::error(
                                "duplicate-field",
                                field.name.span,
                                format!("field `{}` appears twice", field.name.text),
                            ));
                            continue;
                        }
                        let ty =
                            self.lower_signature_type(scope, field.ty, diagnostics, &mut checks);
                        fields.push((field.name.text.clone(), ty));
                    }
                    self.structs[id.0 as usize].fields = fields;
                }
                ast::Item::Enum(def) => {
                    let Some(TypeDef::Enum(id)) = self.modules[module_id.0 as usize]
                        .types
                        .get(&key_of(&def.name))
                        .copied()
                    else {
                        continue;
                    };
                    if self.enums[id.0 as usize].span != def.span {
                        continue;
                    }
                    let generics: Vec<String> =
                        def.generics.iter().map(|g| g.name.text.clone()).collect();
                    let bounds = self.enums[id.0 as usize].bounds.clone();
                    let scope = TypeLoweringScope {
                        module_id,
                        module,
                        generics: &generics,
                        bounds: &bounds,
                    };
                    let mut variants = Vec::new();
                    for variant in &def.variants {
                        if variants
                            .iter()
                            .any(|(n, _): &(String, _)| n == &variant.name.text)
                        {
                            diagnostics.push(Diagnostic::error(
                                "duplicate-variant",
                                variant.name.span,
                                format!("variant `{}` appears twice", variant.name.text),
                            ));
                            continue;
                        }
                        let payload = variant
                            .payload
                            .iter()
                            .map(|&t| self.lower_signature_type(scope, t, diagnostics, &mut checks))
                            .collect();
                        variants.push((variant.name.text.clone(), payload));
                    }
                    for (index, (name, _)) in variants.iter().enumerate() {
                        self.modules[module_id.0 as usize]
                            .variants
                            .entry(name.clone())
                            .or_default()
                            .push((id, index as u32));
                    }
                    self.enums[id.0 as usize].variants = variants;
                }
                ast::Item::Fn(def) => {
                    let Some(ValueDef::Fns(set)) = self.modules[module_id.0 as usize]
                        .values
                        .get(&key_of(&def.name))
                        .cloned()
                    else {
                        continue;
                    };
                    let Some(id) = set
                        .into_iter()
                        .find(|id| self.fns[id.0 as usize].body == def.body)
                    else {
                        continue;
                    };
                    let generics: Vec<String> =
                        def.generics.iter().map(|g| g.name.text.clone()).collect();
                    let bounds = self.fns[id.0 as usize].bounds.clone();
                    let scope = TypeLoweringScope {
                        module_id,
                        module,
                        generics: &generics,
                        bounds: &bounds,
                    };
                    let nonescaping = super::escape::nonescaping_params_in(budget, module, def)?;
                    let mut params = Vec::new();
                    for (index, param) in def.params.iter().enumerate() {
                        let ty =
                            self.lower_signature_type(scope, param.ty, diagnostics, &mut checks);
                        let pattern = module.pat(param.pattern);
                        let label = match &pattern.kind {
                            ast::PatKind::Path {
                                segments,
                                args: None,
                            } if segments.len() == 1 => Some(segments[0].text.clone()),
                            _ => None,
                        };
                        params.push(ParamSig {
                            label,
                            pattern: param.pattern,
                            inout: param.inout,
                            ty,
                            default: param.default,
                            span: pattern.span,
                            nonescaping: nonescaping[index],
                        });
                    }
                    let retirement = nonescaping.retirement_work_in(budget)?;
                    budget.work(retirement)?;
                    drop(nonescaping);
                    let ret = match def.ret {
                        Some(t) => self.lower_signature_type(scope, t, diagnostics, &mut checks),
                        None => Ty::unit(),
                    };
                    let declared_effects =
                        self.resolve_uses(module_id, def.uses.as_ref(), diagnostics);
                    let effect_params = params
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| matches!(p.ty, Ty::Fn(..)))
                        .map(|(i, _)| i as u32)
                        .collect();
                    let info = &mut self.fns[id.0 as usize];
                    info.params = params;
                    info.ret = ret;
                    info.declared_effects = declared_effects;
                    info.effect_params = effect_params;
                }
                ast::Item::Const(def) => {
                    let Some(ValueDef::Const(id)) = self.modules[module_id.0 as usize]
                        .values
                        .get(&key_of(&def.name))
                        .cloned()
                    else {
                        continue;
                    };
                    if self.consts[id.0 as usize].value != def.value {
                        continue;
                    }
                    let annotation = def.ty.map(|t| {
                        self.lower_signature_type(
                            TypeLoweringScope {
                                module_id,
                                module,
                                generics: &[],
                                bounds: &[],
                            },
                            t,
                            diagnostics,
                            &mut checks,
                        )
                    });
                    self.consts[id.0 as usize].annotation = annotation;
                }
                _ => {}
            }
        }
        Ok(checks)
    }

    pub(crate) fn validate_signature_types(
        &self,
        module_id: ModuleId,
        checks: Vec<SignatureTypeCheck>,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        for check in checks {
            match check {
                SignatureTypeCheck::MapKey {
                    key,
                    bounds,
                    names,
                    span,
                } => self.require_hashable_key(module_id, &key, &bounds, &names, span, diagnostics),
                SignatureTypeCheck::SetElement {
                    element,
                    bounds,
                    names,
                    span,
                } => self.require_hashable_set_element(
                    module_id,
                    &element,
                    &bounds,
                    &names,
                    span,
                    diagnostics,
                ),
                SignatureTypeCheck::Bound {
                    arg,
                    wanted,
                    outer,
                    owner,
                    span,
                } => self.require_type_bound(
                    TypeBoundScope {
                        module_id,
                        bounds: &outer,
                    },
                    &arg,
                    wanted,
                    &owner,
                    span,
                    diagnostics,
                ),
            }
        }
    }

    /// A map key must hash; ADR-0024 excludes `Float` and anything holding one.
    pub fn require_hashable_key(
        &self,
        from: ModuleId,
        key: &Ty,
        bounds: &[TraitSet],
        names: &[String],
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let missing = [Trait::Hash, Trait::Copy]
            .into_iter()
            .find(|wanted| !traits::holds_from_ordinary(self, from, key, *wanted, bounds));
        let Some(missing) = missing else {
            return;
        };
        let culprit = traits::blame_from_ordinary(self, from, key, missing, bounds)
            .unwrap_or_else(|| key.clone());
        // A type parameter is an index in the IR and a name in the source; the
        // author has to be able to recognise the one being complained about.
        let named = crate::check::types::WithParams {
            names: self,
            params: names,
        };
        let shown = display(key, &named);
        let blamed = display(&culprit, &named);
        let detail = if matches!(culprit, Ty::Param(_)) {
            format!("`{blamed}` needs a `{}` bound", missing.name())
        } else if matches!(culprit, Ty::Float) {
            "`Float` is deliberately not hashable; choose an Int or String key".to_string()
        } else {
            format!("`{blamed}` has no hash")
        };
        diagnostics.push(Diagnostic::error(
            "map-key-type",
            span,
            format!("`{shown}` cannot be a map key: {detail}"),
        ));
    }

    pub fn require_hashable_set_element(
        &self,
        from: ModuleId,
        element: &Ty,
        bounds: &[TraitSet],
        names: &[String],
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let missing = [Trait::Hash, Trait::Copy]
            .into_iter()
            .find(|wanted| !traits::holds_from_ordinary(self, from, element, *wanted, bounds));
        let Some(missing) = missing else {
            return;
        };
        let culprit = traits::blame_from_ordinary(self, from, element, missing, bounds)
            .unwrap_or_else(|| element.clone());
        let named = crate::check::types::WithParams {
            names: self,
            params: names,
        };
        let shown = display(element, &named);
        let blamed = display(&culprit, &named);
        let detail = if matches!(culprit, Ty::Param(_)) {
            format!("`{blamed}` needs a `{}` bound", missing.name())
        } else if matches!(culprit, Ty::Float) {
            "`Float` is deliberately not hashable; choose an Int or String element".to_string()
        } else {
            format!("`{blamed}` has no hash")
        };
        diagnostics.push(Diagnostic::error(
            "set-element-type",
            span,
            format!("`{shown}` cannot be a set element; {detail}"),
        ));
    }

    /// Resolves a written `uses` clause against the declared effect forest.
    fn resolve_uses(
        &self,
        module_id: ModuleId,
        clause: Option<&ast::UsesClause>,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> EffectSet {
        let mut set = EffectSet::new();
        let Some(clause) = clause else { return set };
        for path in &clause.effects {
            let text = path.text();
            let segments: Vec<String> = path
                .segments
                .iter()
                .map(|segment| segment.text.clone())
                .collect();
            match self.resolve_effect(module_id, &segments) {
                Some(id) if !self.effects.visible_to(id, module_id) => {
                    let owner = self
                        .effects
                        .owner(id)
                        .map(|m| self.module(m).name.clone())
                        .unwrap_or_default();
                    let declared_path = self.effects.path(id);
                    diagnostics.push(Diagnostic::error(
                        "private-effect",
                        path.span,
                        format!(
                            "effect `{text}` is private to module `{owner}`: mark it \
                             `pub effect {declared_path}` there to use it here"
                        ),
                    ));
                }
                Some(id) => {
                    set.insert(id);
                }
                None => diagnostics.push(Diagnostic::error(
                    "unknown-effect",
                    path.span,
                    format!(
                        "no effect `{text}` is declared: an effect is declared by the module \
                         that owns its primitives, with `effect {text}`"
                    ),
                )),
            }
        }
        set
    }

    pub fn resolve_effect(
        &self,
        module: ModuleId,
        segments: &[String],
    ) -> Option<effects::EffectId> {
        let text = segments.join(".");
        if let Some(local) = self.effects.lookup_in(module, &text) {
            return Some(local);
        }
        if let Some((binding, rest)) = segments.split_first()
            && !rest.is_empty()
            && let Some(target) = self.module(module).imports.get(binding)
        {
            if target.0 < STD_MODULES as u32 {
                let std_path = format!("{}.{}", self.module(*target).name, rest.join("."));
                if let Some(effect) = self.effects.lookup(&std_path) {
                    return Some(effect);
                }
            } else if let Some(effect) = self.effects.lookup_in(*target, &rest.join(".")) {
                return Some(effect);
            }
        }
        self.effects.lookup(&text)
    }

    /// TypeRef to Ty within a module and a generic scope.
    pub fn lower_type(
        &self,
        module_id: ModuleId,
        module: &ast::Module,
        generics: &[String],
        bounds: &[TraitSet],
        ty: ast::TypeId,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Ty {
        self.lower_type_with(
            TypeLoweringScope {
                module_id,
                module,
                generics,
                bounds,
            },
            ty,
            diagnostics,
            &mut TypeCheckMode::Immediate,
        )
    }

    fn lower_signature_type(
        &self,
        scope: TypeLoweringScope<'_>,
        ty: ast::TypeId,
        diagnostics: &mut Vec<Diagnostic>,
        checks: &mut Vec<SignatureTypeCheck>,
    ) -> Ty {
        self.lower_type_with(scope, ty, diagnostics, &mut TypeCheckMode::Deferred(checks))
    }

    fn lower_path_type(
        &self,
        scope: TypeLoweringScope<'_>,
        segments: &[ast::Name],
        args: Vec<Ty>,
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
        checks: &mut TypeCheckMode<'_>,
    ) -> Ty {
        let TypeLoweringScope {
            module_id,
            generics,
            bounds,
            ..
        } = scope;
        let arity = |expected: usize, name: &str, diagnostics: &mut Vec<Diagnostic>| {
            if args.len() != expected {
                diagnostics.push(Diagnostic::error(
                    "type-arity",
                    span,
                    format!(
                        "`{name}` takes {expected} type argument{}, found {}",
                        if expected == 1 { "" } else { "s" },
                        args.len()
                    ),
                ));
                return false;
            }
            true
        };

        match segments {
            [single] => {
                let name = single.text.as_str();
                if let Some(i) = generics.iter().position(|g| g == name) {
                    if !args.is_empty() {
                        diagnostics.push(Diagnostic::error(
                            "type-arity",
                            span,
                            format!("type parameter `{name}` takes no arguments"),
                        ));
                    }
                    return Ty::Param(i as u32);
                }
                match name {
                    "Int" => return Ty::Int,
                    "Float" => return Ty::Float,
                    "Bool" => return Ty::Bool,
                    "String" => return Ty::Str,
                    "Range" => {
                        if !arity(0, "Range", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::Struct(self.range, Vec::new());
                    }
                    "Caps" => {
                        if !arity(0, "Caps", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::Struct(self.caps, Vec::new());
                    }
                    "List" => {
                        if !arity(1, "List", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::List(Box::new(args.into_iter().next().unwrap()));
                    }
                    "Map" => {
                        if !arity(2, "Map", diagnostics) {
                            return Ty::Error;
                        }
                        let mut it = args.into_iter();
                        let key = it.next().unwrap();
                        match checks {
                            TypeCheckMode::Immediate => self.require_hashable_key(
                                module_id,
                                &key,
                                bounds,
                                generics,
                                span,
                                diagnostics,
                            ),
                            TypeCheckMode::Deferred(checks) => {
                                checks.push(SignatureTypeCheck::MapKey {
                                    key: key.clone(),
                                    bounds: bounds.to_vec(),
                                    names: generics.to_vec(),
                                    span,
                                });
                            }
                        }
                        return Ty::Map(Box::new(key), Box::new(it.next().unwrap()));
                    }
                    "Set" => {
                        if !arity(1, "Set", diagnostics) {
                            return Ty::Error;
                        }
                        let elem = args.into_iter().next().unwrap();
                        match checks {
                            TypeCheckMode::Immediate => self.require_hashable_set_element(
                                module_id,
                                &elem,
                                bounds,
                                generics,
                                span,
                                diagnostics,
                            ),
                            TypeCheckMode::Deferred(checks) => {
                                checks.push(SignatureTypeCheck::SetElement {
                                    element: elem.clone(),
                                    bounds: bounds.to_vec(),
                                    names: generics.to_vec(),
                                    span,
                                });
                            }
                        }
                        return Ty::Set(Box::new(elem));
                    }
                    "Deque" => {
                        if !arity(1, "Deque", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::Deque(Box::new(args.into_iter().next().unwrap()));
                    }
                    "Heap" => {
                        if !arity(1, "Heap", diagnostics) {
                            return Ty::Error;
                        }
                        let elem = args.into_iter().next().unwrap();
                        match checks {
                            TypeCheckMode::Immediate => self.require_type_bound(
                                TypeBoundScope { module_id, bounds },
                                &elem,
                                Trait::Ord,
                                "Heap",
                                span,
                                diagnostics,
                            ),
                            TypeCheckMode::Deferred(checks) => {
                                checks.push(SignatureTypeCheck::Bound {
                                    arg: elem.clone(),
                                    wanted: Trait::Ord,
                                    outer: bounds.to_vec(),
                                    owner: "Heap".to_string(),
                                    span,
                                });
                            }
                        }
                        return Ty::Heap(Box::new(elem));
                    }
                    "Option" => {
                        if !arity(1, "Option", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::Enum(self.option, args);
                    }
                    "Result" => {
                        if !arity(2, "Result", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::Enum(self.result, args);
                    }
                    "ParseError" => {
                        if !arity(0, "ParseError", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::Enum(self.parse_error, vec![]);
                    }
                    "Desc" => {
                        if !arity(1, "Desc", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::Enum(self.desc, args);
                    }
                    "Task" => {
                        if !arity(1, "Task", diagnostics) {
                            return Ty::Error;
                        }
                        let payload = args.into_iter().next().unwrap();
                        match checks {
                            TypeCheckMode::Immediate => self.require_type_bound(
                                TypeBoundScope { module_id, bounds },
                                &payload,
                                Trait::Data,
                                "Task",
                                span,
                                diagnostics,
                            ),
                            TypeCheckMode::Deferred(checks) => {
                                checks.push(SignatureTypeCheck::Bound {
                                    arg: payload.clone(),
                                    wanted: Trait::Data,
                                    outer: bounds.to_vec(),
                                    owner: "Task".to_string(),
                                    span,
                                });
                            }
                        }
                        return Ty::Task(Box::new(payload));
                    }
                    "Channel" => {
                        if !arity(1, "Channel", diagnostics) {
                            return Ty::Error;
                        }
                        let payload = args.into_iter().next().unwrap();
                        match checks {
                            TypeCheckMode::Immediate => self.require_type_bound(
                                TypeBoundScope { module_id, bounds },
                                &payload,
                                Trait::Data,
                                "Channel",
                                span,
                                diagnostics,
                            ),
                            TypeCheckMode::Deferred(checks) => {
                                checks.push(SignatureTypeCheck::Bound {
                                    arg: payload.clone(),
                                    wanted: Trait::Data,
                                    outer: bounds.to_vec(),
                                    owner: "Channel".to_string(),
                                    span,
                                });
                            }
                        }
                        return Ty::Chan(Box::new(payload));
                    }
                    _ => {}
                }
                match self.module(module_id).types.get(name) {
                    Some(def) => self.check_def_arity(
                        TypeBoundScope { module_id, bounds },
                        *def,
                        args,
                        span,
                        diagnostics,
                        checks,
                    ),
                    None => {
                        diagnostics.push(Diagnostic::error(
                            "unknown-type",
                            span,
                            format!("cannot find type `{name}`"),
                        ));
                        Ty::Error
                    }
                }
            }
            [alias, type_name] => {
                let Some(&target) = self.module(module_id).imports.get(&alias.text) else {
                    diagnostics.push(Diagnostic::error(
                        "unknown-module",
                        span,
                        format!("`{}` is not an imported module", alias.text),
                    ));
                    return Ty::Error;
                };
                match self.declared_type(target, &type_name.text) {
                    Some(def) => {
                        let visible = match def {
                            TypeDef::Struct(id) => self.struct_info(id).is_pub,
                            TypeDef::Enum(id) => self.enum_info(id).is_pub,
                        };
                        if !visible {
                            diagnostics.push(Diagnostic::error(
                                "private-item",
                                span,
                                format!(
                                    "`{}.{}` is private: mark it `pub` to use it here",
                                    alias.text, type_name.text
                                ),
                            ));
                        }
                        self.check_def_arity(
                            TypeBoundScope { module_id, bounds },
                            def,
                            args,
                            span,
                            diagnostics,
                            checks,
                        )
                    }
                    None => {
                        diagnostics.push(Diagnostic::error(
                            "unknown-type",
                            span,
                            format!("no type `{}` in module `{}`", type_name.text, alias.text),
                        ));
                        Ty::Error
                    }
                }
            }
            _ => {
                diagnostics.push(Diagnostic::error(
                    "unknown-type",
                    span,
                    "types are `Name` or `module.Name`",
                ));
                Ty::Error
            }
        }
    }

    fn check_def_arity(
        &self,
        scope: TypeBoundScope<'_>,
        def: TypeDef,
        args: Vec<Ty>,
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
        checks: &mut TypeCheckMode<'_>,
    ) -> Ty {
        let (expected, name, bounds) = match def {
            TypeDef::Struct(id) => {
                let info = self.struct_info(id);
                (info.generics as usize, info.name.clone(), &info.bounds)
            }
            TypeDef::Enum(id) => {
                let info = self.enum_info(id);
                (info.generics as usize, info.name.clone(), &info.bounds)
            }
        };
        for (arg, wanted) in args.iter().zip(bounds) {
            for &t in wanted {
                match checks {
                    TypeCheckMode::Immediate => {
                        self.require_type_bound(scope, arg, t, &name, span, diagnostics);
                    }
                    TypeCheckMode::Deferred(checks) => {
                        checks.push(SignatureTypeCheck::Bound {
                            arg: arg.clone(),
                            wanted: t,
                            outer: scope.bounds.to_vec(),
                            owner: name.clone(),
                            span,
                        });
                    }
                }
            }
        }
        if args.len() != expected {
            diagnostics.push(Diagnostic::error(
                "type-arity",
                span,
                format!(
                    "`{name}` takes {expected} type argument{}, found {}",
                    if expected == 1 { "" } else { "s" },
                    args.len()
                ),
            ));
            return Ty::Error;
        }
        match def {
            TypeDef::Struct(id) => Ty::Struct(id, args),
            TypeDef::Enum(id) => Ty::Enum(id, args),
        }
    }

    fn require_type_bound(
        &self,
        scope: TypeBoundScope<'_>,
        arg: &Ty,
        wanted: Trait,
        owner: &str,
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        if traits::holds_from_ordinary(self, scope.module_id, arg, wanted, scope.bounds) {
            return;
        }
        let shown = display(arg, self);
        diagnostics.push(Diagnostic::error(
            "missing-bound",
            span,
            format!(
                "`{shown}` must {} here: `{owner}` needs it, but it does not",
                wanted.requirement()
            ),
        ));
    }
}

fn is_std_builtin(kind: Builtin) -> bool {
    matches!(
        kind,
        Builtin::FsReadText
            | Builtin::FsWriteText
            | Builtin::FsExists
            | Builtin::FsListDir
            | Builtin::EnvArgs
            | Builtin::IoReadLine
            | Builtin::IoEprint
    )
}

/// Whether a key is one [key_of] invented, rather than one somebody wrote.
pub fn is_anonymous(key: &str) -> bool {
    key.starts_with('\0')
}
