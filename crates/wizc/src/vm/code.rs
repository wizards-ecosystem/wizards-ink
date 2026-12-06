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

use crate::ast::{ClosureId, FormatSpec};
use crate::check::types::{BuiltinId, ConstId, EnumId, FnId, ModuleId, StructId};
pub(crate) use crate::interp::BuiltinDeclaration;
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
    /// Whether the owner's static type can hold a resource; one that cannot is only released.
    pub holds_resource: bool,
}

impl CleanupDrop {
    pub(crate) const fn intact(slot: u32, holds_resource: bool) -> Self {
        Self {
            slot,
            moved: Vec::new(),
            holds_resource,
        }
    }
}

impl From<&crate::check::linear::Drop> for CleanupDrop {
    fn from(drop: &crate::check::linear::Drop) -> Self {
        Self {
            slot: drop.slot,
            moved: drop.moved.clone(),
            holds_resource: drop.holds_resource,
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
    /// The dictionary register and an index into `Program.bound_calls`: the implementation its
    /// conformance gives the requirement, found by one index.
    Bound(Reg, u32),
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

/// Every instruction once: its opcode, then its operands in the order the image encodes them.
macro_rules! instructions {
    ($callback:ident) => {
        $callback! {
            0 Int(dst: Reg, value: i64),
            1 Float(dst: Reg, value: f64),
            /// `dst`, index into the number pool.
            2 Number(dst: Reg, index: u32),
            3 Bool(dst: Reg, value: bool),
            /// `dst`, index into the string pool.
            4 Str(dst: Reg, index: u32),
            5 Unit(dst: Reg),
            /// Copies or transfers a slot without reading through a cell.
            6 Assign(dst: Reg, source: Operand),
            /// Ends one register's ownership at its CFG-proven last use.
            7 Release(reg: Reg),
            8 FnRef(dst: Reg, id: FnId),
            9 BuiltinRef(dst: Reg, id: BuiltinId),
            10 StructCtorRef(dst: Reg, id: StructId),
            11 VariantRef(dst: Reg, id: EnumId, variant: u32),
            12 ConstRef(dst: Reg, id: ConstId),
            /// Reads a binding, following a cell or a capture.
            13 Load(dst: Reg, source: Operand),
            /// Writes a binding, through a cell when the slot has one.
            14 Store(target: Place, source: Operand),
            15 AddInt(dst: Reg, left: Reg, right: Reg),
            16 SubInt(dst: Reg, left: Reg, right: Reg),
            17 MulInt(dst: Reg, left: Reg, right: Reg),
            18 DivInt(dst: Reg, left: Reg, right: Reg),
            19 RemInt(dst: Reg, left: Reg, right: Reg),
            20 AddIntImm(dst: Reg, source: Reg, value: i64),
            21 SubIntImm(dst: Reg, source: Reg, value: i64),
            22 MulIntImm(dst: Reg, source: Reg, value: i64),
            23 DivIntImm(dst: Reg, source: Reg, value: i64),
            24 RemIntImm(dst: Reg, source: Reg, value: i64),
            25 NegInt(dst: Reg, source: Reg),
            26 AddFloat(dst: Reg, left: Reg, right: Reg),
            27 SubFloat(dst: Reg, left: Reg, right: Reg),
            28 MulFloat(dst: Reg, left: Reg, right: Reg),
            29 DivFloat(dst: Reg, left: Reg, right: Reg),
            30 RemFloat(dst: Reg, left: Reg, right: Reg),
            31 NegFloat(dst: Reg, source: Reg),
            32 Numeric(dst: Reg, left: Reg, right: Reg, numeric: Numeric),
            33 NumericUnary(dst: Reg, source: Reg, numeric: Numeric),
            34 Not(dst: Reg, source: Reg),
            35 Eq(dst: Reg, left: Reg, right: Reg),
            36 Ne(dst: Reg, left: Reg, right: Reg),
            37 Lt(dst: Reg, left: Reg, right: Reg),
            38 Le(dst: Reg, left: Reg, right: Reg),
            39 Gt(dst: Reg, left: Reg, right: Reg),
            40 Ge(dst: Reg, left: Reg, right: Reg),
            41 Jump(target: u32),
            42 JumpIfFalse(reg: Reg, target: u32),
            43 JumpIfTrue(reg: Reg, target: u32),
            /// Branches when an exclusive integer range has reached its limit.
            44 JumpIfIntGe(left: Reg, right: Reg, target: u32),
            /// Increments a proven-exclusive integer range index and takes its loop's back-edge.
            45 IncrementInt(reg: Reg, target: u32),
            46 Return(reg: Reg),
            /// Scratch register, plan: structurally closes one reverse-lexical scope plan.
            47 Cleanup(scratch: Reg, plan: u32),
            /// `dst`, first register of the run, how many.
            48 List(dst: Reg, start: Reg, count: u32),
            49 Tuple(dst: Reg, start: Reg, count: u32),
            50 Set(dst: Reg),
            51 Deque(dst: Reg),
            /// Keys and values interleaved; the count is the number of pairs.
            52 MapLit(dst: Reg, start: Reg, pairs: u32, cleanup_displaced: bool),
            /// `dst`, body, index into the capture table.
            53 Closure(dst: Reg, body: BodyId, captures: u32),
            /// `dst`, source operand; a missing map key reads as `None`.
            54 ReadPath(dst: Reg, source: Operand),
            /// Target place, value: rewrites the binding through the path.
            55 WritePath(target: Place, source: Operand),
            /// Root, target path, tuple, source path: moves one tuple-assignment leaf, leaving a hole.
            56 TupleWrite(root: Root, path: u32, tuple: Reg, source_path: u32, class: OwnershipClass),
            /// Root, path: walks a place for its trap alone; it is taken once the call is ready to run,
            /// so nothing can run in between and read the hole.
            57 CheckPlace(root: Root, path: u32),
            58 Decompose(dst: Reg, source: Operand, declaration: u32),
            /// `dst`, callee, first argument register, count, writeback table index (`0` is empty).
            59 Call(dst: Reg, callee: Callee, start: Reg, count: u32, writebacks: u32),
            /// A default argument, compiled as its own body in the callee's module.
            60 CallDefault(dst: Reg, body: BodyId),
            /// `dst`, first part register, count: parts render in display form.
            61 Concat(dst: Reg, start: Reg, count: u32),
            /// `dst`, source, index into the format-spec table.
            62 Format(dst: Reg, source: Reg, spec: u32),
            /// `dst` is true when `src` is that variant.
            63 IsVariant(dst: Reg, source: Reg, id: EnumId, variant: u32),
            64 Some(dst: Reg, source: Operand),
            65 None(dst: Reg),
            /// The number of elements a `for` will visit.
            66 IterLen(dst: Reg, source: Reg),
            /// Steps the cursor past a map removal's tombstones ([ADR-0095]); emitted only for a map.
            67 IterAdvance(dst: Reg, source: Reg),
            /// The element at an index: a list item, or a `(key, value)` pair.
            68 IterElem(dst: Reg, source: Operand, index: Reg),
            69 Panic(reg: Reg),
            /// Ends a path its types prove never continues, after a diverging operand.
            70 Unreachable,
            /// Starts the thunk in `src` on a green task attached to the innermost open scope.
            71 Spawn(dst: Reg, source: Reg),
            /// Runs the thunk in `closure` as the one child of a fault domain and answers its `Result<T, Fault>`; a `Restart` in `policy` runs a faulted body again. Re-runs when it parks, so it has no resume point.
            72 Supervise(dst: Reg, closure: Reg, policy: Option<Reg>),
            73 ScopeEnter,
            /// Waits for every task of the innermost scope; re-runs when it parks, so it has no resume point.
            74 ScopeExit,
            /// A loop's one fuel checkpoint per iteration ([R-SCHEDULE]).
            75 BackEdge(target: u32),
        }
    };
}

pub(crate) use instructions;

macro_rules! define_op {
    ($($(#[$doc:meta])* $code:literal $name:ident $(($($field:ident: $ty:ty),*))?,)*) => {
        #[derive(Clone, Copy, PartialEq, Debug)]
        pub enum Op {
            $($(#[$doc])* $name $(($($ty),*))?,)*
        }

        const _: () = {
            let codes: &[u8] = &[$($code),*];
            let mut at = 0;
            while at < codes.len() {
                assert!(codes[at] as usize == at, "an opcode is its position in the table");
                at += 1;
            }
        };
    };
}

instructions!(define_op);

/// What an operand must hold for the instruction to read it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Need {
    Any,
    Int,
    Float,
    Bool,
    Number(NumKind),
    /// A value held in a heap block, not a scalar slot.
    Boxed,
}

/// What an instruction does to one register.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Access {
    /// Reads the whole value, which stays.
    Read(Need),
    /// Reads only the value's outer shape: its variant, its length or a cursor's next element.
    Inspect,
    /// Reads the value and moves it out, leaving the register empty.
    Take(Need),
    /// Reads the value and changes it in place.
    Update(Need),
    /// Ends the register's value, whether or not it holds one.
    Drop,
    /// Gives the register a new value.
    Write,
    /// Leaves the register holding nothing the code may read.
    Clobber,
}

impl Access {
    pub(crate) const fn reads(self) -> bool {
        matches!(
            self,
            Self::Read(_) | Self::Inspect | Self::Take(_) | Self::Update(_) | Self::Drop
        )
    }

    pub(crate) const fn changes(self) -> bool {
        matches!(
            self,
            Self::Take(_) | Self::Update(_) | Self::Drop | Self::Write | Self::Clobber
        )
    }

    pub(crate) const fn need(self) -> Need {
        match self {
            Self::Read(need) | Self::Take(need) | Self::Update(need) => need,
            Self::Inspect | Self::Drop | Self::Write | Self::Clobber => Need::Any,
        }
    }
}

/// The program tables an instruction's operands index.
#[derive(Clone, Copy)]
pub(crate) struct Tables<'program> {
    pub(crate) paths: &'program [Vec<Proj>],
    pub(crate) captures: &'program [Vec<CaptureSrc>],
    pub(crate) cleanups: &'program [CleanupPlan],
    pub(crate) writebacks: &'program [Vec<Writeback>],
    pub(crate) bound_calls: &'program [BoundCallDecl],
    pub(crate) dictionary_calls: &'program [DictionaryCallDecl],
}

/// Every register an instruction touches, in operand order; a register may appear more than once.
#[derive(Default, Debug)]
pub(crate) struct Effects {
    pub(crate) accesses: Vec<(Reg, Access)>,
    /// The register the written result borrows from.
    pub(crate) borrows: Option<Reg>,
}

impl Effects {
    /// The registers whose value the instruction reads, each once, in operand order.
    pub(crate) fn uses(&self) -> impl Iterator<Item = Reg> + '_ {
        self.registers(Access::reads)
    }

    /// The registers whose value the instruction may change, each once, in operand order.
    pub(crate) fn changes(&self) -> impl Iterator<Item = Reg> + '_ {
        self.registers(Access::changes)
    }

    /// Whether the instruction leaves `reg` holding nothing.
    pub(crate) fn empties(&self, reg: Reg) -> bool {
        self.accesses
            .iter()
            .rev()
            .find(|&&(touched, access)| touched == reg && access.changes())
            .is_some_and(|&(_, access)| {
                matches!(access, Access::Take(_) | Access::Drop | Access::Clobber)
            })
    }

    fn registers(&self, filter: fn(Access) -> bool) -> impl Iterator<Item = Reg> + '_ {
        self.accesses
            .iter()
            .enumerate()
            .filter(move |&(at, &(reg, access))| {
                filter(access)
                    && !self.accesses[..at]
                        .iter()
                        .any(|&(earlier, access)| earlier == reg && filter(access))
            })
            .map(|(_, &(reg, _))| reg)
    }

    fn add(&mut self, reg: Reg, access: Access) {
        self.accesses.push((reg, access));
    }

    fn root(&mut self, root: Root, access: Access) {
        if let Root::Local(reg) = root {
            self.add(reg, access);
        }
    }

    fn window(&mut self, start: Reg, count: u32, access: Access) {
        for reg in start..start + count {
            self.add(reg, access);
        }
    }

    fn selectors(&mut self, path: &[Proj]) {
        for proj in path {
            if let Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) = *proj {
                self.add(reg, Access::Read(Need::Any));
            }
        }
    }

    /// A whole value moves out; a part moves out of a value that stays, holed.
    fn operand(&mut self, tables: Tables<'_>, operand: Operand) {
        let path = &tables.paths[operand.place.path as usize];
        let access = match (operand.mode, path.is_empty()) {
            (Mode::Copy | Mode::Borrow, _) => Access::Read(Need::Any),
            (Mode::Move, true) => Access::Take(Need::Any),
            (Mode::Move, false) => Access::Update(Need::Any),
        };
        self.root(operand.place.root, access);
        self.selectors(path);
        if operand.mode == Mode::Borrow
            && let Root::Local(reg) = operand.place.root
        {
            self.borrows = Some(reg);
        }
    }
}

impl Op {
    /// The one definition of what the instruction does to registers, which every pass reads.
    #[expect(clippy::too_many_lines, reason = "one arm per bytecode instruction")]
    #[expect(
        clippy::unnested_or_patterns,
        reason = "an instruction family macro sits beside single instructions"
    )]
    pub(crate) fn effects(self, tables: Tables<'_>) -> Effects {
        use Access::{Clobber, Drop, Inspect, Read, Take, Update, Write};
        let mut effects = Effects::default();
        let any = Read(Need::Any);
        match self {
            constant!(dst) | Self::ConstRef(dst, _) | Self::CallDefault(dst, _) => {
                effects.add(dst, Write);
            }
            Self::Release(reg) => effects.add(reg, Drop),
            Self::Assign(dst, source)
            | Self::Some(dst, source)
            | Self::Load(dst, source)
            | Self::ReadPath(dst, source)
            | Self::Decompose(dst, source, _) => {
                effects.operand(tables, source);
                effects.add(dst, Write);
            }
            Self::Store(target, source) => {
                effects.operand(tables, source);
                effects.root(target.root, Write);
            }
            Self::WritePath(target, source) => {
                effects.root(target.root, Update(Need::Any));
                effects.selectors(&tables.paths[target.path as usize]);
                effects.operand(tables, source);
            }
            Self::TupleWrite(root, path, source, source_path, _) => {
                let path = &tables.paths[path as usize];
                if path.is_empty() {
                    effects.root(root, Write);
                } else {
                    effects.root(root, Update(Need::Any));
                }
                effects.selectors(path);
                effects.add(source, Update(Need::Any));
                effects.selectors(&tables.paths[source_path as usize]);
            }
            Self::CheckPlace(root, path) => {
                let path = &tables.paths[path as usize];
                if !path.is_empty() {
                    effects.root(root, any);
                    effects.selectors(path);
                }
            }
            Self::AddInt(dst, left, right)
            | Self::SubInt(dst, left, right)
            | Self::MulInt(dst, left, right)
            | Self::DivInt(dst, left, right)
            | Self::RemInt(dst, left, right) => {
                effects.add(left, Read(Need::Int));
                effects.add(right, Read(Need::Int));
                effects.add(dst, Write);
            }
            Self::AddFloat(dst, left, right)
            | Self::SubFloat(dst, left, right)
            | Self::MulFloat(dst, left, right)
            | Self::DivFloat(dst, left, right)
            | Self::RemFloat(dst, left, right) => {
                effects.add(left, Read(Need::Float));
                effects.add(right, Read(Need::Float));
                effects.add(dst, Write);
            }
            Self::Numeric(dst, left, right, numeric) => {
                let shift = matches!(numeric.op, NumOp::Shl | NumOp::Shr);
                effects.add(left, Read(Need::Number(numeric.kind)));
                effects.add(
                    right,
                    Read(if shift {
                        Need::Int
                    } else {
                        Need::Number(numeric.kind)
                    }),
                );
                effects.add(dst, Write);
            }
            Self::Eq(dst, left, right)
            | Self::Ne(dst, left, right)
            | Self::Lt(dst, left, right)
            | Self::Le(dst, left, right)
            | Self::Gt(dst, left, right)
            | Self::Ge(dst, left, right) => {
                effects.add(left, any);
                effects.add(right, any);
                effects.add(dst, Write);
            }
            Self::AddIntImm(dst, source, _)
            | Self::SubIntImm(dst, source, _)
            | Self::MulIntImm(dst, source, _)
            | Self::DivIntImm(dst, source, _)
            | Self::RemIntImm(dst, source, _)
            | Self::NegInt(dst, source) => {
                effects.add(source, Read(Need::Int));
                effects.add(dst, Write);
            }
            Self::NegFloat(dst, source) => {
                effects.add(source, Read(Need::Float));
                effects.add(dst, Write);
            }
            Self::NumericUnary(dst, source, numeric) => {
                effects.add(source, Read(Need::Number(numeric.kind)));
                effects.add(dst, Write);
            }
            Self::Not(dst, source) => {
                effects.add(source, Read(Need::Bool));
                effects.add(dst, Write);
            }
            Self::Format(dst, source, _) => {
                effects.add(source, any);
                effects.add(dst, Write);
            }
            Self::IterLen(dst, source) | Self::IsVariant(dst, source, _, _) => {
                effects.add(source, Inspect);
                effects.add(dst, Write);
            }
            Self::IterAdvance(cursor, source) => {
                effects.add(source, Inspect);
                effects.add(cursor, Update(Need::Int));
            }
            Self::IterElem(dst, source, cursor) => {
                let access = if source.mode == Mode::Move {
                    Update(Need::Any)
                } else {
                    any
                };
                effects.root(source.place.root, access);
                effects.add(cursor, Read(Need::Int));
                effects.add(dst, Write);
            }
            Self::Jump(_)
            | Self::BackEdge(_)
            | Self::ScopeEnter
            | Self::ScopeExit
            | Self::Unreachable => {}
            Self::JumpIfFalse(reg, _) | Self::JumpIfTrue(reg, _) => {
                effects.add(reg, Read(Need::Bool));
            }
            Self::JumpIfIntGe(left, right, _) => {
                effects.add(left, Read(Need::Int));
                effects.add(right, Read(Need::Int));
            }
            Self::IncrementInt(reg, _) => effects.add(reg, Update(Need::Int)),
            Self::Return(reg) | Self::Panic(reg) => effects.add(reg, any),
            Self::Cleanup(scratch, plan) => {
                for drop in &tables.cleanups[plan as usize].entries {
                    effects.add(drop.slot, Drop);
                }
                effects.add(scratch, Clobber);
            }
            Self::List(dst, start, count) | Self::Tuple(dst, start, count) => {
                effects.window(start, count, Take(Need::Any));
                effects.add(dst, Write);
            }
            Self::MapLit(dst, start, pairs, _) => {
                effects.window(start, pairs * 2, Take(Need::Any));
                effects.add(dst, Write);
            }
            Self::Concat(dst, start, count) => {
                effects.window(start, count, any);
                effects.add(dst, Write);
            }
            Self::Closure(dst, _, captures) => {
                for &source in &tables.captures[captures as usize] {
                    match source {
                        CaptureSrc::Shared(root) | CaptureSrc::Boxed(root) => {
                            effects.root(root, any);
                        }
                        CaptureSrc::Snapshot(operand) => effects.operand(tables, operand),
                    }
                }
                effects.add(dst, Write);
            }
            Self::Call(dst, callee, start, count, writebacks) => {
                let writebacks = &tables.writebacks[writebacks as usize];
                if let Callee::Value(reg) | Callee::Bound(reg, _) = callee {
                    effects.add(reg, any);
                }
                for param in 0..count {
                    if !writebacks.iter().any(|writeback| writeback.param == param) {
                        effects.add(start + param, Take(Need::Any));
                    }
                }
                for writeback in writebacks {
                    effects.root(writeback.source.place.root, Update(Need::Any));
                    effects.selectors(&tables.paths[writeback.source.place.path as usize]);
                }
                for writeback in writebacks {
                    effects.add(start + writeback.param, Clobber);
                }
                let window =
                    call_window(tables.bound_calls, tables.dictionary_calls, callee, count);
                effects.window(start + count, window - count, Clobber);
                effects.add(dst, Write);
            }
            Self::Spawn(dst, source) => {
                effects.add(source, Take(Need::Boxed));
                effects.add(dst, Write);
            }
            Self::Supervise(dst, closure, policy) => {
                effects.add(closure, Take(Need::Boxed));
                if let Some(policy) = policy {
                    effects.add(policy, Take(Need::Boxed));
                }
                effects.add(dst, Write);
            }
        }
        effects
    }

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

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum OwnershipClass {
    None,
    Counted,
    /// A linear value whose type holds no resource, such as a closure: released, never searched.
    Linear,
    /// A linear value whose type can hold a resource: its cleanup searches it for one to close.
    Resource,
}

impl OwnershipClass {
    pub(crate) const fn is_linear(self) -> bool {
        matches!(self, Self::Linear | Self::Resource)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Decomposition {
    pub nominal: StructId,
    pub fields: Vec<OwnershipClass>,
}

impl Decomposition {
    pub(crate) fn product(&self) -> OwnershipClass {
        self.fields
            .iter()
            .copied()
            .fold(OwnershipClass::Counted, OwnershipClass::max)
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
        self.ownership.is_linear() && self.mode != ParamMode::Read
    }
}

#[derive(Debug)]
pub struct DictionaryCallDecl {
    pub function: FnId,
    pub params: Vec<ParamDecl>,
}

/// One requirement call in generic code: the erased parameters every implementation takes, and
/// each conformance's call by its slot among its interface's conformances.
#[derive(Debug)]
pub struct BoundCallDecl {
    pub params: Vec<ParamDecl>,
    pub arms: Vec<u32>,
}

/// A bound call's arm also writes its conformance's dictionaries after the arguments.
pub(crate) fn call_window(
    bound_calls: &[BoundCallDecl],
    dictionary_calls: &[DictionaryCallDecl],
    callee: Callee,
    count: u32,
) -> u32 {
    match callee {
        Callee::Bound(_, index) => bound_calls[index as usize]
            .arms
            .iter()
            .map(|&arm| dictionary_calls[arm as usize].params.len() as u32)
            .fold(count, u32::max),
        _ => count,
    }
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
    /// Registers `0..persistent` are a session `main`'s local slots, which the next entry reads
    /// again after this one's liveness has ended them.
    pub persistent: u32,
    /// Registers proven to contain only immediate scalar values.
    pub scalar: Vec<bool>,
    /// The one scalar representation a register ever has; a temporary reused across types is `None`.
    pub scalar_types: Vec<Option<ScalarType>>,
    /// Exact scalar representation written by each instruction, when any.
    pub scalar_results: Vec<Option<ScalarType>>,
    /// Per instruction, whether it loads a field whose type is a struct, enum or tuple: a block.
    pub block_fields: Vec<bool>,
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
    /// Per register, the shadow that keeps its value to the block's end when it reaches a
    /// channel at its last use ([ADR-0209]); `Reg::MAX` for none, empty when no register has one.
    pub shadows: Vec<Reg>,
    /// The registers below `shadow_start` are the checker's slots; the shadows are the registers
    /// `shadow_start..shadow_end`.
    pub shadow_start: Reg,
    pub shadow_end: Reg,
    /// The cleanup plans whose every owner is a shadow: nothing to release while none is filled.
    pub shadow_cleanups: Vec<u32>,
    /// Whether a cleanup plan names a copyable owner kept to its block's end ([ADR-0209]).
    pub holds_copies: bool,
    /// Whether a binding's type holds a channel, so its plans may retire one.
    pub holds_channels: bool,
}

impl Body {
    pub(crate) fn param_count(&self) -> u32 {
        self.params.len() as u32
    }

    /// A shadow is an optional owner: it holds a copy only when the run-time test filled it.
    pub(crate) fn is_shadow(&self, reg: Reg) -> bool {
        (self.shadow_start..self.shadow_end).contains(&reg)
    }

    /// The shadow that keeps `reg`'s binding to its block's end, when it has one.
    pub(crate) fn shadow_of(&self, reg: Reg) -> Option<Reg> {
        shadow_in(&self.shadows, reg)
    }

    pub(crate) fn has_linear(&self) -> bool {
        self.params.iter().any(|param| param.ownership.is_linear())
            || self
                .captures
                .iter()
                .any(|capture| capture.ownership.is_linear())
            || self.result_ownership.iter().any(|class| class.is_linear())
    }
}

pub(crate) fn shadow_in(shadows: &[Reg], reg: Reg) -> Option<Reg> {
    shadows
        .get(reg as usize)
        .copied()
        .filter(|&shadow| shadow != Reg::MAX)
}

#[derive(Debug)]
pub struct Program {
    pub(crate) bodies: Vec<Body>,
    pub(crate) decompositions: Vec<Decomposition>,
    pub(crate) dictionary_calls: Vec<DictionaryCallDecl>,
    pub(crate) bound_calls: Vec<BoundCallDecl>,
    /// Each conformance's position among its interface's conformances, the index of its arm.
    pub(crate) conformance_slots: Vec<u32>,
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
    pub(crate) closure_bodies: std::collections::HashMap<(u32, ClosureId), BodyId>,
    pub(crate) checked_identity: Option<Arc<()>>,
    pub(crate) world: crate::interp::RunWorld,
    pub(crate) main: Option<crate::check::MainEntry>,
    /// What the entry needs, so a launch with no narrowing flags is made from the program alone.
    pub(crate) entry_effects: Vec<String>,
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
    /// No frame keeps a dead cell for reuse, which must not change what the program does.
    pub fn without_frame_reuse(&mut self) {
        for body in &mut self.bodies {
            body.reuse_capacity = 0;
        }
    }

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

    pub(crate) fn tables(&self) -> Tables<'_> {
        Tables {
            paths: &self.paths,
            captures: &self.captures,
            cleanups: &self.cleanups,
            writebacks: &self.writebacks,
            bound_calls: &self.bound_calls,
            dictionary_calls: &self.dictionary_calls,
        }
    }

    pub(crate) fn call_window(&self, callee: Callee, count: u32) -> u32 {
        call_window(&self.bound_calls, &self.dictionary_calls, callee, count)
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
            Callee::Bound(_, index) => self
                .bound_calls
                .get(index as usize)
                .map(|declaration| declaration.params.as_slice()),
            _ => None,
        }
    }

    /// Whether a call's parameter is `read`, so its argument may be borrowed.
    pub(super) fn reads_param(&self, callee: Callee, param: usize) -> bool {
        match callee {
            Callee::Builtin(id) => param == 0 && self.world.builtins[id.0 as usize].row.first_read,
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
        *self
            .closure_bodies
            .get(&(closure.module.0, closure.site))
            .expect("a closure value's site has a body")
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
            decompositions: Vec::new(),
            dictionary_calls: Vec::new(),
            bound_calls: Vec::new(),
            conformance_slots: Vec::new(),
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
            closure_bodies: std::collections::HashMap::new(),
            checked_identity: None,
            world: crate::interp::RunWorld::default(),
            main: None,
            entry_effects: Vec::new(),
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
