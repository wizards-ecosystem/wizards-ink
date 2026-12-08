#[macro_export]
macro_rules! operand {
    ($root:pat, $path:pat, $mode:pat) => {
        $crate::code::Operand {
            place: $crate::code::Place {
                root: $root,
                path: $path,
            },
            mode: $mode,
        }
    };
}

#[macro_export]
macro_rules! local_operand {
    ($reg:pat, $mode:pat) => {
        $crate::operand!($crate::code::Root::Local($reg), 0, $mode)
    };
    ($reg:pat, $path:pat, $mode:pat) => {
        $crate::operand!($crate::code::Root::Local($reg), $path, $mode)
    };
}

#[macro_export]
macro_rules! local_place {
    ($reg:pat) => {
        $crate::local_place!($reg, 0)
    };
    ($reg:pat, $path:pat) => {
        $crate::code::Place {
            root: $crate::code::Root::Local($reg),
            path: $path,
        }
    };
}

#[macro_export]
macro_rules! constant {
    ($dst:pat) => {
        $crate::code::Op::Int($dst, _)
            | $crate::code::Op::Float($dst, _)
            | $crate::code::Op::Number($dst, _)
            | $crate::code::Op::Bool($dst, _)
            | $crate::code::Op::Str($dst, _)
            | $crate::code::Op::Unit($dst)
            | $crate::code::Op::FnRef($dst, _)
            | $crate::code::Op::BuiltinRef($dst, _)
            | $crate::code::Op::StructCtorRef($dst, _)
            | $crate::code::Op::VariantRef($dst, _, _)
            | $crate::code::Op::Set($dst)
            | $crate::code::Op::Deque($dst)
            | $crate::code::Op::None($dst)
    };
}

#[macro_export]
macro_rules! unary {
    ($dst:pat, $src:pat) => {
        $crate::code::Op::NegInt($dst, $src)
            | $crate::code::Op::NegFloat($dst, $src)
            | $crate::code::Op::NumericUnary($dst, $src, _)
            | $crate::code::Op::Not($dst, $src)
            | $crate::code::Op::AddIntImm($dst, $src, _)
            | $crate::code::Op::SubIntImm($dst, $src, _)
            | $crate::code::Op::MulIntImm($dst, $src, _)
            | $crate::code::Op::DivIntImm($dst, $src, _)
            | $crate::code::Op::RemIntImm($dst, $src, _)
    };
}

#[macro_export]
macro_rules! binary {
    ($dst:pat, $left:pat, $right:pat) => {
        $crate::code::Op::AddInt($dst, $left, $right)
            | $crate::code::Op::SubInt($dst, $left, $right)
            | $crate::code::Op::MulInt($dst, $left, $right)
            | $crate::code::Op::DivInt($dst, $left, $right)
            | $crate::code::Op::RemInt($dst, $left, $right)
            | $crate::code::Op::AddFloat($dst, $left, $right)
            | $crate::code::Op::SubFloat($dst, $left, $right)
            | $crate::code::Op::MulFloat($dst, $left, $right)
            | $crate::code::Op::DivFloat($dst, $left, $right)
            | $crate::code::Op::RemFloat($dst, $left, $right)
            | $crate::code::Op::Numeric($dst, $left, $right, _)
            | $crate::code::Op::Eq($dst, $left, $right)
            | $crate::code::Op::Ne($dst, $left, $right)
            | $crate::code::Op::Lt($dst, $left, $right)
            | $crate::code::Op::Le($dst, $left, $right)
            | $crate::code::Op::Gt($dst, $left, $right)
            | $crate::code::Op::Ge($dst, $left, $right)
    };
}

mod failures;
mod program;
mod types;

pub use crate::run_world::BuiltinDeclaration;
pub use crate::{binary, constant, instructions, local_operand, local_place, operand, unary};
pub use failures::{
    FailureDeclaration, FailureMetadata, FailureProbe, FailureProbePhase, FailureSite,
    FailureSiteId, FailureSiteKind, can_raise_host_error, can_reach_resource_limit,
    cleanup_boundaries, is_panic_boundary,
};
#[cfg(not(target_family = "wasm"))]
pub use program::{BindingSite, ComponentSite};
pub use program::{
    Body, CaptureDecl, CaptureStorage, Decomposition, Number, Program, ScalarType, shadow_in,
};
pub use types::{Frame, Rep, Type, Typing};

use crate::ids::{BuiltinId, ConstId, EnumId, FnId, StructId};
use crate::numeric::{NumKind, NumOp};
use crate::span::Span;

/// A register: an index into the current frame's window.
pub type Reg = u32;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct BodyId(pub u32);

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

    pub const fn at(root: Root, path: u32, mode: Mode) -> Self {
        Self {
            place: Place { root, path },
            mode,
        }
    }

    pub const fn local(reg: Reg, mode: Mode) -> Self {
        Self::new(Root::Local(reg), mode)
    }

    pub fn has_empty_path(self) -> bool {
        self.place.path == 0
    }

    pub fn is_local_value(self) -> bool {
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
    pub const fn intact(slot: u32, holds_resource: bool) -> Self {
        Self {
            slot,
            moved: Vec::new(),
            holds_resource,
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

/// A scope plan is its own resume plan.
pub fn resume_plan(cleanups: &[CleanupPlan], plan: u32) -> u32 {
    match cleanups[plan as usize].kind {
        PlanKind::Scope => plan,
        PlanKind::PendingCall { resume } => resume,
    }
}

impl CleanupPlan {
    /// `Program.cleanups[0]`.
    pub const EMPTY_SCOPE: Self = Self {
        vacancies: Vec::new(),
        entries: Vec::new(),
        kind: PlanKind::Scope,
        retiring: None,
    };

    pub const fn scope(entries: Vec<CleanupDrop>) -> Self {
        Self {
            vacancies: Vec::new(),
            entries,
            kind: PlanKind::Scope,
            retiring: None,
        }
    }

    pub const fn pending_call(entries: Vec<CleanupDrop>, resume: u32) -> Self {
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

/// An operator on one fixed-width integer or raw float domain, or a bit operator on `Int`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Numeric {
    pub op: NumOp,
    pub kind: NumKind,
}

/// Every instruction once: its opcode, then its operands in the order the image encodes them.
#[macro_export]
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
pub enum Need {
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
pub enum Access {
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
    pub const fn reads(self) -> bool {
        matches!(
            self,
            Self::Read(_) | Self::Inspect | Self::Take(_) | Self::Update(_) | Self::Drop
        )
    }

    pub const fn changes(self) -> bool {
        matches!(
            self,
            Self::Take(_) | Self::Update(_) | Self::Drop | Self::Write | Self::Clobber
        )
    }

    pub const fn need(self) -> Need {
        match self {
            Self::Read(need) | Self::Take(need) | Self::Update(need) => need,
            Self::Inspect | Self::Drop | Self::Write | Self::Clobber => Need::Any,
        }
    }
}

/// The program tables an instruction's operands index.
#[derive(Clone, Copy, Debug)]
pub struct Tables<'program> {
    pub paths: &'program [Vec<Proj>],
    pub captures: &'program [Vec<CaptureSrc>],
    pub cleanups: &'program [CleanupPlan],
    pub writebacks: &'program [Vec<Writeback>],
    pub bound_calls: &'program [BoundCallDecl],
    pub dictionary_calls: &'program [DictionaryCallDecl],
}

/// Every register an instruction touches, in operand order; a register may appear more than once.
#[derive(Default, Debug)]
pub struct Effects {
    pub accesses: Vec<(Reg, Access)>,
    /// The register the written result borrows from.
    pub borrows: Option<Reg>,
}

impl Effects {
    /// The registers whose value the instruction reads, each once, in operand order.
    pub fn uses(&self) -> impl Iterator<Item = Reg> + '_ {
        self.registers(Access::reads)
    }

    /// The registers whose value the instruction may change, each once, in operand order.
    pub fn changes(&self) -> impl Iterator<Item = Reg> + '_ {
        self.registers(Access::changes)
    }

    /// Whether the instruction leaves `reg` holding nothing.
    pub fn empties(&self, reg: Reg) -> bool {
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

    /// What an instruction's abnormal-exit plan, and the plan a pending call resumes, do to
    /// registers if they run: end their owners and retiring argument and read their vacancies.
    pub fn of_plan(tables: Tables<'_>, plan: u32) -> Self {
        let mut effects = Self::default();
        for plan in [plan, resume_plan(tables.cleanups, plan)] {
            let plan = &tables.cleanups[plan as usize];
            for drop in &plan.entries {
                effects.add(drop.slot, Access::Drop);
            }
            if let Some(reg) = plan.retiring {
                effects.add(reg, Access::Drop);
            }
            for vacancy in &plan.vacancies {
                effects.root(vacancy.root, Access::Read(Need::Any));
                effects.selectors(&tables.paths[vacancy.path as usize]);
            }
        }
        effects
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
    /// The one definition of what the instruction does to registers, which every pass reads; its
    /// plan's are [`Effects::of_plan`].
    #[expect(clippy::too_many_lines, reason = "one arm per bytecode instruction")]
    #[expect(
        clippy::unnested_or_patterns,
        reason = "an instruction family macro sits beside single instructions"
    )]
    pub fn effects(self, tables: Tables<'_>) -> Effects {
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

    pub fn uses_operand_domain(self) -> bool {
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

    pub fn assigned_reg(self) -> Option<Reg> {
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
    /// A linear value whose type holds no resource: released, never searched.
    Linear,
    /// A linear value whose type can hold a resource: its cleanup searches it for one to close.
    Resource,
}

impl OwnershipClass {
    pub const fn is_linear(self) -> bool {
        matches!(self, Self::Linear | Self::Resource)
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
    pub fn owns_linear(self) -> bool {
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
pub fn call_window(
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

/// Where one capture of a closure comes from, and how it is held.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaptureSrc {
    Shared(Root),
    Boxed(Root),
    Snapshot(Operand),
}
