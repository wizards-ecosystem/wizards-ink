//! The bytecode: a register machine whose arithmetic opcodes are chosen from the checked type.

macro_rules! operand {
    ($root:pat, $path:pat, $mode:pat) => {
        $crate::vm::code::Operand {
            place: $crate::vm::code::Place {
                root: $root,
                path: $path,
            },
            mode: $mode,
        }
    };
}

macro_rules! local_operand {
    ($reg:pat, $mode:pat) => {
        $crate::vm::code::operand!($crate::vm::code::Root::Local($reg), 0, $mode)
    };
    ($reg:pat, $path:pat, $mode:pat) => {
        $crate::vm::code::operand!($crate::vm::code::Root::Local($reg), $path, $mode)
    };
}

macro_rules! local_place {
    ($reg:pat) => {
        $crate::vm::code::local_place!($reg, 0)
    };
    ($reg:pat, $path:pat) => {
        $crate::vm::code::Place {
            root: $crate::vm::code::Root::Local($reg),
            path: $path,
        }
    };
}

macro_rules! constant {
    ($dst:pat) => {
        $crate::vm::code::Op::Int($dst, _)
            | $crate::vm::code::Op::Float($dst, _)
            | $crate::vm::code::Op::Number($dst, _)
            | $crate::vm::code::Op::Bool($dst, _)
            | $crate::vm::code::Op::Str($dst, _)
            | $crate::vm::code::Op::Unit($dst)
            | $crate::vm::code::Op::FnRef($dst, _)
            | $crate::vm::code::Op::BuiltinRef($dst, _)
            | $crate::vm::code::Op::StructCtorRef($dst, _)
            | $crate::vm::code::Op::VariantRef($dst, _, _)
            | $crate::vm::code::Op::Set($dst)
            | $crate::vm::code::Op::Deque($dst)
            | $crate::vm::code::Op::None($dst)
    };
}

macro_rules! unary {
    ($dst:pat, $src:pat) => {
        $crate::vm::code::Op::NegInt($dst, $src)
            | $crate::vm::code::Op::NegFloat($dst, $src)
            | $crate::vm::code::Op::NumericUnary($dst, $src, _)
            | $crate::vm::code::Op::Not($dst, $src)
            | $crate::vm::code::Op::AddIntImm($dst, $src, _)
            | $crate::vm::code::Op::SubIntImm($dst, $src, _)
            | $crate::vm::code::Op::MulIntImm($dst, $src, _)
            | $crate::vm::code::Op::DivIntImm($dst, $src, _)
            | $crate::vm::code::Op::RemIntImm($dst, $src, _)
    };
}

macro_rules! binary {
    ($dst:pat, $left:pat, $right:pat) => {
        $crate::vm::code::Op::AddInt($dst, $left, $right)
            | $crate::vm::code::Op::SubInt($dst, $left, $right)
            | $crate::vm::code::Op::MulInt($dst, $left, $right)
            | $crate::vm::code::Op::DivInt($dst, $left, $right)
            | $crate::vm::code::Op::RemInt($dst, $left, $right)
            | $crate::vm::code::Op::AddFloat($dst, $left, $right)
            | $crate::vm::code::Op::SubFloat($dst, $left, $right)
            | $crate::vm::code::Op::MulFloat($dst, $left, $right)
            | $crate::vm::code::Op::DivFloat($dst, $left, $right)
            | $crate::vm::code::Op::RemFloat($dst, $left, $right)
            | $crate::vm::code::Op::Numeric($dst, $left, $right, _)
            | $crate::vm::code::Op::Eq($dst, $left, $right)
            | $crate::vm::code::Op::Ne($dst, $left, $right)
            | $crate::vm::code::Op::Lt($dst, $left, $right)
            | $crate::vm::code::Op::Le($dst, $left, $right)
            | $crate::vm::code::Op::Gt($dst, $left, $right)
            | $crate::vm::code::Op::Ge($dst, $left, $right)
    };
}

mod failures;

pub use failures::{
    FailureDeclaration, FailureMetadata, FailureProbe, FailureProbePhase, FailureSiteId,
    FailureSiteKind,
};
pub(super) use failures::{
    can_raise_host_error, can_reach_resource_limit, cleanup_boundaries, is_panic_boundary,
};
pub(crate) use {binary, constant, local_operand, local_place, operand, unary};

use std::sync::Arc;

use crate::ast::{ClosureId, FormatSpec, ItemId};
use crate::check::types::{BuiltinId, ConstId, EnumId, FnId, ModuleId, StructId};
use crate::check::world::Builtin;
use crate::numeric::{FixedInt, FloatKind, IntKind, NumKind, NumOp, RawFloat};
use crate::span::Span;

/// A register: an index into the current frame's window.
pub type Reg = u32;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct BodyId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScalarType {
    Int,
    Float,
    /// An integer domain of at most 64 bits other than `Int`; a 128-bit value is not a scalar slot.
    Fixed(IntKind),
    Raw(FloatKind),
    Bool,
    Unit,
}

impl ScalarType {
    /// The slot representation of a numeric domain, when it has one.
    pub fn of(kind: NumKind) -> Option<Self> {
        match kind {
            NumKind::Int(IntKind::I64) => Some(Self::Int),
            NumKind::Int(kind) if kind.bits() <= 64 => Some(Self::Fixed(kind)),
            NumKind::Int(_) => None,
            NumKind::Raw(kind) => Some(Self::Raw(kind)),
        }
    }
}

/// Where a place is rooted.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Root {
    Local(u32),
    Capture(u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Copy,
    Move,
    Borrow,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Place {
    pub root: Root,
    pub path: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Operand {
    pub place: Place,
    pub mode: Mode,
}

impl Operand {
    pub const fn new(root: Root, mode: Mode) -> Self {
        Self {
            place: Place { root, path: 0 },
            mode,
        }
    }

    pub(crate) const fn at(root: Root, path: u32, mode: Mode) -> Self {
        Self {
            place: Place { root, path },
            mode,
        }
    }

    pub const fn local(reg: Reg, mode: Mode) -> Self {
        Self::new(Root::Local(reg), mode)
    }

    pub(super) fn has_empty_path(self) -> bool {
        self.place.path == 0
    }

    fn is_local_value(self) -> bool {
        self.has_empty_path()
            && matches!(self.place.root, Root::Local(_))
            && matches!(self.mode, Mode::Copy | Mode::Move)
    }
}

/// One step of a place: `p.x`, `xs[i]`, `m[k]`, `xs[a..b]`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Proj {
    Field(u32),
    /// A list index, held in a register because it is evaluated in order.
    Index(Reg),
    /// A map key, likewise.
    Key(Reg),
    Slice(Reg),
}

/// A parameter that copies out into a caller's place when the call returns.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Writeback {
    pub param: u32,
    pub source: Operand,
    pub ownership: OwnershipClass,
    /// The place, so a trap on the way out points where one on the way in would.
    pub span: Span,
    /// The scope plan the caller runs when writing this parameter back fails.
    pub return_plan: u32,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct CleanupDrop {
    pub slot: u32,
    pub moved: Vec<Vec<u32>>,
}

impl CleanupDrop {
    pub(crate) const fn intact(slot: u32) -> Self {
        Self {
            slot,
            moved: Vec::new(),
        }
    }
}

impl From<&crate::check::linear::Drop> for CleanupDrop {
    fn from(drop: &crate::check::linear::Drop) -> Self {
        Self {
            slot: drop.slot,
            moved: drop.moved.clone(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PlanKind {
    Scope,
    /// The instruction holds argument owners so far; `resume` applies once it no longer does.
    PendingCall {
        resume: u32,
    },
}

/// One interned abnormal-exit plan ([ADR-0147]); a pending call runs its owners first, newest first.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct CleanupPlan {
    /// Vacant list positions removed before their remaining owner is closed.
    pub vacancies: Vec<Place>,
    pub entries: Vec<CleanupDrop>,
    pub kind: PlanKind,
    /// The register holding a `close`'s whole argument: its fields close after the entries.
    pub retiring: Option<Reg>,
}

impl CleanupPlan {
    /// `Program.cleanups[0]`.
    pub const EMPTY_SCOPE: Self = Self {
        vacancies: Vec::new(),
        entries: Vec::new(),
        kind: PlanKind::Scope,
        retiring: None,
    };

    pub(crate) const fn scope(entries: Vec<CleanupDrop>) -> Self {
        Self {
            vacancies: Vec::new(),
            entries,
            kind: PlanKind::Scope,
            retiring: None,
        }
    }

    pub(super) const fn pending_call(entries: Vec<CleanupDrop>, resume: u32) -> Self {
        Self {
            vacancies: Vec::new(),
            entries,
            kind: PlanKind::PendingCall { resume },
            retiring: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Callee {
    Fn(FnId),
    Dictionary(u32),
    Builtin(BuiltinId),
    Struct(StructId),
    Variant(EnumId, u32),
    Value(Reg),
    /// A call through a value whose closure set is closed: `Program.known_calls` lists the forms.
    Known(Reg, u32),
}

/// One form a closed call site may see, with the code it enters.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KnownForm {
    Closure {
        module: ModuleId,
        site: ClosureId,
        body: BodyId,
    },
    Fn {
        module: ModuleId,
        item: ItemId,
        id: FnId,
    },
}

/// A fixed-width integer or raw float constant, pooled because a 128-bit value would widen `Op`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Number {
    Fixed(FixedInt),
    Raw(RawFloat),
}

impl Number {
    pub fn kind(self) -> NumKind {
        match self {
            Self::Fixed(value) => NumKind::Int(value.kind()),
            Self::Raw(value) => NumKind::Raw(value.kind()),
        }
    }
}

/// An operator on one fixed-width integer or raw float domain, or a bit operator on `Int`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Numeric {
    pub op: NumOp,
    pub kind: NumKind,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Op {
    Int(Reg, i64),
    Float(Reg, f64),
    /// `dst`, index into the number pool.
    Number(Reg, u32),
    Bool(Reg, bool),
    /// `dst`, index into the string pool.
    Str(Reg, u32),
    Unit(Reg),
    /// Copies or transfers a slot without reading through a cell.
    Assign(Reg, Operand),
    /// Ends one register's ownership at its CFG-proven last use.
    Release(Reg),
    FnRef(Reg, FnId),
    BuiltinRef(Reg, BuiltinId),
    StructCtorRef(Reg, StructId),
    VariantRef(Reg, EnumId, u32),
    ConstRef(Reg, ConstId),

    /// Reads a binding, following a cell or a capture.
    Load(Reg, Operand),
    /// Writes a binding, through a cell when the slot has one.
    Store(Place, Operand),
    AddInt(Reg, Reg, Reg),
    SubInt(Reg, Reg, Reg),
    MulInt(Reg, Reg, Reg),
    DivInt(Reg, Reg, Reg),
    RemInt(Reg, Reg, Reg),
    AddIntImm(Reg, Reg, i64),
    SubIntImm(Reg, Reg, i64),
    MulIntImm(Reg, Reg, i64),
    DivIntImm(Reg, Reg, i64),
    RemIntImm(Reg, Reg, i64),
    NegInt(Reg, Reg),
    AddFloat(Reg, Reg, Reg),
    SubFloat(Reg, Reg, Reg),
    MulFloat(Reg, Reg, Reg),
    DivFloat(Reg, Reg, Reg),
    RemFloat(Reg, Reg, Reg),
    NegFloat(Reg, Reg),
    Numeric(Reg, Reg, Reg, Numeric),
    NumericUnary(Reg, Reg, Numeric),
    Not(Reg, Reg),
    Eq(Reg, Reg, Reg),
    Ne(Reg, Reg, Reg),
    Lt(Reg, Reg, Reg),
    Le(Reg, Reg, Reg),
    Gt(Reg, Reg, Reg),
    Ge(Reg, Reg, Reg),

    Jump(u32),
    JumpIfFalse(Reg, u32),
    JumpIfTrue(Reg, u32),
    /// Branches when an exclusive integer range has reached its limit.
    JumpIfIntGe(Reg, Reg, u32),
    /// Increments a proven-exclusive integer range index and jumps back.
    IncrementInt(Reg, u32),
    Return(Reg),
    /// Scratch register, plan: structurally closes one reverse-lexical scope plan.
    Cleanup(Reg, u32),

    /// `dst`, first register of the run, how many.
    List(Reg, Reg, u32),
    Tuple(Reg, Reg, u32),
    Set(Reg),
    Deque(Reg),
    /// Keys and values interleaved; the count is the number of pairs.
    MapLit(Reg, Reg, u32, bool),
    /// `dst`, body, index into the capture table.
    Closure(Reg, BodyId, u32),

    /// `dst`, source operand; a missing map key reads as `None`.
    ReadPath(Reg, Operand),
    /// Target place, value: rewrites the binding through the path.
    WritePath(Place, Operand),
    /// Root, target path, tuple, source path: moves one tuple-assignment leaf, leaving a hole.
    TupleWrite(Root, u32, Reg, u32, OwnershipClass),
    /// Root, path: walks a place for its trap alone; it is taken once the call is ready to run,
    /// so nothing can run in between and read the hole.
    CheckPlace(Root, u32),
    Decompose(Reg, Operand, u32),

    /// `dst`, callee, first argument register, count, writeback table index (`0` is empty).
    Call(Reg, Callee, Reg, u32, u32),
    /// A default argument, compiled as its own body in the callee's module.
    CallDefault(Reg, BodyId),

    /// `dst`, first part register, count: parts render in display form.
    Concat(Reg, Reg, u32),
    /// `dst`, source, index into the format-spec table.
    Format(Reg, Reg, u32),

    /// `dst` is true when `src` is that variant.
    IsVariant(Reg, Reg, EnumId, u32),
    Some(Reg, Operand),
    None(Reg),
    /// The number of elements a `for` will visit.
    IterLen(Reg, Reg),
    /// Steps the cursor past a map removal's tombstones ([ADR-0095]); emitted only for a map.
    IterAdvance(Reg, Reg),
    /// The element at an index: a list item, or a `(key, value)` pair.
    IterElem(Reg, Operand, Reg),
    Panic(Reg),
    /// Ends a path its types prove never continues, after a diverging operand.
    Unreachable,

    /// Starts the thunk in `src` on a green task attached to the innermost open scope.
    Spawn(Reg, Reg),
    /// Runs the thunk in `closure` as the one child of a fault domain and answers its `Result<T, Fault>`; a `Restart` in `policy` runs a faulted body again. Re-runs when it parks, so it has no resume point.
    Supervise(Reg, Reg, Option<Reg>),
    ScopeEnter,
    /// Waits for every task of the innermost scope; re-runs when it parks, so it has no resume point.
    ScopeExit,
}

impl Op {
    pub(super) fn uses_operand_domain(self) -> bool {
        match self {
            Self::Assign(_, source) | Self::Some(_, source) | Self::IterElem(_, source, _) => {
                source.is_local_value()
            }
            Self::Decompose(_, source, _) => source.has_empty_path() && source.mode == Mode::Move,
            Self::ReadPath(_, source) => {
                matches!(source.place.root, Root::Local(_))
                    && matches!(source.mode, Mode::Copy | Mode::Move)
            }
            Self::Store(target, source) => target.path == 0 && source.is_local_value(),
            Self::WritePath(_, source) => source.is_local_value(),
            _ => true,
        }
    }

    pub(crate) fn assigned_reg(self) -> Option<Reg> {
        Some(match self {
            Self::Int(dst, _)
            | Self::Float(dst, _)
            | Self::Number(dst, _)
            | Self::Bool(dst, _)
            | Self::Str(dst, _)
            | Self::Unit(dst)
            | Self::Assign(dst, _)
            | Self::FnRef(dst, _)
            | Self::BuiltinRef(dst, _)
            | Self::StructCtorRef(dst, _)
            | Self::VariantRef(dst, _, _)
            | Self::ConstRef(dst, _)
            | Self::Load(dst, _)
            | Self::AddInt(dst, _, _)
            | Self::SubInt(dst, _, _)
            | Self::MulInt(dst, _, _)
            | Self::DivInt(dst, _, _)
            | Self::RemInt(dst, _, _)
            | Self::AddIntImm(dst, _, _)
            | Self::SubIntImm(dst, _, _)
            | Self::MulIntImm(dst, _, _)
            | Self::DivIntImm(dst, _, _)
            | Self::RemIntImm(dst, _, _)
            | Self::NegInt(dst, _)
            | Self::AddFloat(dst, _, _)
            | Self::SubFloat(dst, _, _)
            | Self::MulFloat(dst, _, _)
            | Self::DivFloat(dst, _, _)
            | Self::RemFloat(dst, _, _)
            | Self::NegFloat(dst, _)
            | Self::Numeric(dst, _, _, _)
            | Self::NumericUnary(dst, _, _)
            | Self::Not(dst, _)
            | Self::Eq(dst, _, _)
            | Self::Ne(dst, _, _)
            | Self::Lt(dst, _, _)
            | Self::Le(dst, _, _)
            | Self::Gt(dst, _, _)
            | Self::Ge(dst, _, _)
            | Self::IncrementInt(dst, _)
            | Self::List(dst, _, _)
            | Self::Tuple(dst, _, _)
            | Self::Set(dst)
            | Self::Deque(dst)
            | Self::MapLit(dst, _, _, _)
            | Self::Closure(dst, _, _)
            | Self::ReadPath(dst, _)
            | Self::Decompose(dst, _, _)
            | Self::Call(dst, _, _, _, _)
            | Self::CallDefault(dst, _)
            | Self::Concat(dst, _, _)
            | Self::Format(dst, _, _)
            | Self::IsVariant(dst, _, _, _)
            | Self::Some(dst, _)
            | Self::None(dst)
            | Self::IterLen(dst, _)
            | Self::IterAdvance(dst, _)
            | Self::IterElem(dst, _, _)
            | Self::Spawn(dst, _)
            | Self::Supervise(dst, _, _)
            | Self::Store(
                Place {
                    root: Root::Local(dst),
                    path: 0,
                },
                Operand {
                    place:
                        Place {
                            root: Root::Local(_),
                            path: 0,
                        },
                    mode: Mode::Copy | Mode::Move,
                },
            ) => dst,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OwnershipClass {
    None,
    Counted,
    Linear,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Decomposition {
    pub nominal: StructId,
    pub fields: Vec<OwnershipClass>,
}

impl Decomposition {
    pub(crate) fn product(&self) -> OwnershipClass {
        if self.fields.contains(&OwnershipClass::Linear) {
            OwnershipClass::Linear
        } else {
            OwnershipClass::Counted
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ParamMode {
    ByValue,
    Inout,
    /// The caller keeps the argument; the frame only reads it.
    Read,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ParamDecl {
    pub mode: ParamMode,
    pub ownership: OwnershipClass,
}

impl ParamDecl {
    /// A frame owns a linear parameter unless the caller lent it `read`.
    pub(super) fn owns_linear(self) -> bool {
        self.ownership == OwnershipClass::Linear && self.mode != ParamMode::Read
    }
}

#[derive(Debug)]
pub struct DictionaryCallDecl {
    pub function: FnId,
    pub params: Vec<ParamDecl>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaptureStorage {
    Cell,
    Snapshot,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CaptureDecl {
    pub storage: CaptureStorage,
    pub ownership: OwnershipClass,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct BuiltinDeclaration {
    pub kind: Builtin,
    pub first_inout: bool,
    pub first_read: bool,
}

/// One compiled body: a function, a test, a constant, a default, or a closure.
#[derive(Debug)]
pub struct Body {
    pub failure_metadata: Option<FailureMetadata>,
    pub name: String,
    pub module: ModuleId,
    pub span: Span,
    /// For a closure body, its source-stable site, which survives a REPL recompilation.
    pub site: Option<(ModuleId, ClosureId)>,
    pub params: Vec<ParamDecl>,
    pub captures: Vec<CaptureDecl>,
    pub registers: u32,
    /// Registers proven to contain only immediate scalar values.
    pub scalar: Vec<bool>,
    /// The one scalar representation a register ever has; a temporary reused across types is `None`.
    pub scalar_types: Vec<Option<ScalarType>>,
    /// Exact scalar representation written by each instruction, when any.
    pub scalar_results: Vec<Option<ScalarType>>,
    pub result_scalar: Option<ScalarType>,
    pub result_ownership: Vec<OwnershipClass>,
    /// The abnormal-exit plan each instruction names in `Program.cleanups`.
    pub unwind: Vec<u32>,
    /// Maximum dead heap cells this activation may retain for same-frame reuse.
    pub reuse_capacity: u32,
    /// Slots that a non-escaping closure shares, so they live in cells; ascending, for lookup.
    pub cells: Vec<u32>,
    pub code: Vec<Op>,
    /// One span per opcode, so a panic points at source.
    pub spans: Vec<Span>,
    /// A resource's own `close`: once it starts, no cleanup plan hands its argument back to it.
    pub retires_argument: bool,
}

impl Body {
    pub(crate) fn param_count(&self) -> u32 {
        self.params.len() as u32
    }

    pub(crate) fn has_linear(&self) -> bool {
        self.params
            .iter()
            .any(|param| param.ownership == OwnershipClass::Linear)
            || self
                .captures
                .iter()
                .any(|capture| capture.ownership == OwnershipClass::Linear)
            || self.result_ownership.contains(&OwnershipClass::Linear)
    }
}

#[derive(Debug)]
pub struct Program {
    pub(crate) bodies: Vec<Body>,
    pub(crate) builtins: Vec<BuiltinDeclaration>,
    pub(crate) decompositions: Vec<Decomposition>,
    pub(crate) dictionary_calls: Vec<DictionaryCallDecl>,
    pub(crate) enum_variant_arities: Vec<Vec<u32>>,
    pub(crate) fns: Vec<BodyId>,
    pub(crate) tests: Vec<BodyId>,
    pub(crate) consts: Vec<BodyId>,
    pub(crate) strings: Vec<String>,
    pub(crate) numbers: Vec<Number>,
    pub(crate) specs: Vec<FormatSpec>,
    pub(crate) paths: Vec<Vec<Proj>>,
    pub(crate) captures: Vec<Vec<CaptureSrc>>,
    pub(crate) writebacks: Vec<Vec<Writeback>>,
    pub(crate) cleanups: Vec<CleanupPlan>,
    /// Closure site to body, so calling a closure value finds its code.
    pub(crate) closure_bodies: SiteTable<BodyId>,
    /// Function item to its id, so calling a function value finds its code.
    pub(crate) fn_items: SiteTable<FnId>,
    /// The forms of each `Callee::Known` site.
    pub(crate) known_calls: Vec<Vec<KnownForm>>,
    pub(crate) checked_identity: Option<Arc<()>>,
    /// The component declarations of every module, by module and item.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) components: Vec<ComponentSite>,
    /// The binding declarations of every module, by module and item.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) bindings: Vec<BindingSite>,
    pub(crate) locations: crate::interp::Locations,
    #[cfg(not(target_family = "wasm"))]
    pub(crate) identity: Arc<()>,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Debug)]
pub(crate) struct ComponentSite {
    pub(crate) module: ModuleId,
    pub(crate) item: u32,
    pub(crate) declaration: Arc<crate::foreign::declaration::Declaration>,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Debug)]
pub(crate) struct BindingSite {
    pub(crate) module: ModuleId,
    pub(crate) item: u32,
    pub(crate) binding: Arc<crate::foreign::binding::Binding>,
}

impl Program {
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn validate_enum_variant_arities(
        &self,
    ) -> Result<(), crate::interp::ExecutionError> {
        super::verify::verify_enum_variant_arities(self)
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn enum_variant_arity(&self, id: EnumId, variant: u32) -> Option<u32> {
        self.enum_variant_arities
            .get(id.0 as usize)?
            .get(variant as usize)
            .copied()
    }

    pub(crate) fn function(&self, callee: Callee) -> Option<FnId> {
        match callee {
            Callee::Fn(id) => Some(id),
            Callee::Dictionary(index) => self
                .dictionary_calls
                .get(index as usize)
                .map(|declaration| declaration.function),
            _ => None,
        }
    }

    pub(crate) fn call_params(&self, callee: Callee) -> Option<&[ParamDecl]> {
        match callee {
            Callee::Fn(id) => self
                .fn_body(id)
                .map(|body| self.body(body).params.as_slice()),
            Callee::Dictionary(index) => self
                .dictionary_calls
                .get(index as usize)
                .map(|declaration| declaration.params.as_slice()),
            _ => None,
        }
    }

    /// Whether a call's parameter is `read`, so its argument may be borrowed.
    pub(super) fn reads_param(&self, callee: Callee, param: usize) -> bool {
        match callee {
            Callee::Builtin(id) => param == 0 && self.builtins[id.0 as usize].first_read,
            _ => self
                .call_params(callee)
                .and_then(|params| params.get(param))
                .is_some_and(|param| param.mode == ParamMode::Read),
        }
    }

    pub(super) fn resolve_callee(&self, callee: Callee) -> Callee {
        match callee {
            Callee::Dictionary(_) => {
                Callee::Fn(self.function(callee).expect("a verified dictionary target"))
            }
            _ => callee,
        }
    }

    pub fn bodies(&self) -> &[Body] {
        &self.bodies
    }

    pub fn fn_body(&self, id: FnId) -> Option<BodyId> {
        self.fns.get(id.0 as usize).copied()
    }

    /// The body a closure value runs.
    pub(super) fn closure_target(&self, closure: &crate::interp::value::ClosureValue) -> BodyId {
        self.closure_bodies
            .get(
                closure.module.0,
                closure.site.owner(),
                closure.site.ordinal(),
            )
            .expect("a closure value's site has a body")
    }

    /// The body a closure value runs at a known site, when it is one of the site's forms.
    pub(super) fn known_closure(
        &self,
        forms: u32,
        closure: &crate::interp::value::ClosureValue,
    ) -> Option<BodyId> {
        self.known_calls[forms as usize]
            .iter()
            .find_map(|form| match *form {
                KnownForm::Closure { module, site, body }
                    if module == closure.module && site == closure.site =>
                {
                    Some(body)
                }
                _ => None,
            })
    }

    /// The function a function value names at a known site, when it is one of the site's forms.
    pub(super) fn known_fn(
        &self,
        forms: u32,
        value: crate::interp::value::FnValue,
    ) -> Option<FnId> {
        self.known_calls[forms as usize]
            .iter()
            .find_map(|form| match *form {
                KnownForm::Fn { module, item, id }
                    if module == value.module && item == value.site =>
                {
                    Some(id)
                }
                _ => None,
            })
    }

    /// The function a function value names.
    pub(super) fn fn_target(&self, value: crate::interp::value::FnValue) -> FnId {
        self.fn_items
            .get(value.module.0, value.site, 0)
            .expect("a function value's item is a function")
    }

    /// The body the call at `pc` of `caller` enters, for a named or dictionary callee.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn callee_body(&self, callee: Callee) -> Option<BodyId> {
        self.fns.get(self.function(callee)?.0 as usize).copied()
    }

    pub(super) fn belongs_to(&self, checked: &crate::check::Checked) -> bool {
        self.checked_identity
            .as_ref()
            .is_some_and(|identity| Arc::ptr_eq(identity, checked.execution_identity()))
    }

    pub fn body(&self, id: BodyId) -> &Body {
        &self.bodies[id.0 as usize]
    }

    pub(super) fn intern_string(&mut self, text: &str) -> u32 {
        if let Some(index) = self.strings.iter().position(|string| string == text) {
            return index as u32;
        }
        self.strings.push(text.to_string());
        self.strings.len() as u32 - 1
    }

    pub(super) fn intern_number(&mut self, number: Number) -> u32 {
        if let Some(index) = self.numbers.iter().position(|pooled| *pooled == number) {
            return index as u32;
        }
        self.numbers.push(number);
        self.numbers.len() as u32 - 1
    }

    pub(super) fn intern_spec(&mut self, spec: FormatSpec) -> u32 {
        if let Some(index) = self.specs.iter().position(|pooled| *pooled == spec) {
            return index as u32;
        }
        self.specs.push(spec);
        self.specs.len() as u32 - 1
    }

    pub(super) fn push_captures(&mut self, captures: Vec<CaptureSrc>) -> u32 {
        self.captures.push(captures);
        self.captures.len() as u32 - 1
    }

    pub(super) fn push_writebacks(&mut self, writebacks: Vec<Writeback>) -> u32 {
        if writebacks.is_empty() {
            return 0;
        }
        self.writebacks.push(writebacks);
        self.writebacks.len() as u32 - 1
    }
}

/// Path, writeback and plan entry zero are the shared empty entries.
impl Default for Program {
    fn default() -> Self {
        Self {
            bodies: Vec::new(),
            builtins: Vec::new(),
            decompositions: Vec::new(),
            dictionary_calls: Vec::new(),
            enum_variant_arities: Vec::new(),
            fns: Vec::new(),
            tests: Vec::new(),
            consts: Vec::new(),
            strings: Vec::new(),
            numbers: Vec::new(),
            specs: Vec::new(),
            paths: vec![Vec::new()],
            captures: Vec::new(),
            writebacks: vec![Vec::new()],
            cleanups: vec![CleanupPlan::EMPTY_SCOPE],
            closure_bodies: SiteTable::default(),
            fn_items: SiteTable::default(),
            known_calls: Vec::new(),
            checked_identity: None,
            locations: crate::interp::Locations::default(),
            #[cfg(not(target_family = "wasm"))]
            components: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            bindings: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            identity: Arc::new(()),
        }
    }
}

/// A value per source site, indexed by module, owning item and ordinal: resolved once, when the
/// code is built, so a call through a value indexes it rather than hashing its site.
#[derive(Debug)]
pub(crate) struct SiteTable<T>(Vec<Vec<Vec<Option<T>>>>);

impl<T> Default for SiteTable<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T: Copy> SiteTable<T> {
    fn slot(item: ItemId) -> usize {
        match item {
            ItemId::Main => 0,
            ItemId::Item(index) => index as usize + 1,
        }
    }

    pub(crate) fn insert(&mut self, module: u32, item: ItemId, ordinal: u32, value: T) {
        let (module, item, ordinal) = (module as usize, Self::slot(item), ordinal as usize);
        if self.0.len() <= module {
            self.0.resize_with(module + 1, Vec::new);
        }
        let items = &mut self.0[module];
        if items.len() <= item {
            items.resize_with(item + 1, Vec::new);
        }
        let ordinals = &mut items[item];
        if ordinals.len() <= ordinal {
            ordinals.resize(ordinal + 1, None);
        }
        ordinals[ordinal] = Some(value);
    }

    pub(crate) fn get(&self, module: u32, item: ItemId, ordinal: u32) -> Option<T> {
        *self
            .0
            .get(module as usize)?
            .get(Self::slot(item))?
            .get(ordinal as usize)?
    }

    pub(crate) fn len(&self) -> usize {
        self.0.iter().flatten().flatten().flatten().count()
    }

    /// Every entry in `(module, item, ordinal)` order.
    pub(crate) fn entries(&self) -> impl Iterator<Item = (u32, ItemId, u32, T)> + '_ {
        self.0.iter().enumerate().flat_map(|(module, items)| {
            items.iter().enumerate().flat_map(move |(item, ordinals)| {
                let item = match item {
                    0 => ItemId::Main,
                    slot => ItemId::Item(slot as u32 - 1),
                };
                ordinals
                    .iter()
                    .enumerate()
                    .filter_map(move |(ordinal, value)| {
                        value.map(|value| (module as u32, item, ordinal as u32, value))
                    })
            })
        })
    }
}

/// Where one capture of a closure comes from, and how it is held.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaptureSrc {
    Shared(Root),
    Boxed(Root),
    Snapshot(Operand),
}

/// A scope plan is its own resume plan.
pub(super) fn resume_plan(cleanups: &[CleanupPlan], plan: u32) -> u32 {
    match cleanups[plan as usize].kind {
        PlanKind::Scope => plan,
        PlanKind::PendingCall { resume } => resume,
    }
}
