//! The machine: one dispatch loop over an explicit frame stack.
//!
//! Guest frames are data, not Rust stack frames: a call pushes a window onto
//! one contiguous register stack and keeps looping. That is what makes a
//! context switch nothing but returning to the loop, which is how green threads
//! will work without any assembly ([docs/design/concurrency.md]).

use crate::interp::value::ValueProjection;
use crate::runtime::RuntimeDriver;
use crate::runtime::observations::CrossingSite;
use crate::vm::code::{Mode as OperandMode, Operand, Place};

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::rc::Rc;

use crate::ast::BinOp;
use crate::check::types::{ConstId, FnId, ModuleId};
use crate::check::{Checked, world};
use crate::execution::{
    CallDepth, CallOwnership, CallableIdentity, DepthRefusal, ExecutionProfile, FailureCause,
    FailureSite,
};
use crate::interp::builtins::{Host, RetainMask};
use crate::interp::heap::{self, FrameContext, TaskContext};
use crate::interp::value::{
    Capture, ChanSender, ChanState, ClosureValue, Heap, MapKey, TaskKey, TaskResult, Value,
    WzBytes, WzList, WzMap, WzSet, argument_plan, checked_float, cleanup_plan, cleanup_values,
    compare_values, drain_deferred, float_binary, format_value, iter_advance, iter_element,
    iter_len, range_slice_bounds, render_display, slice_list, take_iter_element, values_equal,
};
use crate::interp::{CallAdmission, Panic, StackEntry};
use crate::span::Span;
use crate::vm::code::*;

/// Reductions a green thread runs before the scheduler takes its turn back.
/// Counted at call entries and loop back-edges, BEAM-style: straight-line code
/// between them is finite, so latency is bounded without a per-opcode cost
/// ([docs/design/concurrency.md]).
const FUEL: u32 = 4000;
const DEFERRED_DROP_BUDGET: usize = 256;

const DEADLOCK: &str = "every task is blocked: the program cannot make progress";
const TASK_SCOPE_EXITED: &str = "joined a task after the scope that started it exited";

#[cfg(test)]
mod depth_tests;

fn chan_of(handle: &Value) -> Heap<RefCell<ChanState>> {
    match handle {
        Value::Chan(state) => state.clone(),
        other => unreachable!("a channel op takes a channel, found {other:?}"),
    }
}

type Trap<T> = Result<T, Box<Panic>>;

/// Where an instruction is, for the panic it might raise.
#[derive(Clone, Copy)]
struct Site {
    module: ModuleId,
    span: Span,
}

impl From<Site> for FailureSite {
    fn from(site: Site) -> Self {
        Self::Source {
            module: site.module,
            span: site.span,
        }
    }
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
            Value::Int(value) => Slot::Int(value),
            Value::Float(value) => Slot::Float(value),
            Value::Bool(value) => Slot::Bool(value),
            Value::Unit => Slot::Unit,
            value => Slot::Direct(value),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// The result count below which a scope does not look for settled results.
const SETTLE_FLOOR: usize = 16;

pub struct Vm<'a> {
    /// Declared first so it drops first: what the machine's own fields
    /// retire afterwards is freed, since no instruction runs again.
    _running: heap::RunningMachine,
    program: &'a Program,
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
    checked: &'a Checked,
    driver: super::coverage::Driver<'a>,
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
    native: Option<&'a crate::native::NativeProgram>,
    /// Declared last so it drops last: every other field drops while it is the
    /// active heap task and defers its remainder into this task's queue.
    teardown: Teardown,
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

impl<'a> Vm<'a> {
    pub fn new(
        program: &'a Program,
        checked: &'a Checked,
        driver: &'a mut dyn crate::runtime::RuntimeDriver,
    ) -> Result<Self, crate::interp::ExecutionError> {
        Self::new_with_profile(program, checked, driver, ExecutionProfile::default())
    }

    pub fn new_with_profile(
        program: &'a Program,
        checked: &'a Checked,
        driver: &'a mut dyn crate::runtime::RuntimeDriver,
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

    fn new_validated_with_profile(
        program: &'a Program,
        checked: &'a Checked,
        driver: &'a mut dyn crate::runtime::RuntimeDriver,
        profile: ExecutionProfile,
    ) -> Self {
        let root_heap = TaskContext::new(true);
        let observing = driver.observing();
        Vm {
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

    #[cfg(not(target_family = "wasm"))]
    pub fn new_native(
        program: &'a Program,
        checked: &'a Checked,
        driver: &'a mut dyn crate::runtime::RuntimeDriver,
        native: &'a crate::native::NativeProgram,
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
        program: &'a Program,
        checked: &'a Checked,
        driver: &'a mut dyn crate::runtime::RuntimeDriver,
        native: &'a crate::native::NativeProgram,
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

    // ---- frames ----

    fn push_frame(
        &mut self,
        body: BodyId,
        args: Vec<Value>,
        captures: Vec<Capture>,
        ret: Ret,
        site: Site,
        admission: CallAdmission,
    ) -> Trap<()> {
        let args = args.into_iter().map(Slot::from_value).collect();
        self.push_frame_slots(body, args, captures, ret, site, admission)
    }

    fn push_frame_slots(
        &mut self,
        body: BodyId,
        args: Vec<Slot>,
        captures: Vec<Capture>,
        ret: Ret,
        site: Site,
        admission: CallAdmission,
    ) -> Trap<()> {
        let failure_site = if ret.caller_base == usize::MAX {
            FailureSite::HostEntry
        } else {
            site.into()
        };
        let (ownership, refusal) = match self.task_mut(self.current).depth.enter(admission) {
            Ok(ownership) => (ownership, None),
            Err(refusal) => (CallOwnership::Refused, Some(refusal)),
        };
        if admission == CallAdmission::Guest {
            let anchor = if ret.caller_base == usize::MAX {
                Some(super::coverage::CodeAnchor {
                    body: body.0,
                    pc: None,
                })
            } else {
                self.frames.last().and_then(|frame| frame.observed_anchor)
            };
            if let (Some(collector), Some(anchor)) = (&mut self.coverage, anchor) {
                collector.observe(
                    anchor,
                    super::code::FailureSiteKind::ResourceLimit,
                    "boundary",
                    if refusal.is_some() { "failed" } else { "clear" },
                );
            }
        }
        if refusal.is_none() {
            self.fuel = self.fuel.saturating_sub(1);
        }
        self.push_owned_frame(body, args, captures, ret, site, ownership);
        if admission == CallAdmission::Cleanup {
            self.frames.last_mut().expect("close frame").observed_call = None;
        }
        if let Some(refusal) = refusal {
            return Err(self.depth_failure(refusal, self.current_key(), body, failure_site));
        }
        Ok(())
    }

    fn push_owned_frame(
        &mut self,
        body: BodyId,
        args: Vec<Slot>,
        captures: Vec<Capture>,
        ret: Ret,
        site: Site,
        ownership: CallOwnership,
    ) {
        let Ret {
            dst,
            caller_base,
            writebacks,
            named,
            cache_const,
        } = ret;
        let info = self.program.body(body);
        let base = self.regs.len();
        let entry_params = Some(args.len());
        let cells: HashSet<u32> = info.cells.iter().copied().collect();
        for _ in 0..info.registers {
            self.regs.push(Slot::Uninit);
        }
        if cache_const.is_some() {
            self.const_frames += 1;
        }
        self.frames.push(Frame {
            heap: FrameContext::new(info.reuse_capacity as usize),
            ownership,
            body,
            observed_anchor: None,
            observed_call: if self.coverage.is_some() && caller_base != usize::MAX {
                self.frames.last().and_then(|frame| frame.observed_anchor)
            } else {
                None
            },
            cleanup_observation: None,
            base,
            pc: 0,
            dst,
            caller_base,
            captures,
            cells,
            writebacks,
            named,
            cache_const,
            persistent_slots: None,
            cleanup: None,
            deferred: None,
            entry_params,
            plan: 0,
            taken: Vec::new(),
            call_site: site,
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
        for (index, slot) in args.into_iter().enumerate() {
            let index = index as u32;
            if self
                .frames
                .last()
                .expect("new frame")
                .cells
                .contains(&index)
            {
                let value = self.materialize(slot);
                self.write_slot(base, index, value);
            } else {
                self.regs[base + index as usize] = slot;
            }
        }
    }

    fn depth_failure(
        &self,
        refusal: DepthRefusal,
        task: TaskKey,
        body: BodyId,
        site: FailureSite,
    ) -> Box<Panic> {
        let info = self.program.body(body);
        let cause = refusal.at(
            task,
            site,
            CallableIdentity {
                module: info.module,
                span: info.span,
                name: info.name.clone(),
            },
        );
        let (module, span) = match site {
            FailureSite::Source { module, span } => (module, span),
            FailureSite::HostEntry => (info.module, info.span),
        };
        let mut failure = self.raise_boxed(module, span, cause.to_string());
        failure.cause = FailureCause::ResourceLimit(cause);
        failure.unwind_module = info.module;
        failure.unwind_span = info.span;
        failure
    }

    fn write_slot(&mut self, base: usize, slot: u32, value: Value) {
        self.write_slot_slot(base, slot, Slot::from_value(value));
    }

    fn write_slot_slot(&mut self, base: usize, slot: u32, held: Slot) {
        let is_cell = self
            .frames
            .last()
            .is_some_and(|frame| frame.base == base && frame.cells.contains(&slot));
        if is_cell {
            let value = self.materialize(held);
            let entry = &mut self.regs[base + slot as usize];
            match entry {
                Slot::Cell(cell) => *cell.borrow_mut() = value,
                _ => *entry = Slot::Cell(Heap::new(RefCell::new(value))),
            }
            return;
        }
        let entry = &mut self.regs[base + slot as usize];
        *entry = held;
    }

    fn read_reg(&self, base: usize, reg: Reg) -> Value {
        self.read_absolute(base + reg as usize)
    }

    fn clone_absolute_slot(&self, slot: usize) -> Slot {
        match self.resolved_slot(slot) {
            Slot::Int(value) => Slot::Int(*value),
            Slot::Float(value) => Slot::Float(*value),
            Slot::Bool(value) => Slot::Bool(*value),
            Slot::Unit => Slot::Unit,
            Slot::Direct(value) => Slot::Direct(value.clone()),
            #[cfg(not(target_family = "wasm"))]
            Slot::Native(value) => Slot::Native(value.clone()),
            Slot::Cell(cell) => Slot::from_value(cell.borrow().clone()),
            Slot::BorrowedPlace { owner, path } => {
                Slot::from_value(self.read_borrowed_place(*owner, path))
            }
            Slot::Borrowed(_) => unreachable!("resolved slots are not borrowed"),
            Slot::Uninit => unreachable!("the checker guarantees definite assignment"),
        }
    }

    fn read_borrowed_place(
        &self,
        owner: usize,
        path: &[crate::interp::value::ValueProjection],
    ) -> Value {
        match self.resolved_slot(owner) {
            Slot::Direct(value) => value.copy_selected(path),
            Slot::Cell(cell) => cell.borrow().copy_selected(path),
            #[cfg(not(target_family = "wasm"))]
            Slot::Native(value) => value.clone().into_value().copy_selected(path),
            _ => None,
        }
        .expect("a verified field borrow reaches its live selected value")
    }

    fn borrow_place(&mut self, base: usize, dst: Reg, src: Reg, path: u32, site: Site) -> Trap<()> {
        let projections = &self.program.paths[path as usize];
        let mut fields = Vec::new();
        let mut owner = base + src as usize;
        loop {
            match &self.regs[owner] {
                Slot::Borrowed(parent) => owner = *parent,
                Slot::BorrowedPlace {
                    owner: parent,
                    path: prefix,
                } => {
                    let mut combined = prefix.clone();
                    combined.append(&mut fields);
                    fields = combined;
                    owner = *parent;
                }
                _ => break,
            }
        }
        fields = self.resolve_projection_slot(owner, &fields, projections, base, site)?;
        self.regs[base + dst as usize] = Slot::BorrowedPlace {
            owner,
            path: fields,
        };
        Ok(())
    }

    fn read_absolute(&self, slot: usize) -> Value {
        match self.resolved_slot(slot) {
            Slot::Int(value) => Value::Int(*value),
            Slot::Float(value) => Value::Float(*value),
            Slot::Bool(value) => Value::Bool(*value),
            Slot::Unit => Value::Unit,
            Slot::Direct(value) => value.clone(),
            #[cfg(not(target_family = "wasm"))]
            Slot::Native(value) => value.clone().into_value(),
            Slot::Cell(cell) => cell.borrow().clone(),
            Slot::BorrowedPlace { owner, path } => self.read_borrowed_place(*owner, path),
            Slot::Borrowed(_) => unreachable!("resolved slots are not borrowed"),
            Slot::Uninit => unreachable!("the checker guarantees definite assignment"),
        }
    }

    fn read_int(&self, base: usize, reg: Reg) -> i64 {
        self.read_absolute_int(base + reg as usize)
    }

    fn read_absolute_int(&self, slot: usize) -> i64 {
        match self.resolved_slot(slot) {
            Slot::Int(value) => *value,
            Slot::Direct(Value::Int(value)) => *value,
            Slot::BorrowedPlace { owner, path } => match self.read_borrowed_place(*owner, path) {
                Value::Int(value) => value,
                _ => unreachable!("a verified scalar field borrow has its declared representation"),
            },
            Slot::Cell(cell) => match &*cell.borrow() {
                Value::Int(value) => *value,
                _ => unreachable!("an Int register survived checking with another value"),
            },
            _ => unreachable!("an Int register survived checking with another slot kind"),
        }
    }

    fn read_float(&self, base: usize, reg: Reg) -> f64 {
        self.read_absolute_float(base + reg as usize)
    }

    fn read_absolute_float(&self, slot: usize) -> f64 {
        match self.resolved_slot(slot) {
            Slot::Float(value) => *value,
            Slot::Direct(Value::Float(value)) => *value,
            Slot::BorrowedPlace { owner, path } => match self.read_borrowed_place(*owner, path) {
                Value::Float(value) => value,
                _ => unreachable!("a verified scalar field borrow has its declared representation"),
            },
            Slot::Cell(cell) => match &*cell.borrow() {
                Value::Float(value) => *value,
                _ => unreachable!("a Float register survived checking with another value"),
            },
            _ => unreachable!("a Float register survived checking with another slot kind"),
        }
    }

    fn read_bool(&self, base: usize, reg: Reg) -> bool {
        self.read_absolute_bool(base + reg as usize)
    }

    fn read_absolute_bool(&self, slot: usize) -> bool {
        match self.resolved_slot(slot) {
            Slot::Bool(value) => *value,
            Slot::Direct(Value::Bool(value)) => *value,
            Slot::BorrowedPlace { owner, path } => match self.read_borrowed_place(*owner, path) {
                Value::Bool(value) => value,
                _ => unreachable!("a verified scalar field borrow has its declared representation"),
            },
            Slot::Cell(cell) => match &*cell.borrow() {
                Value::Bool(value) => *value,
                _ => unreachable!("a Bool register survived checking with another value"),
            },
            _ => unreachable!("a Bool register survived checking with another slot kind"),
        }
    }

    fn resolved_slot(&self, mut slot: usize) -> &Slot {
        loop {
            match &self.regs[slot] {
                Slot::Borrowed(owner) => slot = *owner,
                value => return value,
            }
        }
    }

    fn scalar_equal(&self, base: usize, a: Reg, b: Reg) -> Option<bool> {
        match (
            self.resolved_slot(base + a as usize),
            self.resolved_slot(base + b as usize),
        ) {
            (Slot::Int(a), Slot::Int(b)) => Some(a == b),
            (Slot::Float(a), Slot::Float(b)) => Some(a == b),
            (Slot::Bool(a), Slot::Bool(b)) => Some(a == b),
            (Slot::Unit, Slot::Unit) => Some(true),
            _ => None,
        }
    }

    fn native_variant_difference(&self, base: usize, a: Reg, b: Reg) -> Option<bool> {
        #[cfg(not(target_family = "wasm"))]
        fn tag(slot: &Slot) -> Option<(crate::check::types::EnumId, u32)> {
            match slot {
                Slot::Native(value) => value.enum_tag(),
                Slot::Direct(Value::Enum { id, variant, .. }) => Some((*id, *variant)),
                _ => None,
            }
        }

        #[cfg(not(target_family = "wasm"))]
        {
            let a = tag(self.resolved_slot(base + a as usize))?;
            let b = tag(self.resolved_slot(base + b as usize))?;
            (a != b).then_some(false)
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = (base, a, b);
            None
        }
    }

    fn scalar_ordering(&self, base: usize, a: Reg, b: Reg) -> Option<std::cmp::Ordering> {
        match (
            self.resolved_slot(base + a as usize),
            self.resolved_slot(base + b as usize),
        ) {
            (Slot::Int(a), Slot::Int(b)) => Some(a.cmp(b)),
            (Slot::Float(a), Slot::Float(b)) => a.partial_cmp(b),
            (Slot::Bool(a), Slot::Bool(b)) => Some(a.cmp(b)),
            (Slot::Unit, Slot::Unit) => Some(std::cmp::Ordering::Equal),
            _ => None,
        }
    }

    fn set_reg(&mut self, base: usize, reg: Reg, value: Value) {
        let entry = &mut self.regs[base + reg as usize];
        match entry {
            Slot::Cell(cell) => *cell.borrow_mut() = value,
            _ => *entry = Slot::from_value(value),
        }
    }

    fn set_slot(&mut self, base: usize, reg: Reg, slot: Slot) {
        let at = base + reg as usize;
        if matches!(self.regs[at], Slot::Cell(_)) {
            let value = self.materialize(slot);
            let Slot::Cell(cell) = &self.regs[at] else {
                unreachable!()
            };
            *cell.borrow_mut() = value;
        } else {
            self.regs[at] = slot;
        }
    }

    fn set_int(&mut self, base: usize, reg: Reg, value: i64) {
        self.set_slot(base, reg, Slot::Int(value));
    }

    fn set_float(&mut self, base: usize, reg: Reg, value: f64) {
        self.set_slot(base, reg, Slot::Float(value));
    }

    fn set_bool(&mut self, base: usize, reg: Reg, value: bool) {
        self.set_slot(base, reg, Slot::Bool(value));
    }

    fn materialize(&self, slot: Slot) -> Value {
        match slot {
            Slot::Int(value) => Value::Int(value),
            Slot::Float(value) => Value::Float(value),
            Slot::Bool(value) => Value::Bool(value),
            Slot::Unit => Value::Unit,
            Slot::Direct(value) => value,
            #[cfg(not(target_family = "wasm"))]
            Slot::Native(value) => value.into_value(),
            Slot::Cell(cell) => cell.borrow().clone(),
            Slot::Borrowed(owner) => self.read_absolute(owner),
            Slot::BorrowedPlace { owner, path } => self.read_borrowed_place(owner, &path),
            Slot::Uninit => unreachable!("an initialized slot is materialized"),
        }
    }

    fn slot_value(&self, slot: &Slot) -> Value {
        match slot {
            Slot::Int(value) => Value::Int(*value),
            Slot::Float(value) => Value::Float(*value),
            Slot::Bool(value) => Value::Bool(*value),
            Slot::Unit => Value::Unit,
            Slot::Direct(value) => value.clone(),
            #[cfg(not(target_family = "wasm"))]
            Slot::Native(value) => value.clone().into_value(),
            Slot::Cell(cell) => cell.borrow().clone(),
            Slot::Borrowed(owner) => self.read_absolute(*owner),
            Slot::BorrowedPlace { owner, path } => self.read_borrowed_place(*owner, path),
            Slot::Uninit => unreachable!("an initialized slot is read"),
        }
    }

    fn move_reg(&mut self, base: usize, reg: Reg) -> Slot {
        let at = base + reg as usize;
        match std::mem::replace(&mut self.regs[at], Slot::Uninit) {
            Slot::Cell(cell) => {
                let value = std::mem::replace(&mut *cell.borrow_mut(), Value::unit());
                self.regs[at] = Slot::Cell(cell);
                Slot::from_value(value)
            }
            slot => slot,
        }
    }

    /// Moves a register's value out, leaving a hole.
    ///
    /// Only for a register the compiler knows is dead: an argument window
    /// after the call reads it, a place after ownership passes to the callee.
    fn take_reg(&mut self, base: usize, reg: Reg) -> Value {
        let slot = self.move_reg(base, reg);
        self.materialize(slot)
    }

    /// Takes a cleanup owner out of its place, emptying a captured cell rather
    /// than copying out of it. The checker's drop tables name owners, so both
    /// backends must consume them alike: a copy left beside the value would
    /// hand `close` a second reference the interpreter never makes.
    fn take_cleanup_reg(&mut self, base: usize, reg: Reg) -> Value {
        let at = base + reg as usize;
        match std::mem::replace(&mut self.regs[at], Slot::Uninit) {
            Slot::Cell(cell) => {
                let value = std::mem::replace(&mut *cell.borrow_mut(), Value::unit());
                self.regs[at] = Slot::Cell(cell);
                value
            }
            Slot::Borrowed(_) | Slot::BorrowedPlace { .. } => {
                unreachable!("cleanup owners are not borrowed")
            }
            slot => self.materialize(slot),
        }
    }

    fn take_root(&mut self, frame: usize, root: Root) -> Value {
        let slot = self.take_root_slot(frame, root);
        self.materialize(slot)
    }

    fn take_root_slot(&mut self, frame: usize, root: Root) -> Slot {
        let f = &mut self.frames[frame];
        match root {
            Root::Local(slot) => {
                let base = f.base;
                self.move_reg(base, slot)
            }
            Root::Capture(index) => Slot::from_value(f.captures[index as usize].take()),
        }
    }

    fn read_root(&self, frame: usize, root: Root) -> Value {
        self.materialize(self.read_root_slot(frame, root))
    }

    fn read_root_slot(&self, frame: usize, root: Root) -> Slot {
        let f = &self.frames[frame];
        match root {
            Root::Local(slot) => self.clone_absolute_slot(f.base + slot as usize),
            Root::Capture(index) => Slot::from_value(f.captures[index as usize].read()),
        }
    }

    fn write_root(&mut self, root: Root, value: Value) {
        self.write_root_slot(root, Slot::from_value(value));
    }

    fn write_root_slot(&mut self, root: Root, slot: Slot) {
        let index = self.frames.len() - 1;
        let base = self.frames[index].base;
        match root {
            Root::Local(root) => self.write_slot_slot(base, root, slot),
            Root::Capture(capture) => match &self.frames[index].captures[capture as usize] {
                Capture::Cell(cell) => *cell.borrow_mut() = self.materialize(slot),
                Capture::Snapshot(_) => unreachable!("the checker rejects snapshot mutation"),
            },
        }
    }

    // ---- the loop ----

    /// Runs one body as the program's first green thread, and keeps the
    /// scheduler turning until that thread is done.
    fn run_root(&mut self, body: BodyId, args: Vec<Value>) -> Trap<Value> {
        let info = self.program.body(body);
        let (module, span) = (info.module, info.span);
        assert_eq!(
            args.len(),
            info.params.len(),
            "the root frame takes exactly the parameters its body declares"
        );
        let entry = self.push_frame(
            body,
            args,
            Vec::new(),
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: false,
                cache_const: None,
            },
            Site { module, span },
            CallAdmission::Guest,
        );
        if let Err(failure) = entry {
            self.begin_unwind(failure);
        }
        self.run_scheduled(Site { module, span })
    }

    fn run_scheduled(&mut self, root_site: Site) -> Trap<Value> {
        loop {
            if let Some(panic) = self.root_failure.take() {
                return Err(panic);
            }
            let step = self.step();
            if self
                .matrix_refusal()
                .is_some_and(|refusal| refusal.cleanup_incomplete)
            {
                let bodies = self.unfinished_bodies();
                self.matrix_control
                    .as_mut()
                    .expect("matrix control")
                    .unfinished(bodies);
                return Err(self.raise_boxed(
                    root_site.module,
                    root_site.span,
                    "matrix cleanup step limit reached".to_string(),
                ));
            }
            match step {
                Ok(Some(value)) if self.frames.is_empty() => {
                    if self.current == 0 {
                        return Ok(value);
                    }
                    let site = root_site;
                    if self.task(self.current).cancelling {
                        let panic = self.cancellation(site);
                        self.fail_task(panic)?;
                    } else {
                        self.finish_task(value, site)?;
                    }
                }
                Ok(_) => {}
                Err(panic) => {
                    let site = Site {
                        module: panic.module,
                        span: panic.span,
                    };
                    if panic.cause.termination().is_some()
                        && self.termination_owner == Some(self.current)
                    {
                        self.start_global_exit(panic);
                        if let Some(panic) = self.root_failure.take() {
                            return Err(panic);
                        }
                        self.schedule(site)?;
                    } else if self.task(self.current).global_cancel {
                        self.absorb_global_signal(*panic);
                        if self.current == 0 {
                            self.start_exit(0, TaskExit::GlobalRoot);
                        } else {
                            self.start_exit(self.current, TaskExit::Child);
                        }
                        if let Some(panic) = self.root_failure.take() {
                            return Err(panic);
                        }
                        self.schedule(site)?;
                    } else if self.current == 0 {
                        self.start_exit(0, TaskExit::Root(panic));
                        if let Some(panic) = self.root_failure.take() {
                            return Err(panic);
                        }
                        self.schedule(site)?;
                    } else {
                        self.fail_task(panic)?;
                    }
                }
            }
        }
    }

    fn pop_frame(&mut self) -> Frame {
        let mut frame = self.frames.pop().expect("a frame");
        if frame.cache_const.is_some() {
            self.const_frames -= 1;
        }
        if let Some(slots) = frame.persistent_slots {
            debug_assert_eq!(frame.base, 0);
            debug_assert_eq!(frame.caller_base, usize::MAX);
            let slots = self
                .regs
                .get(..slots)
                .expect("a resumed main has one register per logical local")
                .iter()
                .map(|slot| match slot {
                    Slot::Uninit => None,
                    Slot::Int(value) => Some(Value::Int(*value)),
                    Slot::Float(value) => Some(Value::Float(*value)),
                    Slot::Bool(value) => Some(Value::Bool(*value)),
                    Slot::Unit => Some(Value::Unit),
                    Slot::Direct(value) => Some(value.clone()),
                    #[cfg(not(target_family = "wasm"))]
                    Slot::Native(value) => Some(value.clone().into_value()),
                    Slot::Cell(cell) => Some(cell.borrow().clone()),
                    Slot::Borrowed(owner) => Some(self.read_absolute(*owner)),
                    Slot::BorrowedPlace { owner, path } => {
                        Some(self.read_borrowed_place(*owner, path))
                    }
                })
                .collect();
            self.saved_main = Some(MainState { slots });
        }
        self.regs.truncate(frame.base);
        frame.heap.finish();
        if let Some(caller) = self.frames.last() {
            caller.heap.activate();
        } else {
            heap::deactivate_frame();
        }
        if frame.named {
            Rc::make_mut(&mut self.stack).pop();
        }
        frame
    }

    fn unwind_frames(&mut self) {
        while !self.frames.is_empty() {
            let frame = self.pop_frame();
            frame
                .ownership
                .retire(&mut self.task_mut(self.current).depth);
        }
    }

    fn begin_unwind(&mut self, panic: Box<Panic>) {
        #[cfg(not(target_family = "wasm"))]
        self.export_resident_native();
        if panic.cause.termination().is_some() && !self.terminating {
            self.terminating = true;
            self.termination_owner = Some(self.current);
            self.cancel_machine(self.current);
        }
        self.cancel_open_children(self.current);
        let site = Site {
            module: panic.unwind_module,
            span: panic.unwind_span,
        };
        let cleanup_owner = self
            .frames
            .iter()
            .rposition(|frame| frame.cleanup.is_some())
            .map(|index| index + 1);
        let mut observed_failure = None;
        let (primary, target_depth, resume) = match cleanup_owner {
            Some(depth) => {
                let owner = &mut self.frames[depth - 1];
                let primary = match owner.deferred.take() {
                    Some(mut primary) => {
                        observed_failure =
                            self.coverage.as_ref().map(|_| ObservedFailure::of(&panic));
                        attach_failure(&mut primary, *panic);
                        primary
                    }
                    None => panic,
                };
                (primary, depth, UnwindResume::CleanupOp)
            }
            None => (panic, 0, UnwindResume::Escape),
        };
        let cursor = self.entry_unwind_cursor(site);
        self.unwind = Some(Unwind {
            primary,
            contexts: vec![UnwindContext {
                observed_failure,
                target_depth,
                resume,
                cursor,
            }],
            waiting: None,
            shield_depth: self.task(self.current).open.len(),
        });
    }

    /// The unwinding frame's current plan: the argument owners it has taken,
    /// newest first, then the plan's entries.
    fn unwind_cursor(&mut self, site: Site) -> FrameUnwind {
        let frame = self.frames.last_mut().expect("frame being unwound");
        let drops = std::mem::take(&mut frame.taken)
            .into_iter()
            .rev()
            .map(|slot| CleanupDrop {
                slot,
                moved: Vec::new(),
            })
            .chain(
                self.program.cleanups[frame.plan as usize]
                    .entries
                    .iter()
                    .cloned(),
            )
            .collect();
        FrameUnwind {
            site,
            anchor: frame.observed_anchor.or(frame.observed_call).or_else(|| {
                self.coverage.as_ref().map(|_| super::coverage::CodeAnchor {
                    body: frame.body.0,
                    pc: None,
                })
            }),
            observations: VecDeque::new(),
            vacancies: self.program.cleanups[frame.plan as usize].vacancies.clone(),
            drops,
            next: 0,
            retiring: self.program.cleanups[frame.plan as usize].retiring,
            leaves: VecDeque::new(),
            arg: 0,
        }
    }

    /// The frame no longer holds the argument owners of its current plan.
    fn resume_plan(&mut self, index: usize) {
        let frame = &mut self.frames[index];
        frame.plan = resume_plan(&self.program.cleanups, frame.plan);
        frame.taken.clear();
    }

    /// An unstarted frame owns its parameters and its linear captures.
    fn entry_unwind_cursor(&mut self, site: Site) -> FrameUnwind {
        match self
            .frames
            .last_mut()
            .and_then(|frame| frame.entry_params.take().map(|count| (frame.base, count)))
        {
            Some((base, count)) => {
                let leaves = self.entry_capture_leaves();
                let anchor = self.frames.last().and_then(|frame| {
                    frame.observed_call.or_else(|| {
                        self.coverage.as_ref().map(|_| super::coverage::CodeAnchor {
                            body: frame.body.0,
                            pc: None,
                        })
                    })
                });
                let observations = self.cleanup_observations(
                    anchor,
                    super::coverage::CleanupMode::Unwind,
                    &leaves,
                );
                FrameUnwind {
                    site,
                    anchor,
                    observations,
                    vacancies: Vec::new(),
                    drops: parameter_drops(&self.regs[base..base + count]),
                    next: 0,
                    retiring: None,
                    leaves,
                    arg: 0,
                }
            }
            None => self.unwind_cursor(site),
        }
    }

    fn entry_capture_leaves(&mut self) -> VecDeque<(FnId, Value)> {
        let frame = self.frames.last_mut().expect("an unstarted frame");
        let declared = &self.program.body(frame.body).captures;
        let mut leaves = VecDeque::new();
        for (capture, declaration) in frame.captures.iter_mut().zip(declared).rev() {
            if declaration.ownership == OwnershipClass::Linear {
                leaves.extend(cleanup_plan(capture.take(), &self.checked.world, &[]));
            }
        }
        leaves
    }

    fn suppress_unwind(&mut self, failure: Panic, target_depth: usize) {
        let site = Site {
            module: failure.unwind_module,
            span: failure.unwind_span,
        };
        let observed_failure = self
            .coverage
            .as_ref()
            .map(|_| ObservedFailure::of(&failure));
        let unwind = self.unwind.as_mut().expect("active unwind");
        attach_failure(&mut unwind.primary, failure);
        let cursor = self.entry_unwind_cursor(site);
        let unwind = self.unwind.as_mut().expect("active unwind");
        unwind.contexts.push(UnwindContext {
            observed_failure,
            target_depth,
            resume: UnwindResume::Cursor,
            cursor,
        });
        unwind.waiting = None;
    }

    fn cleanup_observations(
        &mut self,
        anchor: Option<super::coverage::CodeAnchor>,
        mode: super::coverage::CleanupMode,
        leaves: &VecDeque<(FnId, Value)>,
    ) -> VecDeque<Option<u64>> {
        if self.coverage.is_none() {
            return VecDeque::new();
        }
        leaves
            .iter()
            .map(|(close, _)| {
                if let (Some(collector), Some(anchor)) = (&mut self.coverage, anchor) {
                    Some(collector.cleanup_queued(anchor, mode, self.program.fns[close.0 as usize]))
                } else {
                    None
                }
            })
            .collect()
    }

    fn call_cleanup(
        &mut self,
        frame: usize,
        base: usize,
        call: Invocation,
        site: Site,
        observation: Option<u64>,
    ) -> Trap<Option<Value>> {
        if let (Some(collector), Some(id)) = (&mut self.coverage, observation) {
            collector.cleanup_entered(id);
        }
        let depth = self.frames.len();
        let result = self.call(frame, base, call, site, CallAdmission::Cleanup);
        if self.frames.len() > depth {
            self.frames
                .last_mut()
                .expect("close frame")
                .cleanup_observation = observation;
        } else if let (Some(collector), Some(id)) = (&mut self.coverage, observation) {
            match &result {
                Ok(_) => collector.cleanup_completed(id),
                Err(failure) => collector.cleanup_failed(id, failure.message.clone()),
            }
        }
        result
    }

    fn drive_unwind(&mut self) -> Trap<Option<Value>> {
        loop {
            let waiting = self.unwind.as_ref().and_then(|unwind| unwind.waiting);
            if let Some(owner_depth) = waiting {
                if self.frames.len() == owner_depth {
                    self.unwind.as_mut().expect("active unwind").waiting = None;
                    continue;
                }
                return match self.step_instruction() {
                    Ok(_) => Ok(None),
                    Err(failure) => {
                        if self
                            .matrix_refusal()
                            .is_some_and(|refusal| refusal.cleanup_incomplete)
                        {
                            return Err(failure);
                        }
                        self.suppress_unwind(*failure, owner_depth);
                        Ok(None)
                    }
                };
            }

            let leaf = self
                .unwind
                .as_mut()
                .expect("active unwind")
                .contexts
                .last_mut()
                .expect("unwind context")
                .cursor
                .leaves
                .pop_front();
            if let Some((close, value)) = leaf {
                let observation = self
                    .unwind
                    .as_mut()
                    .expect("unwind")
                    .contexts
                    .last_mut()
                    .expect("cursor")
                    .cursor
                    .observations
                    .pop_front()
                    .flatten();
                let context = self
                    .unwind
                    .as_ref()
                    .expect("active unwind")
                    .contexts
                    .last()
                    .expect("unwind context");
                let arg = context.cursor.arg;
                let site = context.cursor.site;
                let owner = self.frames.len();
                let frame = owner - 1;
                let base = self.frames[frame].base;
                self.set_reg(base, arg, value);
                self.unwind.as_mut().expect("active unwind").waiting = Some(owner);
                match self.call_cleanup(
                    frame,
                    base,
                    Invocation {
                        dst: arg,
                        callee: Callee::Fn(close),
                        start: arg,
                        count: 1,
                        writebacks: 0,
                        copy: false,
                    },
                    site,
                    observation,
                ) {
                    Ok(_) => return Ok(None),
                    Err(failure) => {
                        self.unwind.as_mut().expect("active unwind").waiting = None;
                        attach_failure(
                            &mut self.unwind.as_mut().expect("active unwind").primary,
                            *failure,
                        );
                        continue;
                    }
                }
            }

            if let Some(scope) = self.unwinding_scope() {
                let cursor = &self
                    .unwind
                    .as_ref()
                    .expect("active unwind")
                    .contexts
                    .last()
                    .expect("unwind context")
                    .cursor;
                let site = cursor.site;
                if cursor
                    .drops
                    .get(cursor.next)
                    .is_none_or(|drop| self.scope(scope).entry.contains(&drop.slot))
                {
                    if !self.retire_unwound_scope(scope, site) {
                        return Ok(None);
                    }
                    continue;
                }
            }

            let drop = {
                let cursor = &mut self
                    .unwind
                    .as_mut()
                    .expect("active unwind")
                    .contexts
                    .last_mut()
                    .expect("unwind context")
                    .cursor;
                let drop = cursor.drops.get(cursor.next).cloned();
                if let Some(drop) = &drop {
                    cursor.next += 1;
                    cursor.arg = drop.slot;
                }
                drop
            };
            if let Some(drop) = drop {
                let base = self.frames.last().expect("frame being unwound").base;
                let (vacancies, site) = {
                    let cursor = &mut self
                        .unwind
                        .as_mut()
                        .expect("active unwind")
                        .contexts
                        .last_mut()
                        .expect("unwind context")
                        .cursor;
                    let mut selected = Vec::new();
                    cursor.vacancies.retain(|place| {
                        if place.root == Root::Local(drop.slot) {
                            selected.push(*place);
                            false
                        } else {
                            true
                        }
                    });
                    (selected, cursor.site)
                };
                for vacancy in vacancies {
                    if let Err(failure) = self.retire_vacancy(vacancy, site) {
                        attach_failure(
                            &mut self.unwind.as_mut().expect("active unwind").primary,
                            *failure,
                        );
                    }
                }
                let value = self.take_cleanup_reg(base, drop.slot);
                let leaves = cleanup_plan(value, &self.checked.world, &drop.moved);
                let anchor = self
                    .unwind
                    .as_ref()
                    .expect("unwind")
                    .contexts
                    .last()
                    .expect("cursor")
                    .cursor
                    .anchor;
                let observations = self.cleanup_observations(
                    anchor,
                    super::coverage::CleanupMode::Unwind,
                    &leaves,
                );
                self.unwind
                    .as_mut()
                    .expect("unwind")
                    .contexts
                    .last_mut()
                    .expect("cursor")
                    .cursor
                    .observations = observations;
                self.unwind
                    .as_mut()
                    .expect("active unwind")
                    .contexts
                    .last_mut()
                    .expect("unwind context")
                    .cursor
                    .leaves = leaves;
                continue;
            }

            let retiring = self
                .unwind
                .as_mut()
                .expect("active unwind")
                .contexts
                .last_mut()
                .expect("unwind context")
                .cursor
                .retiring
                .take();
            if let Some(reg) = retiring {
                let base = self.frames.last().expect("frame being unwound").base;
                let value = self.take_cleanup_reg(base, reg);
                let leaves = argument_plan(value, &self.checked.world);
                let anchor = self
                    .unwind
                    .as_ref()
                    .expect("unwind")
                    .contexts
                    .last()
                    .expect("cursor")
                    .cursor
                    .anchor;
                let observations = self.cleanup_observations(
                    anchor,
                    super::coverage::CleanupMode::Unwind,
                    &leaves,
                );
                let cursor = &mut self
                    .unwind
                    .as_mut()
                    .expect("active unwind")
                    .contexts
                    .last_mut()
                    .expect("unwind context")
                    .cursor;
                cursor.observations = observations;
                cursor.leaves = leaves;
                cursor.arg = reg;
                continue;
            }

            let (vacancies, site) = {
                let cursor = &mut self
                    .unwind
                    .as_mut()
                    .expect("active unwind")
                    .contexts
                    .last_mut()
                    .expect("unwind context")
                    .cursor;
                (std::mem::take(&mut cursor.vacancies), cursor.site)
            };
            for vacancy in vacancies {
                if let Err(failure) = self.retire_vacancy(vacancy, site) {
                    attach_failure(
                        &mut self.unwind.as_mut().expect("active unwind").primary,
                        *failure,
                    );
                }
            }
            let base = self.frames.last().expect("frame being unwound").base;
            if self
                .frames
                .last()
                .is_some_and(|frame| frame.persistent_slots.is_none())
            {
                // An unwinding frame closes what it retires before it goes.
                self.release_window(base);
                let leaves = self.retired_leaves();
                if !leaves.is_empty() {
                    if self.regs.len() == base {
                        self.regs.push(Slot::Uninit);
                    }
                    let anchor = self
                        .unwind
                        .as_ref()
                        .expect("unwind")
                        .contexts
                        .last()
                        .expect("cursor")
                        .cursor
                        .anchor;
                    let observations = self.cleanup_observations(
                        anchor,
                        super::coverage::CleanupMode::Unwind,
                        &leaves,
                    );
                    let cursor = &mut self
                        .unwind
                        .as_mut()
                        .expect("active unwind")
                        .contexts
                        .last_mut()
                        .expect("unwind context")
                        .cursor;
                    cursor.observations = observations;
                    cursor.leaves = leaves;
                    cursor.arg = 0;
                    continue;
                }
            }
            // The last frame waits for its detached scopes once its owners are clean.
            if self.frames.len() == 1 {
                match self.retire_detached_scope(site) {
                    Some(true) => continue,
                    Some(false) => return Ok(None),
                    None => {}
                }
            }
            let (target_depth, resume) = {
                let context = self
                    .unwind
                    .as_ref()
                    .expect("active unwind")
                    .contexts
                    .last()
                    .expect("unwind context");
                (context.target_depth, context.resume)
            };
            let frame = self.pop_frame();
            if let Some(collector) = &mut self.coverage {
                let unwind = self.unwind.as_ref().expect("unwind");
                let context = unwind.contexts.last().expect("unwind context");
                let (cause, message) = context.observed_failure.as_ref().map_or_else(
                    || (&unwind.primary.cause, unwind.primary.message.as_str()),
                    |observed| (&observed.cause, observed.message.as_str()),
                );
                if let Some(anchor) = frame.observed_call {
                    collector.observe_panic(anchor, "boundary", Some(cause));
                }
                if let Some(id) = frame.cleanup_observation {
                    collector.cleanup_failed(id, message.to_string());
                }
            }
            frame
                .ownership
                .retire(&mut self.task_mut(self.current).depth);
            if self.frames.len() > target_depth {
                let cursor = self.unwind_cursor(frame.call_site);
                self.unwind
                    .as_mut()
                    .expect("active unwind")
                    .contexts
                    .last_mut()
                    .expect("unwind context")
                    .cursor = cursor;
                continue;
            }
            self.unwind.as_mut().expect("active unwind").contexts.pop();
            match resume {
                UnwindResume::Cursor => continue,
                UnwindResume::CleanupOp => {
                    let unwind = self.unwind.take().expect("active unwind");
                    let mut primary = unwind.primary;
                    primary.unwind_module = frame.call_site.module;
                    primary.unwind_span = frame.call_site.span;
                    self.frames.last_mut().expect("cleanup owner").deferred = Some(primary);
                    return Ok(None);
                }
                UnwindResume::Escape => {
                    let unwind = self.unwind.take().expect("active unwind");
                    return Err(unwind.primary);
                }
            }
        }
    }

    /// The innermost scope the unwinding frame opened and has not left.
    fn unwinding_scope(&self) -> Option<usize> {
        let frame = self.frames.len().checked_sub(1)?;
        self.task(self.current)
            .open
            .iter()
            .rev()
            .copied()
            .find(|scope| self.scope(*scope).frame == Some(frame))
    }

    /// Leaves a scope its frame is unwinding out of: waits for every child to
    /// retire, then closes the results no join took before the frame's older
    /// owners. `false` means the thread parked.
    fn retire_unwound_scope(&mut self, scope: usize, site: Site) -> bool {
        if self.scope(scope).live > 0 {
            let parked = if self.nothing_can_run(Some(self.current_key())) {
                Err(self.deadlock(site))
            } else {
                self.park(Some(WaitReason::Scope(scope)), site)
            };
            match parked {
                Ok(()) => return false,
                // Every task is blocked, so no child retires.
                Err(failure) => {
                    attach_failure(
                        &mut self.unwind.as_mut().expect("active unwind").primary,
                        *failure,
                    );
                    self.scope_mut(scope).frame = None;
                    let results = self.scope_mut(scope).finished_results();
                    self.close_unwound_results(results);
                    return true;
                }
            }
        }
        let current = self.current;
        let at = self
            .task(current)
            .open
            .iter()
            .rposition(|open| *open == scope)
            .expect("an unwound scope is open");
        self.leave_unwound_scope(at);
        self.free_left_scope(scope);
        true
    }

    /// Before a task's last frame goes, waits again for a scope a deadlock
    /// detached while any task can run. Children that still cannot run pass
    /// to the scope whose child this task is, so its owner waits for them and
    /// takes their failures; the root leaves them with their scope. `None`
    /// means there is no detached scope, `Some(false)` that the thread parked.
    fn retire_detached_scope(&mut self, site: Site) -> Option<bool> {
        let current = self.current;
        let at = self
            .task(current)
            .open
            .iter()
            .rposition(|scope| self.scope(*scope).frame.is_none())?;
        let scope = self.task(current).open[at];
        if self.scope(scope).live > 0 && !self.nothing_can_run(Some(self.current_key())) {
            if let Err(failure) = self.park(Some(WaitReason::Scope(scope)), site) {
                attach_failure(
                    &mut self.unwind.as_mut().expect("active unwind").primary,
                    *failure,
                );
                return Some(true);
            }
            return Some(false);
        }
        self.leave_unwound_scope(at);
        if self.scope(scope).live > 0 {
            let Some(parent) = self.task(current).scope else {
                return Some(true);
            };
            self.hand_over_children(scope, parent);
        }
        self.free_left_scope(scope);
        Some(true)
    }

    /// Moves the living children of scope `from`, with every result it keeps,
    /// to scope `to`.
    fn hand_over_children(&mut self, from: usize, to: usize) {
        for child in self.scope(from).living_children() {
            let target = self.scope_mut(to);
            let slot = target.children.len();
            target.children.push(Some(child));
            target.live += 1;
            let task = self.task_by_key_mut(child).expect("a living child");
            task.scope = Some(to);
            task.child_slot = slot;
        }
        let source = self.scope_mut(from);
        source.children.clear();
        source.live = 0;
        for result in std::mem::take(&mut source.results) {
            self.scope_mut(to).keep_result(result);
        }
    }

    /// Frees a scope its task has left, closing the results no join took
    /// before the frame's next owner.
    fn free_left_scope(&mut self, scope: usize) {
        let results = self.scope_mut(scope).exit_results();
        self.free_scope(scope);
        self.close_unwound_results(results);
    }

    /// Takes the open scope at `at` off the unwinding task, suppressing the
    /// failure it stored on the primary.
    fn leave_unwound_scope(&mut self, at: usize) {
        let current = self.current;
        let scope = self.task_mut(current).open.remove(at);
        let failure = self.scope_mut(scope).failure.take();
        let unwind = self.unwind.as_mut().expect("active unwind");
        // The shield counts the scopes open when the unwind began.
        if at < unwind.shield_depth {
            unwind.shield_depth -= 1;
        }
        if let Some(failure) = failure {
            attach_failure(&mut unwind.primary, *failure);
        }
    }

    /// Closes the results an unwound scope left before the frame's next owner.
    fn close_unwound_results(&mut self, results: Vec<Value>) {
        retire_results(results);
        let leaves = self.retired_leaves();
        if !leaves.is_empty() {
            let base = self.frames.last().expect("frame being unwound").base;
            let arg = (self.regs.len() - base) as u32;
            self.regs.push(Slot::Uninit);
            let anchor = self
                .unwind
                .as_ref()
                .expect("unwind")
                .contexts
                .last()
                .expect("cursor")
                .cursor
                .anchor;
            let observations =
                self.cleanup_observations(anchor, super::coverage::CleanupMode::Unwind, &leaves);
            let cursor = &mut self
                .unwind
                .as_mut()
                .expect("active unwind")
                .contexts
                .last_mut()
                .expect("unwind context")
                .cursor;
            cursor.observations = observations;
            cursor.leaves = leaves;
            cursor.arg = arg;
        }
    }

    fn drive_frame_cleanup(&mut self, index: usize) -> Trap<Option<Value>> {
        let (leaf, observation, site, arg, rewind) = {
            let cleanup = self.frames[index]
                .cleanup
                .as_mut()
                .expect("active frame cleanup");
            (
                cleanup.leaves.pop_front(),
                cleanup.observations.pop_front().flatten(),
                cleanup.site,
                cleanup.arg,
                matches!(&cleanup.after, CleanupAfter::Instruction),
            )
        };
        if let Some((close, value)) = leaf {
            if rewind {
                let pc = self.frames[index]
                    .cleanup
                    .as_ref()
                    .expect("active frame cleanup")
                    .pc;
                self.frames[index].pc = pc;
            }
            let base = self.frames[index].base;
            self.set_reg(base, arg, value);
            return self.call_cleanup(
                index,
                base,
                Invocation {
                    dst: arg,
                    callee: Callee::Fn(close),
                    start: arg,
                    count: 1,
                    writebacks: 0,
                    copy: false,
                },
                site,
                observation,
            );
        }
        if self.frames[index].deferred.is_some() {
            let pending = match &mut self.frames[index]
                .cleanup
                .as_mut()
                .expect("active frame cleanup")
                .after
            {
                CleanupAfter::Delivery { value, .. } => value.take(),
                CleanupAfter::Instruction | CleanupAfter::Retirement { .. } => None,
            };
            if let Some(value) = pending {
                let leaves = cleanup_values(vec![value], &self.checked.world);
                if !leaves.is_empty() {
                    let observations = self.cleanup_observations(
                        self.frames[index].observed_anchor,
                        super::coverage::CleanupMode::Delivery,
                        &leaves,
                    );
                    self.frames[index]
                        .cleanup
                        .as_mut()
                        .expect("cleanup")
                        .observations = observations;
                    self.frames[index]
                        .cleanup
                        .as_mut()
                        .expect("active frame cleanup")
                        .leaves = leaves;
                    return self.drive_frame_cleanup(index);
                }
            }
        }
        let cleanup = self.frames[index]
            .cleanup
            .take()
            .expect("active frame cleanup");
        if let Some(collector) = &mut self.coverage {
            let failed = self.frames[index].deferred.is_some();
            if let Some(anchor) = cleanup.pending_call {
                collector.observe_panic(
                    anchor,
                    "boundary",
                    self.frames[index]
                        .deferred
                        .as_ref()
                        .map(|failure| &failure.cause),
                );
            }
            if !failed && let Some(anchor) = cleanup.pending_signal {
                collector.observe(
                    anchor,
                    super::code::FailureSiteKind::TryPropagation,
                    "signal",
                    "failed",
                );
            }
        }
        if let Some(panic) = self.frames[index].deferred.take() {
            match cleanup.after {
                CleanupAfter::Delivery { ownership, .. } => {
                    ownership.retire(&mut self.task_mut(self.current).depth)
                }
                CleanupAfter::Retirement { end } => self.regs.truncate(end),
                CleanupAfter::Instruction => {}
            }
            return Err(panic);
        }
        match cleanup.after {
            CleanupAfter::Instruction => Ok(None),
            CleanupAfter::Retirement { end } => {
                self.regs.truncate(end);
                Ok(None)
            }
            CleanupAfter::Delivery {
                dst,
                value: Some(value),
                ownership,
            } => {
                let base = self.frames[index].base;
                self.set_reg(base, dst, value);
                ownership.retire(&mut self.task_mut(self.current).depth);
                Ok(None)
            }
            CleanupAfter::Delivery { value: None, .. } => {
                unreachable!("a failed delivery cleanup retains its panic")
            }
        }
    }

    fn release_window(&mut self, base: usize) {
        for slot in &mut self.regs[base..] {
            *slot = Slot::Uninit;
        }
    }

    /// What identities that retired since the last step still owned, as
    /// close calls in the order they were handed over: a scope's results in
    /// spawn order, a channel's buffer oldest first.
    fn retired_leaves(&mut self) -> VecDeque<(FnId, Value)> {
        let mut leaves = VecDeque::new();
        while heap::retirements_pending() {
            for value in heap::take_retired() {
                leaves.extend(cleanup_plan(value, &self.checked.world, &[]));
            }
        }
        leaves
    }

    /// Closes retired leaves in the top frame before its next instruction.
    fn begin_retirement(&mut self, index: usize, site: Site) -> Option<Trap<Option<Value>>> {
        let leaves = self.retired_leaves();
        if leaves.is_empty() {
            return None;
        }
        let frame = &self.frames[index];
        let (base, pc) = (frame.base, frame.pc);
        let end = self.regs.len();
        self.regs.push(Slot::Uninit);
        let observations = self.cleanup_observations(
            self.frames[index].observed_anchor,
            super::coverage::CleanupMode::Normal,
            &leaves,
        );
        let shield_depth = self.task(self.current).open.len();
        self.frames[index].cleanup = Some(Cleanup {
            pc,
            leaves,
            observations,
            pending_call: None,
            pending_signal: None,
            shield_depth,
            site,
            arg: (end - base) as Reg,
            after: CleanupAfter::Retirement { end },
        });
        Some(self.drive_frame_cleanup(index))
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
                let value = self.make_closure(index, body, captures);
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

    #[cfg(not(target_family = "wasm"))]
    fn native_site(
        &self,
        state: &crate::native::NativeState,
    ) -> crate::runtime::observations::SourceSite {
        let (body, pc) = state.current();
        let info = self.program.body(body);
        crate::runtime::observations::SourceSite {
            module: info.module.0,
            span: info.spans.get(pc as usize).copied().unwrap_or(info.span),
            body: Some(body.0),
            pc: info.spans.get(pc as usize).map(|_| pc),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn step_native(&mut self, index: usize) -> Trap<Option<Value>> {
        use crate::native::NativeChunk;

        let mut state = self.frames[index]
            .native
            .take()
            .expect("a native continuation");
        let native = self.native.expect("a native program");
        let (chunk, fuel) = match self.frames[index].native_chunk.take() {
            Some(chunk) => chunk,
            None => {
                let key = self.current_key();
                let fuel = self.fuel;
                native
                    .run_chunk(
                        &mut state,
                        &mut self.task_mut(self.current).depth,
                        key,
                        fuel,
                    )
                    .expect("native eligibility and saved state agree")
            }
        };
        self.fuel = fuel;
        self.register_started_tasks(&mut state);
        let transition = match &chunk {
            NativeChunk::Spawn { .. } => crate::runtime::observations::NativeTransition::Spawn,
            NativeChunk::Yielded => crate::runtime::observations::NativeTransition::Yielded,
            NativeChunk::VmFallback => crate::runtime::observations::NativeTransition::Fallback,
            NativeChunk::GuardFailed => crate::runtime::observations::NativeTransition::GuardFailed,
            NativeChunk::Returned(_) => crate::runtime::observations::NativeTransition::Returned,
            NativeChunk::Trapped(_) => crate::runtime::observations::NativeTransition::Trapped,
            NativeChunk::ResourceLimit(_) => {
                crate::runtime::observations::NativeTransition::ResourceLimit
            }
        };
        let site = self.native_site(&state);
        self.observe_separations(Some(site));
        let key = self.current_key();
        self.driver
            .observe(crate::runtime::observations::Observation {
                task: Some(crate::runtime::observations::Task {
                    slot: key.slot,
                    generation: key.generation,
                }),
                site: Some(site),
                kind: crate::runtime::observations::Kind::Native { transition },
            });
        match chunk {
            NativeChunk::Spawn { dst, src } => {
                let Some(spawn) = state.take_spawn(dst, src) else {
                    self.frames[index].native = Some(state);
                    let active = self.export_native(index);
                    self.frames[active].native_suppressed_pc = Some(self.frames[active].pc);
                    return Ok(None);
                };
                let caller = self.program.body(spawn.caller_body);
                let site = Site {
                    module: caller.module,
                    span: caller.spans[spawn.pc as usize],
                };
                let prepared = match self.prepare_task(spawn.body, site) {
                    Ok(prepared) => prepared,
                    Err(mut failure) => {
                        self.frames[index].native = Some(state);
                        self.export_native(index);
                        failure.stack = self.stack.as_ref().clone();
                        return Err(failure);
                    }
                };
                let handle = state.publish_spawn(spawn.dst);
                state.resume_spawn(spawn.pc + 1);
                self.keep_native(index, state);
                let linear = self.result_linear(spawn.caller_body, spawn.pc as usize);
                self.register_native_task(
                    prepared,
                    spawn.body,
                    spawn.captures,
                    handle,
                    linear,
                    site,
                );
                Ok(None)
            }
            NativeChunk::Yielded if self.failure_pending() => {
                self.frames[index].native = Some(state);
                self.export_native(index);
                Ok(None)
            }
            NativeChunk::Yielded => {
                self.keep_native(index, state);
                Ok(None)
            }
            NativeChunk::VmFallback => {
                self.frames[index].native = Some(state);
                let active = self.export_native(index);
                self.frames[active].native_suppressed_pc = Some(self.frames[active].pc);
                Ok(None)
            }
            NativeChunk::GuardFailed => {
                self.frames[index].native = Some(state);
                let active = self.export_native(index);
                let frame = &mut self.frames[active];
                frame.native_suppressed_pc = Some(frame.pc);
                if let Some(region) = native.guarded_region(frame.body, frame.pc) {
                    frame.native_refused.push(region);
                }
                Ok(None)
            }
            NativeChunk::Returned(value) => {
                let value = native_value(value);
                let writebacks = self.frames[index].writebacks as usize;
                if state.owns_nothing() && self.program.writebacks[writebacks].is_empty() {
                    self.frames[index].native_resident = false;
                } else {
                    self.frames[index].native = Some(state);
                    let active = self.export_native(index);
                    assert_eq!(
                        active, index,
                        "nested native calls retire before the root returns"
                    );
                }
                let frame = &self.frames[index];
                if frame.caller_base == usize::MAX && frame.persistent_slots.is_none() {
                    // A task's last frame returns through the VM's return, which
                    // closes what the frame retires before it goes.
                    let body = self.program.body(frame.body);
                    if let Some((pc, Op::Return(reg))) = body
                        .code
                        .iter()
                        .enumerate()
                        .rev()
                        .find(|(_, op)| matches!(op, Op::Return(_)))
                    {
                        let base = frame.base;
                        let reg = *reg;
                        self.frames[index].pc = pc;
                        self.frames[index].native_suppressed_pc = Some(pc);
                        self.set_reg(base, reg, value);
                        return Ok(None);
                    }
                }
                Ok(Some(self.finish_frame(value)?))
            }
            NativeChunk::Trapped(trap) => {
                self.frames[index].native = Some(state);
                self.export_native(index);
                let body = self.program.body(trap.body);
                Err(self.raise_boxed(
                    body.module,
                    body.spans[trap.pc as usize],
                    trap.kind.message().to_string(),
                ))
            }
            NativeChunk::ResourceLimit(cause) => {
                self.frames[index].native = Some(state);
                let active = self.export_native(index);
                let frame = &self.frames[active];
                let info = self.program.body(frame.body);
                assert!(
                    frame.entry_params.is_some(),
                    "an unstarted callee owns its parameters"
                );
                let site = match cause.site {
                    FailureSite::Source { module, span } => Site { module, span },
                    FailureSite::HostEntry => Site {
                        module: info.module,
                        span: info.span,
                    },
                };
                let mut failure = self.raise_boxed(site.module, site.span, cause.to_string());
                failure.unwind_module = info.module;
                failure.unwind_span = info.span;
                failure.cause = FailureCause::ResourceLimit(cause);
                Err(failure)
            }
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn import_native(&mut self, index: usize) {
        use crate::native::NativeValue;

        debug_assert!(self.frames[index].native.is_none());
        let (body, base, pc) = {
            let frame = &self.frames[index];
            (frame.body, frame.base, frame.pc)
        };
        let mut state = self
            .native
            .expect("a native region requires a native program")
            .start_region(body)
            .expect("a supported native region has compiled state");
        state.set_pc(pc);
        let body_info = self.program.body(body);
        let registers = body_info.registers as usize;
        let field_owners: BTreeSet<_> = self.regs[base..base + registers]
            .iter()
            .filter_map(|slot| match slot {
                Slot::BorrowedPlace { owner, .. } => Some(*owner),
                _ => None,
            })
            .collect();
        let ownership = self.ownership[body.0 as usize].state_before(self.program, body_info, pc);
        for (reg, class) in ownership.iter().enumerate().take(registers) {
            let at = base + reg;
            if *class == super::code::OwnershipClass::Linear || field_owners.contains(&at) {
                state.mark_opaque(reg as Reg);
                continue;
            }
            if matches!(self.regs[at], Slot::Native(_)) {
                let Slot::Native(value) = std::mem::replace(&mut self.regs[at], Slot::Uninit)
                else {
                    unreachable!()
                };
                state.write_native_object(reg as Reg, value);
                continue;
            }
            if matches!(&self.regs[at], Slot::Direct(value) if crate::native::NativeState::can_own(value))
            {
                let Slot::Direct(value) = std::mem::replace(&mut self.regs[at], Slot::Uninit)
                else {
                    unreachable!()
                };
                state.write_owned(reg as Reg, value);
                continue;
            }
            let value = match &self.regs[at] {
                Slot::Int(value) => Some(NativeValue::Int(*value)),
                Slot::Float(value) => Some(NativeValue::Float(*value)),
                Slot::Bool(value) => Some(NativeValue::Bool(*value)),
                Slot::Unit => Some(NativeValue::Unit),
                Slot::Direct(value) if crate::native::scalar_ref(value).is_some() => {
                    crate::native::scalar_ref(value)
                }
                Slot::Native(_) => unreachable!("native slots were imported first"),
                Slot::BorrowedPlace { .. } => {
                    state.mark_opaque(reg as Reg);
                    continue;
                }
                Slot::Borrowed(_) => continue,
                Slot::Direct(_) | Slot::Cell(_) => {
                    state.mark_opaque(reg as Reg);
                    None
                }
                Slot::Uninit => None,
            };
            if let Some(value) = value {
                state.write(reg as Reg, value);
            }
        }
        for reg in 0..registers {
            let owner = match &self.regs[base + reg] {
                Slot::Borrowed(owner) => *owner,
                _ => continue,
            };
            let value = if (base..base + registers).contains(&owner) {
                let owner_reg = (owner - base) as Reg;
                if state.write_borrowed(reg as Reg, owner_reg) {
                    None
                } else {
                    state
                        .read(owner_reg)
                        .or_else(|| crate::native::scalar_ref(&self.read_absolute(owner)))
                }
            } else {
                crate::native::scalar_ref(&self.read_absolute(owner))
            };
            match value {
                Some(value) => state.write(reg as Reg, value),
                None if !state.borrowed(reg as Reg) => state.mark_opaque(reg as Reg),
                None => {}
            }
        }
        let frame = &mut self.frames[index];
        frame.native = Some(state);
        frame.native_resident = true;
    }

    /// Keeps a continuation that will resume natively on its frame, with its
    /// nested calls, its permits and its tree arena, across the scheduler's
    /// turn.
    #[cfg(not(target_family = "wasm"))]
    fn keep_native(&mut self, index: usize, state: crate::native::NativeState) {
        let frame = &mut self.frames[index];
        frame.pc = state.pc() as usize;
        frame.native = Some(state);
        frame.native_resident = true;
    }

    /// Hands a resident native continuation on the top frame to VM frames, so
    /// an unwind or a failure site sees every frame it holds.
    #[cfg(not(target_family = "wasm"))]
    fn export_resident_native(&mut self) {
        if let Some(index) = self.frames.len().checked_sub(1)
            && self.frames[index].native_resident
            && self.frames[index].native.is_some()
        {
            self.export_native(index);
        }
    }

    /// Registers the tasks a native chunk started, in the order it started
    /// them, before the VM acts on the chunk.
    #[cfg(not(target_family = "wasm"))]
    fn register_started_tasks(&mut self, state: &mut crate::native::NativeState) {
        for task in state.take_started_tasks() {
            let caller = self.program.body(task.caller_body);
            let site = Site {
                module: caller.module,
                span: caller.spans[task.pc as usize],
            };
            let key = self.task_slot();
            let linear = self.result_linear(task.caller_body, task.pc as usize);
            self.register_native_task(
                PreparedTask {
                    key,
                    depth: task.depth,
                    ownership: task.ownership,
                },
                task.body,
                task.captures,
                task.handle,
                linear,
                site,
            );
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn export_native(&mut self, index: usize) -> usize {
        use crate::native::{NativeSlot, NativeValue};

        assert_eq!(
            index + 1,
            self.frames.len(),
            "the native owner is the active VM frame"
        );
        let state = self.frames[index]
            .native
            .take()
            .expect("a native continuation");
        let continuation = state.into_continuation();
        let mut next_base = self.frames[index].base;
        let bases: Vec<_> = continuation
            .frames
            .iter()
            .map(|frame| {
                let base = next_base;
                next_base += self.program.body(frame.body).registers as usize;
                base
            })
            .collect();
        for (offset, frame) in continuation.frames.into_iter().enumerate() {
            let at = index + offset;
            if offset == 0 {
                assert_eq!(
                    frame.body, self.frames[index].body,
                    "handoff preserves the root body"
                );
                assert!(frame.ownership.is_none() && frame.caller.is_none());
            } else {
                let caller = frame
                    .caller
                    .expect("a nested continuation retains its caller");
                let parent = &mut self.frames[at - 1];
                assert_eq!(parent.body, caller.body);
                assert_eq!(parent.pc, caller.pc as usize);
                let parent_base = parent.base;
                let caller_info = self.program.body(caller.body);
                assert!(
                    matches!(caller_info.code[caller.call_pc as usize],
                    Op::Call(dst, Callee::Fn(_) | Callee::Dictionary(_), start, count, 0)
                    if dst == caller.dst && start == caller.arg_start && count == caller.arg_count),
                    "handoff retains the original call delivery"
                );
                parent.plan = resume_plan(
                    &self.program.cleanups,
                    caller_info.unwind[caller.call_pc as usize],
                );
                parent.taken.clear();
                let site = Site {
                    module: caller_info.module,
                    span: caller_info.spans[caller.call_pc as usize],
                };
                let callee = self.program.body(frame.body);
                Rc::make_mut(&mut self.stack).push(StackEntry {
                    name: callee.name.clone(),
                    module: site.module,
                    span: site.span,
                });
                let ret = Ret {
                    dst: caller.dst,
                    caller_base: parent_base,
                    writebacks: 0,
                    named: true,
                    cache_const: None,
                };
                self.push_owned_frame(
                    frame.body,
                    Vec::new(),
                    Vec::new(),
                    ret,
                    site,
                    frame
                        .ownership
                        .expect("a nested continuation owns its admission"),
                );
            }
            let base = self.frames[at].base;
            assert_eq!(base, bases[offset]);
            assert_eq!(
                frame.slots.len(),
                self.program.body(frame.body).registers as usize
            );
            for (reg, slot) in frame.slots.into_iter().enumerate() {
                let value = match slot {
                    NativeSlot::Opaque => {
                        assert_eq!(offset, 0, "opaque values retain their original VM owner");
                        continue;
                    }
                    NativeSlot::Uninit => Slot::Uninit,
                    NativeSlot::Scalar(NativeValue::Int(value)) => Slot::Int(value),
                    NativeSlot::Scalar(NativeValue::Float(value)) => Slot::Float(value),
                    NativeSlot::Scalar(NativeValue::Bool(value)) => Slot::Bool(value),
                    NativeSlot::Scalar(NativeValue::Unit) => Slot::Unit,
                    NativeSlot::Scalar(value) => Slot::Direct(crate::native::native_value(value)),
                    NativeSlot::Owned(value) => Slot::Native(value),
                    NativeSlot::Borrowed { frame, reg } => {
                        Slot::Borrowed(bases[frame] + reg as usize)
                    }
                };
                self.regs[base + reg] = value;
            }
            self.frames[at].pc = frame.pc as usize;
            self.frames[at].native_resident = false;
            if frame.pc != 0 {
                self.frames[at].entry_params = None;
            } else if offset != 0 {
                let params = self.program.body(frame.body).params.len();
                self.frames[at].entry_params = Some(params);
            }
        }
        let active = self.frames.last_mut().expect("an exported continuation");
        active.plan = self
            .program
            .body(active.body)
            .unwind
            .get(active.pc)
            .copied()
            .unwrap_or(0);
        active.taken.clear();
        self.frames.len() - 1
    }

    /// Pops the returning frame, copies inout parameters back, and hands the
    /// value to the caller.
    #[cfg(not(target_family = "wasm"))]
    fn finish_frame(&mut self, value: Value) -> Trap<Value> {
        self.finish_frame_slot(Slot::from_value(value))
    }

    fn finish_frame_slot(&mut self, value: Slot) -> Trap<Value> {
        let frame = self.frames.last().expect("returning frame");
        let call = frame.observed_call;
        let signal = frame.observed_anchor;
        let cleanup = frame.cleanup_observation;
        let result = self.finish_frame_slot_inner(value);
        let deferred = if let Ok((_, Some(owner))) = &result {
            let delivery = self.frames[*owner]
                .cleanup
                .as_mut()
                .expect("delivery retains its actual owner");
            delivery.pending_call = call;
            delivery.pending_signal = signal;
            true
        } else {
            false
        };
        if let Some(collector) = &mut self.coverage {
            if result.is_ok()
                && !deferred
                && let Some(anchor) = signal
            {
                collector.observe(
                    anchor,
                    super::code::FailureSiteKind::TryPropagation,
                    "signal",
                    "failed",
                );
            }
            if let Some(anchor) = call.filter(|_| !deferred) {
                collector.observe_panic(
                    anchor,
                    "boundary",
                    result.as_ref().err().map(|failure| &failure.cause),
                );
            }
            if let Some(id) = cleanup {
                match &result {
                    Ok(_) => collector.cleanup_completed(id),
                    Err(failure) => collector.cleanup_failed(id, failure.message.clone()),
                }
            }
        }
        result.map(|(value, _)| value)
    }

    fn finish_frame_slot_inner(&mut self, value: Slot) -> Trap<(Value, Option<usize>)> {
        let frame = self.frames.last().expect("a frame");
        let (base, dst, caller_base, writebacks, cache_const) = (
            frame.base,
            frame.dst,
            frame.caller_base,
            frame.writebacks,
            frame.cache_const,
        );
        let entries = self.program.writebacks[writebacks as usize].clone();
        let finals: Vec<(Writeback, Value)> = entries
            .into_iter()
            .map(|w| (w, self.take_cleanup_reg(base, w.param)))
            .collect();
        let retired = self.pop_frame();
        if let Some(id) = cache_const {
            self.consts[id.0 as usize] = Some(self.slot_value(&value));
        }
        if caller_base == usize::MAX {
            let value = self.materialize(value);
            retired
                .ownership
                .retire(&mut self.task_mut(self.current).depth);
            return Ok((value, None));
        }
        let mut finals = finals.into_iter();
        while let Some((writeback, final_value)) = finals.next() {
            let frame = self.frames.len() - 1;
            let caller_frame = self.frames.last().expect("caller");
            let caller = caller_frame.base;
            let module = self.program.body(caller_frame.body).module;
            let at = writeback.span;
            // The callee can invalidate the place it was handed (shortening
            // the list the inout argument pointed into) so writing back is a
            // second chance to trap, not a formality.
            if let Err(failure) = self.write_place(
                frame,
                writeback.source.place.root,
                writeback.source.place.path,
                final_value,
                caller,
                Site { module, span: at },
            ) {
                self.frames[frame].plan = writeback.return_plan;
                let mut owned = vec![failure.value];
                owned.extend(finals.map(|(_, value)| value));
                let pending = self.materialize(value);
                let cleanup = self.finish_delivery(
                    DeliveryTarget {
                        frame,
                        base: caller,
                        dst,
                        site: Site { module, span: at },
                    },
                    owned,
                    Some(pending),
                    Some(failure.panic),
                    retired.ownership,
                )?;
                debug_assert!(cleanup.is_none(), "a failed delivery has no value");
                return Ok((Value::Unit, Some(frame)));
            }
        }
        self.set_slot(caller_base, dst, value);
        retired
            .ownership
            .retire(&mut self.task_mut(self.current).depth);
        Ok((Value::Unit, None))
    }

    /// Empties the argument window into the call.
    ///
    /// A window register is dead the moment the call reads it (writebacks
    /// read the *callee's* parameters) so moving keeps an argument uniquely
    /// held all the way to the callee, which is what makes `inout` free. A
    /// blocking op is the exception: it parks by rewinding onto its own
    /// instruction, so its window has to survive to be read again.
    fn collect(&mut self, base: usize, start: Reg, count: u32, restartable: bool) -> Vec<Value> {
        (0..count)
            .map(|i| {
                if restartable {
                    self.read_reg(base, start + i)
                } else {
                    self.take_reg(base, start + i)
                }
            })
            .collect()
    }

    fn collect_slots(&mut self, base: usize, start: Reg, count: u32) -> Vec<Slot> {
        (0..count)
            .map(|offset| self.move_reg(base, start + offset))
            .collect()
    }

    fn collect_heap(&mut self, base: usize, start: Reg, count: u32) -> Heap<Vec<Value>> {
        Heap::from_values((0..count).map(|offset| self.take_reg(base, start + offset)))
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

    fn make_closure(&mut self, frame: usize, body: BodyId, captures: u32) -> Value {
        let info = self.program.body(body);
        let (module, site) = info.site.expect("a closure body knows its site");
        let sources = self.program.captures[captures as usize].clone();
        let base = self.frames[frame].base;
        let captured = sources
            .iter()
            .map(|source| match source {
                CaptureSrc::Shared(Root::Local(slot)) => match &self.regs[base + *slot as usize] {
                    Slot::Cell(cell) => Capture::Cell(cell.clone()),
                    _ => unreachable!("shared capture slots live in cells"),
                },
                CaptureSrc::Boxed(Root::Local(slot)) => {
                    Capture::Cell(Heap::new(RefCell::new(self.read_reg(base, *slot))))
                }
                CaptureSrc::Snapshot(Operand {
                    place:
                        Place {
                            root: Root::Local(slot),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                }) => Capture::Snapshot(self.read_reg(base, *slot)),
                CaptureSrc::Snapshot(Operand {
                    place:
                        Place {
                            root: Root::Local(slot),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                }) => Capture::Snapshot(self.take_reg(base, *slot)),
                CaptureSrc::Shared(Root::Capture(index)) => {
                    match &self.frames[frame].captures[*index as usize] {
                        Capture::Cell(cell) => Capture::Cell(cell.clone()),
                        Capture::Snapshot(_) => unreachable!("shared sources live in cells"),
                    }
                }
                CaptureSrc::Boxed(Root::Capture(index)) => Capture::Cell(Heap::new(RefCell::new(
                    self.frames[frame].captures[*index as usize].read(),
                ))),
                CaptureSrc::Snapshot(Operand {
                    place:
                        Place {
                            root: Root::Capture(index),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                }) => Capture::Snapshot(self.frames[frame].captures[*index as usize].read()),
                CaptureSrc::Snapshot(Operand {
                    place:
                        Place {
                            root: Root::Capture(index),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                }) => Capture::Snapshot(self.frames[frame].captures[*index as usize].take()),
                CaptureSrc::Snapshot(_) => unreachable!("verified snapshot operand"),
            })
            .collect();
        Value::Closure(Heap::new(ClosureValue {
            module,
            site,
            captures: captured,
            copy: self.program.copy_of.contains_key(&body),
        }))
    }

    // ---- projection ----

    fn validate_place(&mut self, frame: usize, root: Root, path: u32, site: Site) -> Trap<()> {
        let base = self.frames[frame].base;
        let projs = &self.program.paths[path as usize];
        let resolved = match root {
            Root::Local(reg) => {
                self.resolve_projection_slot(base + reg as usize, &[], projs, base, site)
            }
            Root::Capture(index) => match &self.frames[frame].captures[index as usize] {
                Capture::Cell(cell) => {
                    self.resolve_projection(&cell.borrow(), &[], projs, base, site)
                }
                Capture::Snapshot(value) => self.resolve_projection(value, &[], projs, base, site),
            },
        };
        resolved.map(|_| ())
    }

    #[cfg(not(target_family = "wasm"))]
    fn materialize_projection_owner(&mut self, mut slot: usize) {
        while let Slot::Borrowed(owner) | Slot::BorrowedPlace { owner, .. } = &self.regs[slot] {
            slot = *owner;
        }
        if matches!(self.regs[slot], Slot::Native(_)) {
            let Slot::Native(value) = std::mem::replace(&mut self.regs[slot], Slot::Uninit) else {
                unreachable!()
            };
            self.regs[slot] = Slot::Direct(value.into_value());
        }
    }

    fn resolve_projection_slot(
        &mut self,
        slot: usize,
        prefix: &[ValueProjection],
        projs: &[Proj],
        base: usize,
        site: Site,
    ) -> Trap<Vec<ValueProjection>> {
        if let Slot::BorrowedPlace { owner, path } = self.resolved_slot(slot) {
            let owner = *owner;
            let mut combined = path.clone();
            combined.extend_from_slice(prefix);
            return self.resolve_projection_slot(owner, &combined, projs, base, site);
        }
        if prefix.is_empty() && projs.is_empty() {
            return Ok(Vec::new());
        }
        #[cfg(not(target_family = "wasm"))]
        self.materialize_projection_owner(slot);
        match self.resolved_slot(slot) {
            Slot::Direct(value) => self.resolve_projection(value, prefix, projs, base, site),
            Slot::Cell(cell) => self.resolve_projection(&cell.borrow(), prefix, projs, base, site),
            _ => unreachable!("checked projection base"),
        }
    }

    fn resolve_projection(
        &self,
        value: &Value,
        prefix: &[ValueProjection],
        projs: &[Proj],
        base: usize,
        site: Site,
    ) -> Trap<Vec<ValueProjection>> {
        let mut resolved = prefix.to_vec();
        for proj in projs {
            let selected = match proj {
                Proj::Field(field) => ValueProjection::Field(*field as usize),
                Proj::Index(reg) => {
                    let len = value
                        .selected_list_len(&resolved)
                        .expect("checked list base");
                    let at = self.read_int(base, *reg);
                    let index = usize::try_from(at)
                        .ok()
                        .filter(|index| *index < len)
                        .ok_or_else(|| {
                            self.raise_boxed(
                                site.module,
                                site.span,
                                format!("index {at} is out of bounds (length {len})"),
                            )
                        })?;
                    ValueProjection::Index(index)
                }
                Proj::Key(reg) => ValueProjection::Key(
                    MapKey::of(&self.read_reg(base, *reg)).expect("checked key"),
                ),
                Proj::Slice(reg) => {
                    let len = value
                        .selected_list_len(&resolved)
                        .expect("checked slice base");
                    let (start, end) = self.slice_bounds(base, *reg, len, site)?;
                    ValueProjection::Slice(start, end)
                }
            };
            resolved.push(selected);
            if !value.has_selected(&resolved) {
                return Err(self.raise_boxed(
                    site.module,
                    site.span,
                    "no value for this key".to_string(),
                ));
            }
        }
        Ok(resolved)
    }

    fn project_slot(
        &mut self,
        src: Reg,
        path: u32,
        base: usize,
        site: Site,
        as_place: bool,
    ) -> Trap<Value> {
        let projs = &self.program.paths[path as usize];
        if projs.is_empty() {
            return Ok(self.read_reg(base, src));
        }
        #[cfg(not(target_family = "wasm"))]
        self.materialize_projection_owner(base + src as usize);
        match self.resolved_slot(base + src as usize) {
            Slot::Direct(value) => self.project_ref(value, projs, base, site, as_place),
            Slot::Cell(cell) => self.project_ref(&cell.borrow(), projs, base, site, as_place),
            Slot::Int(_) | Slot::Float(_) | Slot::Bool(_) | Slot::Unit => {
                unreachable!("a projected value survived checking as a scalar")
            }
            Slot::BorrowedPlace { owner, path } => self.project_ref(
                &self.read_borrowed_place(*owner, path),
                projs,
                base,
                site,
                as_place,
            ),
            Slot::Borrowed(_) => unreachable!("resolved slots are not borrowed"),
            #[cfg(not(target_family = "wasm"))]
            Slot::Native(_) => unreachable!("projection owners are materialized"),
            Slot::Uninit => unreachable!("a projected register is initialized"),
        }
    }

    fn project_ref(
        &self,
        value: &Value,
        projs: &[Proj],
        base: usize,
        site: Site,
        as_place: bool,
    ) -> Trap<Value> {
        let Some((proj, rest)) = projs.split_first() else {
            return Ok(value.clone());
        };
        let Site { module, span } = site;
        match (proj, value) {
            (Proj::Field(index), Value::Struct { fields, .. }) => {
                self.project_ref(&fields[*index as usize], rest, base, site, as_place)
            }
            (Proj::Field(index), Value::Tuple(items)) => {
                self.project_ref(&items[*index as usize], rest, base, site, as_place)
            }
            (Proj::Field(index), Value::List(items)) => {
                self.project_ref(&items[*index as usize], rest, base, site, as_place)
            }
            (Proj::Field(index), Value::Enum { payload, .. }) => {
                self.project_ref(&payload[*index as usize], rest, base, site, as_place)
            }
            (Proj::Index(reg), Value::List(items)) => {
                let at = self.read_int(base, *reg);
                match usize::try_from(at).ok().filter(|i| *i < items.len()) {
                    Some(index) => self.project_ref(&items[index], rest, base, site, as_place),
                    None => Err(self.raise_boxed(
                        module,
                        span,
                        format!("index {at} is out of bounds (length {})", items.len()),
                    )),
                }
            }
            (Proj::Index(reg), Value::Bytes(bytes)) => self.read_byte(bytes, *reg, base, site),
            (Proj::Key(reg), Value::Map(map)) => {
                let key = self.read_reg(base, *reg);
                let key = MapKey::of(&key).expect("the checker proved this key hashes");
                match (map.get(&key), as_place) {
                    (Some(found), true) => self.project_ref(found, rest, base, site, as_place),
                    (Some(found), false) => {
                        let option = Value::Enum {
                            id: self.checked.world.option,
                            variant: 0,
                            payload: Heap::new(vec![found.clone()]),
                        };
                        if rest.is_empty() {
                            Ok(option)
                        } else {
                            self.project_ref(&option, rest, base, site, as_place)
                        }
                    }
                    (None, true) => {
                        Err(self.raise_boxed(module, span, "no value for this key".to_string()))
                    }
                    (None, false) => {
                        let option = Value::Enum {
                            id: self.checked.world.option,
                            variant: 1,
                            payload: Heap::new(Vec::new()),
                        };
                        if rest.is_empty() {
                            Ok(option)
                        } else {
                            self.project_ref(&option, rest, base, site, as_place)
                        }
                    }
                }
            }
            (Proj::Slice(range), value) => {
                let range = self.read_reg(base, *range);
                let sliced = slice_list(value, &range, self.checked.world.range)
                    .map_err(|message| self.raise_boxed(module, span, message))?;
                if rest.is_empty() {
                    Ok(sliced)
                } else {
                    self.project_ref(&sliced, rest, base, site, as_place)
                }
            }
            (proj, other) => unreachable!("{proj:?} of {other:?} survived checking"),
        }
    }

    fn project(
        &mut self,
        mut value: Value,
        path: u32,
        base: usize,
        site: Site,
        as_place: bool,
    ) -> Trap<Value> {
        let Site { module, span } = site;
        let projs = self.program.paths[path as usize].clone();
        for proj in &projs {
            value = match (proj, &value) {
                (
                    Proj::Field(index),
                    Value::Struct { fields, .. }
                    | Value::Tuple(fields)
                    | Value::Enum {
                        payload: fields, ..
                    },
                ) => fields[*index as usize].clone(),
                (Proj::Index(reg), Value::List(items)) => {
                    let at = self.read_int(base, *reg);
                    match usize::try_from(at).ok().filter(|i| *i < items.len()) {
                        Some(index) => items[index].clone(),
                        None => {
                            return Err(self.raise_boxed(
                                module,
                                span,
                                format!("index {at} is out of bounds (length {})", items.len()),
                            ));
                        }
                    }
                }
                (Proj::Index(reg), Value::Bytes(bytes)) => {
                    self.read_byte(bytes, *reg, base, site)?
                }
                (Proj::Key(reg), Value::Map(map)) => {
                    let key = self.read_reg(base, *reg);
                    let key = MapKey::of(&key).expect("the checker proved this key hashes");
                    match (map.get(&key), as_place) {
                        (Some(found), true) => found.clone(),
                        (Some(found), false) => Value::Enum {
                            id: self.checked.world.option,
                            variant: 0,
                            payload: Heap::new(vec![found.clone()]),
                        },
                        (None, true) => {
                            return Err(self.raise_boxed(
                                module,
                                span,
                                "no value for this key".to_string(),
                            ));
                        }
                        (None, false) => Value::Enum {
                            id: self.checked.world.option,
                            variant: 1,
                            payload: Heap::new(Vec::new()),
                        },
                    }
                }
                (Proj::Slice(range), value) => {
                    let range = self.read_reg(base, *range);
                    slice_list(value, &range, self.checked.world.range)
                        .map_err(|message| self.raise_boxed(module, span, message))?
                }
                (proj, other) => unreachable!("{proj:?} of {other:?} survived checking"),
            };
        }
        Ok(value)
    }

    fn read_byte(&self, bytes: &WzBytes, index: Reg, base: usize, site: Site) -> Trap<Value> {
        let at = self.read_int(base, index);
        match usize::try_from(at).ok().filter(|i| *i < bytes.len()) {
            Some(index) => Ok(Value::byte(bytes.as_slice()[index])),
            None => Err(self.raise_boxed(
                site.module,
                site.span,
                format!("index {at} is out of bounds (length {})", bytes.len()),
            )),
        }
    }

    /// Writes `new` through the rest of a path into `bytes`, whose visible
    /// window is `window`. A byte is the last step of any path.
    fn write_bytes(
        &self,
        bytes: &mut WzBytes,
        window: (usize, usize),
        projs: &[Proj],
        new: &mut Option<Value>,
        base: usize,
        site: Site,
    ) -> Trap<()> {
        let (start, end) = window;
        match projs {
            [] => {
                let Some(Value::Bytes(segment)) = new.take() else {
                    unreachable!("slice assignment type survived checking")
                };
                bytes.replace_range(start..end, segment.as_slice());
                Ok(())
            }
            [Proj::Index(reg)] => {
                let at = self.read_int(base, *reg);
                let len = end - start;
                let Some(index) = usize::try_from(at).ok().filter(|i| *i < len) else {
                    return Err(self.raise_boxed(
                        site.module,
                        site.span,
                        format!("index {at} is out of bounds (length {len})"),
                    ));
                };
                let byte = new.take().expect("a write has a value").as_byte();
                bytes.as_mut_slice()[start + index] = byte;
                Ok(())
            }
            [Proj::Slice(range), rest @ ..] => {
                let (a, b) = self.slice_bounds(base, *range, end - start, site)?;
                self.write_bytes(bytes, (start + a, start + b), rest, new, base, site)
            }
            _ => unreachable!("a byte has no place below it"),
        }
    }

    fn slice_bounds(
        &self,
        base: usize,
        range: Reg,
        len: usize,
        site: Site,
    ) -> Trap<(usize, usize)> {
        let Site { module, span } = site;
        let range = self.read_reg(base, range);
        range_slice_bounds(&range, self.checked.world.range, len)
            .map_err(|message| self.raise_boxed(module, span, message))
    }

    /// Rewrites the value at a place.
    ///
    /// The value comes out of its root first, so what the walk uniquifies is
    /// held nowhere else and each hop costs nothing: writing through a place
    /// is the same ownership threading a `&` argument gets. The root is put
    /// back even when the walk traps, because a trap can be caught by a scope
    /// above and the place still has to hold a value.
    fn write_place(
        &mut self,
        frame: usize,
        root: Root,
        path: u32,
        new: Value,
        base: usize,
        site: Site,
    ) -> Result<(), WriteFailure> {
        if self.program.paths[path as usize].is_empty() {
            self.write_root(root, new);
            return Ok(());
        }
        let mut target = self.take_root(frame, root);
        let projs = self.program.paths[path as usize].clone();
        let mut new = Some(new);
        let done = self.write_projected(&mut target, &projs, &mut new, base, site);
        self.write_root(root, target);
        done.map_err(|panic| WriteFailure {
            panic,
            value: new.expect("a failed place write has not consumed its value"),
        })
    }

    fn swap_tuple_reg(&mut self, base: usize, source: Reg, path: u32, value: Value) -> Value {
        let mut source_value = self.take_reg(base, source);
        let path = self.program.paths[path as usize].clone();
        let previous = Self::swap_tuple_path(&mut source_value, &path, value);
        self.set_reg(base, source, source_value);
        previous
    }

    fn swap_tuple_path(target: &mut Value, path: &[Proj], value: Value) -> Value {
        let Some((first, rest)) = path.split_first() else {
            return std::mem::replace(target, value);
        };
        let Proj::Field(field) = first else {
            unreachable!("a tuple assignment source path contains only fields")
        };
        let Value::Tuple(parts) = target else {
            unreachable!("a tuple assignment source holds its checked tuple")
        };
        Self::swap_tuple_path(&mut parts.make_mut()[*field as usize], rest, value)
    }

    /// Moves the value at a path out of `target`, leaving a hole behind.
    ///
    /// Every hop on the way is uniquified exactly once (the design's
    /// uniquify-chain) so a nested `&a.b[i].c` costs one clone per shared
    /// hop rather than a copy-out and copy-in of every level.
    fn take_rvalue_projected(
        &mut self,
        value: &mut Value,
        projs: &[Proj],
        base: usize,
        site: Site,
    ) -> Trap<Value> {
        if let [Proj::Key(reg)] = projs {
            let key = MapKey::of(&self.read_reg(base, *reg)).expect("a checked map key");
            if let Value::Map(map) = value {
                let selected = if map.get(&key).is_some() {
                    Some(
                        map.make_mut()
                            .insert(key, Value::Unit)
                            .expect("an existing map key"),
                    )
                } else {
                    None
                };
                return Ok(Value::Enum {
                    id: self.checked.world.option,
                    variant: u32::from(selected.is_none()),
                    payload: Heap::from_values(selected.into_iter()),
                });
            }
        }
        self.take_projected(value, projs, base, site)
    }

    fn take_projected(
        &mut self,
        target: &mut Value,
        projs: &[Proj],
        base: usize,
        site: Site,
    ) -> Trap<Value> {
        let Site { module, span } = site;
        let Some((first, rest)) = projs.split_first() else {
            return Ok(std::mem::replace(target, Value::unit()));
        };
        match (first, target) {
            (
                Proj::Field(index),
                Value::Struct { fields, .. }
                | Value::Tuple(fields)
                | Value::Enum {
                    payload: fields, ..
                },
            ) => {
                let fields = fields.make_mut();
                self.take_projected(&mut fields[*index as usize], rest, base, site)
            }
            (Proj::Index(reg), Value::List(items)) => {
                let at = self.read_int(base, *reg);
                let len = items.len();
                match usize::try_from(at).ok().filter(|i| *i < len) {
                    Some(index) => {
                        let items = items.as_mut_slice();
                        self.take_projected(&mut items[index], rest, base, site)
                    }
                    None => Err(self.raise_boxed(
                        module,
                        span,
                        format!("index {at} is out of bounds (length {len})"),
                    )),
                }
            }
            (Proj::Key(reg), Value::Map(map)) => {
                let key = self.read_reg(base, *reg);
                let key = MapKey::of(&key).expect("the checker proved this key hashes");
                let map = map.make_mut();
                match map.get_mut(&key) {
                    Some(slot) => {
                        if rest.is_empty() {
                            return Ok(std::mem::replace(slot, Value::unit()));
                        }
                        let mut inner = std::mem::replace(slot, Value::unit());
                        let taken = self.take_projected(&mut inner, rest, base, site);
                        if let Some(slot) = map.get_mut(&key) {
                            *slot = inner;
                        }
                        taken
                    }
                    None => {
                        Err(self.raise_boxed(module, span, "no value for this key".to_string()))
                    }
                }
            }
            (Proj::Index(_) | Proj::Slice(_), bytes @ Value::Bytes(_)) => {
                self.project_ref(bytes, projs, base, site, true)
            }
            // A slice is a value window; writeback replaces the selected range.
            (Proj::Slice(range), Value::List(items)) => {
                let len = items.len();
                let (a, b) = self.slice_bounds(base, *range, len, site)?;
                if rest.is_empty() {
                    let selected = items.as_mut_slice()[a..b]
                        .iter_mut()
                        .map(|value| std::mem::replace(value, Value::unit()))
                        .collect();
                    return Ok(Value::List(WzList::new(selected)));
                }
                let selected = items.as_mut_slice()[a..b]
                    .iter_mut()
                    .map(|value| std::mem::replace(value, Value::unit()))
                    .collect();
                let mut inner = Value::List(WzList::new(selected));
                let taken = self.take_projected(&mut inner, rest, base, site);
                let Value::List(segment) = inner else {
                    unreachable!()
                };
                items.replace_range(a..b, segment);
                taken
            }
            (proj, value) => unreachable!("{proj:?} through {value:?} survived checking"),
        }
    }

    fn retire_vacancy(&mut self, place: Place, site: Site) -> Trap<()> {
        use crate::interp::value::ValueProjection;
        let frame = self.frames.len() - 1;
        let base = self.frames[frame].base;
        let path = &self.program.paths[place.path as usize];
        let mut root = match place.root {
            Root::Local(slot) => self.take_cleanup_reg(base, slot),
            Root::Capture(_) => self.take_root(frame, place.root),
        };
        let result = (|| {
            let mut resolved = Vec::with_capacity(path.len());
            for projection in path {
                resolved.push(match projection {
                    Proj::Field(field) => ValueProjection::Field(*field as usize),
                    Proj::Index(index) => {
                        ValueProjection::Index(self.read_int(base, *index) as usize)
                    }
                    Proj::Key(key) => ValueProjection::Key(
                        MapKey::of(&self.read_reg(base, *key)).expect("checked key"),
                    ),
                    Proj::Slice(range) => {
                        let len = root.selected_list_len(&resolved).ok_or_else(|| {
                            self.raise_boxed(
                                site.module,
                                site.span,
                                "invalid list vacancy".to_string(),
                            )
                        })?;
                        let (start, end) = self.slice_bounds(base, *range, len, site)?;
                        ValueProjection::Slice(start, end)
                    }
                });
            }
            if root.remove_selected_vacancy(&resolved) {
                Ok(())
            } else {
                Err(self.raise_boxed(site.module, site.span, "invalid list vacancy".to_string()))
            }
        })();
        self.write_root(place.root, root);
        result
    }

    fn write_projected(
        &mut self,
        target: &mut Value,
        projs: &[Proj],
        new: &mut Option<Value>,
        base: usize,
        site: Site,
    ) -> Trap<()> {
        let Site { module, span } = site;
        let Some((first, rest)) = projs.split_first() else {
            *target = new.take().expect("a write has a value");
            return Ok(());
        };
        match (first, target) {
            (
                Proj::Field(index),
                Value::Struct { fields, .. }
                | Value::Tuple(fields)
                | Value::Enum {
                    payload: fields, ..
                },
            ) => {
                let fields = fields.make_mut();
                self.write_projected(&mut fields[*index as usize], rest, new, base, site)
            }
            (Proj::Index(reg), Value::List(items)) => {
                let at = self.read_int(base, *reg);
                let len = items.len();
                match usize::try_from(at).ok().filter(|i| *i < len) {
                    Some(index) => {
                        let items = items.as_mut_slice();
                        self.write_projected(&mut items[index], rest, new, base, site)
                    }
                    None => Err(self.raise_boxed(
                        module,
                        span,
                        format!("index {at} is out of bounds (length {len})"),
                    )),
                }
            }
            (Proj::Key(reg), Value::Map(map)) => {
                let key = self.read_reg(base, *reg);
                let key = MapKey::of(&key).expect("the checker proved this key hashes");
                let map = map.make_mut();
                if rest.is_empty() {
                    let _ = map.insert(key, new.take().expect("a write has a value"));
                    return Ok(());
                }
                match map.get(&key) {
                    Some(existing) => {
                        let mut inner = existing.clone();
                        self.write_projected(&mut inner, rest, new, base, site)?;
                        let _ = map.insert(key, inner);
                        Ok(())
                    }
                    None => {
                        Err(self.raise_boxed(module, span, "no value for this key".to_string()))
                    }
                }
            }
            (Proj::Index(_) | Proj::Slice(_), Value::Bytes(bytes)) => {
                let len = bytes.len();
                self.write_bytes(bytes, (0, len), projs, new, base, site)
            }
            (Proj::Slice(range), Value::List(items)) => {
                let len = items.len();
                let (a, b) = self.slice_bounds(base, *range, len, site)?;
                if rest.is_empty() {
                    let Value::List(segment) = new.take().expect("a write has a value") else {
                        unreachable!("slice assignment type survived checking")
                    };
                    items.replace_range(a..b, segment);
                    return Ok(());
                }
                let mut inner = Value::List(items.slice(a, b));
                self.write_projected(&mut inner, rest, new, base, site)?;
                let Value::List(segment) = inner else {
                    unreachable!()
                };
                items.replace_range(a..b, segment);
                Ok(())
            }
            (proj, other) => unreachable!("{proj:?} of {other:?} survived checking"),
        }
    }

    // ---- calls ----

    fn retained_call_args(
        &self,
        frame: usize,
        callee: Callee,
        start: Reg,
        count: u32,
        writebacks: u32,
    ) -> RetainMask {
        let owner = &self.frames[frame];
        let pc = owner
            .pc
            .checked_sub(1)
            .expect("a call instruction is active");
        let body = self.program.body(owner.body);
        let writebacks = &self.program.writebacks[writebacks as usize];
        let ownership = self.ownership[owner.body.0 as usize].state_before(self.program, body, pc);
        let mut retain = RetainMask::default();
        for offset in 0..count {
            let kept = ownership[(start + offset) as usize] == super::code::OwnershipClass::Linear
                && !self.program.reads_param(callee, offset as usize)
                || writebacks.iter().any(|entry| entry.param == offset);
            retain.push(kept);
        }
        retain
    }

    fn finish_builtin(
        &mut self,
        frame: usize,
        base: usize,
        dst: Reg,
        writebacks: u32,
        site: Site,
        outcome: crate::interp::builtins::Outcome,
    ) -> Trap<Option<Value>> {
        let entries = self.program.writebacks[writebacks as usize].clone();
        let (value, mut owned, primary) = match outcome {
            Ok(mut success) => {
                let mut primary = None;
                if let Some(new_first) = success.writeback {
                    let entry = entries
                        .first()
                        .copied()
                        .expect("an inout builtin has a place");
                    if let Err(failure) = self.write_place(
                        frame,
                        entry.source.place.root,
                        entry.source.place.path,
                        new_first,
                        base,
                        site,
                    ) {
                        self.frames[frame].plan = entry.return_plan;
                        primary = Some(failure.panic);
                        success.owned.push(crate::interp::builtins::OwnedValue {
                            param: entry.param as usize,
                            value: failure.value,
                        });
                    }
                }
                (Some(success.value), success.owned, primary)
            }
            Err(failure) => (None, failure.owned, Some(failure.panic)),
        };
        owned.sort_by_key(|owned| owned.param);
        self.finish_delivery(
            DeliveryTarget {
                frame,
                base,
                dst,
                site,
            },
            owned.into_iter().map(|owned| owned.value).collect(),
            value,
            primary,
            CallOwnership::Synthetic,
        )
    }

    fn finish_delivery(
        &mut self,
        target: DeliveryTarget,
        owned: Vec<Value>,
        mut value: Option<Value>,
        mut primary: Option<Box<Panic>>,
        ownership: CallOwnership,
    ) -> Trap<Option<Value>> {
        let mut leaves = cleanup_values(owned, &self.checked.world);
        if primary.is_some()
            && let Some(pending) = value.take()
        {
            leaves.extend(cleanup_plan(pending, &self.checked.world, &[]));
        }
        if leaves.is_empty() {
            if let Some(panic) = primary {
                ownership.retire(&mut self.task_mut(self.current).depth);
                return Err(panic);
            }
            self.set_reg(
                target.base,
                target.dst,
                value.expect("a successful builtin has a value"),
            );
            ownership.retire(&mut self.task_mut(self.current).depth);
            return Ok(None);
        }
        let shield_depth = self.task(self.current).open.len();
        let observations = self.cleanup_observations(
            self.frames[target.frame].observed_anchor,
            super::coverage::CleanupMode::Delivery,
            &leaves,
        );
        self.frames[target.frame].cleanup = Some(Cleanup {
            pc: self.frames[target.frame].pc,
            leaves,
            observations,
            pending_call: None,
            pending_signal: None,
            shield_depth,
            site: target.site,
            arg: target.dst,
            after: CleanupAfter::Delivery {
                dst: target.dst,
                value,
                ownership,
            },
        });
        self.frames[target.frame].deferred = primary.take();
        self.drive_frame_cleanup(target.frame)
    }

    fn call(
        &mut self,
        frame: usize,
        base: usize,
        call: Invocation,
        site: Site,
        admission: CallAdmission,
    ) -> Trap<Option<Value>> {
        let Site { module, span } = site;
        let Invocation {
            dst,
            callee,
            start,
            count,
            writebacks,
            copy,
        } = call;
        match self.program.resolve_callee(callee) {
            Callee::Fn(id) => {
                let body = self.program.call_target(id, copy);
                let name = self.checked.world.fn_info(id).name.clone();
                let args = self.collect_slots(base, start, count);
                Rc::make_mut(&mut self.stack).push(StackEntry { name, module, span });
                self.push_frame_slots(
                    body,
                    args,
                    Vec::new(),
                    Ret {
                        dst,
                        caller_base: base,
                        writebacks,
                        named: true,
                        cache_const: None,
                    },
                    site,
                    admission,
                )?;
                Ok(None)
            }
            Callee::Builtin(id) => {
                let kind = self.checked.world.builtin(id).kind;
                let retain = self.retained_call_args(frame, callee, start, count, writebacks);
                let args = self.collect(base, start, count, blocking(kind));
                if let Some(outcome) = self.concurrency(kind, &args, site) {
                    let finished = !matches!(outcome, Ok(None));
                    if finished {
                        for offset in 0..count {
                            let at = base + (start + offset) as usize;
                            if !matches!(self.regs[at], Slot::Cell(_)) {
                                self.regs[at] = Slot::Uninit;
                            }
                        }
                    }
                    return match outcome {
                        Ok(Some(value)) => {
                            self.set_reg(base, dst, value);
                            Ok(None)
                        }
                        Ok(None) => Ok(None),
                        Err(panic) => self.fail_handoff(
                            DeliveryTarget {
                                frame,
                                base,
                                dst,
                                site,
                            },
                            args,
                            panic,
                        ),
                    };
                }
                let host: &mut dyn Host = self;
                let called = host.builtin(kind, args, retain.as_slice(), module, span);
                self.finish_builtin(frame, base, dst, writebacks, site, called)
            }
            Callee::Struct(id) => {
                let fields = self.collect_heap(base, start, count);
                self.set_reg(base, dst, Value::Struct { id, fields });
                Ok(None)
            }
            Callee::Variant(enm, variant) => {
                let payload = self.collect_heap(base, start, count);
                self.set_reg(
                    base,
                    dst,
                    Value::Enum {
                        id: enm,
                        variant,
                        payload,
                    },
                );
                Ok(None)
            }
            Callee::Dictionary(_) => unreachable!("dictionary calls resolve before dispatch"),
            Callee::Value(reg) => {
                let value = self.read_reg(base, reg);
                // A blocking builtin behind a value parks and re-runs this
                // instruction, so its argument window must survive the retry.
                let restartable = matches!(&value, Value::Builtin(id)
                    if blocking(self.checked.world.builtin(*id).kind));
                let retain = if matches!(&value, Value::Builtin(_)) {
                    self.retained_call_args(frame, callee, start, count, writebacks)
                } else {
                    RetainMask::default()
                };
                let args = self.collect(base, start, count, restartable);
                if let Some(result) = self.enter_value(value, args, retain, dst, base, site)? {
                    if restartable {
                        for offset in 0..count {
                            let at = base + (start + offset) as usize;
                            if !matches!(self.regs[at], Slot::Cell(_)) {
                                self.regs[at] = Slot::Uninit;
                            }
                        }
                    }
                    self.set_reg(base, dst, result);
                }
                Ok(None)
            }
        }
    }

    /// Calls whatever a function value turns out to be. `Some(value)` means it
    /// finished immediately; `None` means a frame was pushed and the loop must
    /// keep running.
    fn enter_value(
        &mut self,
        value: Value,
        args: Vec<Value>,
        retain: RetainMask,
        dst: Reg,
        base: usize,
        site: Site,
    ) -> Trap<Option<Value>> {
        let Site { module, span } = site;
        match value {
            Value::Fn(value) => {
                let id = self.checked.world.fn_id(value.module, value.site);
                let body = self.program.fns[id.0 as usize];
                let name = self.checked.world.fn_info(id).name.clone();
                Rc::make_mut(&mut self.stack).push(StackEntry { name, module, span });
                self.push_frame(
                    body,
                    args,
                    Vec::new(),
                    Ret {
                        dst,
                        caller_base: base,
                        writebacks: 0,
                        named: true,
                        cache_const: None,
                    },
                    site,
                    CallAdmission::Guest,
                )?;
                Ok(None)
            }
            Value::Closure(closure) => {
                let body = self.program.closure_target(&closure);
                Rc::make_mut(&mut self.stack).push(StackEntry {
                    name: "fn(..)".to_string(),
                    module,
                    span,
                });
                self.push_frame(
                    body,
                    args,
                    closure.captures.clone(),
                    Ret {
                        dst,
                        caller_base: base,
                        writebacks: 0,
                        named: true,
                        cache_const: None,
                    },
                    site,
                    CallAdmission::Guest,
                )?;
                Ok(None)
            }
            Value::Builtin(id) => {
                let kind = self.checked.world.builtin(id).kind;
                if let Some(outcome) = self.concurrency(kind, &args, site) {
                    return match outcome {
                        Err(panic) => self.fail_handoff(
                            DeliveryTarget {
                                frame: self.frames.len() - 1,
                                base,
                                dst,
                                site,
                            },
                            args,
                            panic,
                        ),
                        outcome => outcome,
                    };
                }
                let host: &mut dyn Host = self;
                let called = host.builtin(kind, args, retain.as_slice(), module, span);
                self.finish_builtin(self.frames.len() - 1, base, dst, 0, site, called)
            }
            Value::StructCtor(id) => Ok(Some(Value::Struct {
                id,
                fields: Heap::new(args),
            })),
            Value::VariantCtor(enm, variant) => Ok(Some(Value::Enum {
                id: enm,
                variant,
                payload: Heap::new(args),
            })),
            other => unreachable!("calling {other:?} survived checking"),
        }
    }

    // ---- green threads ----

    fn task(&self, id: usize) -> &Task {
        self.tasks[id].as_ref().expect("a live thread")
    }

    fn task_mut(&mut self, id: usize) -> &mut Task {
        self.tasks[id].as_mut().expect("a live thread")
    }

    fn current_key(&self) -> TaskKey {
        self.task(self.current).key
    }

    fn task_by_key(&self, key: TaskKey) -> Option<&Task> {
        self.tasks
            .get(key.slot as usize)
            .and_then(Option::as_ref)
            .filter(|task| task.key == key)
    }

    fn task_by_key_mut(&mut self, key: TaskKey) -> Option<&mut Task> {
        self.tasks
            .get_mut(key.slot as usize)
            .and_then(Option::as_mut)
            .filter(|task| task.key == key)
    }

    fn scope(&self, id: usize) -> &Scope {
        self.scopes[id].as_ref().expect("an open scope")
    }

    fn scope_mut(&mut self, id: usize) -> &mut Scope {
        self.scopes[id].as_mut().expect("an open scope")
    }

    fn take_state(&mut self) -> Saved {
        debug_assert_eq!(self.const_frames, 0);
        heap::deactivate_frame();
        heap::deactivate_task();
        Saved {
            frames: std::mem::take(&mut self.frames),
            regs: std::mem::take(&mut self.regs),
            stack: std::mem::take(&mut self.stack),
            fuel: self.fuel,
            unwind: self.unwind.take(),
        }
    }

    fn install(&mut self, saved: Saved) {
        if let Some(heap) = &self.task(self.current).heap {
            heap.activate();
        }
        self.frames = saved.frames;
        self.regs = saved.regs;
        self.stack = saved.stack;
        self.fuel = saved.fuel;
        self.unwind = saved.unwind;
        if let Some(frame) = self.frames.last() {
            frame.heap.activate();
        } else {
            heap::deactivate_frame();
        }
    }

    /// Re-runs the current instruction when this thread wakes. Every blocking
    /// op is written to be restartable, so a wake-up needs no resume point and
    /// a spurious one costs nothing.
    fn retry(&mut self) {
        self.frames.last_mut().expect("a frame").pc -= 1;
    }

    fn runnable(&self) -> bool {
        !self.ready.is_empty()
    }

    /// No task is ready and the unwinding owner `schedule` would wake next is
    /// `joining`, the task asking, or none.
    fn nothing_can_run(&self, joining: Option<TaskKey>) -> bool {
        !self.runnable()
            && self
                .stuck_owner(joining)
                .is_none_or(|owner| Some(owner) == joining)
    }

    fn enqueue_ready(&mut self, id: usize) {
        if std::mem::replace(&mut self.ready_queued[id], true) {
            return;
        }
        self.ready.push_back(id);
        let key = self.task(id).key;
        self.observe_transition(key, crate::runtime::observations::Kind::Queued, None);
    }

    fn observed_site(&self, site: Site) -> crate::runtime::observations::SourceSite {
        let anchor = self.frames.last().and_then(|frame| {
            let body = self.program.body(frame.body);
            if body.module != site.module {
                return None;
            }
            [frame.pc.saturating_sub(1), frame.pc]
                .into_iter()
                .find(|pc| body.spans.get(*pc) == Some(&site.span))
                .map(|pc| (frame.body.0, pc as u32))
        });
        crate::runtime::observations::SourceSite {
            module: site.module.0,
            span: site.span,
            body: anchor.map(|(body, _)| body),
            pc: anchor.map(|(_, pc)| pc),
        }
    }

    fn observe_crossing(&mut self, site: CrossingSite, value: &Value, holders: usize) {
        let mode = value.crossing(holders);
        heap::record_crossing(mode);
        self.observe_transition(
            self.current_key(),
            crate::runtime::observations::Kind::Crossed { site, mode },
            None,
        );
    }

    fn observe_transition(
        &mut self,
        key: TaskKey,
        kind: crate::runtime::observations::Kind,
        site: Option<Site>,
    ) {
        let site = site.or_else(|| {
            self.frames.last().map(|frame| {
                let body = self.program.body(frame.body);
                Site {
                    module: body.module,
                    span: body
                        .spans
                        .get(frame.pc.saturating_sub(1))
                        .copied()
                        .unwrap_or(body.span),
                }
            })
        });
        let site = site.map(|site| self.observed_site(site));
        self.driver
            .observe(crate::runtime::observations::Observation {
                task: Some(crate::runtime::observations::Task {
                    slot: key.slot,
                    generation: key.generation,
                }),
                site,
                kind,
            });
    }

    fn remove_ready(&mut self, id: usize) {
        if !std::mem::replace(&mut self.ready_queued[id], false) {
            return;
        }
        let at = self
            .ready
            .iter()
            .position(|candidate| *candidate == id)
            .expect("a queued task is present");
        self.ready.remove(at);
        self.observe_transition(
            self.task(id).key,
            crate::runtime::observations::Kind::QueueAbandoned,
            None,
        );
    }

    fn begin_observed_wait(&mut self, key: TaskKey) -> u64 {
        if let Some(next) = self.next_observation_wait.checked_add(1) {
            self.next_observation_wait = next;
        } else {
            self.observe_transition(
                key,
                crate::runtime::observations::Kind::Refused {
                    reason: crate::runtime::observations::Refusal::IdentityExhausted,
                },
                None,
            );
        }
        self.task_by_key_mut(key)
            .expect("the waiting task stays live")
            .observation_wait = self.next_observation_wait;
        self.next_observation_wait
    }

    fn is_waiting(&self, key: TaskKey, token: WaitToken) -> bool {
        self.task_by_key(key).is_some_and(|task| {
            matches!(
                &task.state,
                TaskState::Blocked(_, reason) | TaskState::Waiting(_, reason)
                    if reason.token() == token
            )
        })
    }

    fn take_resume(&mut self, token: WaitToken) -> Option<TaskResume> {
        let task = self.task_mut(self.current);
        if task
            .resume
            .as_ref()
            .is_some_and(|reply| reply.token() == token)
        {
            task.resume.take()
        } else {
            None
        }
    }

    fn park(&mut self, reason: Option<WaitReason>, site: Site) -> Trap<()> {
        // A non-root task leaves the deadlock to the root's wake in `schedule`.
        if reason.is_some()
            && self.nothing_can_run(None)
            && (self.current == 0 || !self.root_parked())
        {
            return Err(self.deadlock(site));
        }
        let kind = match &reason {
            Some(reason) => crate::runtime::observations::Kind::Parked {
                wait: reason.token().observation(),
                instance: self.begin_observed_wait(self.current_key()),
            },
            None => crate::runtime::observations::Kind::QuantumYield,
        };
        self.observe_transition(self.current_key(), kind, Some(site));
        drain_deferred(DEFERRED_DROP_BUDGET);
        let saved = self.take_state();
        let current = self.current;
        self.task_mut(current).state = match reason {
            Some(reason) => TaskState::Blocked(saved, reason),
            None => {
                self.enqueue_ready(current);
                TaskState::Ready(saved)
            }
        };
        self.schedule(site)
    }

    fn schedule(&mut self, site: Site) -> Trap<()> {
        while !self.ready.is_empty() {
            let choice = self
                .driver
                .choose_queued_task(&self.ready, self.schedule_event);
            self.schedule_event += 1;
            let at = choice.min(self.ready.len() - 1);
            let id = self.ready.remove(at).expect("the ready queue is nonempty");
            self.ready_queued[id] = false;
            let Some(task) = self.tasks[id].as_mut() else {
                unreachable!("the ready queue contains only live tasks")
            };
            let (cancelling, deadlocked) = (task.cancelling, task.deadlocked);
            let task_state = std::mem::replace(&mut task.state, TaskState::Running);
            self.current = id;
            let key = self.current_key();
            let resumed = match &task_state {
                TaskState::Ready(saved) => saved.frames.last().map(|frame| (frame.body, frame.pc)),
                TaskState::ReadyStart(pending) => Some((pending.body, 0)),
                #[cfg(not(target_family = "wasm"))]
                TaskState::ReadyNative(pending) => Some((pending.body, 0)),
                _ => None,
            }
            .map(|(id, pc)| {
                let body = self.program.body(id);
                crate::runtime::observations::SourceSite {
                    module: body.module.0,
                    span: body.spans.get(pc).copied().unwrap_or(body.span),
                    body: Some(id.0),
                    pc: Some(pc as u32),
                }
            });
            self.driver
                .observe(crate::runtime::observations::Observation {
                    task: Some(crate::runtime::observations::Task {
                        slot: key.slot,
                        generation: key.generation,
                    }),
                    site: resumed,
                    kind: crate::runtime::observations::Kind::Resumed,
                });
            if !self.run_ready(id, task_state) {
                continue;
            }
            let shielded = cancelling && self.cleanup_shielded();
            // A task woken into cancellation or a deadlock inside a handoff takes
            // it at that operation, which hands back what the operation still owns.
            if (deadlocked || cancelling && !shielded) && self.parked_in_handoff() {
                return Ok(());
            }
            let mut anchor = None;
            if let (Some(_), Some(frame)) = (&self.coverage, self.frames.last_mut())
                && frame.pc < self.program.body(frame.body).code.len()
            {
                frame.observed_anchor = Some(super::coverage::CodeAnchor {
                    body: frame.body.0,
                    pc: Some(frame.pc as u32),
                });
                anchor = frame.observed_anchor;
            }
            let site = self.current_site(site);
            if deadlocked {
                self.task_mut(id).deadlocked = false;
                self.begin_unwind(self.deadlock(site));
            } else if self.cancellation_checkpoint(site, anchor) {
                self.begin_unwind(self.cancellation(site));
            }
            return Ok(());
        }
        if self.root_failure.is_some() {
            return Ok(());
        }
        // Nothing can run, so a wait that may end by deadlock runs again: an
        // unwinding owner's wait for its scope first, then the root's wait.
        if let Some(owner) = self.stuck_owner(None) {
            self.abandon_wait(owner);
            return self.schedule(site);
        }
        if let Some(root) = self.tasks.first_mut().and_then(Option::as_mut) {
            // A root held by a failed scope takes the deadlock where it resumes.
            if let TaskState::Waiting(saved, WaitReason::ScopeFailure(_)) = &root.state
                && saved.unwind.is_none()
            {
                root.deadlocked = true;
            }
            let root = root.key;
            if self.abandon_wait(root) {
                return self.schedule(site);
            }
        }
        Err(self.deadlock(site))
    }

    fn root_parked(&self) -> bool {
        self.tasks
            .first()
            .and_then(Option::as_ref)
            .is_some_and(|root| {
                matches!(root.state, TaskState::Blocked(..) | TaskState::Waiting(..))
            })
    }

    /// An unwinding task parked in a wait for its own scope (or `joining`,
    /// about to park in one), none of whose descendants is also one.
    fn stuck_owner(&self, joining: Option<TaskKey>) -> Option<TaskKey> {
        let owners: Vec<TaskKey> = self
            .tasks
            .iter()
            .skip(1)
            .flatten()
            .filter(|task| {
                Some(task.key) == joining
                    || match &task.state {
                        TaskState::Blocked(saved, WaitReason::Scope(_))
                        | TaskState::Waiting(saved, WaitReason::ScopeFailure(_)) => saved
                            .unwind
                            .as_ref()
                            .is_some_and(|unwind| unwind.waiting.is_none()),
                        _ => false,
                    }
            })
            .map(|task| task.key)
            .collect();
        let mut ancestor = vec![false; self.tasks.len()];
        for owner in &owners {
            let mut at = *owner;
            while let Some(scope) = self.task_by_key(at).and_then(|task| task.scope) {
                at = self.scope(scope).owner;
                if std::mem::replace(&mut ancestor[at.slot as usize], true) {
                    break;
                }
            }
        }
        owners
            .into_iter()
            .find(|owner| !ancestor[owner.slot as usize])
    }

    /// Records one cancellation checkpoint of the current task; `true` when
    /// it delivers the cancellation.
    fn cancellation_checkpoint(
        &mut self,
        site: Site,
        anchor: Option<super::coverage::CodeAnchor>,
    ) -> bool {
        let cancelling = self.task(self.current).cancelling;
        let shielded = cancelling && self.cleanup_shielded();
        self.observe_transition(
            self.current_key(),
            crate::runtime::observations::Kind::CancellationCheckpoint {
                outcome: if !cancelling {
                    crate::runtime::observations::Checkpoint::Clear
                } else if shielded {
                    crate::runtime::observations::Checkpoint::Deferred
                } else {
                    crate::runtime::observations::Checkpoint::Delivered
                },
            },
            Some(site),
        );
        if let (Some(collector), Some(anchor)) = (&mut self.coverage, anchor) {
            collector.observe(
                anchor,
                super::code::FailureSiteKind::Cancellation,
                "boundary",
                if !cancelling {
                    "clear"
                } else if shielded {
                    "deferred"
                } else {
                    "failed"
                },
            );
        }
        cancelling && !shielded
    }

    fn parked_in_handoff(&self) -> bool {
        let Some(frame) = self.frames.last() else {
            return false;
        };
        #[cfg(not(target_family = "wasm"))]
        if frame.native_resident {
            return false;
        }
        if frame.cleanup.is_some() {
            return false;
        }
        let Some(Op::Call(_, Callee::Builtin(id), ..)) =
            self.program.body(frame.body).code.get(frame.pc)
        else {
            return false;
        };
        use world::Builtin as B;
        matches!(
            self.checked.world.builtin(*id).kind,
            B::TaskJoin | B::ChanSend | B::ChanReceive
        )
    }

    /// Makes the chosen ready task the running one. False when a native task's
    /// first chunk finished it without a frame, so the scheduler chooses again.
    fn run_ready(&mut self, id: usize, task_state: TaskState) -> bool {
        match task_state {
            TaskState::Ready(saved) => self.install(saved),
            TaskState::ReadyStart(pending) => {
                self.task(id)
                    .heap
                    .as_ref()
                    .expect("a VM task has a heap context")
                    .activate();
                self.stack = pending.stack;
                self.fuel = FUEL;
                self.enter_task(pending.body, pending.captures, pending.site);
            }
            #[cfg(not(target_family = "wasm"))]
            TaskState::ReadyNative(pending) => {
                return self.start_native_task(id, pending);
            }
            _ => unreachable!("the ready queue contains only ready tasks"),
        }
        true
    }

    /// Starts a native closure task, running its first chunk before it has a
    /// frame. False when that chunk finished the task.
    #[cfg(not(target_family = "wasm"))]
    fn start_native_task(&mut self, id: usize, pending: PendingNativeTask) -> bool {
        let cancelling = self.task(id).cancelling;
        // Defensive: a drop in the first chunk, if one exists,
        // defers to the child's own queue under the turn budget.
        match &self.task(id).heap {
            Some(heap) => heap.activate(),
            None => self.task_mut(id).heap = Some(TaskContext::new(true)),
        }
        self.stack = pending.stack;
        self.fuel = FUEL;
        let native = self
            .native
            .expect("a native task requires a native program");
        let mut started = None;
        if !cancelling && native.supports_closure(pending.body, &pending.captures) {
            let mut state = native
                .start_closure(pending.body, &pending.captures)
                .expect("native closure eligibility and capture initialization agree");
            let entry = state.pc();
            // The chunk runs with the fuel left after the entry,
            // as it would in the frame `enter_task` pushes.
            let key = self.current_key();
            let fuel = self.fuel.saturating_sub(1);
            let span = self.separations.is_some().then(heap::SeparationSpan::begin);
            let chunk = native
                .run_chunk(&mut state, &mut self.task_mut(id).depth, key, fuel)
                .expect("native closure eligibility and execution agree");
            let returned = matches!(chunk, (crate::native::NativeChunk::Returned(_), _))
                && state.owns_nothing()
                && !state.started_tasks();
            if span.is_some() {
                self.observe_separations(Some(if returned {
                    self.observed_site(pending.site)
                } else {
                    self.native_site(&state)
                }));
            }
            drop(span);
            if let (crate::native::NativeChunk::Returned(value), left) = chunk
                && returned
            {
                self.observe_transition(
                    self.current_key(),
                    crate::runtime::observations::Kind::Native {
                        transition: crate::runtime::observations::NativeTransition::Returned,
                    },
                    Some(pending.site),
                );
                self.fuel = left;
                let root = self
                    .task_mut(id)
                    .entry
                    .take()
                    .expect("a child reserves its root before publication");
                root.retire(&mut self.task_mut(id).depth);
                native.keep_closure_state(state);
                self.complete_task(native_value(value));
                return false;
            }
            started = Some((state, entry, chunk));
        }
        let captures = pending
            .captures
            .into_iter()
            .map(|value| Capture::Snapshot(native_value(value)))
            .collect();
        self.enter_task(pending.body, captures, pending.site);
        if let Some((state, entry, chunk)) = started {
            let frame = self.frames.last_mut().expect("the admitted child root");
            frame.pc = entry as usize;
            frame.native_chunk = Some(chunk);
            if frame.pc != 0 {
                frame.entry_params = None;
                frame.plan = resume_plan(
                    &self.program.cleanups,
                    self.program.body(frame.body).unwind[frame.pc],
                );
            }
            frame.native = Some(state);
            frame.native_resident = true;
        }
        true
    }

    fn wake(&mut self, key: TaskKey, token: WaitToken) -> bool {
        self.wake_with(key, token, None)
    }

    fn wake_with(&mut self, key: TaskKey, token: WaitToken, resume: Option<TaskResume>) -> bool {
        {
            let Some(task) = self.task_by_key_mut(key) else {
                return false;
            };
            let state = std::mem::replace(&mut task.state, TaskState::Running);
            let saved = match state {
                TaskState::Blocked(saved, reason) | TaskState::Waiting(saved, reason)
                    if reason.token() == token =>
                {
                    saved
                }
                state => {
                    task.state = state;
                    return false;
                }
            };
            // A scope-failure wake leaves a value delivered before it in place.
            if resume.is_some() {
                debug_assert!(task.resume.is_none());
                task.resume = resume;
            }
            task.state = TaskState::Ready(saved);
        }
        self.observe_transition(
            key,
            crate::runtime::observations::Kind::Woken {
                wait: token.observation(),
                instance: self
                    .task_by_key(key)
                    .expect("the woken task stays live")
                    .observation_wait,
            },
            None,
        );
        self.enqueue_ready(key.slot as usize);
        true
    }

    fn unlink_wait(&mut self, key: TaskKey, reason: &WaitReason) {
        match reason {
            WaitReason::Join(target) => {
                if let Some(task) = self.task_by_key_mut(*target) {
                    task.joiners.retain(|joiner| *joiner != key);
                }
            }
            WaitReason::ChannelSend { id, channel } => {
                if channel.borrow().id == *id {
                    channel
                        .borrow_mut()
                        .senders
                        .retain(|sender| sender.task != key);
                }
            }
            WaitReason::ChannelReceive { id, channel } => {
                if channel.borrow().id == *id {
                    channel
                        .borrow_mut()
                        .receivers
                        .retain(|waiter| *waiter != key);
                }
            }
            WaitReason::Scope(_) | WaitReason::ScopeFailure(_) => {}
        }
    }

    fn cleanup_shielded(&self) -> bool {
        self.unwind.is_some() || self.frames.iter().any(|frame| frame.cleanup.is_some())
    }

    /// The current program point: the top frame's, or, when that frame holds
    /// a resident native continuation, its innermost frame's.
    fn current_site(&self, fallback: Site) -> Site {
        let Some(frame) = self.frames.last() else {
            return fallback;
        };
        #[cfg(not(target_family = "wasm"))]
        let (body, pc) = match &frame.native {
            Some(state) if frame.native_resident => {
                let (body, pc) = state.current();
                (body, pc as usize)
            }
            _ => (frame.body, frame.pc),
        };
        #[cfg(target_family = "wasm")]
        let (body, pc) = (frame.body, frame.pc);
        let body = self.program.body(body);
        Site {
            module: body.module,
            span: body.spans.get(pc).copied().unwrap_or(body.span),
        }
    }

    fn start_task(&mut self, thunk: Value, site: Site) -> Trap<Value> {
        let handle = Heap::new(RefCell::new(TaskResult::Cancelled));
        let Value::Closure(closure) = thunk else {
            unreachable!("`spawn` always lowers to a closure")
        };
        let body = self.program.closure_target(&closure);
        let captures = closure.captures.clone();
        for capture in &captures {
            match capture {
                // The closure and the pending task hold each snapshot.
                Capture::Snapshot(value) => self.observe_crossing(CrossingSite::Spawn, value, 2),
                Capture::Cell(_) => self.observe_crossing(CrossingSite::Spawn, &Value::Unit, 0),
            }
        }
        let linear = self
            .frames
            .last()
            .is_some_and(|frame| self.result_linear(frame.body, frame.pc.wrapping_sub(1)));
        self.register_task(body, captures, handle.clone(), linear, site)?;
        Ok(Value::Task(handle))
    }

    fn result_linear(&self, body: BodyId, pc: usize) -> bool {
        self.program.body(body).result_ownership.get(pc) == Some(&OwnershipClass::Linear)
    }

    fn register_task(
        &mut self,
        body: BodyId,
        captures: Vec<Capture>,
        handle: Heap<RefCell<TaskResult>>,
        linear: bool,
        site: Site,
    ) -> Trap<()> {
        let prepared = self.prepare_task(body, site)?;
        let state = TaskState::ReadyStart(PendingTask {
            body,
            captures,
            site,
            stack: self.stack.clone(),
        });
        self.register_task_state(
            prepared,
            state,
            SchedulerTaskHandle::Heap(handle),
            linear,
            true,
        );
        Ok(())
    }

    #[cfg(not(target_family = "wasm"))]
    fn register_native_task(
        &mut self,
        prepared: PreparedTask,
        body: BodyId,
        captures: Vec<crate::native::NativeValue>,
        handle: crate::native::NativePendingHandle,
        linear: bool,
        site: Site,
    ) {
        for capture in &captures {
            self.observe_crossing(CrossingSite::Spawn, &native_value(*capture), 0);
        }
        let state = TaskState::ReadyNative(PendingNativeTask {
            body,
            captures,
            site,
            stack: self.stack.clone(),
        });
        let handle = match handle {
            crate::native::NativePendingHandle::Heap(handle) => SchedulerTaskHandle::Heap(handle),
            crate::native::NativePendingHandle::Compact(handle) => {
                SchedulerTaskHandle::Compact(handle)
            }
        };
        let TaskState::ReadyNative(pending) = &state else {
            unreachable!("a native task starts ready")
        };
        let heap = !self
            .native
            .expect("a native task requires a native program")
            .supports_closure(pending.body, &pending.captures);
        self.register_task_state(prepared, state, handle, linear, heap);
    }

    fn prepare_task(&mut self, body: BodyId, site: Site) -> Trap<PreparedTask> {
        let key = self.task_slot();
        let mut depth = CallDepth::new(self.task(self.current).depth.profile());
        let admission = depth.admit();
        if let (Some(collector), Some(anchor)) = (
            &mut self.coverage,
            self.frames.last().and_then(|frame| frame.observed_anchor),
        ) {
            collector.observe(
                anchor,
                super::code::FailureSiteKind::ResourceLimit,
                "boundary",
                if admission.is_err() {
                    "failed"
                } else {
                    "clear"
                },
            );
        }
        match admission {
            Ok(permit) => Ok(PreparedTask {
                key,
                depth,
                ownership: CallOwnership::Guest(permit),
            }),
            Err(refusal) => {
                self.free_tasks.insert(key.slot as usize);
                let mut failure = self.depth_failure(refusal, key, body, site.into());
                failure.unwind_module = site.module;
                failure.unwind_span = site.span;
                Err(failure)
            }
        }
    }

    /// Takes a free task slot, or a new one, under its next generation.
    fn task_slot(&mut self) -> TaskKey {
        let (id, generation) = match self.free_tasks.pop_first() {
            Some(id) => {
                let generation = self.task_generations[id]
                    .checked_add(1)
                    .expect("a scheduler task generation is exhausted");
                self.task_generations[id] = generation;
                (id, generation)
            }
            None => {
                self.tasks.push(None);
                self.ready_queued.push(false);
                self.task_generations.push(0);
                (self.tasks.len() - 1, 0)
            }
        };
        TaskKey {
            slot: u32::try_from(id).expect("the scheduler supports at most u32::MAX task slots"),
            generation,
        }
    }

    /// Registers a prepared task. A native closure task gets its heap context
    /// only if it comes to need a frame.
    fn register_task_state(
        &mut self,
        prepared: PreparedTask,
        state: TaskState,
        handle: SchedulerTaskHandle,
        linear: bool,
        heap: bool,
    ) {
        let PreparedTask {
            key,
            depth,
            ownership,
        } = prepared;
        let id = key.slot as usize;
        let parent = self.current;
        let scope = *self
            .task(parent)
            .open
            .last()
            .expect("the checker requires an enclosing scope");
        handle.set_running(key);
        self.tasks[id] = Some(Task {
            key,
            depth,
            entry: Some(ownership),
            heap: heap.then(|| TaskContext::new(false)),
            state,
            scope: Some(scope),
            open: Vec::new(),
            joiners: VecDeque::new(),
            child_slot: 0,
            resume: None,
            observation_wait: 0,
            handle: handle.clone(),
            cancelling: false,
            global_cancel: false,
            deadlocked: false,
        });
        let s = self.scope_mut(scope);
        s.keep_result(ScopeResult { handle, linear });
        s.children.push(Some(key));
        let slot = s.children.len() - 1;
        s.live += 1;
        self.task_mut(id).child_slot = slot;
        debug_assert_eq!(self.current, parent);
        self.enqueue_ready(id);
    }

    /// Pushes a spawned thunk's frame as the root of a fresh green thread.
    fn enter_task(&mut self, body: BodyId, captures: Vec<Capture>, site: Site) {
        let ret = Ret {
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: false,
            cache_const: None,
        };
        let ownership = self
            .task_mut(self.current)
            .entry
            .take()
            .expect("a child reserves its root before publication");
        self.fuel = self.fuel.saturating_sub(1);
        self.push_owned_frame(body, Vec::new(), captures, ret, site, ownership);
    }

    fn open_scope(&mut self) {
        let frame = self.frames.len() - 1;
        let scope = Scope {
            owner: self.current_key(),
            frame: Some(frame),
            entry: self.program.cleanups[self.frames[frame].plan as usize]
                .entries
                .iter()
                .map(|drop| drop.slot)
                .collect(),
            children: Vec::new(),
            retired: 0,
            live: 0,
            failure: None,
            results: Vec::new(),
            settled_at: 0,
        };
        let id = match self.free_scopes.pop_first() {
            Some(id) => {
                self.scopes[id] = Some(scope);
                id
            }
            None => {
                self.scopes.push(Some(scope));
                self.scopes.len() - 1
            }
        };
        self.task_mut(self.current).open.push(id);
    }

    fn free_scope(&mut self, id: usize) {
        self.scopes[id] = None;
        self.free_scopes.insert(id);
    }

    fn free_task(&mut self, id: usize) {
        debug_assert!(!self.ready_queued[id]);
        self.observe_transition(
            self.task(id).key,
            crate::runtime::observations::Kind::Retired,
            None,
        );
        let mut task = self.tasks[id].take().expect("a live task");
        assert!(
            task.entry.is_none(),
            "a pending root is cleaned before task retirement"
        );
        assert_eq!(task.depth.active(), 0, "a retired task has no live calls");
        if let Some(heap) = &mut task.heap {
            heap.finish();
        }
        // Pay a budget here too, so the queue drains at the rate threads retire.
        drain_deferred(DEFERRED_DROP_BUDGET);
        self.free_tasks.insert(id);
    }

    /// Leaves the innermost scope, once every task it started has finished.
    /// `false` means the thread parked and the op will run again.
    fn close_scope(&mut self, site: Site) -> Trap<bool> {
        if let Some(panic) = self.pending_failure(site) {
            return Err(panic);
        }
        let current = self.current;
        let scope = *self.task(current).open.last().expect("a scope to close");
        if self.scope(scope).live > 0 {
            self.retry();
            self.park(Some(WaitReason::Scope(scope)), site)?;
            return Ok(false);
        }
        self.task_mut(current).open.pop();
        let results = self.scope_mut(scope).exit_results();
        retire_results(results);
        self.free_scope(scope);
        Ok(true)
    }

    /// Whether the current task has a cancellation or a failed scope to take
    /// at a checkpoint: a continuation that yields now unwinds rather than
    /// resumes.
    #[cfg(not(target_family = "wasm"))]
    fn failure_pending(&self) -> bool {
        let task = self.task(self.current);
        let floor = self.cleanup_floor().min(task.open.len());
        (task.cancelling && !self.cleanup_shielded())
            || task.open[floor..]
                .iter()
                .any(|scope| self.scope(*scope).failure.is_some())
    }

    fn cleanup_floor(&self) -> usize {
        self.unwind
            .as_ref()
            .map(|unwind| unwind.shield_depth)
            .or_else(|| {
                self.frames
                    .iter()
                    .rev()
                    .find_map(|frame| frame.cleanup.as_ref().map(|cleanup| cleanup.shield_depth))
            })
            .unwrap_or(0)
    }

    /// Cancellation is level-triggered: a scope whose child failed raises in
    /// its owner at the owner's *next* checkpoint, not only at scope exit, so
    /// a thread parked somewhere else still learns about it.
    fn pending_failure(&mut self, site: Site) -> Option<Box<Panic>> {
        if std::mem::take(&mut self.task_mut(self.current).deadlocked) {
            return Some(self.deadlock(site));
        }
        let anchor = self.frames.last().and_then(|frame| frame.observed_anchor);
        if self.cancellation_checkpoint(site, anchor) {
            return Some(self.cancellation(site));
        }
        let open = self.task(self.current).open.clone();
        let floor = self.cleanup_floor().min(open.len());
        let hit = open[floor..]
            .iter()
            .position(|scope| self.scope(*scope).failure.is_some());
        if hit.is_none() {
            self.observe_transition(
                self.current_key(),
                crate::runtime::observations::Kind::ScopeFailureCheckpoint {
                    outcome: crate::runtime::observations::Checkpoint::Clear,
                },
                Some(site),
            );
            if let (Some(collector), Some(anchor)) = (&mut self.coverage, anchor) {
                collector.observe(
                    anchor,
                    super::code::FailureSiteKind::ChildTaskFailure,
                    "boundary",
                    "clear",
                );
            }
            return None;
        }
        let hit = floor + hit.expect("failed scope");
        // Leaving through a failed scope abandons everything nested in it.
        for scope in &open[hit..] {
            for child in self.scope(*scope).living_children() {
                self.cancel_task(child);
            }
        }
        let deferred = open[hit..].iter().any(|scope| self.scope(*scope).live > 0);
        self.observe_transition(
            self.current_key(),
            crate::runtime::observations::Kind::ScopeFailureCheckpoint {
                outcome: if deferred {
                    crate::runtime::observations::Checkpoint::Deferred
                } else {
                    crate::runtime::observations::Checkpoint::Delivered
                },
            },
            Some(site),
        );
        if let (Some(collector), Some(anchor)) = (&mut self.coverage, anchor) {
            collector.observe(
                anchor,
                super::code::FailureSiteKind::ChildTaskFailure,
                "boundary",
                if deferred { "deferred" } else { "failed" },
            );
        }
        if deferred {
            return None;
        }
        // The unwind leaves these scopes as their frames go, like any other exit.
        self.scope_mut(open[hit]).failure.take().map(|mut failure| {
            failure.unwind_module = site.module;
            failure.unwind_span = site.span;
            failure
        })
    }

    /// Takes a finished thread out of its scope's ledger and wakes whoever is
    /// waiting on that scope.
    fn retire_from_scope(&mut self, key: TaskKey) {
        let Some((scope, slot)) = self
            .task_by_key(key)
            .and_then(|task| Some((task.scope?, task.child_slot)))
        else {
            return;
        };
        let entry = self.scope_mut(scope);
        entry.live -= 1;
        entry.children[slot] = None;
        entry.retired += 1;
        let empty = entry.live == 0;
        if entry.retired > entry.live {
            self.compact_children(scope);
        }
        let owner = self.scope(scope).owner;
        if empty {
            self.wake(owner, WaitToken::Scope(scope));
            self.wake(owner, WaitToken::ScopeFailure(scope));
        }
    }

    /// Closes the holes retired threads left, and tells the survivors where
    /// they moved to.
    fn compact_children(&mut self, scope: usize) {
        let children = std::mem::take(&mut self.scope_mut(scope).children);
        let kept: Vec<TaskKey> = children.into_iter().flatten().collect();
        for (slot, key) in kept.iter().enumerate() {
            if let Some(task) = self.task_by_key_mut(*key) {
                task.child_slot = slot;
            }
        }
        let entry = self.scope_mut(scope);
        entry.children = kept.into_iter().map(Some).collect();
        entry.retired = 0;
    }

    fn finish_task(&mut self, value: Value, site: Site) -> Trap<()> {
        self.complete_task(value);
        self.schedule(site)
    }

    fn complete_task(&mut self, value: Value) {
        self.observe_crossing(CrossingSite::Result, &value, 1);
        let id = self.current;
        let key = self.current_key();
        self.regs.clear();
        self.stack = Rc::new(Vec::new());
        self.task(id).handle.set_done(value);
        let joiners = std::mem::take(&mut self.task_mut(id).joiners);
        for joiner in joiners {
            self.wake(joiner, WaitToken::Join(key));
        }
        self.retire_from_scope(key);
        self.free_task(id);
    }

    fn fail_task(&mut self, panic: Box<Panic>) -> Trap<()> {
        let id = self.current;
        let key = self.current_key();
        let site = Site {
            module: panic.module,
            span: panic.span,
        };
        self.unwind_frames();
        self.regs.clear();
        self.stack = Rc::new(Vec::new());
        let scope = self.task(id).scope.expect("a spawned task has a scope");
        if panic.cause.is_cancellation() {
            for failure in panic.suppressed {
                Self::append_failure(&mut self.scope_mut(scope).failure, Box::new(failure));
            }
        } else {
            Self::append_failure(&mut self.scope_mut(scope).failure, panic);
        }
        for child in self.scope(scope).living_children() {
            if child != key {
                self.cancel_task(child);
            }
        }
        let owner = self.scope(scope).owner;
        self.wait_for_failure(owner, scope);
        self.start_exit(id, TaskExit::Child);
        self.schedule(site)
    }

    fn wait_for_failure(&mut self, key: TaskKey, scope: usize) {
        let Some(task) = self.task_by_key_mut(key) else {
            return;
        };
        let state = std::mem::replace(&mut task.state, TaskState::Running);
        let was_ready = matches!(state, TaskState::Ready(_));
        let (state, old_wait, parked) = match state {
            TaskState::Ready(saved) => (
                TaskState::Waiting(saved, WaitReason::ScopeFailure(scope)),
                None,
                true,
            ),
            TaskState::Blocked(saved, reason) | TaskState::Waiting(saved, reason) => (
                TaskState::Waiting(saved, WaitReason::ScopeFailure(scope)),
                Some(reason),
                true,
            ),
            other => (other, None, false),
        };
        // A resume already delivered stays with the owner: it wakes into the
        // failure at the same operation, which hands the delivered value to
        // its cleanup.
        self.task_by_key_mut(key)
            .expect("the owner stays live")
            .state = state;
        if let Some(reason) = old_wait {
            self.unlink_wait(key, &reason);
            self.observe_transition(
                key,
                crate::runtime::observations::Kind::WaitAbandoned {
                    wait: reason.token().observation(),
                    instance: self
                        .task_by_key(key)
                        .expect("the task stays live")
                        .observation_wait,
                },
                None,
            );
        }
        if was_ready {
            self.remove_ready(key.slot as usize);
        }
        if parked {
            let instance = self.begin_observed_wait(key);
            self.observe_transition(
                key,
                crate::runtime::observations::Kind::Parked {
                    wait: crate::runtime::observations::Wait::ScopeFailure { id: scope as u64 },
                    instance,
                },
                None,
            );
        }
    }

    fn cancel_task(&mut self, key: TaskKey) {
        let mut pending = vec![key];
        while let Some(key) = pending.pop() {
            let Some(task) = self.task_by_key(key) else {
                continue;
            };
            if task.cancelling {
                continue;
            }
            let scopes = task.open.clone();
            self.task_by_key_mut(key)
                .expect("the task stays live")
                .cancelling = true;
            self.abandon_wait(key);
            for scope in scopes.into_iter().rev() {
                let children = self.scope(scope).living_children();
                pending.extend(children.into_iter().rev());
            }
        }
    }

    /// Makes a parked task ready without what it waits for; `false` when it
    /// was not parked.
    fn abandon_wait(&mut self, key: TaskKey) -> bool {
        let state = {
            let task = self.task_by_key_mut(key).expect("the task stays live");
            std::mem::replace(&mut task.state, TaskState::Running)
        };
        let (state, old_wait) = match state {
            TaskState::Blocked(saved, reason) | TaskState::Waiting(saved, reason) => {
                (TaskState::Ready(saved), Some(reason))
            }
            state => (state, None),
        };
        self.task_by_key_mut(key)
            .expect("the task stays live")
            .state = state;
        let Some(reason) = old_wait else {
            return false;
        };
        self.unlink_wait(key, &reason);
        self.observe_transition(
            key,
            crate::runtime::observations::Kind::WaitAbandoned {
                wait: reason.token().observation(),
                instance: self
                    .task_by_key(key)
                    .expect("the task stays live")
                    .observation_wait,
            },
            None,
        );
        self.enqueue_ready(key.slot as usize);
        true
    }

    fn cancel_machine(&mut self, initiator: usize) {
        let tasks: Vec<TaskKey> = self
            .tasks
            .iter()
            .filter_map(|task| task.as_ref().map(|task| task.key))
            .collect();
        for key in tasks {
            self.task_by_key_mut(key)
                .expect("the task stays live")
                .global_cancel = true;
            if key.slot as usize != initiator {
                self.cancel_task(key);
            }
        }
    }

    fn suppress_global(&mut self, failure: Panic) {
        if let Some(primary) = &mut self.global_exit {
            attach_failure(primary, failure);
        } else {
            self.global_suppressed.push(failure);
        }
    }

    fn absorb_global_signal(&mut self, panic: Panic) {
        if panic.cause.is_cancellation() {
            for failure in panic.suppressed {
                self.suppress_global(failure);
            }
        } else {
            self.suppress_global(panic);
        }
    }

    fn start_global_exit(&mut self, mut primary: Box<Panic>) {
        for failure in std::mem::take(&mut self.global_suppressed) {
            attach_failure(&mut primary, failure);
        }
        self.global_exit = Some(primary);
        let id = self.current;
        if id == 0 {
            self.start_exit(id, TaskExit::GlobalRoot);
        } else {
            self.start_exit(id, TaskExit::Child);
        }
    }

    fn cancel_open_children(&mut self, id: usize) {
        let Some(task) = self.tasks.get(id).and_then(Option::as_ref) else {
            return;
        };
        for scope in task.open.clone() {
            for child in self.scope(scope).living_children() {
                self.cancel_task(child);
            }
        }
    }

    fn start_exit(&mut self, id: usize, exit: TaskExit) {
        debug_assert!(
            self.task(id).open.is_empty(),
            "an unwind leaves every scope it opened"
        );
        match exit {
            TaskExit::Root(primary) => self.root_failure = Some(primary),
            TaskExit::GlobalRoot => {
                let mut primary = self.global_exit.take().expect("a primary exit request");
                for failure in std::mem::take(&mut self.global_suppressed) {
                    attach_failure(&mut primary, failure);
                }
                self.root_failure = Some(primary);
            }
            TaskExit::Child => {
                let key = self.task(id).key;
                self.task(id).handle.set_cancelled();
                let joiners = std::mem::take(&mut self.task_mut(id).joiners);
                for joiner in joiners {
                    self.wake(joiner, WaitToken::Join(key));
                }
                self.retire_from_scope(key);
                self.free_task(id);
            }
        }
    }

    fn append_failure(primary: &mut Option<Box<Panic>>, failure: Box<Panic>) {
        match primary {
            Some(primary) => attach_failure(primary, *failure),
            None => *primary = Some(failure),
        }
    }

    // ---- the scheduling builtins ----

    /// `Some` when the builtin is a scheduling primitive: the machine runs
    /// those itself, because only the machine can park the caller. `Ok(None)`
    /// inside means the thread parked and the instruction will run again.
    fn concurrency(
        &mut self,
        kind: world::Builtin,
        args: &[Value],
        site: Site,
    ) -> Option<Trap<Option<Value>>> {
        if !blocking(kind) {
            return None;
        }
        use world::Builtin as B;
        if let Some(panic) = self.pending_failure(site) {
            return Some(Err(panic));
        }
        match kind {
            B::TaskJoin => Some(self.join_task(&args[0], site)),
            B::ChanNew => Some(self.new_chan(&args[0], site)),
            B::ChanSend => Some(self.chan_send(&args[0], args[1].clone(), site)),
            B::ChanReceive => Some(self.chan_receive(&args[0], site)),
            B::ChanClose => Some(self.chan_close(&args[0])),
            _ => None,
        }
    }

    /// A scheduling operation that fails hands back what it still owns: its
    /// arguments, unless a completed send already gave its value away, and a
    /// value delivered to it that it never took.
    fn fail_handoff(
        &mut self,
        target: DeliveryTarget,
        mut owned: Vec<Value>,
        panic: Box<Panic>,
    ) -> Trap<Option<Value>> {
        match self.task_mut(self.current).resume.take() {
            Some(TaskResume::ChannelSent(_)) => owned.clear(),
            Some(TaskResume::ChannelReceived(_, Some(value))) => owned.push(value),
            Some(TaskResume::ChannelReceived(_, None)) | None => {}
        }
        self.finish_delivery(target, owned, None, Some(panic), CallOwnership::Synthetic)
    }

    fn join_task(&mut self, handle: &Value, site: Site) -> Trap<Option<Value>> {
        let Value::Task(handle) = handle else {
            unreachable!("join takes a task")
        };
        // A linear result moves out to its one joiner; the handle is gone.
        let linear = self
            .frames
            .last()
            .is_some_and(|frame| self.result_linear(frame.body, frame.pc.wrapping_sub(1)));
        if linear && matches!(&*handle.borrow(), TaskResult::Done(_)) {
            let TaskResult::Done(value) =
                std::mem::replace(&mut *handle.borrow_mut(), TaskResult::Cancelled)
            else {
                unreachable!("a finished result")
            };
            return Ok(Some(value));
        }
        let running = match &*handle.borrow() {
            TaskResult::Done(value) => return Ok(Some(value.clone())),
            TaskResult::Cancelled => {
                return Err(self.raise_boxed(
                    site.module,
                    site.span,
                    "joined a task that its scope cancelled".to_string(),
                ));
            }
            TaskResult::Exited => {
                return Err(self.raise_boxed(
                    site.module,
                    site.span,
                    TASK_SCOPE_EXITED.to_string(),
                ));
            }
            TaskResult::Running(key) => *key,
        };
        let current = self.current_key();
        let target = self
            .task_by_key_mut(running)
            .expect("a running task handle names its live generation");
        if !target.joiners.contains(&current) {
            target.joiners.push_back(current);
        }
        self.retry();
        if let Err(panic) = self.park(Some(WaitReason::Join(running)), site) {
            self.task_by_key_mut(running)
                .expect("a deadlocked join target stays live")
                .joiners
                .retain(|joiner| *joiner != current);
            return Err(panic);
        }
        Ok(None)
    }

    fn new_chan(&mut self, capacity: &Value, site: Site) -> Trap<Option<Value>> {
        let Value::Int(capacity) = capacity else {
            unreachable!("a capacity is an Int")
        };
        if *capacity < 0 {
            return Err(self.raise_boxed(
                site.module,
                site.span,
                format!("channel capacity {capacity} is negative"),
            ));
        }
        let id = self.next_channel;
        self.next_channel = id.checked_add(1).expect("channel identities are exhausted");
        Ok(Some(Value::Chan(Heap::new(RefCell::new(ChanState {
            id,
            capacity: *capacity as usize,
            queue: VecDeque::new(),
            closed: false,
            senders: VecDeque::new(),
            receivers: VecDeque::new(),
        })))))
    }

    fn chan_send(&mut self, handle: &Value, value: Value, site: Site) -> Trap<Option<Value>> {
        let chan = chan_of(handle);
        let id = chan.borrow().id;
        if let Some(reply) = self.take_resume(WaitToken::ChannelSend(id)) {
            let TaskResume::ChannelSent(reply_id) = reply else {
                unreachable!("a channel-send wake has a send reply")
            };
            debug_assert_eq!(reply_id, id);
            return Ok(Some(Value::unit()));
        }
        if chan.borrow().closed {
            return Err(self.raise_boxed(
                site.module,
                site.span,
                "sent on a closed channel".to_string(),
            ));
        }
        let receiver = {
            let mut state = chan.borrow_mut();
            loop {
                let Some(receiver) = state.receivers.pop_front() else {
                    break None;
                };
                if self.is_waiting(receiver, WaitToken::ChannelReceive(id)) {
                    break Some(receiver);
                }
            }
        };
        // The sender's register, its argument list and `value` hold it.
        const SENDING: usize = 3;
        if let Some(receiver) = receiver {
            self.observe_crossing(CrossingSite::Send, &value, SENDING);
            assert!(self.wake_with(
                receiver,
                WaitToken::ChannelReceive(id),
                Some(TaskResume::ChannelReceived(id, Some(value))),
            ));
            return Ok(Some(Value::unit()));
        }
        let room = {
            let state = chan.borrow();
            state.queue.len() < state.capacity
        };
        if room {
            self.observe_crossing(CrossingSite::Send, &value, SENDING);
            let mut state = chan.borrow_mut();
            state.queue.push_back(value);
            return Ok(Some(Value::unit()));
        }

        let current = self.current_key();
        chan.borrow_mut().senders.push_back(ChanSender {
            task: current,
            value,
        });
        self.retry();
        let reason = WaitReason::ChannelSend {
            id,
            channel: chan.clone(),
        };
        if let Err(panic) = self.park(Some(reason), site) {
            chan.borrow_mut()
                .senders
                .retain(|sender| sender.task != current);
            return Err(panic);
        }
        Ok(None)
    }

    fn chan_receive(&mut self, handle: &Value, site: Site) -> Trap<Option<Value>> {
        let chan = chan_of(handle);
        let id = chan.borrow().id;
        if let Some(reply) = self.take_resume(WaitToken::ChannelReceive(id)) {
            let TaskResume::ChannelReceived(reply_id, value) = reply else {
                unreachable!("a channel-receive wake has a receive reply")
            };
            debug_assert_eq!(reply_id, id);
            return Ok(Some(
                value.map_or_else(|| self.none(), |value| self.some(value)),
            ));
        }

        let taken = chan.borrow_mut().queue.pop_front();
        if let Some(value) = taken {
            let sender = {
                let mut state = chan.borrow_mut();
                loop {
                    let Some(sender) = state.senders.pop_front() else {
                        break None;
                    };
                    if self.is_waiting(sender.task, WaitToken::ChannelSend(id)) {
                        break Some(sender);
                    }
                }
            };
            if let Some(sender) = sender {
                // The parked sender's register and its entry hold it.
                self.observe_crossing(CrossingSite::Send, &sender.value, 2);
                chan.borrow_mut().queue.push_back(sender.value);
                assert!(self.wake_with(
                    sender.task,
                    WaitToken::ChannelSend(id),
                    Some(TaskResume::ChannelSent(id)),
                ));
            }
            return Ok(Some(self.some(value)));
        }

        let sender = {
            let mut state = chan.borrow_mut();
            loop {
                let Some(sender) = state.senders.pop_front() else {
                    break None;
                };
                if self.is_waiting(sender.task, WaitToken::ChannelSend(id)) {
                    break Some(sender);
                }
            }
        };
        if let Some(sender) = sender {
            // A rendezvous completes the send first: the sender re-runs, hands
            // its value over, and only then does this receive resume. Its
            // parked copy of the value is dropped with the entry.
            assert!(self.wake(sender.task, WaitToken::ChannelSend(id)));
        } else if chan.borrow().closed {
            return Ok(Some(self.none()));
        }
        let current = self.current_key();
        chan.borrow_mut().receivers.push_back(current);
        self.retry();
        let reason = WaitReason::ChannelReceive {
            id,
            channel: chan.clone(),
        };
        if let Err(panic) = self.park(Some(reason), site) {
            chan.borrow_mut()
                .receivers
                .retain(|receiver| *receiver != current);
            return Err(panic);
        }
        Ok(None)
    }

    fn chan_close(&mut self, handle: &Value) -> Trap<Option<Value>> {
        let chan = chan_of(handle);
        let id = chan.borrow().id;
        let (receivers, senders) = {
            let mut state = chan.borrow_mut();
            state.closed = true;
            let mut receivers = Vec::new();
            while let Some(receiver) = state.receivers.pop_front() {
                if self.is_waiting(receiver, WaitToken::ChannelReceive(id)) {
                    receivers.push((receiver, state.queue.pop_front()));
                }
            }
            let senders: Vec<_> = state
                .senders
                .drain(..)
                .filter_map(|sender| {
                    self.is_waiting(sender.task, WaitToken::ChannelSend(id))
                        .then_some(sender.task)
                })
                .collect();
            (receivers, senders)
        };
        for (receiver, value) in receivers {
            assert!(self.wake_with(
                receiver,
                WaitToken::ChannelReceive(id),
                Some(TaskResume::ChannelReceived(id, value)),
            ));
        }
        for sender in senders {
            self.wake(sender, WaitToken::ChannelSend(id));
        }
        Ok(Some(Value::unit()))
    }

    fn some(&self, value: Value) -> Value {
        Value::Enum {
            id: self.checked.world.option,
            variant: 0,
            payload: Heap::new(vec![value]),
        }
    }

    fn none(&self) -> Value {
        Value::Enum {
            id: self.checked.world.option,
            variant: 1,
            payload: Heap::new(Vec::new()),
        }
    }

    fn raise_boxed(&self, module: ModuleId, span: Span, message: String) -> Box<Panic> {
        Box::new(Panic {
            message,
            module,
            span,
            stack: self.stack.as_ref().clone(),
            suppressed: Vec::new(),
            unwind_module: module,
            unwind_span: span,
            cause: FailureCause::Panic,
        })
    }

    fn deadlock(&self, site: Site) -> Box<Panic> {
        let mut panic = self.raise_boxed(site.module, site.span, DEADLOCK.to_string());
        panic.cause = FailureCause::Deadlock;
        panic
    }

    fn cancellation(&self, site: Site) -> Box<Panic> {
        let mut panic = self.raise_boxed(site.module, site.span, "task cancelled".to_string());
        panic.cause = FailureCause::Cancellation;
        panic
    }
}

fn carries_deadlock(failure: &Panic) -> bool {
    failure.cause.is_deadlock() || failure.suppressed.iter().any(carries_deadlock)
}

/// Suppresses `failure` on `primary`; a failure chain reports the deadlock once.
fn attach_failure(primary: &mut Panic, mut failure: Panic) {
    if carries_deadlock(primary) {
        drop_deadlock(&mut failure);
        if failure.cause.is_deadlock() {
            primary.suppressed.append(&mut failure.suppressed);
            return;
        }
    }
    primary.suppressed.push(failure);
}

fn drop_deadlock(failure: &mut Panic) {
    for mut cause in std::mem::take(&mut failure.suppressed) {
        drop_deadlock(&mut cause);
        if cause.cause.is_deadlock() {
            failure.suppressed.append(&mut cause.suppressed);
        } else {
            failure.suppressed.push(cause);
        }
    }
}

impl<'a> Host for Vm<'a> {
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

/// Hands the results a scope exit took to the machine, which closes them in
/// the exiting task, in the given order, before its next step.
fn retire_results(results: Vec<Value>) {
    let mut uncollected = Vec::new();
    heap::retire_owned(results.into_iter(), &mut uncollected);
    assert!(
        uncollected.is_empty(),
        "a running machine collects retirements"
    );
}

/// Whether a builtin can park, and so can be run more than once.
///
/// Every one of these is written to be restartable: waking up re-runs the
/// instruction rather than resuming inside it, so a spurious wake-up costs
/// nothing and the scheduler needs no resume points.
fn blocking(kind: world::Builtin) -> bool {
    use world::Builtin as B;
    matches!(
        kind,
        B::TaskJoin | B::ChanNew | B::ChanSend | B::ChanReceive | B::ChanClose
    )
}

#[cfg(not(target_family = "wasm"))]
fn native_value(value: crate::native::NativeValue) -> Value {
    crate::native::native_value(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::ModuleUnit;
    use crate::project;

    #[cfg(not(target_family = "wasm"))]
    fn step_checked_iterator(vm: &mut Vm<'_>, pc: usize) -> crate::memory::RuntimeCounters {
        let frame = vm.frames.last_mut().unwrap();
        assert!(frame.native.is_none());
        frame.pc = pc;
        frame.native_suppressed_pc = Some(pc);
        crate::memory::reset_runtime_counters();
        vm.fuel = 1;
        assert!(vm.step_instruction().unwrap().is_none());
        assert_eq!(vm.frames.last().unwrap().pc, pc + 1);
        let counters = crate::memory::runtime_counters();
        crate::memory::stop_runtime_counters();
        counters
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn native_readonly_iteration_preserves_absolute_borrows_and_current_mutations() {
        use crate::interp::value::{NativeIntList, ValueProjection};
        use crate::native::NativeObject;
        let modules = project::with_prelude(vec![
            project::analyze_source(
                "main",
                "main.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/native_fallback_cost/list_to_set32.wzi"
                )
                .to_owned(),
            )
            .unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).unwrap();
        let native = crate::native::NativeProgram::compile(&program).unwrap();
        let root = program.fns[checked.main_fn().unwrap().0 as usize];
        let body = BodyId(
            program
                .bodies
                .iter()
                .position(|body| body.name == "distinct")
                .unwrap() as u32,
        );
        let info = program.body(body);
        let (len_pc, len_dst, len_src) = info
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, op)| match *op {
                Op::IterLen(dst, src) => Some((pc, dst, src)),
                _ => None,
            })
            .unwrap();
        let (copy_pc, copy_dst, copy_src, at) = info
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, op)| match *op {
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
                ) => Some((pc, dst, src, at)),
                _ => None,
            })
            .unwrap();
        assert_eq!(len_src, copy_src);
        let src = copy_src;
        let chain = (0..info.registers)
            .find(|reg| ![src, len_dst, copy_dst, at].contains(reg))
            .unwrap();
        let site = Site {
            module: info.module,
            span: info.span,
        };
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let mut vm = Vm::new_native(&program, &checked, &mut driver, &native).unwrap();
        vm.push_frame(
            root,
            Vec::new(),
            Vec::new(),
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: false,
                cache_const: None,
            },
            site,
            CallAdmission::Guest,
        )
        .unwrap();
        vm.push_frame(
            body,
            vec![Value::List(WzList::new(Vec::new()))],
            Vec::new(),
            Ret {
                dst: 0,
                caller_base: vm.frames[0].base,
                writebacks: 0,
                named: false,
                cache_const: None,
            },
            site,
            CallAdmission::Guest,
        )
        .unwrap();
        let base = vm.frames[1].base;
        let outer = vm.frames[0].base;
        assert!(base > 0 && outer + 1 < base);
        for borrowed in [false, true] {
            let owner = if borrowed { outer } else { base + src as usize };
            vm.regs[owner] = Slot::Native(NativeObject::IntList(
                NativeIntList::from_list(WzList::new(vec![
                    Value::Int(11),
                    Value::Int(22),
                    Value::Int(33),
                ]))
                .unwrap(),
            ));
            if borrowed {
                vm.regs[outer + 1] = Slot::Borrowed(owner);
                vm.regs[base + chain as usize] = Slot::Borrowed(outer + 1);
                vm.regs[base + src as usize] = Slot::Borrowed(base + chain as usize);
            }
            let counts = step_checked_iterator(&mut vm, len_pc);
            assert_eq!(vm.read_int(base, len_dst), 3);
            assert_eq!(
                (counts.cow_clones, counts.retains, counts.allocations),
                (0, 0, 0)
            );
            vm.set_int(base, at, 2);
            let counts = step_checked_iterator(&mut vm, copy_pc);
            assert_eq!(vm.read_int(base, copy_dst), 33);
            assert_eq!(
                (counts.cow_clones, counts.retains, counts.allocations),
                (0, 0, 0)
            );
            assert!(
                matches!(&vm.regs[owner], Slot::Native(NativeObject::IntList(list)) if list.values() == [11, 22, 33])
            );
            if borrowed {
                assert!(matches!(vm.regs[outer + 1], Slot::Borrowed(value) if value == owner));
                assert!(
                    matches!(vm.regs[base + chain as usize], Slot::Borrowed(value) if value == outer + 1)
                );
                assert!(
                    matches!(vm.regs[base + src as usize], Slot::Borrowed(value) if value == base + chain as usize)
                );
            }
            vm.regs[owner] = Slot::Native(NativeObject::IntList(NativeIntList::new()));
            let counts = step_checked_iterator(&mut vm, len_pc);
            assert_eq!(vm.read_int(base, len_dst), 0);
            assert_eq!(
                (counts.cow_clones, counts.retains, counts.allocations),
                (0, 0, 0)
            );
        }
        for shared in [false, true] {
            let mut list = NativeIntList::from_list(WzList::new(vec![
                Value::Int(11),
                Value::Int(22),
                Value::Int(33),
            ]))
            .unwrap();
            crate::memory::reset_runtime_counters();
            assert!(list.write(2, 99));
            assert_eq!(crate::memory::runtime_counters().cow_clones, 0);
            crate::memory::stop_runtime_counters();
            let alias = shared.then(|| list.clone());
            vm.regs[base + src as usize] = Slot::Native(NativeObject::IntList(list));
            vm.set_int(base, at, 2);
            let counts = step_checked_iterator(&mut vm, copy_pc);
            let read = vm.read_int(base, copy_dst);
            assert_eq!(read, 99);
            assert_eq!(
                (counts.cow_clones, counts.retains, counts.allocations),
                (0, 0, 0)
            );
            crate::memory::reset_runtime_counters();
            let Slot::Native(NativeObject::IntList(list)) = &mut vm.regs[base + src as usize]
            else {
                unreachable!()
            };
            assert!(list.write(2, 123));
            assert_eq!(
                crate::memory::runtime_counters().cow_clones,
                u64::from(shared)
            );
            crate::memory::stop_runtime_counters();
            assert_eq!(list.values(), [11, 22, 123]);
            assert_eq!(read, 99);
            if let Some(alias) = alias {
                assert_eq!(alias.values(), [11, 22, 99]);
                assert!(matches!(
                    alias.into_list().as_slice(),
                    [Value::Int(11), Value::Int(22), Value::Int(99)]
                ));
            }
            let counts = step_checked_iterator(&mut vm, copy_pc);
            assert_eq!(vm.read_int(base, copy_dst), 123);
            assert_eq!(
                (counts.cow_clones, counts.retains, counts.allocations),
                (0, 0, 0)
            );
        }
        vm.regs[outer] = Slot::Native(NativeObject::Guest(Value::Tuple(Heap::new(vec![
            Value::List(WzList::new(vec![
                Value::Int(41),
                Value::Int(42),
                Value::Int(43),
            ])),
        ]))));
        vm.regs[base + src as usize] = Slot::BorrowedPlace {
            owner: outer,
            path: vec![ValueProjection::Field(0)],
        };
        let counts = step_checked_iterator(&mut vm, len_pc);
        assert_eq!(vm.read_int(base, len_dst), 3);
        assert_eq!(counts.cow_clones, 0);
        assert!(counts.retains > 0);
        vm.set_int(base, at, 2);
        let counts = step_checked_iterator(&mut vm, copy_pc);
        assert_eq!(vm.read_int(base, copy_dst), 43);
        assert_eq!(counts.cow_clones, 0);
        assert!(counts.retains > 0);
        assert!(
            matches!(&vm.regs[base + src as usize], Slot::BorrowedPlace { owner, path } if *owner == outer && matches!(path.as_slice(), [ValueProjection::Field(0)]))
        );
        assert!(matches!(
            vm.regs[outer],
            Slot::Native(NativeObject::Guest(Value::Tuple(_)))
        ));
        drop(vm);
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn native_readonly_iteration_keeps_out_of_frame_import_probe_separate() {
        use crate::interp::value::NativeIntList;
        use crate::native::NativeObject;
        let modules = project::with_prelude(vec![
            project::analyze_source(
                "main",
                "main.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/native_fallback_cost/list_to_set32.wzi"
                )
                .to_owned(),
            )
            .unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).unwrap();
        let native = crate::native::NativeProgram::compile(&program).unwrap();
        let root = program.fns[checked.main_fn().unwrap().0 as usize];
        let body = BodyId(
            program
                .bodies
                .iter()
                .position(|body| body.name == "distinct")
                .unwrap() as u32,
        );
        let site = Site {
            module: program.body(body).module,
            span: program.body(body).span,
        };
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let mut vm = Vm::new_native(&program, &checked, &mut driver, &native).unwrap();
        vm.push_frame(
            root,
            Vec::new(),
            Vec::new(),
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: false,
                cache_const: None,
            },
            site,
            CallAdmission::Guest,
        )
        .unwrap();
        vm.push_frame(
            body,
            vec![Value::List(WzList::new(Vec::new()))],
            Vec::new(),
            Ret {
                dst: 0,
                caller_base: vm.frames[0].base,
                writebacks: 0,
                named: false,
                cache_const: None,
            },
            site,
            CallAdmission::Guest,
        )
        .unwrap();
        let outer = vm.frames[0].base;
        let base = vm.frames[1].base;
        assert!(base > 0 && outer < base);
        vm.regs[outer] = Slot::Native(NativeObject::IntList(
            NativeIntList::from_list(WzList::new(vec![Value::Int(11), Value::Int(22)])).unwrap(),
        ));
        vm.regs[base] = Slot::Borrowed(outer);
        crate::memory::reset_runtime_counters();
        vm.import_native(1);
        let counts = crate::memory::runtime_counters();
        crate::memory::stop_runtime_counters();
        assert_eq!(
            (counts.cow_clones, counts.retains, counts.allocations),
            (1, 1, 1)
        );
        assert!(!vm.frames[1].native.as_ref().unwrap().borrowed(0));
        assert!(!vm.frames[1].native.as_ref().unwrap().owned(0));
        assert!(matches!(vm.regs[base], Slot::Borrowed(owner) if owner == outer));
        assert!(
            matches!(&vm.regs[outer], Slot::Native(NativeObject::IntList(list)) if list.values() == [11, 22])
        );
        vm.export_native(1);
        assert!(matches!(vm.regs[base], Slot::Borrowed(owner) if owner == outer));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn native_readonly_iteration_keeps_consuming_materialization_and_holes() {
        use crate::interp::value::NativeIntList;
        use crate::native::NativeObject;
        use crate::vm::code::{OwnershipClass, ScalarType};
        let modules = project::with_prelude(vec![
            project::analyze_source(
                "main",
                "main.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/native_fallback_cost/list_to_set32.wzi"
                )
                .to_owned(),
            )
            .unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let mut program = crate::vm::compile(&checked, &units).unwrap();
        let root = program.fns[checked.main_fn().unwrap().0 as usize];
        let info = &mut program.bodies[root.0 as usize];
        info.code = vec![
            Op::Int(0, 11),
            Op::Int(1, 22),
            Op::Int(2, 33),
            Op::List(3, 0, 3),
            Op::Int(4, 1),
            Op::IterElem(5, Operand::local(3, OperandMode::Move), 4),
            Op::Release(3),
            Op::Unit(6),
            Op::Return(6),
        ];
        info.registers = 7;
        info.scalar = vec![true, true, true, false, true, true, true];
        info.scalar_types = vec![
            Some(ScalarType::Int),
            Some(ScalarType::Int),
            Some(ScalarType::Int),
            None,
            Some(ScalarType::Int),
            Some(ScalarType::Int),
            Some(ScalarType::Unit),
        ];
        info.scalar_results = vec![
            Some(ScalarType::Int),
            Some(ScalarType::Int),
            Some(ScalarType::Int),
            None,
            Some(ScalarType::Int),
            Some(ScalarType::Int),
            None,
            Some(ScalarType::Unit),
            None,
        ];
        info.result_ownership = vec![OwnershipClass::None; info.code.len()];
        info.result_ownership[3] = OwnershipClass::Counted;
        info.unwind = vec![0; info.code.len()];
        info.spans = vec![info.span; info.code.len()];
        info.reuse_capacity = 0;
        info.cells.clear();
        info.failure_metadata = None;
        let mut metadata = super::super::code::FailureMetadata {
            instructions: vec![Vec::new(); program.body(root).code.len()],
            ..Default::default()
        };
        metadata.complete(&program, program.body(root));
        program.bodies[root.0 as usize].failure_metadata = Some(metadata);
        crate::vm::verify::verify(&program).unwrap();
        let native = crate::native::NativeProgram::compile(&program).unwrap();
        let (pc, dst, src, at) = (5, 5, 3, 4);
        let site = Site {
            module: program.body(root).module,
            span: program.body(root).span,
        };
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let mut vm = Vm::new_native(&program, &checked, &mut driver, &native).unwrap();
        for _ in 0..2 {
            vm.push_frame(
                root,
                Vec::new(),
                Vec::new(),
                Ret {
                    dst: 0,
                    caller_base: usize::MAX,
                    writebacks: 0,
                    named: false,
                    cache_const: None,
                },
                site,
                CallAdmission::Guest,
            )
            .unwrap();
        }
        let base = vm.frames[1].base;
        assert!(base > 0);
        for shared in [false, true] {
            let list = NativeIntList::from_list(WzList::new(vec![
                Value::Int(11),
                Value::Int(22),
                Value::Int(33),
            ]))
            .unwrap();
            let alias = shared.then(|| list.clone());
            vm.regs[base + src as usize] = Slot::Native(NativeObject::IntList(list));
            vm.set_int(base, at, 1);
            let counts = step_checked_iterator(&mut vm, pc);
            assert_eq!(vm.read_int(base, dst), 22);
            assert_eq!(counts.cow_clones, u64::from(shared));
            assert_eq!(counts.allocations, u64::from(shared));
            assert_eq!(counts.retains, 0);
            assert!(
                matches!(&vm.regs[base + src as usize], Slot::Direct(Value::List(list)) if matches!(list.as_slice(), [Value::Int(11), Value::Unit, Value::Int(33)]))
            );
            if let Some(alias) = alias {
                assert_eq!(alias.values(), [11, 22, 33]);
                assert!(matches!(
                    alias.into_list().as_slice(),
                    [Value::Int(11), Value::Int(22), Value::Int(33)]
                ));
            }
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn native_readonly_iteration_attributes_actual_fallback_operands() {
        let modules = project::with_prelude(vec![
            project::analyze_source(
                "main",
                "main.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/native_fallback_cost/list_to_set32.wzi"
                )
                .to_owned(),
            )
            .unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).unwrap();
        let native = crate::native::NativeProgram::compile(&program).unwrap();
        let root = program.fns[checked.main_fn().unwrap().0 as usize];
        let distinct = BodyId(
            program
                .bodies
                .iter()
                .position(|body| body.name == "distinct")
                .unwrap() as u32,
        );
        assert!(
            !program
                .body(distinct)
                .code
                .iter()
                .any(|op| matches!(op, Op::IterAdvance(..)))
        );
        let site = Site {
            module: program.body(root).module,
            span: program.body(root).span,
        };
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let mut vm = Vm::new_native(&program, &checked, &mut driver, &native).unwrap();
        vm.push_frame(
            root,
            Vec::new(),
            Vec::new(),
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: false,
                cache_const: None,
            },
            site,
            CallAdmission::Guest,
        )
        .unwrap();
        crate::memory::reset_runtime_counters();
        let mut copies = Vec::new();
        let mut lengths = Vec::new();
        let mut complete = false;
        for _ in 0..50000 {
            let frame = vm.frames.last().unwrap();
            let (body, base, pc) = (frame.body, frame.base, frame.pc);
            let operand = match program.body(body).code.get(pc) {
                Some(Op::IterLen(dst, src)) => Some(("len", *dst, *src, None)),
                Some(Op::IterElem(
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
                )) => Some(("copy", *dst, *src, Some(*at))),
                _ => None,
            };
            if body == distinct
                && frame.native.is_none()
                && let Some((operation, dst, src, at)) = operand
            {
                assert!(
                    !native.supports_region(body, pc) || frame.native_suppressed_pc == Some(pc)
                );
                assert!(base > 0);
                let Slot::Native(crate::native::NativeObject::IntList(list)) =
                    vm.resolved_slot(base + src as usize)
                else {
                    panic!("native fallback retains its actual IntList owner");
                };
                assert_eq!(list.values(), &(0..32).collect::<Vec<_>>());
                let expected = at.map_or(32, |at| vm.read_int(base, at));
                crate::memory::reset_runtime_counters();
                vm.fuel = 1;
                vm.step_instruction().unwrap();
                let counters = crate::memory::runtime_counters();
                assert_eq!(vm.frames.last().unwrap().pc, pc + 1);
                assert_eq!(vm.read_int(base, dst), expected);
                assert!(
                    matches!(vm.resolved_slot(base + src as usize), Slot::Native(crate::native::NativeObject::IntList(list)) if list.values() == (0..32).collect::<Vec<_>>())
                );
                if operation == "len" {
                    lengths.push(counters);
                } else {
                    copies.push(counters);
                }
            } else {
                vm.fuel = 1;
                vm.step_instruction().unwrap();
                if vm.frames.is_empty() {
                    complete = true;
                    break;
                }
            }
        }
        assert!(complete);
        assert_eq!(lengths.len(), 1);
        assert_eq!(copies.len(), 32);
        drop(vm);
        crate::memory::stop_runtime_counters();
        assert_eq!(stdout, b"32\n");
        assert!(stderr.is_empty());
        for counters in lengths.into_iter().chain(copies) {
            assert_eq!(
                (counters.cow_clones, counters.retains, counters.allocations),
                (0, 0, 0),
                "{counters:?}"
            );
        }
    }

    #[test]
    fn fresh_terminal_projections_transfer_their_result_without_a_retain() {
        let modules = project::with_prelude(vec![project::analyze_source(
            "main",
            "main.wzi",
            include_str!("../../tests/fixtures/embedded/programs/memory/an_abandoned_owner_moves_into_its_cleanup-01.wzi").to_string(),
        ).unwrap()]).unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).unwrap();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
        let site = Site {
            module: program.bodies[0].module,
            span: program.bodies[0].span,
        };
        let base = vm.regs.len();
        vm.regs.extend([
            Slot::Int(7),
            Slot::Int(8),
            Slot::Int(0),
            Slot::Int(9),
            Slot::Direct(Value::Struct {
                id: checked.world.range,
                fields: Heap::new(vec![Value::Int(0), Value::Int(1), Value::Bool(false)]),
            }),
        ]);
        let mut map = WzMap::default();
        map.insert(MapKey::of(&Value::Int(7)).unwrap(), Value::Int(42));
        let map = Value::Map(Heap::new(map));
        for (key, variant) in [(0, 0), (1, 1)] {
            crate::memory::reset_runtime_counters();
            let result = vm
                .project_ref(&map, &[Proj::Key(key)], base, site, false)
                .unwrap();
            assert_eq!(crate::memory::runtime_counters().retains, 0);
            assert!(matches!(result, Value::Enum { variant: actual, .. } if actual == variant));
        }
        assert!(
            matches!(&map, Value::Map(map) if matches!(map.get(&MapKey::of(&Value::Int(7)).unwrap()), Some(Value::Int(42))))
        );

        let list = Value::List(WzList::new(vec![Value::Int(42), Value::Int(43)]));
        let alias = list.clone();
        crate::memory::reset_runtime_counters();
        let sliced = vm
            .project_ref(&list, &[Proj::Slice(4)], base, site, false)
            .unwrap();
        assert_eq!(crate::memory::runtime_counters().retains, 2);
        assert!(
            matches!(&sliced, Value::List(items) if items.len() == 1 && matches!(items[0], Value::Int(42)))
        );
        assert!(values_equal(&list, &alias));
        drop(sliced);
        crate::memory::reset_runtime_counters();
        let selected = vm
            .project_ref(&list, &[Proj::Slice(4), Proj::Index(2)], base, site, false)
            .unwrap();
        assert!(matches!(selected, Value::Int(42)));
        assert_eq!(crate::memory::runtime_counters().retains, 2);
        let before = crate::memory::runtime_counters();
        assert!(
            vm.project_ref(&list, &[Proj::Slice(4), Proj::Index(3)], base, site, false)
                .is_err()
        );
        let after = crate::memory::runtime_counters();
        assert_eq!(after.retains - before.retains, 2);
        assert_eq!(
            after.allocations - before.allocations,
            after.logical_frees - before.logical_frees
        );
        assert!(values_equal(&list, &alias));

        let mut map = WzMap::default();
        map.insert(MapKey::of(&Value::Int(7)).unwrap(), list);
        let map = Value::Map(Heap::new(map));
        crate::memory::reset_runtime_counters();
        let result = vm
            .project_ref(
                &map,
                &[Proj::Key(0), Proj::Field(0), Proj::Index(2)],
                base,
                site,
                false,
            )
            .unwrap();
        assert!(matches!(result, Value::Int(42)));
        assert_eq!(crate::memory::runtime_counters().retains, 1);
        let before = crate::memory::runtime_counters();
        let failed = vm.project_ref(
            &map,
            &[Proj::Key(0), Proj::Field(0), Proj::Index(3)],
            base,
            site,
            false,
        );
        assert!(failed.is_err());
        let after = crate::memory::runtime_counters();
        assert_eq!(after.retains - before.retains, 1);
        assert_eq!(
            after.allocations - before.allocations,
            after.logical_frees - before.logical_frees
        );
        assert!(
            matches!(&map, Value::Map(map) if values_equal(map.get(&MapKey::of(&Value::Int(7)).unwrap()).unwrap(), &alias))
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn native_projection_fallback_materializes_the_actual_owner_without_copying() {
        let source = include_str!(
            "../../tests/fixtures/embedded/programs/vm/native_tree_fallback_preserves_nested_unsupported_fields-01.wzi"
        );
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).unwrap();
        let native = crate::native::NativeProgram::compile(&program).unwrap();
        let root = program.fns[checked.main_fn().unwrap().0 as usize];
        let info = program.body(root);
        let (pc, source, _path, dst) = info
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, op)| match *op {
                Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(source),
                                path,
                            },
                        mode: OperandMode::Copy,
                    },
                ) if path != 0 => Some((pc, source, path, dst)),
                _ => None,
            })
            .unwrap();
        let site = Site {
            module: info.module,
            span: info.spans[pc],
        };
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let mut vm = Vm::new_native(&program, &checked, &mut driver, &native).unwrap();
        vm.push_frame(
            root,
            Vec::new(),
            Vec::new(),
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: false,
                cache_const: None,
            },
            site,
            CallAdmission::Guest,
        )
        .unwrap();
        let mut reached = false;
        let predecessor = pc.checked_sub(1).expect("the Copy follows owner seating");
        assert!(matches!(
            info.code[predecessor],
            Op::Store(
                Place { root: Root::Local(owner), path: 0 },
                Operand { place: Place { root: Root::Local(_), path: 0 }, mode: OperandMode::Move }
            ) if owner == source
        ));
        for _ in 0..2000 {
            if vm.frames.len() == 1
                && vm.frames[0].pc == predecessor
                && vm.frames[0].native.is_none()
            {
                vm.frames[0].native_suppressed_pc = Some(predecessor);
            }
            if let Some(state) = &vm.frames.last().unwrap().native
                && state.current() == (root, pc as u32)
            {
                let frame = vm.frames.len() - 1;
                vm.export_native(frame);
            }
            if vm.frames.len() == 1 && vm.frames[0].pc == pc && vm.frames[0].native.is_none() {
                reached = true;
                break;
            }
            vm.fuel = 1;
            vm.step_instruction().unwrap();
            assert!(!vm.frames.is_empty());
        }
        assert!(
            reached,
            "staged native execution reaches the unchanged collection Copy projection"
        );
        let base = vm.frames[0].base;
        assert!(matches!(
            vm.regs[base + source as usize],
            Slot::Native(crate::native::NativeObject::Guest(Value::Struct { .. }))
        ));
        crate::memory::reset_runtime_counters();
        vm.frames[0].native_suppressed_pc = Some(pc);
        assert!(vm.step_instruction().unwrap().is_none());
        assert_eq!(vm.frames[0].pc, pc + 1);
        let counters = crate::memory::runtime_counters();
        assert_eq!(
            counters.retains, 1,
            "only the selected List Copy retains its backing"
        );
        assert_eq!(counters.cow_clones, 0);
        assert!(
            matches!(&vm.regs[base + dst as usize], Slot::Direct(Value::List(items)) if items.len() == 64)
        );
        assert!(matches!(
            &vm.regs[base + source as usize],
            Slot::Direct(Value::Struct { .. })
        ));
        drop(vm);
        crate::memory::stop_runtime_counters();
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn native_projection_preserves_borrowed_paths_and_opaque_owners() {
        use crate::interp::value::ValueProjection;
        let modules = project::with_prelude(vec![project::analyze_source("main", "main.wzi", include_str!("../../tests/fixtures/embedded/programs/vm/native_tree_fallback_preserves_nested_unsupported_fields-01.wzi").to_string()).unwrap()]).unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let mut program = crate::vm::compile(&checked, &units).unwrap();
        let field = program.paths.len() as u32;
        program.paths.push(vec![Proj::Field(0)]);
        let index = program.paths.len() as u32;
        program.paths.push(vec![Proj::Index(4)]);
        let native = crate::native::NativeProgram::compile(&program).unwrap();
        let root = BodyId(
            program
                .bodies
                .iter()
                .position(|body| body.name == "build")
                .unwrap() as u32,
        );
        let info = program.body(root);
        let site = Site {
            module: info.module,
            span: info.span,
        };
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let mut vm = Vm::new_native(&program, &checked, &mut driver, &native).unwrap();
        vm.push_frame(
            root,
            vec![Value::Int(64)],
            Vec::new(),
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: false,
                cache_const: None,
            },
            site,
            CallAdmission::Guest,
        )
        .unwrap();
        let base = vm.frames[0].base;
        vm.regs[base] = Slot::Native(crate::native::NativeObject::Guest(Value::Tuple(Heap::new(
            vec![Value::Tuple(Heap::new(vec![Value::List(WzList::new(
                vec![Value::Int(7), Value::Int(8)],
            ))]))],
        ))));
        vm.regs[base + 1] = Slot::Borrowed(base);
        vm.regs[base + 2] = Slot::Borrowed(base + 1);
        vm.regs[base + 3] = Slot::BorrowedPlace {
            owner: base + 2,
            path: vec![ValueProjection::Field(0)],
        };
        vm.regs[base + 4] = Slot::Int(0);
        vm.regs[base + 5] = Slot::Int(9);
        crate::memory::reset_runtime_counters();
        assert!(
            vm.resolve_projection_slot(base + 2, &[], &[], base, site)
                .unwrap()
                .is_empty()
        );
        assert!(matches!(vm.regs[base], Slot::Native(_)));
        assert!(matches!(
            vm.resolve_projection_slot(base + 3, &[], &[], base, site)
                .unwrap()
                .as_slice(),
            [ValueProjection::Field(0)]
        ));
        assert!(matches!(vm.regs[base], Slot::Direct(Value::Tuple(_))));
        assert_eq!(crate::memory::runtime_counters().retains, 0);
        assert!(matches!(
            vm.resolve_projection_slot(
                base + 3,
                &[],
                &[Proj::Field(0), Proj::Index(4)],
                base,
                site
            )
            .unwrap()
            .as_slice(),
            [
                ValueProjection::Field(0),
                ValueProjection::Field(0),
                ValueProjection::Index(0)
            ]
        ));
        let failure = vm
            .resolve_projection_slot(base + 3, &[], &[Proj::Field(0), Proj::Index(5)], base, site)
            .err()
            .unwrap();
        assert!(
            failure
                .message
                .contains("index 9 is out of bounds (length 2)")
        );
        assert!(matches!(vm.regs[base + 1], Slot::Borrowed(owner) if owner == base));
        assert!(matches!(vm.regs[base + 2], Slot::Borrowed(owner) if owner == base + 1));
        vm.borrow_place(base, 6, 3, field, site).unwrap();
        assert!(
            matches!(&vm.regs[base + 6], Slot::BorrowedPlace { owner, path } if *owner == base && matches!(path.as_slice(), [ValueProjection::Field(0), ValueProjection::Field(0)]))
        );
        assert!(
            matches!(vm.read_borrowed_place(base, &[ValueProjection::Field(0), ValueProjection::Field(0)]), Value::List(items) if items.len() == 2)
        );
        vm.regs[base + 1] = Slot::Native(crate::native::NativeObject::Guest(Value::List(
            WzList::new(vec![Value::Int(7), Value::Int(8)]),
        )));
        for at in [2, 3, 6] {
            vm.regs[base + at] = Slot::Uninit;
        }
        vm.regs[base] = Slot::Int(64);
        vm.borrow_place(base, 6, 1, index, site).unwrap();
        assert!(
            matches!(&vm.regs[base + 6], Slot::BorrowedPlace { owner, path } if *owner == base + 1 && matches!(path.as_slice(), [ValueProjection::Index(0)]))
        );
        assert!(
            matches!(&vm.regs[base + 1], Slot::Direct(value) if crate::native::NativeState::can_own(value))
        );
        vm.import_native(0);
        assert!(!vm.frames[0].native.as_ref().unwrap().owned(1));
        assert!(matches!(vm.regs[base + 1], Slot::Direct(Value::List(_))));
        vm.export_native(0);
        assert!(matches!(
            vm.read_borrowed_place(base + 1, &[ValueProjection::Index(0)]),
            Value::Int(7)
        ));
        drop(vm);
        crate::memory::stop_runtime_counters();
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn native_map_projection_preserves_real_aliases_and_failed_temporaries() {
        let modules = project::with_prelude(vec![
            project::analyze_source(
                "main",
                "main.wzi",
                include_str!("../../../../benchmarks/memory/list_map_churn.wzi").to_string(),
            )
            .unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let mut program = crate::vm::compile(&checked, &units).unwrap();
        let key = program.paths.len() as u32;
        program.paths.push(vec![Proj::Key(1)]);
        let failed = program.paths.len() as u32;
        program
            .paths
            .push(vec![Proj::Key(1), Proj::Field(0), Proj::Index(2)]);
        let native = crate::native::NativeProgram::compile(&program).unwrap();
        let root = program.fns[checked.main_fn().unwrap().0 as usize];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
        let site = Site {
            module: program.bodies[0].module,
            span: program.bodies[0].span,
        };
        vm.regs.extend([Slot::Uninit, Slot::Int(7), Slot::Int(9)]);
        for shared in [false, true] {
            crate::memory::reset_runtime_counters();
            let initial_live = crate::memory::runtime_counters().live;
            let mut staged = Vm::new_native(&program, &checked, &mut vm.driver, &native).unwrap();
            staged
                .push_frame(
                    root,
                    Vec::new(),
                    Vec::new(),
                    Ret {
                        dst: 0,
                        caller_base: usize::MAX,
                        writebacks: 0,
                        named: false,
                        cache_const: None,
                    },
                    site,
                    CallAdmission::Guest,
                )
                .unwrap();
            let mut selected = None;
            for _ in 0..10000 {
                staged.fuel = 1;
                staged.step_instruction().unwrap();
                assert!(!staged.frames.is_empty());
                if staged.frames.last().unwrap().native.is_some() {
                    let frame = staged.frames.len() - 1;
                    staged.export_native(frame);
                }
                for slot in &mut staged.regs {
                    if let Slot::Native(map @ crate::native::NativeObject::IntMap(_)) = slot {
                        let Value::Map(probe) = map.clone().into_value() else {
                            unreachable!()
                        };
                        let ready = matches!(
                            probe.get(&MapKey::of(&Value::Int(7)).unwrap()),
                            Some(Value::Int(7))
                        );
                        drop(probe);
                        if ready {
                            let Slot::Native(map) = std::mem::replace(slot, Slot::Uninit) else {
                                unreachable!()
                            };
                            selected = Some(map);
                            break;
                        }
                    }
                }
                if selected.is_some() {
                    break;
                }
            }
            let map = selected.expect("native execution did not export its populated compact map");
            assert!(matches!(map, crate::native::NativeObject::IntMap(_)));
            drop(staged);
            let alias = shared.then(|| map.clone());
            vm.regs[0] = Slot::Native(map);
            let before = crate::memory::runtime_counters();
            let found = vm.project_slot(0, key, 0, site, false).unwrap();
            assert!(
                matches!(&found, Value::Enum { variant: 0, payload, .. } if matches!(payload[0], Value::Int(7)))
            );
            let after = crate::memory::runtime_counters();
            assert_eq!(after.retains - before.retains, 0);
            assert_eq!(after.cow_clones - before.cow_clones, u64::from(shared));
            drop(found);
            vm.regs[1] = Slot::Int(8);
            let before = crate::memory::runtime_counters();
            let missing = vm.project_slot(0, key, 0, site, false).unwrap();
            assert!(matches!(&missing, Value::Enum { variant: 1, .. }));
            assert_eq!(
                crate::memory::runtime_counters().retains - before.retains,
                0
            );
            assert_eq!(
                crate::memory::runtime_counters().cow_clones,
                after.cow_clones
            );
            drop(missing);
            if let Some(alias) = alias {
                assert!(matches!(alias, crate::native::NativeObject::IntMap(_)));
                let Slot::Direct(Value::Map(map)) = &mut vm.regs[0] else {
                    unreachable!()
                };
                map.make_mut()
                    .insert(MapKey::of(&Value::Int(7)).unwrap(), Value::Int(43));
                let Value::Map(alias) = alias.into_value() else {
                    unreachable!()
                };
                assert!(matches!(
                    alias.get(&MapKey::of(&Value::Int(7)).unwrap()),
                    Some(Value::Int(7))
                ));
                assert!(matches!(
                    map.get(&MapKey::of(&Value::Int(7)).unwrap()),
                    Some(Value::Int(43))
                ));
                drop(alias);
            }
            vm.regs[0] = Slot::Uninit;
            let retired = crate::memory::runtime_counters();
            assert_eq!(retired.allocations, retired.logical_frees);
            assert_eq!(retired.live, initial_live);
            vm.regs[1] = Slot::Int(7);
            crate::memory::stop_runtime_counters();
        }
        for shared in [false, true] {
            let mut map = WzMap::default();
            map.insert(MapKey::of(&Value::Int(7)).unwrap(), Value::Int(42));
            let map = Heap::new(map);
            let identity = &*map as *const WzMap;
            let alias = shared.then(|| map.clone());
            vm.regs[0] = Slot::Native(crate::native::NativeObject::Guest(Value::Map(map)));
            crate::memory::reset_runtime_counters();
            let found = vm.project_slot(0, key, 0, site, false).unwrap();
            assert!(
                matches!(found, Value::Enum { variant: 0, ref payload, .. } if matches!(payload[0], Value::Int(42)))
            );
            drop(found);
            vm.regs[1] = Slot::Int(8);
            let missing = vm.project_slot(0, key, 0, site, false).unwrap();
            assert!(matches!(missing, Value::Enum { variant: 1, .. }));
            drop(missing);
            let counters = crate::memory::runtime_counters();
            assert_eq!(counters.retains, 0);
            assert_eq!(counters.cow_clones, 0);
            assert_eq!(counters.allocations, counters.logical_frees);
            assert!(
                matches!(&vm.regs[0], Slot::Direct(Value::Map(map)) if std::ptr::eq(&**map, identity))
            );
            if let Some(alias) = alias {
                vm.regs[1] = Slot::Int(7);
                let Slot::Direct(Value::Map(map)) = &mut vm.regs[0] else {
                    unreachable!()
                };
                map.make_mut()
                    .insert(MapKey::of(&Value::Int(7)).unwrap(), Value::Int(43));
                assert!(matches!(
                    alias.get(&MapKey::of(&Value::Int(7)).unwrap()),
                    Some(Value::Int(42))
                ));
                assert_eq!(crate::memory::runtime_counters().cow_clones, 1);
            }
            vm.regs[1] = Slot::Int(7);
        }
        let mut map = WzMap::default();
        map.insert(
            MapKey::of(&Value::Int(7)).unwrap(),
            Value::List(WzList::new(vec![Value::Int(42)])),
        );
        vm.regs[0] = Slot::Native(crate::native::NativeObject::Guest(Value::Map(Heap::new(
            map,
        ))));
        crate::memory::reset_runtime_counters();
        let failure = vm.project_slot(0, failed, 0, site, false).unwrap_err();
        assert!(
            failure
                .message
                .contains("index 9 is out of bounds (length 1)")
        );
        let counters = crate::memory::runtime_counters();
        assert_eq!(
            counters.retains, 1,
            "only the selected List payload is copied"
        );
        assert_eq!(counters.cow_clones, 0);
        assert_eq!(counters.allocations, counters.logical_frees);
        assert!(
            matches!(&vm.regs[0], Slot::Direct(Value::Map(map)) if matches!(map.get(&MapKey::of(&Value::Int(7)).unwrap()), Some(Value::List(items)) if matches!(items[0], Value::Int(42))))
        );
        drop(vm);
        crate::memory::stop_runtime_counters();
    }

    fn cleanup_transfer_boundary(abnormal: Option<bool>, cell_owner: bool) {
        let modules = project::with_prelude(vec![project::analyze_source(
                "main",
                "main.wzi",
                include_str!("../../tests/fixtures/embedded/programs/memory/an_abandoned_owner_moves_into_its_cleanup-01.wzi").to_string(),
            ).unwrap()]).unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).unwrap();
        let run = program
            .bodies
            .iter()
            .position(|body| body.name == "run")
            .unwrap();
        let ledger = checked
            .world
            .structs
            .iter()
            .position(|info| info.name == "Ledger")
            .unwrap() as u32;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();

        crate::memory::reset_runtime_counters();
        if abnormal.is_none() {
            for cell in [false, true] {
                let value = Value::Tuple(Heap::new(vec![Value::Int(7)]));
                let Value::Tuple(fields) = &value else {
                    unreachable!()
                };
                let identity = &**fields as *const Vec<Value>;
                let at = vm.regs.len();
                vm.regs.push(if cell {
                    Slot::Cell(Heap::new(RefCell::new(value)))
                } else {
                    Slot::Direct(value)
                });
                let before = crate::memory::runtime_counters().retains;
                let copied = vm.read_reg(0, at as Reg);
                assert_eq!(crate::memory::runtime_counters().retains - before, 1);
                match &vm.regs[at] {
                    Slot::Cell(cell) => assert!(
                        matches!(&*cell.borrow(), Value::Tuple(fields) if std::ptr::eq(&**fields, identity))
                    ),
                    Slot::Direct(Value::Tuple(fields)) => {
                        assert_eq!(&**fields as *const Vec<Value>, identity)
                    }
                    _ => panic!("read emptied its source"),
                }
                drop(copied);
                let before = crate::memory::runtime_counters().retains;
                let taken = vm.take_cleanup_reg(0, at as Reg);
                assert_eq!(crate::memory::runtime_counters().retains - before, 0);
                let Value::Tuple(fields) = taken else {
                    unreachable!()
                };
                assert_eq!(&*fields as *const Vec<Value>, identity);
                match &vm.regs[at] {
                    Slot::Cell(cell) => assert!(matches!(*cell.borrow(), Value::Unit)),
                    slot => assert!(matches!(slot, Slot::Uninit)),
                }
                vm.regs.pop();
            }
            return;
        }
        let abnormal = abnormal.unwrap();

        let body = BodyId(run as u32);
        let info = program.body(body);
        let site = Site {
            module: info.module,
            span: info.span,
        };
        vm.push_frame(
            body,
            Vec::new(),
            Vec::new(),
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: false,
                cache_const: None,
            },
            site,
            CallAdmission::Guest,
        )
        .unwrap();
        let mut steps = 0;
        let slot = loop {
            steps += 1;
            assert!(steps < 10_000, "canonical cleanup must be reached");
            let frame = vm.frames.last().unwrap();
            if frame.body == body
                && let Op::Cleanup(_, plan) = info.code[frame.pc]
                && let Some(drop) = program.cleanups[plan as usize].entries.iter().find(|drop| matches!(&vm.regs[frame.base + drop.slot as usize], Slot::Direct(Value::Struct { id, .. }) if id.0 == ledger))
            {
                break drop.slot;
            }
            vm.step_instruction().unwrap();
        };
        let owner = vm.frames.len() - 1;
        let at = vm.frames[owner].base + slot as usize;
        let Slot::Direct(Value::Struct { fields, .. }) = &vm.regs[at] else {
            unreachable!()
        };
        let identity = &**fields as *const Vec<Value>;
        if cell_owner {
            let Slot::Direct(value) = std::mem::replace(&mut vm.regs[at], Slot::Uninit) else {
                unreachable!()
            };
            vm.regs[at] = Slot::Cell(Heap::new(RefCell::new(value)));
        }
        let before = crate::memory::runtime_counters().retains;
        if abnormal {
            vm.frames[owner].plan = info.unwind[vm.frames[owner].pc];
            let failure = vm.raise(
                site.module,
                site.span,
                "cleanup boundary failure".to_string(),
            );
            vm.begin_unwind(failure);
            vm.drive_unwind().unwrap();
        } else {
            vm.step_instruction().unwrap();
        }
        assert_eq!(crate::memory::runtime_counters().retains - before, 0);
        match &vm.regs[at] {
            Slot::Cell(cell) if cell_owner => assert!(matches!(*cell.borrow(), Value::Unit)),
            slot => assert!(matches!(slot, Slot::Uninit)),
        }
        assert_eq!(vm.frames.len(), owner + 2);
        let close = vm.frames.last().unwrap();
        assert_eq!(program.body(close.body).name, "close");
        assert_eq!(close.pc, 0);
        let Slot::Direct(Value::Struct { fields, .. }) = &vm.regs[close.base] else {
            unreachable!()
        };
        assert_eq!(&**fields as *const Vec<Value>, identity);
        let result = vm.run_scheduled(site);
        if abnormal {
            assert_eq!(result.unwrap_err().message, "cleanup boundary failure");
        } else {
            result.unwrap();
        }
        drop(vm);
        drop(driver);
        assert_eq!(String::from_utf8(stderr).unwrap(), "ledger/4");
    }

    #[test]
    fn cleanup_helper_moves_direct_and_cell_payloads_while_reads_copy() {
        cleanup_transfer_boundary(None, false);
    }

    #[test]
    fn normal_cleanup_takes_the_original_owner_before_close() {
        for cell_owner in [false, true] {
            cleanup_transfer_boundary(Some(false), cell_owner);
        }
    }

    #[test]
    fn abnormal_cleanup_takes_the_original_owner_before_close() {
        for cell_owner in [false, true] {
            cleanup_transfer_boundary(Some(true), cell_owner);
        }
    }

    #[test]
    fn entry_cleanup_tracks_ownership_in_reverse_parameter_order() {
        for owned in 0..256u32 {
            let args: Vec<_> = (0..8)
                .map(|slot| {
                    if owned & (1 << slot) == 0 {
                        Slot::Borrowed(slot)
                    } else if slot % 2 == 0 {
                        Slot::Direct(Value::List(WzList::from_values(
                            [Value::Int(slot as i64)].into_iter(),
                        )))
                    } else {
                        Slot::Cell(Heap::new(RefCell::new(Value::Int(slot as i64))))
                    }
                })
                .collect();
            let drops = parameter_drops(&args);
            let expected: Vec<_> = (0..8)
                .rev()
                .filter(|slot| owned & (1 << slot) != 0)
                .collect();
            assert_eq!(
                drops.iter().map(|drop| drop.slot).collect::<Vec<_>>(),
                expected
            );
            assert!(drops.iter().all(|drop| drop.moved.is_empty()));
        }
    }

    #[test]
    fn slot_reads_and_entry_cleanup_preserve_the_owning_storage() {
        std::thread::spawn(|| {
            let modules = project::with_prelude(vec![
                project::analyze_source("main", "main.wzi", "fn main() {}\n".to_string()).unwrap(),
            ])
            .unwrap();
            let checked = project::check_modules(&modules, 0).unwrap();
            let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
            let program = crate::vm::compile(&checked, &units).expect("valid program");
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let mut driver = crate::runtime::ProductionDriver::new(
                Vec::new(),
                crate::interp::eval::TEST_SEED,
                &mut stdout,
                &mut stderr,
            );
            let mut vm = Vm::new(&program, &checked, &mut driver).expect("matching program");
            vm.regs.push(Slot::Int(42));
            for previous in 0..20_000 {
                vm.regs.push(Slot::Borrowed(previous));
            }
            let last = vm.regs.len() - 1;
            assert_eq!(vm.read_absolute_int(last), 42);
            assert!(matches!(vm.read_absolute(last), Value::Int(42)));
            assert!(matches!(vm.clone_absolute_slot(last), Slot::Int(42)));
            vm.regs[0] = Slot::Float(1.5);
            assert_eq!(vm.read_absolute_float(last), 1.5);
            vm.regs[0] = Slot::Bool(true);
            assert!(vm.read_absolute_bool(last));

            vm.regs.truncate(1);
            let cell = Heap::new(RefCell::new(Value::Int(7)));
            vm.regs.push(Slot::Borrowed(0));
            vm.regs.push(Slot::Cell(cell.clone()));
            let drops = parameter_drops(&vm.regs[1..]);
            assert_eq!(drops.len(), 1);
            let value = vm.take_cleanup_reg(1, drops[0].slot);
            assert!(matches!(value, Value::Int(7)));
            assert!(matches!(*cell.borrow(), Value::Unit));
            assert!(vm.read_absolute_bool(0));
            assert!(vm.read_absolute_bool(1));

            *cell.borrow_mut() = Value::Int(9);
            assert!(matches!(vm.read_reg(0, 2), Value::Int(9)));
            assert!(matches!(*cell.borrow(), Value::Int(9)));
            let moved = vm.move_reg(0, 2);
            assert!(matches!(moved, Slot::Int(9)));
            assert!(matches!(*cell.borrow(), Value::Unit));
            assert!(matches!(vm.regs[2], Slot::Cell(_)));
            vm.write_slot_slot(0, 2, Slot::Int(11));
            assert!(matches!(vm.read_reg(0, 2), Value::Int(11)));
        })
        .join()
        .expect("slot traversal fits the ordinary thread stack");
    }

    /// Runs a program and reports how many scheduler slots it ever needed.
    fn slots(source: &str) -> (usize, usize) {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            checked.module_tables[0].diagnostics.is_empty(),
            "{:?}",
            checked.module_tables[0].diagnostics
        );
        let units: Vec<ModuleUnit> = modules.iter().map(|m| m.unit()).collect();
        let program = crate::vm::compile(&checked, &units).expect("program is executable");
        let mut out = Vec::new();
        let main = match checked.world.module(checked.entry).values.get("main") {
            Some(def) if def.sole_fn().is_some() => def.sole_fn().expect("checked"),
            _ => unreachable!("a main"),
        };
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut out,
            &mut stderr,
        );
        let mut vm = Vm::new(&program, &checked, &mut driver).expect("program matches its check");
        assert!(vm.call_named_fn(main).is_ok(), "the program panicked");
        (vm.tasks.len(), vm.scopes.len())
    }

    /// The native path is entered per region, and an aggregate register is
    /// opaque to it, so a root that is copied, forwarded, stored in a struct
    /// and read back out is the case that would break if the fallback lost it.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
    fn native_execution_carries_the_root_capability() {
        let source = include_str!(
            "../../tests/fixtures/embedded/programs/capabilities/native_execution_carries_the_root_capability-01.wzi"
        );
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            checked
                .module_tables()
                .iter()
                .all(|tables| tables.diagnostics.is_empty()),
            "fixture must check"
        );
        let units: Vec<ModuleUnit> = modules.iter().map(|m| m.unit()).collect();
        let program = crate::vm::compile(&checked, &units).expect("program is executable");
        let native = crate::native::NativeProgram::compile(&program).expect("native program");
        let entry = checked.main_entry().expect("a capability entry");
        let launch = crate::authority::Launch::unflagged(&checked);

        let mut outputs = Vec::new();
        for use_native in [false, true] {
            let mut out = Vec::new();
            let mut stderr = Vec::new();
            let mut driver = crate::runtime::ProductionDriver::new(
                Vec::new(),
                crate::interp::eval::TEST_SEED,
                &mut out,
                &mut stderr,
            );
            let args = crate::interp::entry_args(&checked, entry, &launch);
            let result = {
                let mut vm = if use_native {
                    Vm::new_native(&program, &checked, &mut driver, &native)
                        .expect("native program matches its bytecode")
                } else {
                    Vm::new(&program, &checked, &mut driver).expect("program matches its check")
                };
                vm.call_named_fn_with(entry.function, args)
            };
            assert!(result.is_ok(), "native = {use_native}");
            drop(driver);
            outputs.push(String::from_utf8(out).expect("guest stdout is UTF-8"));
        }
        assert_eq!(outputs[0], outputs[1]);
        assert_eq!(outputs[0], "3\n");
    }

    #[test]
    fn a_retired_thread_gives_its_slot_back() {
        // Two hundred spawns, one at a time: `main` plus one child is all the
        // scheduler should ever have needed.
        let (tasks, scopes) = slots(
            "fn main() {\n    var total = 0\n    for i in 1..=200 {\n        scope {\n            let t = spawn i\n            total += t.join()\n        }\n    }\n}\n",
        );
        assert_eq!(tasks, 2);
        assert_eq!(scopes, 1);
    }

    #[test]
    fn a_ledger_with_holes_still_finds_its_threads() {
        // A thread that retires mid-scope leaves a hole in its scope's ledger,
        // and the spawn after it lands past that hole. Compaction moves the
        // survivors, so their recorded places have to move with them.
        let (tasks, scopes) = slots(
            "fn main() {
    scope {
        let a = spawn 1
        let b = spawn 2
        let _ = a.join()
        let c = spawn 3
        let _ = b.join() + c.join()
    }
}
",
        );
        assert_eq!(scopes, 1);
        assert!(tasks <= 4, "{tasks} slots for at most three live threads");
    }

    #[test]
    fn concurrent_threads_get_their_own_slots() {
        let (tasks, _) = slots(
            "fn main() {\n    scope {\n        let a = spawn 1\n        let b = spawn 2\n        let c = spawn 3\n        let _ = a.join() + b.join() + c.join()\n    }\n}\n",
        );
        assert_eq!(tasks, 4);
    }

    #[test]
    fn deep_task_trees_cancel_without_host_recursion() {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(checked.module_tables[0].diagnostics.is_empty());
        let units: Vec<ModuleUnit> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).expect("program is executable");
        let mut out = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut out,
            &mut stderr,
        );
        let mut vm = Vm::new(&program, &checked, &mut driver).expect("program matches its check");

        const DEPTH: usize = 20_000;
        vm.task_mut(0).open.push(0);
        for owner in 0..DEPTH {
            let child = owner + 1;
            let owner_key = TaskKey {
                slot: owner as u32,
                generation: 0,
            };
            let child_key = TaskKey {
                slot: child as u32,
                generation: 0,
            };
            vm.scopes.push(Some(Scope {
                owner: owner_key,
                frame: None,
                entry: Vec::new(),
                children: vec![Some(child_key)],
                retired: 0,
                live: 1,
                failure: None,
                results: Vec::new(),
                settled_at: 0,
            }));
            vm.tasks.push(Some(Task {
                key: child_key,
                depth: CallDepth::new(ExecutionProfile::default()),
                entry: None,
                heap: None,
                state: TaskState::Running,
                scope: Some(owner),
                open: (child < DEPTH).then_some(child).into_iter().collect(),
                joiners: VecDeque::new(),
                child_slot: 0,
                resume: None,
                observation_wait: 0,
                handle: SchedulerTaskHandle::Heap(Heap::new(RefCell::new(TaskResult::Running(
                    child_key,
                )))),
                cancelling: false,
                global_cancel: false,
                deadlocked: false,
            }));
            vm.task_generations.push(0);
            vm.ready_queued.push(false);
        }

        vm.cancel_task(TaskKey {
            slot: 1,
            generation: 0,
        });
        assert!(
            vm.tasks[1..]
                .iter()
                .all(|task| task.as_ref().is_some_and(|task| task.cancelling))
        );
    }

    #[test]
    fn a_deep_chain_of_stuck_owners_is_woken_in_linear_passes() {
        let source = "resource Waiter {
    ch: Channel<Int>
}

fn close(w: Waiter) {
    match w {
        Waiter(ch: ch) => {
            let _ = ch.receive()
        }
    }
}

fn chain(n: Int, ch: Channel<Int>, ready: Channel<Int>) -> Int {
    if n == 0 {
        ready.send(1)
        let _w = Waiter(ch: ch)
        0
    } else {
        scope {
            let t = spawn chain(n - 1, ch, ready)
            t.join()
        }
    }
}

fn fails(ready: Channel<Int>) -> Int {
    let _ = ready.receive()
    panic(\"boom\")
}

fn main() {
    let ch: Channel<Int> = channel(0)
    let ready: Channel<Int> = channel(1)
    scope {
        let _c = spawn chain(1000, ch, ready)
        let _f = spawn fails(ready)
    }
}
";
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            checked.module_tables[0].diagnostics.is_empty(),
            "{:?}",
            checked.module_tables[0].diagnostics
        );
        let units: Vec<ModuleUnit> = modules.iter().map(|m| m.unit()).collect();
        let program = crate::vm::compile(&checked, &units).expect("program is executable");
        let main = checked
            .world
            .module(checked.entry)
            .values
            .get("main")
            .and_then(|def| def.sole_fn())
            .expect("a main");
        let mut out = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut out,
            &mut stderr,
        );
        let mut vm = Vm::new(&program, &checked, &mut driver).expect("program matches its check");
        let failure = vm.call_named_fn(main).expect_err("the root deadlocks");
        assert_eq!(
            failure.message,
            "every task is blocked: the program cannot make progress"
        );
        let suppressed: Vec<&str> = failure
            .suppressed
            .iter()
            .map(|f| f.message.as_str())
            .collect();
        assert_eq!(suppressed, ["boom"]);
    }

    #[test]
    fn cancellation_aborts_call_consultations_without_panic_credit() {
        let modules = project::with_prelude(vec![
            project::analyze_source(
                "main",
                "main.wzi",
                include_str!("../../tests/fixtures/embedded/programs/coverage/depth_limit.wzi")
                    .to_string(),
            )
            .unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).unwrap();
        let recurse = FnId(
            checked
                .world
                .fns
                .iter()
                .position(|info| info.module == checked.entry && info.name == "recurse")
                .unwrap() as u32,
        );
        let recursive_body = program.fns[recurse.0 as usize];
        let call = program
            .body(recursive_body)
            .code
            .iter()
            .position(|op| matches!(op, Op::Call(_, Callee::Fn(id), ..) if *id == recurse))
            .unwrap();
        let mut executions = Vec::new();
        for observed in [false, true] {
            let mut driver = crate::runtime::SimulationDriver::new(41);
            let failure = {
                let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
                if observed {
                    vm.enable_coverage().unwrap();
                }
                let root = program.tests[0];
                let site = Site {
                    module: program.body(root).module,
                    span: program.body(root).span,
                };
                vm.push_frame(
                    root,
                    Vec::new(),
                    Vec::new(),
                    Ret {
                        dst: 0,
                        caller_base: usize::MAX,
                        writebacks: 0,
                        named: false,
                        cache_const: None,
                    },
                    site,
                    CallAdmission::Guest,
                )
                .unwrap();
                for _ in 0..100 {
                    if vm
                        .frames
                        .last()
                        .is_some_and(|frame| frame.body == recursive_body && frame.pc == call)
                    {
                        break;
                    }
                    vm.step().unwrap();
                }
                assert_eq!(vm.frames.len(), 2);
                assert_eq!(vm.frames[1].pc, call);
                vm.cancel_task(TaskKey::ROOT);
                vm.fuel = 0;
                let failure = vm
                    .run_scheduled(site)
                    .expect_err("the actual checkpoint cancels");
                assert_eq!(failure.cause, FailureCause::Cancellation);
                assert!(failure.suppressed.is_empty());
                if observed {
                    let report = vm.take_coverage(&units).unwrap().unwrap();
                    assert!(report.cleanup_complete && report.origin_errors.is_empty());
                    assert!(
                        report
                            .failure_kinds
                            .iter()
                            .filter(|summary| matches!(
                                summary.kind.as_str(),
                                "panic" | "assertion"
                            ))
                            .all(|summary| summary.failed == 0)
                    );
                    assert!(
                        report
                            .failure_kinds
                            .iter()
                            .any(|summary| summary.kind == "cancellation" && summary.failed > 0)
                    );
                    assert!(
                        report
                            .observations
                            .iter()
                            .any(|event| event.outcome == "aborted"
                                && event.failure_kind == Some("cancellation"))
                    );
                    assert!(report.cleanups.iter().all(|cleanup| cleanup.entered
                        && cleanup.completed
                        && cleanup.failed.is_none()));
                }
                failure.to_json()
            };
            crate::runtime::RuntimeDriver::finish(&mut driver);
            assert_eq!(driver.stdout, "closed depth 3\n");
            executions.push((failure, driver.stdout.clone(), driver.recording()));
        }
        assert_eq!(executions[0], executions[1]);
    }

    #[test]
    fn cleanup_helper_panics_keep_their_cause_under_abnormal_primary_failures() {
        let modules = project::with_prelude(vec![
            project::analyze_source(
                "main",
                "main.wzi",
                include_str!("../../tests/fixtures/embedded/programs/coverage/cleanup_failure.wzi")
                    .to_string(),
            )
            .unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).unwrap();
        let close = checked
            .world
            .structs
            .iter()
            .find(|info| info.module == checked.entry && info.name == "Fragile")
            .unwrap()
            .close
            .unwrap();
        let helper = FnId(
            checked
                .world
                .fns
                .iter()
                .position(|info| info.module == checked.entry && info.name == "fail_cleanup")
                .unwrap() as u32,
        );
        let close_body = program.fns[close.0 as usize];
        let call_pc = program
            .body(close_body)
            .code
            .iter()
            .position(|op| matches!(op, Op::Call(_, Callee::Fn(id), ..) if *id == helper))
            .unwrap() as u32;
        for cancellation in [false, true] {
            let mut executions = Vec::new();
            for observed in [false, true] {
                let profile = crate::execution::ExecutionOptions { max_call_depth: 3 }
                    .validate()
                    .unwrap();
                let mut driver = crate::runtime::SimulationDriver::with_profile(41, profile);
                let failure = {
                    let mut vm =
                        Vm::new_with_profile(&program, &checked, &mut driver, profile).unwrap();
                    if observed {
                        vm.enable_coverage().unwrap();
                    }
                    let failure = if cancellation {
                        let root = program.tests[0];
                        let body = program.body(root);
                        let loop_pc = body
                            .code
                            .iter()
                            .enumerate()
                            .find_map(|(pc, op)| match op {
                                Op::Jump(target) if *target as usize <= pc => Some(pc),
                                _ => None,
                            })
                            .unwrap();
                        let site = Site {
                            module: body.module,
                            span: body.span,
                        };
                        vm.push_frame(
                            root,
                            Vec::new(),
                            Vec::new(),
                            Ret {
                                dst: 0,
                                caller_base: usize::MAX,
                                writebacks: 0,
                                named: false,
                                cache_const: None,
                            },
                            site,
                            CallAdmission::Guest,
                        )
                        .unwrap();
                        for _ in 0..100 {
                            if vm
                                .frames
                                .last()
                                .is_some_and(|frame| frame.body == root && frame.pc == loop_pc)
                            {
                                break;
                            }
                            vm.step().unwrap();
                        }
                        assert_eq!(vm.frames.last().unwrap().pc, loop_pc);
                        vm.cancel_task(TaskKey::ROOT);
                        vm.fuel = 0;
                        vm.run_scheduled(site).unwrap_err()
                    } else {
                        vm.call_test(3).unwrap_err()
                    };
                    if cancellation {
                        assert_eq!(failure.cause, FailureCause::Cancellation);
                    } else {
                        assert!(matches!(failure.cause, FailureCause::ResourceLimit(_)));
                    }
                    assert_eq!(failure.suppressed.len(), 1);
                    assert_eq!(failure.suppressed[0].cause, FailureCause::Panic);
                    assert_eq!(failure.suppressed[0].message, "cleanup failed");
                    if observed {
                        let report = vm.take_coverage(&units).unwrap().unwrap();
                        assert!(report.cleanup_complete && report.origin_errors.is_empty());
                        let helper_call = report
                            .failures
                            .iter()
                            .find(|site| {
                                site.body == close_body.0
                                    && site.kind == "panic"
                                    && site.bindings.contains(&Some(call_pc))
                            })
                            .unwrap();
                        assert_eq!(helper_call.counts.consultations, 1);
                        assert_eq!(helper_call.counts.failed_boundaries, 1);
                        assert!(report.observations.iter().any(|event| event.anchor.body
                            == close_body.0
                            && event.site == helper_call.site
                            && event.outcome == "failed"
                            && event.failure_kind == Some("panic")));
                        assert!(report.cleanups.iter().any(|cleanup| cleanup.entered
                            && !cleanup.completed
                            && cleanup.failed.as_deref() == Some("cleanup failed")));
                        if !cancellation {
                            assert!(
                                report
                                    .observations
                                    .iter()
                                    .any(|event| event.outcome == "aborted"
                                        && event.failure_kind == Some("resource-limit"))
                            );
                        }
                    }
                    failure.to_json()
                };
                crate::runtime::RuntimeDriver::finish(&mut driver);
                assert_eq!(
                    driver.stdout,
                    if cancellation {
                        "closed loop\n"
                    } else {
                        "closed depth\n"
                    }
                );
                executions.push((failure, driver.stdout.clone(), driver.recording()));
            }
            assert_eq!(executions[0], executions[1]);
        }
    }

    #[test]
    fn raw_linear_host_entry_reports_real_cleanup_without_a_source_pc() {
        let modules = project::with_prelude(vec![
            project::analyze_source(
                "main",
                "main.wzi",
                include_str!("../../tests/fixtures/embedded/programs/coverage/cleanup_paths.wzi")
                    .to_string(),
            )
            .unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors());
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).unwrap();
        let marker = crate::check::types::StructId(
            checked
                .world
                .structs
                .iter()
                .position(|info| info.module == checked.entry && info.name == "Tracked")
                .unwrap() as u32,
        );
        let close = checked.world.structs[marker.0 as usize].close.unwrap();
        let body = program.fns[close.0 as usize];
        for limit in [0, 1] {
            let mut executions = Vec::new();
            for observed in [false, true] {
                let profile = crate::execution::ExecutionOptions {
                    max_call_depth: limit,
                }
                .validate()
                .unwrap();
                let mut driver = crate::runtime::SimulationDriver::with_profile(41, profile);
                let failure = {
                    let mut vm =
                        Vm::new_with_profile(&program, &checked, &mut driver, profile).unwrap();
                    if observed {
                        vm.enable_coverage().unwrap();
                    }
                    let result = vm.call_named_fn_with(
                        close,
                        vec![Value::Struct {
                            id: marker,
                            fields: Heap::new(vec![Value::str("entry")]),
                        }],
                    );
                    if limit == 0 {
                        assert!(matches!(
                            result.as_ref().unwrap_err().cause,
                            FailureCause::ResourceLimit(_)
                        ));
                    } else {
                        assert!(result.is_ok());
                    }
                    assert_eq!(vm.task(0).depth.active(), 0);
                    let report = vm.take_coverage(&units).unwrap();
                    if observed {
                        let report = report.unwrap();
                        assert!(
                            report.origin_errors.is_empty(),
                            "{:?}",
                            report.origin_errors
                        );
                        assert!(report.cleanup_complete);
                        let entry = report
                            .failures
                            .iter()
                            .find(|site| {
                                site.body == body.0
                                    && site.kind == "cleanup"
                                    && site.bindings == [None]
                            })
                            .unwrap();
                        assert_eq!(entry.module, None);
                        assert_eq!(entry.span, None);
                        assert_eq!(entry.counts.consultations, u64::from(limit == 0));
                        let cleanups: Vec<_> = report
                            .cleanups
                            .iter()
                            .filter(|cleanup| {
                                cleanup.anchor.body == body.0 && cleanup.anchor.pc.is_none()
                            })
                            .collect();
                        assert_eq!(cleanups.len(), usize::from(limit == 0));
                        for cleanup in cleanups {
                            assert_eq!(cleanup.mode, super::super::coverage::CleanupMode::Unwind);
                            assert!(
                                cleanup.entered && cleanup.completed && cleanup.failed.is_none()
                            );
                        }
                        assert!(report.observations.iter().any(|event| {
                            event.anchor.body == body.0
                                && event.anchor.pc.is_none()
                                && event.outcome == if limit == 0 { "failed" } else { "clear" }
                        }));
                    } else {
                        assert!(report.is_none());
                    }
                    result.err().map(|failure| failure.to_json())
                };
                crate::runtime::RuntimeDriver::finish(&mut driver);
                assert_eq!(driver.stdout, "closed entry\n");
                executions.push((failure, driver.stdout.clone(), driver.recording()));
            }
            assert_eq!(executions[0], executions[1]);
        }
    }

    #[test]
    fn coverage_sessions_require_quiescence_and_allow_completed_session_reuse() {
        for unfinished in [false, true] {
            let source = if unfinished {
                include_str!("../../tests/fixtures/embedded/programs/coverage/cleanup_failure.wzi")
            } else {
                include_str!("../../tests/fixtures/embedded/programs/coverage/cleanup_paths.wzi")
            };
            let modules = project::with_prelude(vec![
                project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
            ])
            .unwrap();
            let checked = project::check_modules(&modules, 0).unwrap();
            let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
            let program = crate::vm::compile(&checked, &units).unwrap();
            let mut driver = crate::runtime::SimulationDriver::new(41);
            let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
            if unfinished {
                vm.bound_matrix(super::super::fault_matrix::MatrixOptions {
                    steps_per_phase: 200,
                    ..Default::default()
                })
                .unwrap();
                vm.enable_coverage().unwrap();
                vm.call_test(1)
                    .expect_err("the looping cleanup cannot finish");
                let report = vm.take_coverage(&units).unwrap().unwrap();
                assert!(!report.cleanup_complete);
                assert!(!report.unfinished_bodies.is_empty());
                assert!(vm.enable_coverage().unwrap_err().contains("quiescent"));
                assert!(vm.coverage.is_none());
            } else {
                for _ in 0..2 {
                    vm.enable_coverage().unwrap();
                    vm.call_test(0).unwrap();
                    assert!(vm.take_coverage(&units).unwrap().unwrap().cleanup_complete);
                }
            }
        }
    }

    #[test]
    fn repeated_return_delivery_uses_the_actual_owner_activation() {
        let source =
            include_str!("../../tests/fixtures/embedded/programs/coverage/cleanup_paths.wzi");
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        assert!(
            !checked.has_errors(),
            "{:?}",
            checked
                .module_tables()
                .iter()
                .flat_map(|tables| &tables.diagnostics)
                .collect::<Vec<_>>()
        );
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).unwrap();
        assert_eq!(crate::vm::verify::verify(&program), Ok(()));
        let transfer = FnId(
            checked
                .world
                .fns
                .iter()
                .position(|info| info.name == "transfer_marker")
                .unwrap() as u32,
        );
        let recursive = FnId(
            checked
                .world
                .fns
                .iter()
                .position(|info| info.name == "recursive_return")
                .unwrap() as u32,
        );
        let recursive_body = program.fns[recursive.0 as usize];
        let (pc, list_slot) = program
            .body(recursive_body)
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, op)| {
                if let Op::Call(_, Callee::Fn(id), _, _, table) = *op
                    && id == transfer
                {
                    let Root::Local(slot) = program.writebacks[table as usize][0].source.place.root
                    else {
                        panic!("local list owns the writeback");
                    };
                    return Some((pc, slot));
                }
                None
            })
            .unwrap();
        for test in [5, 6] {
            let mut records = Vec::new();
            for observed in [false, true] {
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                let mut driver =
                    crate::runtime::ProductionDriver::new(Vec::new(), 41, &mut stdout, &mut stderr);
                let (failure, report) = {
                    let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
                    if observed {
                        vm.enable_coverage().unwrap();
                    }
                    let body = program.tests[test];
                    let info = program.body(body);
                    let site = Site {
                        module: info.module,
                        span: info.spans[0],
                    };
                    vm.push_frame(
                        body,
                        Vec::new(),
                        Vec::new(),
                        Ret {
                            dst: 0,
                            caller_base: usize::MAX,
                            writebacks: 0,
                            named: false,
                            cache_const: None,
                        },
                        site,
                        CallAdmission::Guest,
                    )
                    .unwrap();
                    let mut invalidations = 0;
                    let failure = loop {
                        if vm.frames.last().is_some_and(|frame| {
                            frame.body == program.fns[transfer.0 as usize]
                                && frame.entry_params.is_some()
                        }) {
                            let caller = vm.frames.len() - 2;
                            assert_eq!(vm.frames[caller].body, recursive_body);
                            let base = vm.frames[caller].base;
                            vm.set_reg(
                                base,
                                list_slot,
                                Value::List(WzList::from_values(std::iter::empty())),
                            );
                            invalidations += 1;
                        }
                        match vm.step() {
                            Ok(Some(value)) if vm.frames.is_empty() && vm.current != 0 => {
                                vm.finish_task(value, site).unwrap();
                            }
                            Ok(_) => {}
                            Err(failure) => break failure,
                        }
                    };
                    assert_eq!(invalidations, 4);
                    assert!(failure.message.contains("out of bounds"), "{failure:?}");
                    let report = vm.take_coverage(&units).unwrap();
                    (failure.to_json(), report)
                };
                driver.finish();
                let recording = driver.effect_trace().to_vec();
                drop(driver);
                records.push((failure, stdout, recording));
                if let Some(report) = report {
                    assert!(
                        report.origin_errors.is_empty(),
                        "{:?}",
                        report.origin_errors
                    );
                    assert!(report.cleanup_complete, "{:?}", report.cleanups);
                    let call = report
                        .failures
                        .iter()
                        .find(|site| {
                            site.body == recursive_body.0
                                && site.kind == "panic"
                                && site.bindings.contains(&Some(pc as u32))
                        })
                        .unwrap();
                    assert_eq!(call.counts.consultations, 4);
                    assert_eq!(call.counts.failed_boundaries, 4);
                    let propagation = report
                        .failures
                        .iter()
                        .find(|site| {
                            site.body == program.fns[transfer.0 as usize].0
                                && site.kind == "tryPropagation"
                                && site.counts.attempts > 0
                        })
                        .unwrap();
                    assert_eq!(propagation.counts.attempts, 4);
                    assert_eq!(propagation.counts.signals, 0);
                }
            }
            assert_eq!(records[0], records[1]);
        }
    }
}
