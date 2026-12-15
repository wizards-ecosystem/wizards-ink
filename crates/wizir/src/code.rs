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
pub use crate::{binary, constant, local_operand, local_place, operand, unary};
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
pub use types::{Binding, Frame, MAX_TYPE_DEPTH, Rep, Shape, Type, TypeId, Types, Typing};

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
    /// A payload of an enum value of that variant, which the engine checks it is.
    Payload(u32, u32),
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

// The instruction rows of `instructions.toml`, a row's place its opcode: `instructions!` and `Op::effects`.
include!("instructions.rs");

pub(crate) use instructions;

macro_rules! define_op {
    ($($(#[$doc:meta])* $code:literal $name:ident $(($($field:ident: $ty:ty),*))?,)*) => {
        #[derive(Clone, Copy, PartialEq, Debug)]
        pub enum Op {
            $($(#[$doc])* $name $(($($ty),*))?,)*
        }

        impl Op {
            /// The instruction's name in the table.
            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$name { .. } => stringify!($name),)*
                }
            }
        }
    };
}

instructions!(define_op);

/// Where an instruction's result type comes from: the rule its row's `result` names, over the
/// operands that rule reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ResultRule {
    Nothing,
    Fixed(Base),
    /// An entry of the number pool.
    Number(u32),
    /// The type the operand reads as a place.
    Operand(Operand),
    /// The type the operand reads as a value: a map key reads as an option.
    Path(Operand),
    Store(Place, Operand),
    Function(FnId),
    Builtin(BuiltinId),
    Constructor(StructId),
    Variant(EnumId, u32),
    List(Reg, u32),
    Tuple(Reg, u32),
    Map(Reg, u32),
    Closure(BodyId),
    /// A conformance's dictionary from its bounds' dictionaries in a run.
    Dictionary(u32, Reg, u32),
    /// The part of a tuple register at a path.
    Element(Reg, u32),
    /// The element a loop over the operand's collection visits.
    Item(Operand),
    Some(Operand),
    Task(Reg),
    Supervised(Reg),
    /// A tuple of the fields of the struct the operand holds.
    Fields(Operand, u32),
    Constant(ConstId),
    Body(BodyId),
    Call(Callee),
}

/// A result whose type no operand gives.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Base {
    Int,
    Float,
    Bool,
    Unit,
    Str,
    Number(NumKind),
    /// An empty set or deque, or `None`: of a type its annotation gives.
    Set,
    Deque,
    Option,
}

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
                effects.selectors(tables, vacancy.path);
            }
        }
        effects
    }

    fn window(&mut self, start: Reg, count: u32, access: Access) {
        for reg in start..start + count {
            self.add(reg, access);
        }
    }

    fn projections(&mut self, path: &[Proj]) {
        for &proj in path {
            match proj {
                Proj::Field(_) | Proj::Payload(..) => {}
                Proj::Index(reg) => self.add(reg, Access::Read(Need::Int)),
                Proj::Key(reg) | Proj::Slice(reg) => self.add(reg, Access::Read(Need::Any)),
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
        self.projections(path);
        if operand.mode == Mode::Borrow
            && let Root::Local(reg) = operand.place.root
        {
            self.borrows = Some(reg);
        }
    }

    fn selectors(&mut self, tables: Tables<'_>, path: u32) {
        self.projections(&tables.paths[path as usize]);
    }

    fn update_place(&mut self, tables: Tables<'_>, target: Place) {
        self.root(target.root, Access::Update(Need::Any));
        self.selectors(tables, target.path);
    }

    /// Writes the root itself, or a part of a value that stays.
    fn assign_place(&mut self, tables: Tables<'_>, root: Root, path: u32) {
        let access = if tables.paths[path as usize].is_empty() {
            Access::Write
        } else {
            Access::Update(Need::Any)
        };
        self.root(root, access);
        self.selectors(tables, path);
    }

    /// A place with no path has nothing to walk.
    fn check_place(&mut self, tables: Tables<'_>, root: Root, path: u32) {
        if !tables.paths[path as usize].is_empty() {
            self.root(root, Access::Read(Need::Any));
            self.selectors(tables, path);
        }
    }

    fn number(&mut self, _: Tables<'_>, reg: Reg, numeric: Numeric) {
        self.add(reg, Access::Read(Need::Number(numeric.kind)));
    }

    /// A shift's amount is an `Int` whatever the domain it shifts.
    fn number_or_shift(&mut self, tables: Tables<'_>, reg: Reg, numeric: Numeric) {
        if matches!(numeric.op, NumOp::Shl | NumOp::Shr) {
            self.add(reg, Access::Read(Need::Int));
        } else {
            self.number(tables, reg, numeric);
        }
    }

    /// An element moved out leaves its collection holed; only the root is touched.
    fn element(&mut self, _: Tables<'_>, source: Operand) {
        let access = if source.mode == Mode::Move {
            Access::Update(Need::Any)
        } else {
            Access::Read(Need::Any)
        };
        self.root(source.place.root, access);
    }

    fn cleanup(&mut self, tables: Tables<'_>, plan: u32) {
        for drop in &tables.cleanups[plan as usize].entries {
            self.add(drop.slot, Access::Drop);
        }
    }

    fn take_run(&mut self, _: Tables<'_>, start: Reg, count: u32) {
        self.window(start, count, Access::Take(Need::Any));
    }

    fn take_pairs(&mut self, _: Tables<'_>, start: Reg, pairs: u32) {
        self.window(start, pairs * 2, Access::Take(Need::Any));
    }

    fn read_run(&mut self, _: Tables<'_>, start: Reg, count: u32) {
        self.window(start, count, Access::Read(Need::Any));
    }

    fn captures(&mut self, tables: Tables<'_>, captures: u32) {
        for &source in &tables.captures[captures as usize] {
            match source {
                CaptureSrc::Shared(root) | CaptureSrc::Boxed(root) => {
                    self.root(root, Access::Read(Need::Any));
                }
                CaptureSrc::Snapshot(operand) => self.operand(tables, operand),
            }
        }
    }

    fn call(
        &mut self,
        tables: Tables<'_>,
        callee: Callee,
        start: Reg,
        count: u32,
        writebacks: u32,
    ) {
        let writebacks = &tables.writebacks[writebacks as usize];
        if let Callee::Value(reg) | Callee::Bound(reg, _) = callee {
            self.add(reg, Access::Read(Need::Any));
        }
        for param in 0..count {
            if !writebacks.iter().any(|writeback| writeback.param == param) {
                self.add(start + param, Access::Take(Need::Any));
            }
        }
        for writeback in writebacks {
            self.root(writeback.source.place.root, Access::Update(Need::Any));
            self.selectors(tables, writeback.source.place.path);
        }
        for writeback in writebacks {
            self.add(start + writeback.param, Access::Clobber);
        }
        let window = call_window(tables.bound_calls, tables.dictionary_calls, callee, count);
        self.window(start + count, window - count, Access::Clobber);
    }
}

impl Op {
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
            | Self::Dictionary(dst, _, _, _)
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

    pub const fn holds_resource(self) -> bool {
        matches!(self, Self::Resource)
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

/// One requirement call in generic code: the erased parameters every implementation takes, the
/// interface and the requirement's types over its type arguments then Self, and each conformance's
/// call by its slot among its interface's conformances.
#[derive(Debug)]
pub struct BoundCallDecl {
    pub params: Vec<ParamDecl>,
    pub interface: u32,
    pub types: Vec<TypeId>,
    pub result: TypeId,
    pub arms: Vec<u32>,
}

/// A conformance as dictionaries see it: its interface, its type parameters, the interface's type
/// arguments then the conforming type, and each bound's interface and arguments then its type, all
/// over its own parameters.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ConformanceDecl {
    pub interface: Option<u32>,
    pub generics: u32,
    pub args: Vec<TypeId>,
    pub witnesses: Vec<(u32, Vec<TypeId>)>,
}

/// Each conformance's arm: its position among the conformances of its interface.
pub fn conformance_slots(conformances: &[ConformanceDecl]) -> Vec<u32> {
    let mut next: std::collections::HashMap<Option<u32>, u32> = std::collections::HashMap::new();
    conformances
        .iter()
        .map(|conformance| {
            let slot = next.entry(conformance.interface).or_insert(0);
            *slot += 1;
            *slot - 1
        })
        .collect()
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
