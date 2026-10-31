//! The machine: one dispatch loop over an explicit frame stack.
//!
//! Guest frames are data, not Rust stack frames: a call pushes a window onto
//! one contiguous register stack and keeps looping. That is what makes a
//! context switch nothing but returning to the loop, which is how green threads
//! will work without any assembly ([docs/design/concurrency.md]).

mod calls;
mod channels;
mod frames;
#[cfg(not(target_family = "wasm"))]
mod native;
mod places;
mod scheduler;
mod tasks;
mod unwind;

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::fmt;
use std::rc::Rc;

use crate::ast::BinOp;
use crate::check::types::{ConstId, FnId, ModuleId};
use crate::check::{Checked, world};
use crate::execution::{CallDepth, CallOwnership, ExecutionProfile, FailureCause, FailureSite};
use crate::interp::builtins::Host;
use crate::interp::heap::{self, FrameContext, TaskContext};
use crate::interp::value::{
    Capture, ChanState, Heap, MapKey, TaskKey, TaskResult, Value, WzList, WzMap, WzSet,
    checked_float, cleanup_plan, compare_values, drain_deferred, float_binary, format_value,
    iter_advance, iter_element, iter_len, render_display, take_iter_element, values_equal,
};
use crate::interp::{CallAdmission, Panic, StackEntry};
use crate::runtime::RuntimeDriver;
use crate::span::Span;
use crate::vm::code::*;
use crate::vm::code::{Mode as OperandMode, Operand, Place};

/// Reductions a green thread runs before the scheduler takes its turn back.
/// Counted at call entries and loop back-edges, BEAM-style: straight-line code
/// between them is finite, so latency is bounded without a per-opcode cost
/// ([docs/design/concurrency.md]).
const FUEL: u32 = 4000;
const DEFERRED_DROP_BUDGET: usize = 256;

/// The result count below which a scope does not look for settled results.
const SETTLE_FLOOR: usize = 16;

type Trap<T> = Result<T, Box<Panic>>;

/// Where an instruction is, for the panic it might raise.
#[derive(Clone, Copy)]
struct Site {
    module: ModuleId,
    span: Span,
}

#[derive(Clone, Copy)]
struct DeliveryTarget {
    frame: usize,
    base: usize,
    dst: Reg,
    site: Site,
}

/// One `Op::Call`'s operands, together: where the result goes, what is being
/// called, which registers hold the arguments, and how many of them are
/// written back.
///
/// They travel as a group because they are one instruction's payload. Passed
/// one by one they pushed `call` past the argument count clippy warns at, and
/// the warning was answered with an `#[allow]`: the lint was right, and the
/// argument window was an unnamed `(Reg, u32)` besides.
#[derive(Clone, Copy)]
struct Invocation {
    dst: Reg,
    callee: Callee,
    /// The first argument register, and how many follow it.
    start: Reg,
    count: u32,
    writebacks: u32,
    /// Whether a named callee runs its Copy body.
    copy: bool,
}

/// Where a frame's result goes when it returns.
#[derive(Clone, Copy)]
struct Ret {
    dst: Reg,
    caller_base: usize,
    writebacks: u32,
    /// Whether this frame appears in a reported stack trace.
    named: bool,
    cache_const: Option<ConstId>,
}

enum Slot {
    Uninit,
    Int(i64),
    Float(f64),
    Bool(bool),
    Unit,
    Direct(Value),
    #[cfg(not(target_family = "wasm"))]
    Native(crate::native::NativeObject),
    Cell(Heap<RefCell<Value>>),
    Borrowed(usize),
    BorrowedPlace {
        owner: usize,
        path: Vec<crate::interp::value::ValueProjection>,
    },
}

impl Slot {
    fn from_value(value: Value) -> Self {
        match value {
            Value::Int(value) => Self::Int(value),
            Value::Float(value) => Self::Float(value),
            Value::Bool(value) => Self::Bool(value),
            Value::Unit => Self::Unit,
            value => Self::Direct(value),
        }
    }
}

/// The logical locals left by one completed REPL entry.
///
/// Cells belong to one execution of `main`: only non-escaping closures share
/// them, so none can survive the entry that borrowed them. Keeping values here
/// makes local binding updates transactional and lets the newly checked body
/// choose its current cell layout. Identity values retain their identity.
#[derive(Default)]
pub(crate) struct MainState {
    slots: Vec<Option<Value>>,
}

struct Frame {
    heap: FrameContext,
    ownership: CallOwnership,
    body: BodyId,
    observed_anchor: Option<super::coverage::CodeAnchor>,
    observed_call: Option<super::coverage::CodeAnchor>,
    cleanup_observation: Option<u64>,
    base: usize,
    pc: usize,
    /// Where the caller wants this frame's value, in the caller's window.
    dst: Reg,
    /// The caller's window base, so a return writes to the right place.
    caller_base: usize,
    captures: Vec<Capture>,
    cells: HashSet<u32>,
    /// Parameters to copy out, and where they go in the caller.
    writebacks: u32,
    /// Whether this frame put an entry on the reported call stack.
    named: bool,
    cache_const: Option<ConstId>,
    /// How many logical locals a resumed REPL `main` preserves on return.
    persistent_slots: Option<usize>,
    cleanup: Option<Cleanup>,
    deferred: Option<Box<Panic>>,
    /// Raw parameter window owned until the first instruction begins.
    entry_params: Option<usize>,
    /// The abnormal-exit plan this frame runs now ([ADR-0147]).
    plan: u32,
    /// Argument owners the current call has taken so far, oldest first.
    taken: Vec<Reg>,
    call_site: Site,
    #[cfg(not(target_family = "wasm"))]
    native: Option<crate::native::NativeState>,
    #[cfg(not(target_family = "wasm"))]
    native_resident: bool,
    #[cfg(not(target_family = "wasm"))]
    native_suppressed_pc: Option<usize>,
    /// The loop regions whose list guards failed in this activation, which
    /// the VM runs from then on.
    #[cfg(not(target_family = "wasm"))]
    native_refused: Vec<u32>,
    /// A chunk the scheduler ran before the frame existed, which the frame's
    /// next step takes as its result.
    #[cfg(not(target_family = "wasm"))]
    native_chunk: Option<(crate::native::NativeChunk, u32)>,
}

struct Cleanup {
    pc: usize,
    leaves: VecDeque<(FnId, Value)>,
    observations: VecDeque<Option<u64>>,
    pending_call: Option<super::coverage::CodeAnchor>,
    pending_signal: Option<super::coverage::CodeAnchor>,
    shield_depth: usize,
    site: Site,
    arg: Reg,
    after: CleanupAfter,
}

struct WriteFailure {
    panic: Box<Panic>,
    value: Value,
}

enum CleanupAfter {
    Instruction,
    /// Closes what retiring identities left, then runs the instruction the
    /// frame stopped before; `end` drops the scratch register it used.
    Retirement {
        end: usize,
    },
    Delivery {
        dst: Reg,
        value: Option<Value>,
        ownership: CallOwnership,
    },
}

struct Unwind {
    primary: Box<Panic>,
    contexts: Vec<UnwindContext>,
    waiting: Option<usize>,
    shield_depth: usize,
}

struct UnwindContext {
    observed_failure: Option<ObservedFailure>,
    target_depth: usize,
    resume: UnwindResume,
    cursor: FrameUnwind,
}

/// What coverage reports for a cleanup that failed while unwinding, held apart
/// from the chain because suppressing the failure may drop its deadlock entry.
struct ObservedFailure {
    cause: FailureCause,
    message: String,
}

impl ObservedFailure {
    fn of(failure: &Panic) -> Self {
        Self {
            cause: failure.cause.clone(),
            message: failure.message.clone(),
        }
    }
}

#[derive(Clone, Copy)]
enum UnwindResume {
    Escape,
    CleanupOp,
    Cursor,
}

struct FrameUnwind {
    site: Site,
    anchor: Option<super::coverage::CodeAnchor>,
    vacancies: Vec<Place>,
    drops: Vec<CleanupDrop>,
    next: usize,
    retiring: Option<Reg>,
    leaves: VecDeque<(FnId, Value)>,
    observations: VecDeque<Option<u64>>,
    arg: u32,
}

/// Everything a parked green thread has to remember. A context switch is three
/// vector swaps, because guest frames are data rather than Rust stack frames.
struct Saved {
    frames: Vec<Frame>,
    regs: Vec<Slot>,
    stack: Rc<Vec<StackEntry>>,
    fuel: u32,
    unwind: Option<Unwind>,
}

struct PendingTask {
    body: BodyId,
    captures: Vec<Capture>,
    site: Site,
    stack: Rc<Vec<StackEntry>>,
}

#[cfg(not(target_family = "wasm"))]
struct PendingNativeTask {
    body: BodyId,
    captures: Vec<crate::native::NativeValue>,
    site: Site,
    stack: Rc<Vec<StackEntry>>,
}

/// Where a live scheduler slot is. A finished thread has no slot at all:
/// its answer moved into the handle callers hold.
enum TaskState {
    Running,
    ReadyStart(PendingTask),
    #[cfg(not(target_family = "wasm"))]
    ReadyNative(PendingNativeTask),
    Ready(Saved),
    Blocked(Saved, WaitReason),
    Waiting(Saved, WaitReason),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum WaitToken {
    Join(TaskKey),
    Scope(usize),
    ScopeFailure(usize),
    ChannelSend(u64),
    ChannelReceive(u64),
}

impl WaitToken {
    fn observation(self) -> crate::runtime::observations::Wait {
        use crate::runtime::observations::{Task, Wait};
        match self {
            Self::Join(task) => Wait::Join {
                task: Task {
                    slot: task.slot,
                    generation: task.generation,
                },
            },
            Self::Scope(id) => Wait::Scope { id: id as u64 },
            Self::ScopeFailure(id) => Wait::ScopeFailure { id: id as u64 },
            Self::ChannelSend(id) => Wait::ChannelSend { id },
            Self::ChannelReceive(id) => Wait::ChannelReceive { id },
        }
    }
}

enum WaitReason {
    Join(TaskKey),
    Scope(usize),
    ScopeFailure(usize),
    ChannelSend {
        id: u64,
        channel: Heap<RefCell<ChanState>>,
    },
    ChannelReceive {
        id: u64,
        channel: Heap<RefCell<ChanState>>,
    },
}

impl WaitReason {
    fn token(&self) -> WaitToken {
        match self {
            Self::Join(task) => WaitToken::Join(*task),
            Self::Scope(scope) => WaitToken::Scope(*scope),
            Self::ScopeFailure(scope) => WaitToken::ScopeFailure(*scope),
            Self::ChannelSend { id, .. } => WaitToken::ChannelSend(*id),
            Self::ChannelReceive { id, .. } => WaitToken::ChannelReceive(*id),
        }
    }
}

enum TaskResume {
    ChannelSent(u64),
    ChannelReceived(u64, Option<Value>),
}

impl TaskResume {
    fn token(&self) -> WaitToken {
        match self {
            Self::ChannelSent(id) => WaitToken::ChannelSend(*id),
            Self::ChannelReceived(id, _) => WaitToken::ChannelReceive(*id),
        }
    }
}

enum TaskExit {
    Root(Box<Panic>),
    GlobalRoot,
    Child,
}

struct Task {
    key: TaskKey,
    depth: CallDepth,
    entry: Option<CallOwnership>,
    heap: Option<TaskContext>,
    state: TaskState,
    /// The scope that waits for it. `main` is the one task without one.
    scope: Option<usize>,
    /// Scopes this task has opened, innermost last.
    open: Vec<usize>,
    /// Threads parked in `join()` on this one.
    joiners: VecDeque<TaskKey>,
    /// This thread's place in its scope's ledger.
    child_slot: usize,
    resume: Option<TaskResume>,
    observation_wait: u64,
    /// The handle callers hold. It outlives this slot, which is why the slot
    /// can be recycled the moment the thread retires.
    handle: SchedulerTaskHandle,
    cancelling: bool,
    global_cancel: bool,
    /// A deadlock woke it from a scope-failure wait; it takes the deadlock on resuming.
    deadlocked: bool,
}

struct PreparedTask {
    key: TaskKey,
    depth: CallDepth,
    ownership: CallOwnership,
}

#[derive(Clone)]
enum SchedulerTaskHandle {
    Heap(Heap<RefCell<TaskResult>>),
    #[cfg(not(target_family = "wasm"))]
    Compact(crate::native::NativeScalarTask),
}

impl SchedulerTaskHandle {
    fn set_running(&self, key: TaskKey) {
        match self {
            Self::Heap(handle) => *handle.borrow_mut() = TaskResult::Running(key),
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => handle.set_running(key),
        }
    }

    fn set_done(&self, value: Value) {
        match self {
            Self::Heap(handle) => *handle.borrow_mut() = TaskResult::Done(value),
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => handle.set_done(
                crate::native::scalar_ref(&value)
                    .unwrap_or_else(|| unreachable!("a compact scalar task returned {value:?}")),
            ),
        }
    }

    fn set_cancelled(&self) {
        match self {
            Self::Heap(handle) => *handle.borrow_mut() = TaskResult::Cancelled,
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => handle.set_cancelled(),
        }
    }

    /// Marks the result as its exited scope's, and takes what no join took.
    fn exit(&self) -> Option<Value> {
        match self {
            Self::Heap(handle) => {
                match std::mem::replace(&mut *handle.borrow_mut(), TaskResult::Exited) {
                    TaskResult::Done(value) => Some(value),
                    _ => None,
                }
            }
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => {
                handle.set_exited();
                None
            }
        }
    }

    fn is_done(&self) -> bool {
        match self {
            Self::Heap(handle) => matches!(&*handle.borrow(), TaskResult::Done(_)),
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => {
                matches!(handle.status(), crate::native::NativeTaskStatus::Done(_))
            }
        }
    }

    fn is_unique(&self) -> bool {
        match self {
            Self::Heap(handle) => handle.is_unique(),
            #[cfg(not(target_family = "wasm"))]
            Self::Compact(handle) => handle.is_unique(),
        }
    }
}

/// A child's result, which its scope closes at exit unless a join took it.
struct ScopeResult {
    handle: SchedulerTaskHandle,
    linear: bool,
}

impl ScopeResult {
    /// Nothing is left to close and no handle can reach it.
    fn settled(&self) -> bool {
        self.handle.is_unique() && !(self.linear && self.handle.is_done())
    }
}

/// One `scope { }` block: the tasks it started, and the failure that killed it.
///
/// A retiring child clears its own place rather than being searched for, so a
/// scope holding many threads does not pay its width once per thread. The
/// holes are compacted once they outnumber the threads still in the ledger,
/// which keeps both the order cancellation walks and the memory bounded.
struct Scope {
    owner: TaskKey,
    /// The frame whose unwinding retires it; a deadlock leaves it to the task's last frame.
    frame: Option<usize>,
    /// The owners that frame held on entry, which it closes only after the scope.
    entry: Vec<Reg>,
    children: Vec<Option<TaskKey>>,
    retired: usize,
    live: usize,
    failure: Option<Box<Panic>>,
    /// Every child's result in spawn order, less those already settled.
    results: Vec<ScopeResult>,
    settled_at: usize,
}

impl Scope {
    fn living_children(&self) -> Vec<TaskKey> {
        self.children.iter().flatten().copied().collect()
    }

    fn keep_result(&mut self, result: ScopeResult) {
        self.results.push(result);
        if self.results.len() > (2 * self.settled_at).max(SETTLE_FLOOR) {
            self.results.retain(|result| !result.settled());
            self.settled_at = self.results.len();
        }
    }

    /// Takes the delivered results no join took, in spawn order.
    fn finished_results(&mut self) -> Vec<Value> {
        let mut finished = Vec::new();
        self.results.retain(|result| {
            if result.handle.is_done() {
                finished.extend(result.handle.exit());
                false
            } else {
                true
            }
        });
        finished
    }

    /// Takes every result no join took, in spawn order; a join after this fails.
    fn exit_results(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.results)
            .iter()
            .filter_map(|result| result.handle.exit())
            .collect()
    }
}

pub struct Vm<'program> {
    /// Declared first so it drops first: what the machine's own fields
    /// retire afterwards is freed, since no instruction runs again.
    _running: heap::RunningMachine,
    program: &'program Program,
    ownership: Vec<super::memory::OwnershipFlow>,
    coverage: Option<super::coverage::Collector>,
    observed_dispatch: Option<super::coverage::CodeAnchor>,
    separations: Option<heap::SeparationWatch>,
    _separation_pause: heap::SeparationPause,
    /// The instruction a separation recorded now is attributed to.
    separation_origin: Option<(TaskKey, crate::runtime::observations::SourceSite)>,
    /// Coverage or separations need the instrumented dispatch.
    instrumented: bool,
    matrix_control: Option<super::fault_matrix::Control>,
    checked: &'program Checked,
    driver: super::coverage::Driver<'program>,
    consts: Vec<Option<Value>>,
    /// Each program string's rooted literal, resolved by its first load.
    literals: Vec<Option<Value>>,
    stack: Rc<Vec<StackEntry>>,
    frames: Vec<Frame>,
    regs: Vec<Slot>,
    /// Scheduler slots. A retired thread's slot is emptied and reused, so a
    /// program that spawns forever does not grow forever.
    tasks: Vec<Option<Task>>,
    task_generations: Vec<u64>,
    free_tasks: BTreeSet<usize>,
    scopes: Vec<Option<Scope>>,
    free_scopes: BTreeSet<usize>,
    next_channel: u64,
    current: usize,
    ready: VecDeque<usize>,
    ready_queued: Vec<bool>,
    schedule_event: u64,
    next_observation_wait: u64,
    fuel: u32,
    /// Constant evaluation stays atomic even though its frames are data.
    const_frames: usize,
    /// The logical locals an outermost resumed frame left behind.
    saved_main: Option<MainState>,
    unwind: Option<Unwind>,
    root_failure: Option<Box<Panic>>,
    terminating: bool,
    termination_owner: Option<usize>,
    global_exit: Option<Box<Panic>>,
    global_suppressed: Vec<Panic>,
    #[cfg(not(target_family = "wasm"))]
    native: Option<&'program crate::native::NativeProgram>,
    /// Declared last so it drops last: every other field drops while it is the
    /// active heap task and defers its remainder into this task's queue.
    teardown: Teardown,
}

impl<'program> Vm<'program> {
    pub fn new(
        program: &'program Program,
        checked: &'program Checked,
        driver: &'program mut dyn crate::runtime::RuntimeDriver,
    ) -> Result<Self, crate::interp::ExecutionError> {
        Self::new_with_profile(program, checked, driver, ExecutionProfile::default())
    }

    pub fn new_with_profile(
        program: &'program Program,
        checked: &'program Checked,
        driver: &'program mut dyn crate::runtime::RuntimeDriver,
        profile: ExecutionProfile,
    ) -> Result<Self, crate::interp::ExecutionError> {
        if !program.belongs_to(checked) {
            return Err(crate::interp::ExecutionError::ProgramMismatch);
        }
        driver.begin_execution(profile)?;
        Ok(Self::new_validated_with_profile(
            program, checked, driver, profile,
        ))
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn new_native(
        program: &'program Program,
        checked: &'program Checked,
        driver: &'program mut dyn crate::runtime::RuntimeDriver,
        native: &'program crate::native::NativeProgram,
    ) -> Result<Self, crate::interp::ExecutionError> {
        Self::new_native_with_profile(
            program,
            checked,
            driver,
            native,
            ExecutionProfile::default(),
        )
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn new_native_with_profile(
        program: &'program Program,
        checked: &'program Checked,
        driver: &'program mut dyn crate::runtime::RuntimeDriver,
        native: &'program crate::native::NativeProgram,
        profile: ExecutionProfile,
    ) -> Result<Self, crate::interp::ExecutionError> {
        if !native.belongs_to(program) {
            return Err(crate::interp::ExecutionError::ProgramMismatch);
        }
        let mut vm = Self::new_with_profile(program, checked, driver, profile)?;
        vm.native = Some(native);
        Ok(vm)
    }

    pub fn bound_matrix(
        &mut self,
        options: super::fault_matrix::MatrixOptions,
    ) -> Result<(), String> {
        #[cfg(not(target_family = "wasm"))]
        if self.native.is_some() {
            return Err("native execution does not provide matrix step accounting".to_string());
        }
        if self.matrix_control.is_some() {
            return Err("matrix quota is already configured".to_string());
        }
        self.matrix_control = Some(super::fault_matrix::Control::new(options)?);
        Ok(())
    }

    pub(crate) fn bound_matrix_aggregate(
        &mut self,
        options: super::fault_matrix::MatrixOptions,
        ordinary: u64,
        cleanup: u64,
    ) -> Result<(), String> {
        self.bound_matrix(options)?;
        self.matrix_control = Some(super::fault_matrix::Control::aggregate(
            options, ordinary, cleanup,
        )?);
        Ok(())
    }

    pub fn matrix_usage(&self) -> Option<super::fault_matrix::MatrixUsage> {
        self.matrix_control
            .as_ref()
            .map(super::fault_matrix::Control::usage)
    }

    pub fn matrix_refusal(&self) -> Option<&super::fault_matrix::MatrixLimit> {
        self.matrix_control
            .as_ref()
            .and_then(super::fault_matrix::Control::refusal)
    }

    pub fn enable_coverage(&mut self) -> Result<(), String> {
        #[cfg(not(target_family = "wasm"))]
        if self.native.is_some() {
            return Err("native execution does not provide bytecode coverage".to_string());
        }
        if !self.program.has_failure_metadata() {
            return Err("compiler failure metadata is unavailable for coverage".to_string());
        }
        super::verify::verify(self.program).map_err(|error| error.to_string())?;
        if self.coverage.is_some() {
            return Err("coverage is already enabled".to_string());
        }
        if !self.unfinished_bodies().is_empty() {
            return Err("coverage requires quiescent execution before a new session".to_string());
        }
        self.coverage = Some(super::coverage::Collector::new(self.program));
        self.instrumented = true;
        Ok(())
    }

    pub fn take_coverage(
        &mut self,
        units: &[crate::interp::ModuleUnit<'_>],
    ) -> Result<Option<super::coverage::Report>, crate::interp::ExecutionError> {
        if self.coverage.is_none() {
            return Ok(None);
        }
        crate::interp::validate_execution(self.checked, units)?;
        if let Some(collector) = &mut self.coverage {
            for outcome in std::mem::take(&mut self.driver.outcomes) {
                collector.host(outcome);
            }
        }
        self.driver.anchor = None;
        let unfinished_bodies = self.unfinished_bodies();
        self.instrumented = self.separations.is_some();
        Ok(self.coverage.take().map(|collector| {
            let mut report = collector.report(self.program, units);
            report.cleanup_complete &= unfinished_bodies.is_empty();
            report.unfinished_bodies = unfinished_bodies
                .into_iter()
                .map(|body| self.program.general_body(BodyId(body)).0)
                .collect();
            report
        }))
    }

    pub fn call_named_fn(&mut self, id: FnId) -> Trap<Value> {
        self.call_named_fn_with(id, Vec::new())
    }

    pub(crate) fn call_named_fn_with(&mut self, id: FnId, args: Vec<Value>) -> Trap<Value> {
        let info = self.checked.world.fn_info(id);
        assert!(
            info.witnesses.is_empty(),
            "the host enters no function with an interface bound: no call chooses its conformances"
        );
        let (module, span, name) = (info.module, info.span, info.name.clone());
        let body = self.program.fns[id.0 as usize];
        Rc::make_mut(&mut self.stack).push(StackEntry { name, module, span });
        let result = self.run_root(body, args);
        Rc::make_mut(&mut self.stack).pop();
        result
    }

    /// Runs one entry of a session: the *new* instructions of `fn main()`,
    /// on the logical locals the last entry left behind.
    ///
    /// A session's `main` only ever grows at the end, and the checker numbers
    /// slots in declaration order, so an entry's instructions are a suffix and
    /// its bindings follow the locals already filled. That is
    /// what makes a REPL a query over the same compiler rather than a second
    /// implementation of it ([crate::api]).
    pub(crate) fn resume_main(
        &mut self,
        id: FnId,
        from: usize,
        state: &MainState,
    ) -> Trap<MainState> {
        let info = self.checked.world.fn_info(id);
        let (module, span, name) = (info.module, info.span, info.name.clone());
        let body = self.program.fns[id.0 as usize];
        let registers = self.program.body(body).registers as usize;
        let slots = self.checked.tables(module).bodies[&info.body].slots as usize;
        assert!(
            info.params.is_empty(),
            "a session renders its own ambient `main`, so nothing is passed to resume"
        );
        assert!(
            state.slots.len() <= slots,
            "a resumed main cannot lose locals while its source only grows"
        );
        Rc::make_mut(&mut self.stack).push(StackEntry { name, module, span });

        let ownership = match self
            .task_mut(self.current)
            .depth
            .enter(CallAdmission::Guest)
        {
            Ok(ownership) => ownership,
            Err(refusal) => {
                let failure =
                    self.depth_failure(refusal, self.current_key(), body, FailureSite::HostEntry);
                Rc::make_mut(&mut self.stack).pop();
                return Err(failure);
            }
        };
        self.fuel = self.fuel.saturating_sub(1);
        self.regs = state
            .slots
            .iter()
            .map(|slot| match slot {
                Some(value) => Slot::from_value(value.clone()),
                None => Slot::Uninit,
            })
            .collect();
        self.regs.resize_with(registers, || Slot::Uninit);
        let cells: HashSet<u32> = self.program.body(body).cells.iter().copied().collect();
        for &slot in &cells {
            let slot = slot as usize;
            if slot >= state.slots.len() {
                continue;
            }
            let held = std::mem::replace(&mut self.regs[slot], Slot::Uninit);
            self.regs[slot] = match held {
                Slot::Int(value) => Slot::Cell(Heap::new(RefCell::new(Value::Int(value)))),
                Slot::Float(value) => Slot::Cell(Heap::new(RefCell::new(Value::Float(value)))),
                Slot::Bool(value) => Slot::Cell(Heap::new(RefCell::new(Value::Bool(value)))),
                Slot::Unit => Slot::Cell(Heap::new(RefCell::new(Value::Unit))),
                Slot::Direct(value) => Slot::Cell(Heap::new(RefCell::new(value))),
                #[cfg(not(target_family = "wasm"))]
                Slot::Native(value) => Slot::Cell(Heap::new(RefCell::new(value.into_value()))),
                Slot::Uninit => Slot::Uninit,
                Slot::Cell(_) => unreachable!("session state stores values, not runtime cells"),
                Slot::Borrowed(_) | Slot::BorrowedPlace { .. } => {
                    unreachable!("session state stores values, not runtime borrows")
                }
            };
        }
        self.frames.push(Frame {
            heap: FrameContext::new(self.program.body(body).reuse_capacity as usize),
            ownership,
            body,
            observed_anchor: None,
            observed_call: None,
            cleanup_observation: None,
            base: 0,
            pc: from,
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: false,
            cache_const: None,
            persistent_slots: Some(slots),
            captures: Vec::new(),
            cells,
            cleanup: None,
            deferred: None,
            entry_params: None,
            plan: 0,
            taken: Vec::new(),
            call_site: Site { module, span },
            #[cfg(not(target_family = "wasm"))]
            native: None,
            #[cfg(not(target_family = "wasm"))]
            native_resident: false,
            #[cfg(not(target_family = "wasm"))]
            native_suppressed_pc: None,
            #[cfg(not(target_family = "wasm"))]
            native_refused: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            native_chunk: None,
        });
        let result = self.run_scheduled(Site { module, span });
        Rc::make_mut(&mut self.stack).pop();
        result?;
        Ok(self
            .saved_main
            .take()
            .expect("a resumed main returns its logical locals"))
    }

    pub fn call_test(&mut self, index: usize) -> Trap<()> {
        let info = &self.checked.world.tests[index];
        let (module, span) = (info.module, info.span);
        let name = format!("test \"{}\"", info.name);
        let body = self.program.tests[index];
        Rc::make_mut(&mut self.stack).push(StackEntry { name, module, span });
        let result = self.run_root(body, Vec::new());
        Rc::make_mut(&mut self.stack).pop();
        result.map(|_| ())
    }

    fn new_validated_with_profile(
        program: &'program Program,
        checked: &'program Checked,
        driver: &'program mut dyn crate::runtime::RuntimeDriver,
        profile: ExecutionProfile,
    ) -> Self {
        let root_heap = TaskContext::new(true);
        let observing = driver.observing();
        Self {
            _running: heap::RunningMachine::new(),
            ownership: program
                .bodies
                .iter()
                .map(|body| super::memory::OwnershipFlow::new(program, body))
                .collect(),
            program,
            checked,
            driver: super::coverage::Driver::new(driver),
            coverage: None,
            observed_dispatch: None,
            separations: observing.then(heap::SeparationWatch::new),
            _separation_pause: heap::SeparationPause::new(),
            separation_origin: None,
            instrumented: observing,
            matrix_control: None,
            consts: vec![None; checked.world.consts.len()],
            literals: vec![None; program.strings.len()],
            stack: Rc::new(Vec::new()),
            frames: Vec::new(),
            regs: Vec::new(),
            tasks: vec![Some(Task {
                depth: CallDepth::new(profile),
                entry: None,
                key: TaskKey {
                    slot: 0,
                    generation: 0,
                },
                heap: Some(root_heap),
                state: TaskState::Running,
                scope: None,
                open: Vec::new(),
                joiners: VecDeque::new(),
                child_slot: 0,
                resume: None,
                observation_wait: 0,
                handle: SchedulerTaskHandle::Heap(Heap::new(RefCell::new(TaskResult::Running(
                    TaskKey {
                        slot: 0,
                        generation: 0,
                    },
                )))),
                cancelling: false,
                global_cancel: false,
                deadlocked: false,
            })],
            task_generations: vec![0],
            free_tasks: BTreeSet::new(),
            scopes: Vec::new(),
            free_scopes: BTreeSet::new(),
            next_channel: 0,
            current: 0,
            ready: VecDeque::new(),
            ready_queued: vec![false],
            schedule_event: 0,
            next_observation_wait: 0,
            fuel: FUEL,
            const_frames: 0,
            saved_main: None,
            unwind: None,
            root_failure: None,
            terminating: false,
            termination_owner: None,
            global_exit: None,
            global_suppressed: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            native: None,
            teardown: Teardown(TaskContext::new(false)),
        }
    }

    fn unfinished_bodies(&self) -> Vec<u32> {
        let mut bodies: Vec<_> = self.frames.iter().map(|frame| frame.body.0).collect();
        for task in self.tasks.iter().flatten() {
            match &task.state {
                TaskState::Ready(saved)
                | TaskState::Blocked(saved, _)
                | TaskState::Waiting(saved, _) => {
                    bodies.extend(saved.frames.iter().map(|frame| frame.body.0))
                }
                TaskState::ReadyStart(pending) => bodies.push(pending.body.0),
                #[cfg(not(target_family = "wasm"))]
                TaskState::ReadyNative(pending) => bodies.push(pending.body.0),
                TaskState::Running => {}
            }
        }
        bodies
    }

    fn step(&mut self) -> Trap<Option<Value>> {
        if self.unwind.is_some() {
            return self.drive_unwind();
        }
        match self.step_instruction() {
            Ok(value) => Ok(value),
            Err(panic) => {
                if self
                    .matrix_refusal()
                    .is_some_and(|refusal| refusal.cleanup_incomplete)
                {
                    return Err(panic);
                }
                self.begin_unwind(panic);
                self.drive_unwind()
            }
        }
    }

    /// Executes one instruction. `Some(value)` means a frame returned.
    fn step_instruction(&mut self) -> Trap<Option<Value>> {
        if !self.instrumented {
            return self.step_instruction_inner();
        }
        if self.separations.is_none() {
            return self.step_covered();
        }
        let span = heap::SeparationSpan::begin();
        let frame = self.frames.last().expect("a frame");
        let (body, pc) = (frame.body, frame.pc);
        let info = self.program.body(body);
        self.separation_origin = Some((
            self.current_key(),
            crate::runtime::observations::SourceSite {
                module: info.module.0,
                span: info.spans.get(pc).copied().unwrap_or(info.span),
                body: Some(body.0),
                pc: Some(pc as u32),
            },
        ));
        let result = if self.coverage.is_some() {
            self.step_covered()
        } else {
            self.step_instruction_inner()
        };
        self.observe_separations(None);
        drop(span);
        self.separation_origin = None;
        result
    }

    /// Reports each copy-on-write separation the current span recorded: at
    /// `native`, the site of the native transition that ends the chunk they
    /// ran in, or else at the instruction executing.
    fn observe_separations(&mut self, native: Option<crate::runtime::observations::SourceSite>) {
        if self.separations.is_none() {
            return;
        }
        let (task, site) = match (native, self.separation_origin) {
            (Some(site), _) => (Some(self.current_key()), Some(site)),
            (None, Some((task, site))) => (Some(task), Some(site)),
            (None, None) => (
                self.tasks
                    .get(self.current)
                    .and_then(Option::as_ref)
                    .map(|task| task.key),
                None,
            ),
        };
        let task = task.map(|task| crate::runtime::observations::Task {
            slot: task.slot,
            generation: task.generation,
        });
        let watch = self.separations.as_mut().expect("a separation watch");
        let (separated, refused) = watch.take();
        for &elements in separated {
            self.driver
                .observe(crate::runtime::observations::Observation {
                    task,
                    site,
                    kind: crate::runtime::observations::Kind::CopyOnWrite {
                        elements,
                        native: native.is_some(),
                    },
                });
        }
        if refused {
            self.driver
                .observe(crate::runtime::observations::Observation {
                    task,
                    site,
                    kind: crate::runtime::observations::Kind::Refused {
                        reason: crate::runtime::observations::Refusal::Allocation,
                    },
                });
        }
    }

    fn step_covered(&mut self) -> Trap<Option<Value>> {
        self.observed_dispatch = None;
        let depth = self.frames.len();
        let result = self.step_instruction_inner();
        if let Some(anchor) = self.observed_dispatch.take() {
            let op = self.program.body(BodyId(anchor.body)).code
                [anchor.pc.expect("dispatch pc") as usize];
            let pending_call =
                matches!(op, Op::Call(..) | Op::CallDefault(..)) && self.frames.len() > depth;
            if pending_call
                && self
                    .frames
                    .last()
                    .is_some_and(|frame| frame.cleanup_observation.is_some())
                && let Some(cleanup) = &mut self.frames[depth - 1].cleanup
                && matches!(cleanup.after, CleanupAfter::Delivery { .. })
            {
                cleanup.pending_call = Some(anchor);
            }
            if let Err(failure) = &result
                && let Some(id) = self
                    .frames
                    .iter()
                    .rev()
                    .find_map(|frame| frame.cleanup_observation)
            {
                self.coverage
                    .as_mut()
                    .expect("collector")
                    .cleanup_failed(id, failure.message.clone());
            }
            if !pending_call && !matches!(op, Op::Return(..)) {
                self.coverage.as_mut().expect("collector").observe_panic(
                    anchor,
                    "boundary",
                    result.as_ref().err().map(|failure| &failure.cause),
                );
            }
            if matches!(op, Op::Panic(..))
                && result
                    .as_ref()
                    .err()
                    .is_some_and(|failure| failure.cause == FailureCause::Panic)
            {
                self.coverage.as_mut().expect("collector").observe(
                    anchor,
                    super::code::FailureSiteKind::Assertion,
                    "signal",
                    "failed",
                );
                self.coverage.as_mut().expect("collector").observe_panic(
                    anchor,
                    "signal",
                    result.as_ref().err().map(|failure| &failure.cause),
                );
            }
        }
        for outcome in std::mem::take(&mut self.driver.outcomes) {
            self.coverage.as_mut().expect("collector").host(outcome);
        }
        self.driver.anchor = None;
        result
    }

    fn step_instruction_inner(&mut self) -> Trap<Option<Value>> {
        let index = self.frames.len() - 1;
        let (body, base, pc) = {
            let frame = &self.frames[index];
            (frame.body, frame.base, frame.pc)
        };
        let info = self.program.body(body);
        let span = info.spans.get(pc).copied().unwrap_or(info.span);
        let module = info.module;
        let delivering = self.frames[index].cleanup.as_ref().is_some_and(|cleanup| {
            matches!(
                &cleanup.after,
                CleanupAfter::Delivery { .. } | CleanupAfter::Retirement { .. }
            )
        });
        let continuing_cleanup = self.frames[index].cleanup.as_ref().is_some_and(|cleanup| {
            cleanup.pc == pc && matches!(&cleanup.after, CleanupAfter::Instruction)
        });
        if !delivering && !continuing_cleanup {
            self.frames[index].plan = info.unwind[pc];
            self.frames[index].taken.clear();
        }
        if self.coverage.is_some() {
            self.frames[index].observed_anchor = Some(super::coverage::CodeAnchor {
                body: body.0,
                pc: Some(pc as u32),
            });
        }
        let shielded = self
            .matrix_control
            .as_ref()
            .map(|_| self.cleanup_shielded());
        let matrix_refused = self
            .matrix_control
            .as_mut()
            .zip(shielded)
            .is_some_and(|(control, shielded)| !control.admit(shielded));
        if matrix_refused {
            return Err(self.raise_boxed(
                module,
                span,
                "matrix execution step limit reached".to_string(),
            ));
        }
        if self.fuel == 0 {
            self.fuel = FUEL;
            // The scheduler's turn, and the point where a scope that lost a
            // child delivers that failure to its owner.
            if self.const_frames == 0 {
                let site = self.current_site(Site { module, span });
                if let Some(panic) = self.pending_failure(site) {
                    return Err(panic);
                }
                self.park(None, Site { module, span })?;
                return Ok(None);
            }
        }
        if delivering {
            return self.drive_frame_cleanup(index);
        }
        #[cfg(not(target_family = "wasm"))]
        let resident = self.frames[index].native_resident;
        #[cfg(target_family = "wasm")]
        let resident = false;
        if !resident
            && !continuing_cleanup
            && heap::retirements_pending()
            && let Some(result) = self.begin_retirement(index, Site { module, span })
        {
            return result;
        }
        #[cfg(not(target_family = "wasm"))]
        if let Some(native) = self.native {
            if self.frames[index].native_resident {
                self.resume_plan(index);
                self.frames[index]
                    .native
                    .as_mut()
                    .expect("a resident continuation keeps its native state")
                    .reclaim_tree_arena();
                return self.step_native(index);
            }
            let suppressed = self.frames[index].native_suppressed_pc.take() == Some(pc);
            let refused = native
                .guarded_region(body, pc)
                .is_some_and(|region| self.frames[index].native_refused.contains(&region));
            let supported = native.supports_region(body, pc);
            if supported && !suppressed && !refused {
                self.resume_plan(index);
                self.import_native(index);
                return self.step_native(index);
            }
        }
        self.frames[index].entry_params = None;
        let op = info.code[pc];
        if let Some(collector) = &mut self.coverage {
            collector.instruction(body, pc);
            self.observed_dispatch = Some(super::coverage::CodeAnchor {
                body: body.0,
                pc: Some(pc as u32),
            });
            self.driver.anchor = Some(super::coverage::CodeAnchor {
                body: body.0,
                pc: Some(pc as u32),
            });
        }
        self.frames[index].pc += 1;

        match op {
            Op::Int(dst, n) => self.set_int(base, dst, n),
            Op::Float(dst, f) => self.set_float(
                base,
                dst,
                checked_float(f).expect("lowering admits only finite Float literals"),
            ),
            Op::Number(dst, index) => {
                let value = match self.program.numbers[index as usize] {
                    super::code::Number::Fixed(value) => Value::Fixed(value),
                    super::code::Number::Raw(value) => Value::Raw(value),
                };
                self.set_reg(base, dst, value);
            }
            Op::Bool(dst, b) => self.set_bool(base, dst, b),
            Op::Str(dst, index) => {
                let text = crate::interp::value::load_literal(
                    &mut self.literals[index as usize],
                    &self.program.strings[index as usize],
                );
                self.set_reg(base, dst, text);
            }
            Op::Unit(dst) => self.set_slot(base, dst, Slot::Unit),
            Op::Assign(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
            ) => {
                let slot = self.clone_absolute_slot(base + src as usize);
                self.set_slot(base, dst, slot);
            }
            Op::Assign(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => {
                let value = self.move_reg(base, src);
                self.set_slot(base, dst, value);
            }
            Op::Release(reg) => {
                let persistent = self.frames[index]
                    .persistent_slots
                    .is_some_and(|count| (reg as usize) < count);
                if !persistent && !matches!(self.regs[base + reg as usize], Slot::Cell(_)) {
                    self.regs[base + reg as usize] = Slot::Uninit;
                }
            }
            Op::FnRef(dst, id) => {
                let info = self.checked.world.fn_info(id);
                self.set_reg(
                    base,
                    dst,
                    Value::Fn(crate::interp::value::FnValue {
                        module: info.module,
                        site: info.site,
                    }),
                );
            }
            Op::BuiltinRef(dst, id) => self.set_reg(base, dst, Value::Builtin(id)),
            Op::StructCtorRef(dst, id) => self.set_reg(base, dst, Value::StructCtor(id)),
            Op::VariantRef(dst, enm, variant) => {
                // A payload-free variant names a value, not a constructor:
                // `None` is a value, `Some` is a function.
                let empty = self.checked.world.enum_info(enm).variants[variant as usize]
                    .1
                    .is_empty();
                let value = if empty {
                    Value::Enum {
                        id: enm,
                        variant,
                        payload: Heap::new(Vec::new()),
                    }
                } else {
                    Value::VariantCtor(enm, variant)
                };
                self.set_reg(base, dst, value);
            }
            Op::ConstRef(dst, id) => {
                if let Some(value) = &self.consts[id.0 as usize] {
                    self.set_reg(base, dst, value.clone());
                } else {
                    let body = self.program.consts[id.0 as usize];
                    let site = Site { module, span };
                    self.push_frame(
                        body,
                        Vec::new(),
                        Vec::new(),
                        Ret {
                            dst,
                            caller_base: base,
                            writebacks: 0,
                            named: false,
                            cache_const: Some(id),
                        },
                        site,
                        CallAdmission::Synthetic,
                    )?;
                }
            }
            Op::Decompose(
                dst,
                Operand {
                    place: Place { root, path: 0 },
                    mode: OperandMode::Move,
                },
                declaration,
            ) => {
                let declaration = &self.program.decompositions[declaration as usize];
                let (nominal, arity) = (declaration.nominal, declaration.fields.len());
                let value = self.take_root(index, root);
                match value.decompose(nominal, arity) {
                    Ok(value) => self.set_reg(base, dst, value),
                    Err(value) => {
                        self.write_root(root, value);
                        return Err(self.raise_boxed(
                            module,
                            span,
                            "invalid WIR nominal decomposition".into(),
                        ));
                    }
                }
            }
            Op::Load(
                dst,
                Operand {
                    place: Place { root, path },
                    mode,
                },
            ) if path != 0 => {
                let site = Site { module, span };
                let value = match mode {
                    OperandMode::Copy => match root {
                        Root::Local(src) => self.project_slot(src, path, base, site, true)?,
                        Root::Capture(_) => {
                            let source = self.read_root(index, root);
                            self.project(source, path, base, site, true)?
                        }
                    },
                    OperandMode::Move => {
                        let mut target = self.take_root(index, root);
                        let projs = self.program.paths[path as usize].clone();
                        let result = if projs
                            .iter()
                            .all(|projection| matches!(projection, Proj::Field(_)))
                        {
                            let fields: Vec<_> = projs
                                .iter()
                                .map(|projection| match projection {
                                    Proj::Field(field) => *field,
                                    _ => unreachable!(),
                                })
                                .collect();
                            target.take_fields(&fields).ok_or_else(|| {
                                self.raise_boxed(module, span, "invalid WIR field transfer".into())
                            })
                        } else {
                            self.take_projected(&mut target, &projs, base, site)
                        };
                        self.write_root(root, target);
                        result?
                    }
                    OperandMode::Borrow => {
                        let Root::Local(src) = root else {
                            unreachable!("field borrows root in local slots")
                        };
                        self.borrow_place(base, dst, src, path, site)?;
                        return Ok(None);
                    }
                };
                self.set_reg(base, dst, value);
            }
            Op::Load(
                dst,
                Operand {
                    place: Place { root, path: 0 },
                    mode: OperandMode::Copy,
                },
            ) => {
                let slot = self.read_root_slot(index, root);
                self.set_slot(base, dst, slot);
            }
            Op::Load(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(slot),
                            path: 0,
                        },
                    mode: OperandMode::Borrow,
                },
            ) => {
                self.regs[base + dst as usize] = Slot::Borrowed(base + slot as usize);
            }
            Op::Load(
                dst,
                Operand {
                    place: Place { root, path: 0 },
                    mode: OperandMode::Borrow,
                },
            ) => {
                let value = self.read_root(index, root);
                self.set_reg(base, dst, value);
            }
            Op::Load(
                dst,
                Operand {
                    place: Place { root, path: 0 },
                    mode: OperandMode::Move,
                },
            ) => {
                let preserves = match root {
                    Root::Local(slot) => {
                        self.frames[index]
                            .persistent_slots
                            .is_some_and(|count| (slot as usize) < count)
                            && self.program.body(self.frames[index].body).result_ownership
                                [self.frames[index].pc - 1]
                                != super::code::OwnershipClass::Linear
                    }
                    Root::Capture(_) => false,
                };
                let slot = if preserves {
                    self.read_root_slot(index, root)
                } else {
                    self.take_root_slot(index, root)
                };
                self.set_slot(base, dst, slot);
            }
            Op::Store(
                Place { root, path: 0 },
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
            ) => {
                let slot = self.clone_absolute_slot(base + src as usize);
                self.write_root_slot(root, slot);
            }
            Op::Store(
                Place { root, path: 0 },
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => {
                let slot = self.move_reg(base, src);
                self.write_root_slot(root, slot);
            }

            Op::AddInt(dst, a, b) => self.int_op(
                base,
                dst,
                (a, b),
                Site { module, span },
                "+",
                i64::checked_add,
            )?,
            Op::SubInt(dst, a, b) => self.int_op(
                base,
                dst,
                (a, b),
                Site { module, span },
                "-",
                i64::checked_sub,
            )?,
            Op::MulInt(dst, a, b) => self.int_op(
                base,
                dst,
                (a, b),
                Site { module, span },
                "*",
                i64::checked_mul,
            )?,
            Op::DivInt(dst, a, b) => {
                self.int_div(base, dst, (a, b), Site { module, span }, false)?
            }
            Op::RemInt(dst, a, b) => {
                self.int_div(base, dst, (a, b), Site { module, span }, true)?
            }
            Op::AddIntImm(dst, src, value) => self.int_imm(
                base,
                dst,
                (src, value),
                Site { module, span },
                "+",
                i64::checked_add,
            )?,
            Op::SubIntImm(dst, src, value) => self.int_imm(
                base,
                dst,
                (src, value),
                Site { module, span },
                "-",
                i64::checked_sub,
            )?,
            Op::MulIntImm(dst, src, value) => self.int_imm(
                base,
                dst,
                (src, value),
                Site { module, span },
                "*",
                i64::checked_mul,
            )?,
            Op::DivIntImm(dst, src, value) => {
                self.int_div_imm(base, dst, src, value, Site { module, span }, false)?
            }
            Op::RemIntImm(dst, src, value) => {
                self.int_div_imm(base, dst, src, value, Site { module, span }, true)?
            }
            Op::NegInt(dst, src) => {
                let n = self.read_int(base, src);
                match n.checked_neg() {
                    Some(v) => self.set_int(base, dst, v),
                    None => {
                        return Err(self.raise_boxed(
                            module,
                            span,
                            "Int overflow in negation".into(),
                        ));
                    }
                }
            }
            Op::AddFloat(dst, a, b) => {
                self.float_op(base, dst, a, b, BinOp::Add, Site { module, span })?
            }
            Op::SubFloat(dst, a, b) => {
                self.float_op(base, dst, a, b, BinOp::Sub, Site { module, span })?
            }
            Op::MulFloat(dst, a, b) => {
                self.float_op(base, dst, a, b, BinOp::Mul, Site { module, span })?
            }
            Op::DivFloat(dst, a, b) => {
                self.float_op(base, dst, a, b, BinOp::Div, Site { module, span })?
            }
            Op::RemFloat(dst, a, b) => {
                self.float_op(base, dst, a, b, BinOp::Rem, Site { module, span })?
            }
            Op::NegFloat(dst, src) => {
                let f = self.read_float(base, src);
                self.set_float(base, dst, checked_float(-f).expect("negation stays finite"));
            }
            Op::Numeric(dst, a, b, numeric) => {
                let value = crate::interp::value::numeric_binary(
                    numeric.op,
                    &self.read_reg(base, a),
                    &self.read_reg(base, b),
                )
                .map_err(|message| self.raise_boxed(module, span, message))?;
                self.set_reg(base, dst, value);
            }
            Op::NumericUnary(dst, src, numeric) => {
                let value =
                    crate::interp::value::numeric_unary(numeric.op, &self.read_reg(base, src))
                        .map_err(|message| self.raise_boxed(module, span, message))?;
                self.set_reg(base, dst, value);
            }
            Op::Not(dst, src) => {
                let b = self.read_bool(base, src);
                self.set_bool(base, dst, !b);
            }
            Op::Eq(dst, a, b) => {
                let same = self
                    .scalar_equal(base, a, b)
                    .or_else(|| self.native_variant_difference(base, a, b))
                    .unwrap_or_else(|| {
                        values_equal(&self.read_reg(base, a), &self.read_reg(base, b))
                    });
                self.set_bool(base, dst, same);
            }
            Op::Ne(dst, a, b) => {
                let same = self
                    .scalar_equal(base, a, b)
                    .or_else(|| self.native_variant_difference(base, a, b))
                    .unwrap_or_else(|| {
                        values_equal(&self.read_reg(base, a), &self.read_reg(base, b))
                    });
                self.set_bool(base, dst, !same);
            }
            Op::Lt(dst, a, b) => self.compare(base, dst, a, b, |o| o.is_lt()),
            Op::Le(dst, a, b) => self.compare(base, dst, a, b, |o| o.is_le()),
            Op::Gt(dst, a, b) => self.compare(base, dst, a, b, |o| o.is_gt()),
            Op::Ge(dst, a, b) => self.compare(base, dst, a, b, |o| o.is_ge()),

            Op::Jump(target) => {
                if (target as usize) <= pc {
                    self.fuel = self.fuel.saturating_sub(1);
                }
                self.frames[index].pc = target as usize;
            }
            Op::JumpIfFalse(cond, target) => {
                let taken = !self.read_bool(base, cond);
                if let Some(collector) = &mut self.coverage {
                    collector.branch(body, pc, taken);
                }
                if taken {
                    self.frames[index].pc = target as usize;
                }
            }
            Op::JumpIfTrue(cond, target) => {
                let taken = self.read_bool(base, cond);
                if let Some(collector) = &mut self.coverage {
                    collector.branch(body, pc, taken);
                }
                if taken {
                    self.frames[index].pc = target as usize;
                }
            }
            Op::JumpIfIntGe(value, limit, target) => {
                let taken = self.read_int(base, value) >= self.read_int(base, limit);
                if let Some(collector) = &mut self.coverage {
                    collector.branch(body, pc, taken);
                }
                if taken {
                    self.frames[index].pc = target as usize;
                }
            }
            Op::IncrementInt(reg, target) => {
                let Some(value) = self.read_int(base, reg).checked_add(1) else {
                    return Err(self.raise_boxed(module, span, "Int overflow in `+`".to_string()));
                };
                self.set_int(base, reg, value);
                self.fuel = self.fuel.saturating_sub(1);
                self.frames[index].pc = target as usize;
            }
            Op::Return(src) => {
                let frame = &self.frames[index];
                if frame.caller_base == usize::MAX
                    && frame.persistent_slots.is_none()
                    && self.current != 0
                    && self.task(self.current).cancelling
                    && !self.cleanup_shielded()
                {
                    let (anchor, site) = (frame.observed_anchor, Site { module, span });
                    self.cancellation_checkpoint(site, anchor);
                    // A cancelled child delivers no result, so its frame closes it.
                    return Err(self.cancellation(site));
                }
                let is_writeback = self
                    .program
                    .body(body)
                    .params
                    .get(src as usize)
                    .is_some_and(|param| param.mode == super::code::ParamMode::Inout);
                let mut value = if is_writeback {
                    self.clone_absolute_slot(base + src as usize)
                } else {
                    self.move_reg(base, src)
                };
                let frame = &self.frames[index];
                if frame.caller_base == usize::MAX && frame.persistent_slots.is_none() {
                    // A task's last frame closes what it retires before it goes;
                    // the program's last frame first drains every drop left, a
                    // budget at a time, as teardown would.
                    self.release_window(base);
                    loop {
                        if heap::retirements_pending() {
                            self.set_slot(base, src, value);
                            self.frames[index].pc = pc;
                            if let Some(result) =
                                self.begin_retirement(index, Site { module, span })
                            {
                                return result;
                            }
                            self.frames[index].pc = pc + 1;
                            value = self.move_reg(base, src);
                        }
                        if self.current != 0 || !heap::deferred_pending() {
                            break;
                        }
                        drain_deferred(DEFERRED_DROP_BUDGET);
                    }
                }
                return Ok(Some(self.finish_frame_slot(value)?));
            }
            Op::Cleanup(src, cleanup) => {
                let starts = self.frames[index].cleanup.as_ref().is_none_or(|state| {
                    state.pc != pc || !matches!(&state.after, CleanupAfter::Instruction)
                });
                if starts {
                    let mut leaves = VecDeque::new();
                    let program = self.program;
                    for drop in &program.cleanups[cleanup as usize].entries {
                        let value = self.take_cleanup_reg(base, drop.slot);
                        leaves.extend(cleanup_plan(value, &self.checked.world, &drop.moved));
                    }
                    let shield_depth = self.task(self.current).open.len();
                    let observations = self.cleanup_observations(
                        self.frames[index].observed_anchor,
                        super::coverage::CleanupMode::Normal,
                        &leaves,
                    );
                    self.frames[index].cleanup = Some(Cleanup {
                        pc,
                        leaves,
                        observations,
                        pending_call: None,
                        pending_signal: None,
                        shield_depth,
                        site: Site { module, span },
                        arg: src,
                        after: CleanupAfter::Instruction,
                    });
                    self.resume_plan(index);
                }
                return self.drive_frame_cleanup(index);
            }

            Op::List(dst, start, count) => {
                let items = (0..count).map(|offset| self.take_reg(base, start + offset));
                let list = WzList::from_values(items);
                self.set_reg(base, dst, Value::List(list));
            }
            Op::Tuple(dst, start, count) => {
                let items = self.collect_heap(base, start, count);
                self.set_reg(base, dst, Value::Tuple(items));
            }
            Op::Set(dst) => {
                self.set_reg(base, dst, Value::Set(Heap::new(WzSet::default())));
            }
            Op::Deque(dst) => {
                self.set_reg(base, dst, Value::Deque(Heap::new(VecDeque::new())));
            }
            Op::MapLit(dst, start, pairs, cleanup_displaced) => {
                let mut map = WzMap::default();
                let mut displaced = Vec::new();
                for pair in 0..pairs {
                    let key = self.take_reg(base, start + pair * 2);
                    let value = self.take_reg(base, start + pair * 2 + 1);
                    let key = MapKey::of(&key).expect("the checker proved this key hashes");
                    if let Some(previous) = map.insert(key, value)
                        && cleanup_displaced
                    {
                        displaced.push(previous);
                    }
                }
                self.resume_plan(index);
                return self.finish_delivery(
                    DeliveryTarget {
                        frame: index,
                        base,
                        dst,
                        site: Site { module, span },
                    },
                    displaced,
                    Some(Value::Map(Heap::new(map))),
                    None,
                    CallOwnership::Synthetic,
                );
            }
            Op::Closure(dst, body, captures) => {
                let value = self.materialize_closure(index, body, captures);
                self.set_reg(base, dst, value);
            }

            Op::ReadPath(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path,
                        },
                    mode,
                },
            ) => {
                let value = if mode == OperandMode::Copy {
                    self.project_slot(src, path, base, Site { module, span }, false)?
                } else {
                    let mut value = self.take_reg(base, src);
                    let projs = self.program.paths[path as usize].clone();
                    let selected =
                        self.take_rvalue_projected(&mut value, &projs, base, Site { module, span });
                    self.set_reg(base, src, value);
                    selected?
                };
                self.set_reg(base, dst, value);
            }
            Op::CheckPlace(root, path) => {
                if !self.program.paths[path as usize].is_empty() {
                    self.validate_place(index, root, path, Site { module, span })?;
                }
            }
            Op::WritePath(
                Place { root, path },
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
            ) => {
                let new = self.read_reg(base, src);
                if let Err(failure) =
                    self.write_place(index, root, path, new, base, Site { module, span })
                {
                    return Err(failure.panic);
                }
            }
            Op::WritePath(
                Place { root, path },
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => {
                let new = self.take_reg(base, src);
                if let Err(failure) =
                    self.write_place(index, root, path, new, base, Site { module, span })
                {
                    self.set_reg(base, src, failure.value);
                    return Err(failure.panic);
                }
            }
            Op::TupleWrite(root, path, source, source_path, _) => {
                let value = self.swap_tuple_reg(base, source, source_path, Value::unit());
                if let Err(failure) =
                    self.write_place(index, root, path, value, base, Site { module, span })
                {
                    let displaced = self.swap_tuple_reg(base, source, source_path, failure.value);
                    debug_assert!(matches!(displaced, Value::Unit));
                    return Err(failure.panic);
                }
            }

            Op::Spawn(dst, src) => {
                let thunk = self.read_reg(base, src);
                let task = self.start_task(thunk, Site { module, span })?;
                self.regs[base + src as usize] = Slot::Uninit;
                self.set_reg(base, dst, task);
            }
            Op::ScopeEnter => self.open_scope(),
            Op::ScopeExit => {
                self.close_scope(Site { module, span })?;
                return Ok(None);
            }

            Op::Call(dst, callee, start, argc, writebacks) => {
                for writeback in &self.program.writebacks[writebacks as usize] {
                    let Place { root, path } = writeback.source.place;
                    if path != 0 {
                        let site = Site {
                            module,
                            span: writeback.span,
                        };
                        self.validate_place(index, root, path, site)?;
                    }
                }
                // Only a pending-call plan runs the owners its call has taken.
                let pending = matches!(
                    self.program.cleanups[self.frames[index].plan as usize].kind,
                    PlanKind::PendingCall { .. }
                );
                for writeback in &self.program.writebacks[writebacks as usize] {
                    let Writeback {
                        param,
                        source:
                            Operand {
                                place: Place { root, path },
                                mode,
                            },
                        span,
                        ..
                    } = *writeback;
                    let taken = if mode == OperandMode::Copy {
                        match root {
                            Root::Local(source) => {
                                self.project_slot(source, path, base, Site { module, span }, true)
                            }
                            Root::Capture(_) => {
                                let value = self.read_root(index, root);
                                self.project(value, path, base, Site { module, span }, true)
                            }
                        }
                    } else {
                        let mut target = self.take_root(index, root);
                        let projs = self.program.paths[path as usize].clone();
                        let taken =
                            self.take_projected(&mut target, &projs, base, Site { module, span });
                        self.write_root(root, target);
                        taken
                    };
                    self.set_reg(base, start + param, taken?);
                    if pending {
                        self.frames[index].taken.push(start + param);
                    }
                }
                self.resume_plan(index);
                return self.call(
                    index,
                    base,
                    Invocation {
                        dst,
                        callee,
                        start,
                        count: argc,
                        writebacks,
                        copy: info.enters_copy(pc),
                    },
                    Site { module, span },
                    CallAdmission::Guest,
                );
            }
            Op::CallDefault(dst, body) => {
                self.push_frame(
                    body,
                    Vec::new(),
                    Vec::new(),
                    Ret {
                        dst,
                        caller_base: base,
                        writebacks: 0,
                        named: false,
                        cache_const: None,
                    },
                    Site { module, span },
                    CallAdmission::Synthetic,
                )?;
            }

            Op::Concat(dst, start, count) => {
                let mut text = String::new();
                for offset in 0..count {
                    let value = self.read_reg(base, start + offset);
                    match &value {
                        Value::Str(s) => text.push_str(s),
                        other => text.push_str(&render_display(other, &self.checked.world)),
                    }
                }
                self.set_reg(base, dst, Value::str(text));
            }
            Op::Format(dst, src, spec) => {
                let value = self.read_reg(base, src);
                let spec = self.program.specs[spec as usize];
                let text = format_value(&value, &spec, &self.checked.world);
                self.set_reg(base, dst, Value::str(text));
            }

            Op::IsVariant(dst, src, enm, variant) => {
                #[cfg(not(target_family = "wasm"))]
                let native = match self.resolved_slot(base + src as usize) {
                    Slot::Native(value) => value.enum_tag(),
                    _ => None,
                };
                #[cfg(not(target_family = "wasm"))]
                let hit = native.map_or_else(
                    || {
                        matches!(
                            self.read_reg(base, src),
                            Value::Enum { id, variant: v, .. } if id == enm && v == variant
                        )
                    },
                    |(id, actual)| id == enm && actual == variant,
                );
                #[cfg(target_family = "wasm")]
                let hit = matches!(
                    self.read_reg(base, src),
                    Value::Enum { id, variant: v, .. } if id == enm && v == variant
                );
                self.set_bool(base, dst, hit);
            }
            Op::Some(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
            ) => {
                let inner = self.read_reg(base, src);
                let value = Value::Enum {
                    id: self.checked.world.option,
                    variant: 0,
                    payload: Heap::new(vec![inner]),
                };
                self.set_reg(base, dst, value);
            }
            Op::Some(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => {
                let inner = self.take_reg(base, src);
                let value = Value::Enum {
                    id: self.checked.world.option,
                    variant: 0,
                    payload: Heap::new(vec![inner]),
                };
                self.set_reg(base, dst, value);
            }
            Op::None(dst) => {
                let value = Value::Enum {
                    id: self.checked.world.option,
                    variant: 1,
                    payload: Heap::new(Vec::new()),
                };
                self.set_reg(base, dst, value);
            }
            Op::IterLen(dst, src) => {
                let len = match self.resolved_slot(base + src as usize) {
                    #[cfg(not(target_family = "wasm"))]
                    Slot::Native(crate::native::NativeObject::IntList(list)) => list.values().len(),
                    _ => iter_len(&self.read_reg(base, src)),
                };
                self.set_int(base, dst, len as i64);
            }
            Op::IterAdvance(dst, src) => {
                let at = match self.read_reg(base, dst) {
                    Value::Int(at) => at as usize,
                    other => unreachable!("a loop cursor is an Int, not {other:?}"),
                };
                let next = iter_advance(&self.read_reg(base, src), at);
                self.set_reg(base, dst, Value::Int(next as i64));
            }
            Op::IterElem(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
                at,
            ) => {
                let at = self.read_int(base, at);
                let value = match self.resolved_slot(base + src as usize) {
                    #[cfg(not(target_family = "wasm"))]
                    Slot::Native(crate::native::NativeObject::IntList(list)) => {
                        Value::Int(list.values()[at as usize])
                    }
                    _ => iter_element(&self.read_reg(base, src), at as usize),
                };
                self.set_reg(base, dst, value);
            }
            Op::IterElem(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
                at,
            ) => {
                let at = self.read_int(base, at);
                #[cfg(not(target_family = "wasm"))]
                if matches!(self.regs[base + src as usize], Slot::Native(_)) {
                    let slot = self.move_reg(base, src);
                    self.regs[base + src as usize] = Slot::Direct(self.materialize(slot));
                }
                let value = match &mut self.regs[base + src as usize] {
                    Slot::Direct(value) => take_iter_element(value, at as usize),
                    Slot::Cell(cell) => take_iter_element(&mut cell.borrow_mut(), at as usize),
                    Slot::Borrowed(_) | Slot::BorrowedPlace { .. } => {
                        unreachable!("a consuming iterator cannot borrow its collection")
                    }
                    Slot::Int(_) | Slot::Float(_) | Slot::Bool(_) | Slot::Unit => {
                        unreachable!("an iterable survived checking as a scalar")
                    }
                    #[cfg(not(target_family = "wasm"))]
                    Slot::Native(_) => unreachable!("native iterables are materialized"),
                    Slot::Uninit => unreachable!("the iterator binding is initialized"),
                };
                self.set_reg(base, dst, value);
            }
            Op::Panic(message) => {
                let Value::Str(text) = self.read_reg(base, message) else {
                    unreachable!()
                };
                return Err(self.raise_boxed(module, span, text.to_string()));
            }
            Op::Assign(..)
            | Op::Load(..)
            | Op::Store(..)
            | Op::WritePath(..)
            | Op::Decompose(..)
            | Op::ReadPath(..)
            | Op::Some(..)
            | Op::IterElem(..) => unreachable!("verified operand domain"),
            Op::Unreachable => unreachable!("a diverging operand never continues"),
        }
        Ok(None)
    }

    fn compare(
        &mut self,
        base: usize,
        dst: Reg,
        a: Reg,
        b: Reg,
        test: fn(std::cmp::Ordering) -> bool,
    ) {
        let ordering = self.scalar_ordering(base, a, b).unwrap_or_else(|| {
            compare_values(
                self.world().desc,
                &self.read_reg(base, a),
                &self.read_reg(base, b),
            )
        });
        self.set_bool(base, dst, test(ordering));
    }

    fn int_op(
        &mut self,
        base: usize,
        dst: Reg,
        operands: (Reg, Reg),
        site: Site,
        symbol: &str,
        op: fn(i64, i64) -> Option<i64>,
    ) -> Trap<()> {
        let (a, b) = operands;
        let (Site { module, span }, _) = (site, ());
        let (x, y) = (self.read_int(base, a), self.read_int(base, b));
        match op(x, y) {
            Some(value) => {
                self.set_int(base, dst, value);
                Ok(())
            }
            None => Err(self.raise_boxed(module, span, format!("Int overflow in `{symbol}`"))),
        }
    }

    fn int_div(
        &mut self,
        base: usize,
        dst: Reg,
        operands: (Reg, Reg),
        site: Site,
        remainder: bool,
    ) -> Trap<()> {
        let (a, b) = operands;
        let Site { module, span } = site;
        let (x, y) = (self.read_int(base, a), self.read_int(base, b));
        if y == 0 {
            let what = if remainder { "modulo" } else { "division" };
            return Err(self.raise_boxed(module, span, format!("{what} by zero")));
        }
        // `MIN % -1` is 0, and 0 is an `Int`: `checked_rem` refuses it only
        // because the instruction it shares with division traps on the
        // quotient. Overflow traps; arithmetic that fits does not
        // ([ADR-0013](../../../../docs/decisions/0013-numeric-semantics.md)).
        let value = if remainder {
            Some(x.wrapping_rem(y))
        } else {
            x.checked_div(y)
        };
        match value {
            Some(value) => {
                self.set_int(base, dst, value);
                Ok(())
            }
            None => {
                let what = if remainder { "%" } else { "/" };
                Err(self.raise_boxed(module, span, format!("Int overflow in `{what}`")))
            }
        }
    }

    fn int_imm(
        &mut self,
        base: usize,
        dst: Reg,
        operand: (Reg, i64),
        site: Site,
        symbol: &str,
        op: fn(i64, i64) -> Option<i64>,
    ) -> Trap<()> {
        let (src, value) = operand;
        let lhs = self.read_int(base, src);
        match op(lhs, value) {
            Some(result) => {
                self.set_int(base, dst, result);
                Ok(())
            }
            None => Err(self.raise_boxed(
                site.module,
                site.span,
                format!("Int overflow in `{symbol}`"),
            )),
        }
    }

    fn int_div_imm(
        &mut self,
        base: usize,
        dst: Reg,
        src: Reg,
        value: i64,
        site: Site,
        remainder: bool,
    ) -> Trap<()> {
        let lhs = self.read_int(base, src);
        if value == 0 {
            let what = if remainder { "modulo" } else { "division" };
            return Err(self.raise_boxed(site.module, site.span, format!("{what} by zero")));
        }
        let result = if remainder {
            Some(lhs.wrapping_rem(value))
        } else {
            lhs.checked_div(value)
        };
        match result {
            Some(result) => {
                self.set_int(base, dst, result);
                Ok(())
            }
            None => {
                let what = if remainder { "%" } else { "/" };
                Err(self.raise_boxed(site.module, site.span, format!("Int overflow in `{what}`")))
            }
        }
    }

    fn float_op(
        &mut self,
        base: usize,
        dst: Reg,
        a: Reg,
        b: Reg,
        op: BinOp,
        site: Site,
    ) -> Trap<()> {
        let (x, y) = (self.read_float(base, a), self.read_float(base, b));
        let value = float_binary(op, x, y)
            .map_err(|message| self.raise_boxed(site.module, site.span, message.into()))?;
        self.set_float(base, dst, value);
        Ok(())
    }
}

impl fmt::Debug for Vm<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Vm").finish_non_exhaustive()
    }
}

impl Drop for Vm<'_> {
    fn drop(&mut self) {
        self.observe_separations(None);
        heap::deactivate_frame();
        // The scheduler is gone. The fields drop after this body: the guest
        // tasks' heaps hand their queues to the orphaned queue as they finish,
        // and every value the machine itself still holds defers into the
        // teardown task, which drops last and takes the synthetic turns.
        self.teardown.0.activate();
    }
}

impl Host for Vm<'_> {
    fn world(&self) -> &world::World {
        &self.checked.world
    }

    fn driver(&mut self) -> &mut dyn crate::runtime::RuntimeDriver {
        let key = self.current_key();
        self.driver
            .observation_task(Some(crate::runtime::observations::Task {
                slot: key.slot,
                generation: key.generation,
            }));
        &mut self.driver
    }

    fn raise(&self, module: ModuleId, span: Span, message: String) -> Box<Panic> {
        self.raise_boxed(module, span, message)
    }
}

/// The heap task teardown runs under. Retiring it moves whatever the machine's
/// own fields deferred onto the orphaned queue, and then it takes synthetic
/// turns under the scheduler's bound until that queue is empty ([ADR-0140]).
struct Teardown(TaskContext);

impl Drop for Teardown {
    fn drop(&mut self) {
        self.0.finish();
        while heap::orphaned_deferred_remains() {
            drain_deferred(DEFERRED_DROP_BUDGET);
        }
    }
}

impl From<Site> for FailureSite {
    fn from(site: Site) -> Self {
        Self::Source {
            module: site.module,
            span: site.span,
        }
    }
}

fn parameter_drops(args: &[Slot]) -> Vec<CleanupDrop> {
    args.iter()
        .enumerate()
        .rev()
        .filter(|(_, slot)| !matches!(slot, Slot::Borrowed(_) | Slot::BorrowedPlace { .. }))
        .map(|(slot, _)| CleanupDrop {
            slot: slot as u32,
            moved: Vec::new(),
        })
        .collect()
}

#[cfg(test)]
mod depth_tests;

#[cfg(test)]
mod tests;
