pub mod aggregates;
pub mod cleanup;
pub mod continuation;
pub mod facts;
pub mod helpers;
pub mod hosted;
#[cfg(debug_assertions)]
mod invariants;
pub mod objects;
pub mod scheduler;
mod stack;
pub mod state;
pub mod tasks;
#[cfg(test)]
mod tests;

pub use objects::{NativeObject, NativePendingHandle, NativeSlot};
pub use state::NativeState;
pub use tasks::{NativeScalarTask, NativeTaskStatus};

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use wizir::code::{Body, BodyId, Callee, Mode, Op, Program, Reg, Root, ScalarType, Writeback};
use wizir::numeric::{FixedInt, FloatKind, IntKind, RawFloat};

use crate::execution::{CallDepth, CallableIdentity, ResourceLimit};
use crate::interp::builtins::Host;
use crate::interp::value::Value as GuestValue;
use crate::interp::{ConstantCache, Panic};

use tasks::ScalarClosurePlan;

const NO_TRANSITIONS: NativeTransitions = NativeTransitions {
    call_exits: 0,
    spawn_exits: 0,
    vm_fallbacks: 0,
    region_starts: 0,
    closure_starts: 0,
    exports: 0,
    yields: 0,
};

thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static TRANSITIONS: Cell<NativeTransitions> = const { Cell::new(NO_TRANSITIONS) };
}

pub const EXIT_VALUE: i32 = std::mem::offset_of!(NativeExit, value) as i32;
pub const EXIT_PC: i32 = std::mem::offset_of!(NativeExit, pc) as i32;
pub const EXIT_TRAP: i32 = std::mem::offset_of!(NativeExit, trap) as i32;
pub const EXIT_FUEL: i32 = std::mem::offset_of!(NativeExit, fuel) as i32;
pub const EXIT_STATUS: i32 = std::mem::offset_of!(NativeExit, status) as i32;
pub const EXIT_TAG: i32 = std::mem::offset_of!(NativeExit, tag) as i32;
pub const EXIT_TRAP_BODY: i32 = std::mem::offset_of!(NativeExit, trap_body) as i32;

pub const EXIT_TARGET: i32 = std::mem::offset_of!(NativeExit, target) as i32;
pub const EXIT_DST: i32 = std::mem::offset_of!(NativeExit, dst) as i32;
pub const EXIT_START: i32 = std::mem::offset_of!(NativeExit, start) as i32;
pub const EXIT_COUNT: i32 = std::mem::offset_of!(NativeExit, count) as i32;
pub const EXIT_RESULT: i32 = std::mem::offset_of!(NativeExit, result) as i32;

pub const SLOT_UNINIT: i64 = 0;
pub const SLOT_INT: i64 = 1;
pub const SLOT_FLOAT: i64 = 2;
pub const SLOT_BOOL: i64 = 3;
pub const SLOT_UNIT: i64 = 4;
pub const SLOT_OBJECT: i64 = 5;
pub const SLOT_BORROWED: i64 = 6;
pub const SLOT_INT_LIST_OBJECT: i64 = 7;
pub const SLOT_INT_LIST_BORROWED: i64 = 8;
pub const SLOT_SHARED_INT_LIST_OBJECT: i64 = 9;
pub const SLOT_SHARED_INT_LIST_BORROWED: i64 = 10;
pub const SLOT_INT_MAP_OBJECT: i64 = 11;
pub const SLOT_SHARED_INT_MAP_OBJECT: i64 = 12;
pub const SLOT_INT_MAP_BORROWED: i64 = 13;
pub const SLOT_SHARED_INT_MAP_BORROWED: i64 = 14;
/// A pointer to a block whose count the register holds, or one its owner keeps ([ADR-0216]).
pub const SLOT_BLOCK_OBJECT: i64 = 19;
pub const SLOT_BLOCK_BORROWED: i64 = 20;
pub const SLOT_KIND_MASK: i64 = 0xff;

const SLOT_KIND_BITS: u32 = 8;
const LOAN_REG_BITS: u32 = wizir::image::MAX_BODY_REGISTERS.trailing_zeros();
pub const BLOCK_LOAN_FRAME_SHIFT: u32 = SLOT_KIND_BITS + LOAN_REG_BITS;
const BLOCK_LOAN_ORIGIN: i64 = 1 << (BLOCK_LOAN_FRAME_SHIFT + u32::BITS);

const _: () = {
    assert!(wizir::image::MAX_BODY_REGISTERS.is_power_of_two());
    assert!(BLOCK_LOAN_FRAME_SHIFT + u32::BITS < i64::BITS - 1);
};

/// Standalone borrowed blocks carry their exact frame and register above the tag kind.
pub const fn block_loan_tag(frame: u32, reg: wizir::code::Reg) -> i64 {
    assert!(reg < wizir::image::MAX_BODY_REGISTERS);
    BLOCK_LOAN_ORIGIN
        | ((frame as i64) << BLOCK_LOAN_FRAME_SHIFT)
        | ((reg as i64) << SLOT_KIND_BITS)
        | SLOT_BLOCK_BORROWED
}

fn block_loan_origin(tag: i64) -> Option<(usize, wizir::code::Reg)> {
    if tag & SLOT_KIND_MASK != SLOT_BLOCK_BORROWED || tag & BLOCK_LOAN_ORIGIN == 0 {
        return None;
    }
    let frame = (tag >> BLOCK_LOAN_FRAME_SHIFT) as u32;
    let reg = ((tag >> SLOT_KIND_BITS) as u32) & (wizir::image::MAX_BODY_REGISTERS - 1);
    Some((frame as usize, reg))
}

/// Index into the native task’s table of frame-relative place loans.
pub const SLOT_PLACE_BORROWED: i64 = 33;
/// `SLOT_FIXED + IntKind as i64` for a narrow integer domain, `SLOT_RAW + FloatKind as i64` for a raw float.
pub const SLOT_FIXED: i64 = 21;
pub const SLOT_RAW: i64 = 31;
pub const SLOT_OPAQUE: i64 = 255;
pub const HELPER_SUCCESS: i32 = 0;
pub const HELPER_FALLBACK: i32 = 1;
/// The helper consumed its operands and failed; the state holds the panic it raised.
pub const HELPER_RAISED: i32 = 2;
/// A builtin has owners to close before its result or failure is delivered.
pub const HELPER_DELIVERY: i32 = 3;
/// The exit trap of a raised panic, which the state holds; beyond every `NativeTrapKind`.
pub const TRAP_RAISED: u32 = 255;
/// One register window per level; a deeper call enters its callee through the trampoline.
const NATIVE_MACHINE_DEPTH: u32 = 256;
/// One entry's share of a large stack; the thread's own low bound keeps a small stack safe.
const NATIVE_STACK_BUDGET: usize = 256 * 1024;

pub const OWNED_TAGS: [i64; 6] = [
    SLOT_OBJECT,
    SLOT_INT_LIST_OBJECT,
    SLOT_SHARED_INT_LIST_OBJECT,
    SLOT_INT_MAP_OBJECT,
    SLOT_SHARED_INT_MAP_OBJECT,
    SLOT_BLOCK_OBJECT,
];
/// The tags whose value a release only clears: nothing or a scalar.
pub const CLEARED_TAGS: [i64; 14] = [
    SLOT_UNINIT,
    SLOT_INT,
    SLOT_FLOAT,
    SLOT_BOOL,
    SLOT_UNIT,
    SLOT_FIXED + IntKind::I8 as i64,
    SLOT_FIXED + IntKind::I16 as i64,
    SLOT_FIXED + IntKind::I32 as i64,
    SLOT_FIXED + IntKind::U8 as i64,
    SLOT_FIXED + IntKind::U16 as i64,
    SLOT_FIXED + IntKind::U32 as i64,
    SLOT_FIXED + IntKind::U64 as i64,
    SLOT_RAW + FloatKind::F32 as i64,
    SLOT_RAW + FloatKind::F64 as i64,
];
pub const BORROWED_TAGS: [i64; 7] = [
    SLOT_BORROWED,
    SLOT_INT_LIST_BORROWED,
    SLOT_SHARED_INT_LIST_BORROWED,
    SLOT_INT_MAP_BORROWED,
    SLOT_SHARED_INT_MAP_BORROWED,
    SLOT_BLOCK_BORROWED,
    SLOT_PLACE_BORROWED,
];

pub const STATUS_FINISHED: u32 = 0;
pub const STATUS_YIELDED: u32 = 1;
pub const STATUS_INVALID_PC: u32 = 2;
pub const STATUS_VM_FALLBACK: u32 = 3;
pub const STATUS_CALL: u32 = 4;
pub const STATUS_SPAWN: u32 = 5;
/// A direct call's frame continues in its body's resumable entry at the exit pc.
pub const STATUS_HANDOFF: u32 = 6;
/// A loop region's list guard failed at the exit pc.
pub const STATUS_GUARD_FAILED: u32 = 7;
pub const STATUS_SYNTHETIC: u32 = 9;
pub const STATUS_VALUE_CALL: u32 = 10;
pub const STATUS_CLEANUP: u32 = 11;
pub const STATUS_SCHEDULE: u32 = 12;
pub const STATUS_RETIRE: u32 = 13;

#[derive(Clone, Copy, Debug)]
#[repr(u32)]
pub enum ScheduleOp {
    ScopeEnter,
    ScopeExit,
    Supervise,
    Builtin,
}

pub type NativeFn = unsafe extern "C" fn(*mut NativeState, *mut i64, *mut NativeExit);

/// Events raised while a synchronous import holds the scheduler.
#[derive(Debug, Default)]
pub struct BoundaryEvents {
    pub cancel_root: bool,
    pub exit: Option<crate::scheduler::Termination>,
}

/// The machine compiled code runs under: the builtins' host, the program it was compiled from,
/// that program's text literals, and the running task's call depth.
pub trait NativeHost: Host {
    fn program(&self) -> &Program;
    fn redact(&self, message: String) -> String;
    /// The literal at `index` of the program's string pool, made once and shared after.
    fn literal(&mut self, index: u32) -> GuestValue;
    fn constants(&mut self) -> &mut ConstantCache;
    fn depth(&mut self) -> &mut CallDepth;
    /// The scheduler selects a task before entering any of its compiled code.
    fn select_task(&mut self, _key: crate::execution::TaskKey, _cancelling: bool) {}

    /// An interrupt or an exit raised while a synchronous import held the
    /// scheduler. It must win over any later failure from the enclosing turn.
    fn take_boundary_events(&mut self) -> BoundaryEvents {
        BoundaryEvents::default()
    }

    /// Hosted execution leaves this boundary to its VM. Standalone calls
    /// use the checked launch's library and component dispatchers.
    fn foreign(
        &mut self,
        _kind: wizir::builtin::Builtin,
        _args: &[GuestValue],
        module: wizir::ids::ModuleId,
        span: wizir::span::Span,
    ) -> crate::interp::builtins::Outcome {
        Err(crate::interp::builtins::BuiltinFailure {
            panic: self.raise(module, span, "no foreign runtime is linked".into()),
            owned: Vec::new(),
        })
    }

    fn schedules_native_tasks(&self) -> bool {
        false
    }
}

/// Counted per OS thread since the last reset.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct NativeTransitions {
    /// Guest calls compiled code handed to the call trampoline.
    pub call_exits: u64,
    /// Spawns compiled code handed to the VM.
    pub spawn_exits: u64,
    /// Chunks that ended in a VM fallback.
    pub vm_fallbacks: u64,
    /// Native states started at a VM frame's region entry.
    pub region_starts: u64,
    /// Native states started for a child task's first chunk, before it has a VM frame.
    pub closure_starts: u64,
    /// Native continuations exported to VM frames.
    pub exports: u64,
    /// Chunks that ended by yielding to the scheduler.
    pub yields: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum NativeTrapKind {
    AddOverflow = 1,
    SubOverflow,
    MulOverflow,
    DivByZero,
    DivOverflow,
    RemByZero,
    NegOverflow,
    FloatAddOverflow,
    FloatSubOverflow,
    FloatMulOverflow,
    FloatDivOverflow,
    Unreachable,
}

impl NativeTrapKind {
    pub fn message(self) -> &'static str {
        match self {
            Self::AddOverflow => "Int overflow in `+`",
            Self::SubOverflow => "Int overflow in `-`",
            Self::MulOverflow => "Int overflow in `*`",
            Self::DivByZero => "division by zero",
            Self::DivOverflow => "Int overflow in `/`",
            Self::RemByZero => "modulo by zero",
            Self::NegOverflow => "Int overflow in negation",
            Self::FloatAddOverflow => "Float overflow in `+`",
            Self::FloatSubOverflow => "Float overflow in `-`",
            Self::FloatMulOverflow => "Float overflow in `*`",
            Self::FloatDivOverflow => "Float overflow in `/`",
            Self::Unreachable => crate::execution::INVALID_CONTROL_FLOW,
        }
    }

    fn from_raw(raw: u32) -> Option<Self> {
        Some(match raw {
            1 => Self::AddOverflow,
            2 => Self::SubOverflow,
            3 => Self::MulOverflow,
            4 => Self::DivByZero,
            5 => Self::DivOverflow,
            6 => Self::RemByZero,
            7 => Self::NegOverflow,
            8 => Self::FloatAddOverflow,
            9 => Self::FloatSubOverflow,
            10 => Self::FloatMulOverflow,
            11 => Self::FloatDivOverflow,
            12 => Self::Unreachable,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NativeTrap {
    pub body: BodyId,
    pub pc: u32,
    pub kind: NativeTrapKind,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum NativeValue {
    Int(i64),
    Float(f64),
    Fixed(FixedInt),
    Raw(RawFloat),
    Bool(bool),
    Unit,
}

impl NativeValue {
    pub fn of_guest(value: &GuestValue) -> Option<Self> {
        Some(match value {
            GuestValue::Int(value) => Self::Int(*value),
            GuestValue::Float(value) => Self::Float(*value),
            GuestValue::Fixed(value) if value.kind().bits() <= 64 => Self::Fixed(*value),
            GuestValue::Raw(value) => Self::Raw(*value),
            GuestValue::Bool(value) => Self::Bool(*value),
            GuestValue::Unit => Self::Unit,
            _ => return None,
        })
    }

    pub fn into_guest(self) -> GuestValue {
        match self {
            Self::Int(value) => GuestValue::Int(value),
            Self::Float(value) => GuestValue::Float(value),
            Self::Fixed(value) => GuestValue::Fixed(value),
            Self::Raw(value) => GuestValue::Raw(value),
            Self::Bool(value) => GuestValue::Bool(value),
            Self::Unit => GuestValue::Unit,
        }
    }

    pub fn kind(self) -> ScalarType {
        match self {
            Self::Int(_) => ScalarType::Int,
            Self::Float(_) => ScalarType::Float,
            Self::Fixed(value) => ScalarType::Fixed(value.kind()),
            Self::Raw(value) => ScalarType::Raw(value.kind()),
            Self::Bool(_) => ScalarType::Bool,
            Self::Unit => ScalarType::Unit,
        }
    }

    pub fn bits(self) -> i64 {
        match self {
            Self::Int(value) => value,
            Self::Float(value) => value.to_bits() as i64,
            Self::Fixed(value) => value.word(),
            Self::Raw(value) => value.bits() as i64,
            Self::Bool(value) => i64::from(value),
            Self::Unit => 0,
        }
    }
}

#[repr(C)]
#[derive(Default, Debug)]
pub struct NativeExit {
    value: i64,
    pc: u32,
    trap: u32,
    fuel: u32,
    status: u32,
    tag: u32,
    trap_body: u32,
    target: u32,
    dst: u32,
    start: u32,
    count: u32,
    result: Reg,
}

#[derive(Debug)]
pub enum NativeChunk {
    Returned(Reg),
    Trapped(NativeTrap),
    /// A panic or a builtin failed; the panic's stack holds only the frames outside compiled code.
    Raised(Box<Panic>),
    ResourceLimit(ResourceLimit),
    Yielded,
    VmFallback,
    /// The VM runs the failed guard's loop region for the rest of the activation.
    GuardFailed,
    Cleanup {
        dst: Reg,
        plan: u32,
    },
    Schedule(NativeSchedule),
    Retire,
    MapLiteral {
        dst: Reg,
        start: Reg,
        pairs: u32,
    },
    CallDelivery {
        dst: Reg,
    },
    Spawn {
        dst: Reg,
        src: Reg,
    },
}

#[derive(Clone, Copy, Debug)]
pub enum NativeSchedule {
    ScopeEnter,
    ScopeExit,
    Join {
        dst: Reg,
        handle: Reg,
    },
    Supervise {
        dst: Reg,
        closure: Reg,
        policy: Option<Reg>,
    },
    Channel {
        op: crate::scheduler::channels::Operation,
        dst: Reg,
        start: Reg,
    },
    HostWait(crate::interp::builtins::WaitKind),
}

impl NativeSchedule {
    pub fn builtin(
        kind: wizir::builtin::Builtin,
        dst: Reg,
        start: Reg,
        count: u32,
    ) -> Option<Self> {
        use crate::scheduler::channels::Operation;
        use wizir::builtin::Builtin;
        let op = match (kind, count) {
            (Builtin::TaskJoin, 1) => return Some(Self::Join { dst, handle: start }),
            (Builtin::ChanNew, 1) => Operation::Open,
            (Builtin::ChanSend, 2) => Operation::Send,
            (Builtin::ChanReceive, 1) => Operation::Receive,
            (Builtin::ChanClose, 1) => Operation::Close,
            _ => {
                return Some(Self::HostWait(crate::interp::builtins::wait_kind(kind)?));
            }
        };
        Some(Self::Channel { op, dst, start })
    }
}

/// What the lowering decided about one body, beside its code.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BodyFacts {
    pub result: Option<ScalarType>,
    pub complete: bool,
    pub closure_complete: bool,
    pub captures: Vec<ScalarType>,
    pub capture_preloads: Vec<(Reg, usize)>,
    pub entries: Vec<bool>,
    pub guard_regions: Vec<Option<u32>>,
}

#[derive(Debug)]
struct CompiledBody {
    entry: NativeFn,
    registers: u32,
    reuse_capacity: usize,
    facts: BodyFacts,
    writebacks: HashMap<u32, Vec<LocalWriteback>>,
}

#[derive(Debug)]
pub struct LocalWriteback {
    pub param: Reg,
    pub root: Root,
    fields: Option<Vec<u32>>,
    path: u32,
    span: wizir::span::Span,
    return_plan: u32,
    cell: bool,
    mode: Mode,
}

impl LocalWriteback {
    pub fn register(&self) -> Option<Reg> {
        match self.root {
            Root::Local(reg) => Some(reg),
            Root::Capture(_) => None,
        }
    }

    pub fn whole_register(&self) -> Option<Reg> {
        if self.cell || !self.fields.as_ref().is_some_and(Vec::is_empty) {
            return None;
        }
        self.register()
    }

    pub fn selectors<'program>(
        &self,
        program: &'program Program,
    ) -> impl Iterator<Item = Reg> + 'program {
        program.paths[self.path as usize]
            .iter()
            .filter_map(|projection| match *projection {
                wizir::code::Proj::Field(_) => None,
                wizir::code::Proj::Index(reg)
                | wizir::code::Proj::Key(reg)
                | wizir::code::Proj::Slice(reg) => Some(reg),
            })
    }

    fn fields(&self) -> &[u32] {
        self.fields.as_deref().expect("a static writeback path")
    }

    fn steps(&self) -> Vec<crate::interp::value::PlaceStep> {
        self.fields()
            .iter()
            .copied()
            .map(crate::interp::value::PlaceStep::Field)
            .collect()
    }
}

pub fn local_call_writebacks(
    program: &Program,
    body: &Body,
    op: Op,
) -> Option<Vec<LocalWriteback>> {
    let Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), start, count, id) = op else {
        return None;
    };
    program.callee_body(callee)?;
    let window = start..start.checked_add(count)?;
    let mut locals: Vec<LocalWriteback> = Vec::new();
    for entry in &program.writebacks[id as usize] {
        let local = local_writeback(program, body, &window, entry)?;
        if locals.iter().any(|earlier| {
            if earlier.root != local.root {
                return false;
            }
            let earlier = &program.paths[earlier.path as usize];
            let current = &program.paths[local.path as usize];
            earlier.starts_with(current) || current.starts_with(earlier)
        }) {
            return None;
        }
        locals.push(local);
    }
    Some(locals)
}

pub fn builtin_writeback(program: &Program, op: Op) -> Option<Writeback> {
    let Op::Call(_, Callee::Builtin(id), start, count @ 1.., writebacks) = op else {
        return None;
    };
    let kind = program.world.builtins.get(id.0 as usize)?.row.kind;
    if !crate::interp::builtins::runs_on_host(kind)
        && crate::interp::builtins::wait_kind(kind).is_none()
    {
        return None;
    }
    let [entry] = program.writebacks.get(writebacks as usize)?.as_slice() else {
        return None;
    };
    let window = start..start.checked_add(count)?;
    let local_in_window =
        matches!(entry.source.place.root, Root::Local(reg) if window.contains(&reg));
    (entry.param == 0
        && (!entry.ownership.is_linear() || entry.source.mode == Mode::Move)
        && matches!(entry.source.mode, Mode::Copy | Mode::Move)
        && !local_in_window)
        .then_some(*entry)
}

fn local_writeback(
    program: &Program,
    body: &Body,
    window: &std::ops::Range<Reg>,
    entry: &Writeback,
) -> Option<LocalWriteback> {
    let root = entry.source.place.root;
    let cell = match root {
        Root::Local(reg) if !window.contains(&reg) => body.cells.contains(&reg),
        Root::Capture(index)
            if body.captures.get(index as usize).is_some_and(|capture| {
                capture.storage == wizir::code::CaptureStorage::Cell
                    && !capture.ownership.is_linear()
            }) =>
        {
            true
        }
        _ => return None,
    };
    if entry.param >= window.end - window.start
        || (entry.ownership.is_linear()
            && (!matches!(root, Root::Local(_)) || entry.source.mode != Mode::Move))
        || !matches!(entry.source.mode, Mode::Copy | Mode::Move)
    {
        return None;
    }
    let path = entry.source.place.path;
    let fields = program
        .paths
        .get(path as usize)?
        .iter()
        .map(|part| match *part {
            wizir::code::Proj::Field(field) => Some(field),
            _ => None,
        })
        .collect::<Option<Vec<_>>>();
    let local = LocalWriteback {
        param: entry.param,
        root,
        fields,
        path,
        span: entry.span,
        return_plan: entry.return_plan,
        cell,
        mode: entry.source.mode,
    };
    local
        .selectors(program)
        .all(|reg| !window.contains(&reg) && !body.cells.contains(&reg))
        .then_some(local)
}

#[derive(Debug)]
pub struct CompiledParts {
    pub bodies: Vec<Option<BodyFacts>>,
    pub hot_loop_complete: Vec<bool>,
    pub direct_bodies: Vec<bool>,
    pub closure_plans: Rc<HashMap<(u32, u32), Rc<ScalarClosurePlan>>>,
    pub machine_stride: usize,
    /// The guard, the helper headroom and the largest direct frame emitted.
    pub stack_reserve: usize,
}

pub struct CompiledProgram {
    bodies: Vec<Option<CompiledBody>>,
    identities: Vec<CallableIdentity>,
    spans: Vec<Vec<wizir::span::Span>>,
    hot_loop_complete: Vec<bool>,
    direct_bodies: Vec<bool>,
    closure_plans: Rc<HashMap<(u32, u32), Rc<ScalarClosurePlan>>>,
    /// `machine_stride` slots per nesting level, allocated at the first entry.
    machine_windows: RefCell<Vec<i64>>,
    machine_stride: usize,
    stack_reserve: usize,
    /// A finished closure task's state, kept for the body's next task.
    closure_states: RefCell<Vec<Option<NativeState>>>,
    program_identity: Arc<()>,
    /// Owns the executable memory every entry points into; declared last, so dropped last.
    _code: Box<dyn Any>,
}

impl CompiledProgram {
    /// The program's compiled bodies, refused unless `entries` gives each body with facts an
    /// entry and no other body one.
    ///
    /// # Safety
    ///
    /// Every entry is finalized code with the exact `NativeFn` ABI, compiled from `program` with
    /// these facts, which stays executable until `code` is dropped and is freed by that drop.
    pub unsafe fn new(
        program: &Program,
        parts: CompiledParts,
        entries: Vec<Option<NativeFn>>,
        code: Box<dyn Any>,
    ) -> Result<Self, String> {
        let CompiledParts {
            bodies,
            hot_loop_complete,
            direct_bodies,
            closure_plans,
            machine_stride,
            stack_reserve,
        } = parts;
        if bodies.len() != program.bodies.len() || entries.len() != program.bodies.len() {
            return Err(format!(
                "{} bodies have {} facts and {} entries",
                program.bodies.len(),
                bodies.len(),
                entries.len()
            ));
        }
        let bodies = bodies
            .into_iter()
            .zip(entries)
            .zip(&program.bodies)
            .enumerate()
            .map(|(index, ((facts, entry), body))| match (facts, entry) {
                (Some(facts), Some(entry)) => Ok(Some(CompiledBody {
                    entry,
                    registers: body.registers,
                    reuse_capacity: reusable_frame_capacity(program, body, &direct_bodies),
                    facts,
                    writebacks: body
                        .code
                        .iter()
                        .copied()
                        .enumerate()
                        .filter_map(|(pc, op)| {
                            let Op::Call(_, _, _, _, 1..) = op else {
                                return None;
                            };
                            local_call_writebacks(program, body, op)
                                .map(|locals| (pc as u32, locals))
                        })
                        .collect(),
                })),
                (None, None) => Ok(None),
                _ => Err(format!(
                    "body {index} has facts without an entry or an entry without facts"
                )),
            })
            .collect::<Result<_, String>>()?;
        Ok(Self {
            bodies,
            identities: program
                .bodies
                .iter()
                .map(|body| CallableIdentity {
                    module: body.module,
                    span: body.span,
                    name: body.name.clone(),
                })
                .collect(),
            spans: program
                .bodies
                .iter()
                .map(|body| body.spans.clone())
                .collect(),
            hot_loop_complete,
            direct_bodies,
            closure_plans,
            machine_windows: RefCell::new(Vec::new()),
            machine_stride,
            stack_reserve,
            closure_states: RefCell::new(program.bodies.iter().map(|_| None).collect()),
            program_identity: Arc::clone(&program.identity),
            _code: code,
        })
    }

    /// The entries and facts this program was built from: what an executable's entry table carries.
    pub fn table(&self) -> (Vec<Option<NativeFn>>, CompiledParts) {
        let entries = self
            .bodies
            .iter()
            .map(|body| body.as_ref().map(|body| body.entry))
            .collect();
        let parts = CompiledParts {
            bodies: self
                .bodies
                .iter()
                .map(|body| body.as_ref().map(|body| body.facts.clone()))
                .collect(),
            hot_loop_complete: self.hot_loop_complete.clone(),
            direct_bodies: self.direct_bodies.clone(),
            closure_plans: Rc::clone(&self.closure_plans),
            machine_stride: self.machine_stride,
            stack_reserve: self.stack_reserve,
        };
        (entries, parts)
    }

    pub fn belongs_to(&self, program: &Program) -> bool {
        Arc::ptr_eq(&self.program_identity, &program.identity)
    }

    pub fn supports(&self, body: BodyId) -> bool {
        self.bodies
            .get(body.0 as usize)
            .and_then(Option::as_ref)
            .is_some_and(|body| body.facts.complete)
    }

    /// Whether every loop of `body` compiled without a generic VM operation.
    pub fn hot_loop_complete(&self, body: BodyId) -> bool {
        self.hot_loop_complete
            .get(body.0 as usize)
            .copied()
            .unwrap_or(false)
    }

    /// Whether `body` has a complete direct native entry.
    pub fn is_direct(&self, body: BodyId) -> bool {
        self.direct_bodies
            .get(body.0 as usize)
            .copied()
            .unwrap_or(false)
    }

    pub fn supports_closure(&self, body: BodyId, captures: &[NativeValue]) -> bool {
        self.bodies
            .get(body.0 as usize)
            .and_then(Option::as_ref)
            .is_some_and(|compiled| {
                (compiled.facts.closure_complete || compiled.facts.complete)
                    && compiled.facts.captures.len() == captures.len()
                    && compiled
                        .facts
                        .captures
                        .iter()
                        .copied()
                        .zip(captures.iter().copied().map(NativeValue::kind))
                        .all(|(expected, actual)| expected == actual)
            })
    }

    pub fn start_closure(
        &self,
        body: BodyId,
        captures: &[NativeValue],
    ) -> Result<NativeState, String> {
        if !self.supports_closure(body, captures) {
            return Err(format!("body {} has no native closure lowering", body.0));
        }
        count_transition(|count| count.closure_starts += 1);
        let kept = self
            .closure_states
            .borrow_mut()
            .get_mut(body.0 as usize)
            .and_then(Option::take);
        let mut state = match kept {
            Some(mut state) => {
                state.restart();
                state
            }
            None => self.start_closure_state(body)?,
        };
        let preloads = &self.compiled(body)?.facts.capture_preloads;
        for &(dst, capture) in preloads {
            state.write(dst, captures[capture]);
        }
        state.pc = preloads.len() as u32;
        Ok(state)
    }

    /// The retention of a finished state, only when nothing it holds can outlive the task.
    pub fn keep_closure_state(&self, state: NativeState) {
        let tasks_idle = state
            .task_arena
            .as_ref()
            .is_none_or(|arena| Rc::strong_count(arena) == 1);
        if state.owns_nothing() && state.started.is_empty() && tasks_idle {
            let body = state.root_body.0 as usize;
            if let Some(kept) = self.closure_states.borrow_mut().get_mut(body) {
                *kept = Some(state);
            }
        }
    }

    pub fn supports_region(&self, body: BodyId, pc: usize) -> bool {
        self.bodies
            .get(body.0 as usize)
            .and_then(Option::as_ref)
            .and_then(|body| body.facts.entries.get(pc))
            .copied()
            .unwrap_or(false)
    }

    pub fn guarded_region(&self, body: BodyId, pc: usize) -> Option<u32> {
        self.bodies
            .get(body.0 as usize)
            .and_then(Option::as_ref)
            .and_then(|body| body.facts.guard_regions.get(pc).copied())
            .flatten()
    }

    pub fn start_region(&self, body: BodyId) -> Result<NativeState, String> {
        let compiled = self.compiled(body)?;
        count_transition(|count| count.region_starts += 1);
        Ok(self.fresh_state(body, compiled.registers))
    }

    fn compiled(&self, body: BodyId) -> Result<&CompiledBody, String> {
        self.bodies
            .get(body.0 as usize)
            .and_then(Option::as_ref)
            .ok_or_else(|| format!("body {} has no native lowering", body.0))
    }

    fn start_closure_state(&self, body: BodyId) -> Result<NativeState, String> {
        let compiled = self.compiled(body)?;
        if !compiled.facts.closure_complete && !compiled.facts.complete {
            return Err(format!("body {} has no native closure lowering", body.0));
        }
        Ok(self.fresh_state(body, compiled.registers))
    }

    fn fresh_state(&self, body: BodyId, registers: u32) -> NativeState {
        NativeState::new(body, registers, Rc::clone(&self.closure_plans))
    }
}

fn reusable_frame_capacity(program: &Program, body: &Body, direct_bodies: &[bool]) -> usize {
    // Direct machine calls run without a frame pool of their own.
    if body.typing.scalar.iter().all(|scalar| *scalar)
        || body.code.iter().any(|op| {
            let Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, 0) = *op else {
                return false;
            };
            program.callee_body(callee).is_some_and(|target| {
                direct_bodies
                    .get(target.0 as usize)
                    .copied()
                    .unwrap_or(true)
            })
        })
    {
        return 0;
    }
    body.reuse_capacity as usize
}

impl fmt::Debug for CompiledProgram {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CompiledProgram")
            .finish_non_exhaustive()
    }
}

/// A scalar's slot tag in native state, and the value a slot of that tag holds.
pub trait SlotTag: Sized {
    fn tag(self) -> i64;
    fn from_tag(tag: i64) -> Option<Self>;
    fn decode(self, value: i64) -> NativeValue;
}

impl SlotTag for ScalarType {
    fn tag(self) -> i64 {
        match self {
            Self::Int => SLOT_INT,
            Self::Float => SLOT_FLOAT,
            Self::Fixed(kind) => SLOT_FIXED + kind as i64,
            Self::Raw(kind) => SLOT_RAW + kind as i64,
            Self::Bool => SLOT_BOOL,
            Self::Unit => SLOT_UNIT,
        }
    }

    fn from_tag(tag: i64) -> Option<Self> {
        Some(match tag {
            SLOT_INT => Self::Int,
            SLOT_FLOAT => Self::Float,
            SLOT_BOOL => Self::Bool,
            SLOT_UNIT => Self::Unit,
            _ => {
                if let Some(kind) = IntKind::ALL.into_iter().find(|kind| {
                    kind.bits() <= 64 && *kind != IntKind::I64 && tag == SLOT_FIXED + *kind as i64
                }) {
                    Self::Fixed(kind)
                } else if tag == SLOT_RAW {
                    Self::Raw(FloatKind::F32)
                } else if tag == SLOT_RAW + 1 {
                    Self::Raw(FloatKind::F64)
                } else {
                    return None;
                }
            }
        })
    }

    fn decode(self, value: i64) -> NativeValue {
        match self {
            Self::Int => NativeValue::Int(value),
            Self::Float => NativeValue::Float(f64::from_bits(value as u64)),
            Self::Fixed(kind) => NativeValue::Fixed(FixedInt::from_word(kind, value)),
            Self::Raw(kind) => NativeValue::Raw(RawFloat::from_bits(kind, value as u64)),
            Self::Bool => NativeValue::Bool(value != 0),
            Self::Unit => NativeValue::Unit,
        }
    }
}

/// The transitions counted on the calling OS thread since the last reset.
pub fn transitions() -> NativeTransitions {
    TRANSITIONS.get()
}

/// A fresh transition count on the calling OS thread.
pub fn reset_transitions() {
    TRANSITIONS.set(NO_TRANSITIONS);
}

fn count_transition(update: impl FnOnce(&mut NativeTransitions)) {
    let mut transitions = TRANSITIONS.get();
    update(&mut transitions);
    TRANSITIONS.set(transitions);
}

/// The lowest stack pointer for a direct call; `usize::MAX` with no known low bound, which forbids them.
fn direct_stack_floor(here: usize, low: Option<usize>, reserve: usize) -> usize {
    low.map_or(usize::MAX, |low| {
        here.saturating_sub(NATIVE_STACK_BUDGET)
            .max(low.saturating_add(reserve))
    })
}
