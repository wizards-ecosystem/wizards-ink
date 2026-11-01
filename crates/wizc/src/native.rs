mod aggregates;
mod calls;
mod compile;
mod continuation;
mod dataflow;
mod eligibility;
mod emit;
mod fusion;
mod guards;
mod helpers;
#[cfg(debug_assertions)]
mod invariants;
mod objects;
mod preparation;
mod regions;
mod registers;
mod sign;
mod stack;
mod state;
mod tasks;

pub(super) use objects::{NativeObject, NativePendingHandle, NativeSlot};
pub(super) use state::NativeState;
pub(super) use tasks::{NativeScalarTask, NativeTaskStatus};

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::mem;
use std::rc::Rc;
use std::sync::Arc;

use cranelift::jit::{JITBuilder, JITModule};
use cranelift::module::{FuncId, Linkage, Module, default_libcall_names};
use cranelift::prelude::{AbiParam, Configurable, settings};

use crate::execution::{
    CallDepth, CallableIdentity, ExecutionProfile, FailureSite, ResourceLimit, TaskKey,
};
use crate::interp::value::Value as GuestValue;
use crate::numeric::{FixedInt, FloatKind, IntKind, RawFloat};
use crate::vm::Program;
use crate::vm::code::{Body, BodyId, Callee, Op, Reg, ScalarType};

use aggregates::{TreeFieldPool, TreeSchema};
use compile::{
    BodyCompile, CompiledBody, NativeHelpers, compile_body, declare_helpers, direct_signature,
};
use eligibility::{
    DirectParameterAnalysis, DirectParameterKind, call_retains_linear_cleanup,
    direct_body_candidates, direct_parameter_analysis, direct_tree_read_only, native_capture_kinds,
    native_capture_preloads, op_is_native, region_register_kinds, result_kind, scalar_closure_plan,
};
use fusion::{DirectGuardedReturn, collect_tree_schemas, direct_guarded_returns};
use helpers::{
    clone_object, construct_aggregate_pair, construct_closure, construct_enum,
    construct_project_struct, construct_struct, construct_tree_at, is_variant, iter_element,
    iter_len, list_new, list_push, list_read, list_write, map_new, map_read, map_write,
    release_object, select_field_object, task_join,
};
use regions::{
    cyclic_instructions, function_recurses, native_computation_entries, native_cycle_entries,
};
use registers::native_regs;
use tasks::ScalarClosurePlan;

const NO_TRANSITIONS: NativeTransitions = NativeTransitions {
    call_exits: 0,
    spawn_exits: 0,
    vm_fallbacks: 0,
    region_starts: 0,
    closure_starts: 0,
    exports: 0,
    yields: 0,
    tree_copies: 0,
    tree_copied_fields: 0,
    tree_arena_resets: 0,
    tree_reclaimed_fields: 0,
};

thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static TRANSITIONS: Cell<NativeTransitions> = const { Cell::new(NO_TRANSITIONS) };
}

const EXIT_VALUE: i32 = std::mem::offset_of!(NativeExit, value) as i32;
const EXIT_PC: i32 = std::mem::offset_of!(NativeExit, pc) as i32;
const EXIT_TRAP: i32 = std::mem::offset_of!(NativeExit, trap) as i32;
const EXIT_FUEL: i32 = std::mem::offset_of!(NativeExit, fuel) as i32;
const EXIT_STATUS: i32 = std::mem::offset_of!(NativeExit, status) as i32;
const EXIT_TAG: i32 = std::mem::offset_of!(NativeExit, tag) as i32;
const EXIT_TRAP_BODY: i32 = std::mem::offset_of!(NativeExit, trap_body) as i32;

const EXIT_TARGET: i32 = std::mem::offset_of!(NativeExit, target) as i32;
const EXIT_DST: i32 = std::mem::offset_of!(NativeExit, dst) as i32;
const EXIT_START: i32 = std::mem::offset_of!(NativeExit, start) as i32;
const EXIT_COUNT: i32 = std::mem::offset_of!(NativeExit, count) as i32;

const SLOT_UNINIT: i64 = 0;
const SLOT_INT: i64 = 1;
const SLOT_FLOAT: i64 = 2;
const SLOT_BOOL: i64 = 3;
const SLOT_UNIT: i64 = 4;
const SLOT_OBJECT: i64 = 5;
const SLOT_BORROWED: i64 = 6;
const SLOT_INT_LIST_OBJECT: i64 = 7;
const SLOT_INT_LIST_BORROWED: i64 = 8;
const SLOT_SHARED_INT_LIST_OBJECT: i64 = 9;
const SLOT_SHARED_INT_LIST_BORROWED: i64 = 10;
const SLOT_INT_MAP_OBJECT: i64 = 11;
const SLOT_SHARED_INT_MAP_OBJECT: i64 = 12;
const SLOT_INT_MAP_BORROWED: i64 = 13;
const SLOT_SHARED_INT_MAP_BORROWED: i64 = 14;
const SLOT_PACKED_OBJECT: i64 = 15;
const SLOT_SHARED_PACKED_OBJECT: i64 = 16;
const SLOT_PACKED_BORROWED: i64 = 17;
const SLOT_SHARED_PACKED_BORROWED: i64 = 18;
const SLOT_TREE_OBJECT: i64 = 19;
const SLOT_TREE_BORROWED: i64 = 20;
/// `SLOT_FIXED + IntKind as i64` for a narrow integer domain, `SLOT_RAW + FloatKind as i64` for a raw float.
const SLOT_FIXED: i64 = 21;
const SLOT_RAW: i64 = 31;
const SLOT_OPAQUE: i64 = 255;
const HELPER_SUCCESS: i32 = 0;
const HELPER_FALLBACK: i32 = 1;
const STRUCT_HELPER: &str = "wizzy_native_construct_struct";
const STRUCT_PROJECT_HELPER: &str = "wizzy_native_construct_project_struct";
const ENUM_HELPER: &str = "wizzy_native_construct_enum";
const AGGREGATE_PAIR_HELPER: &str = "wizzy_native_construct_aggregate_pair";
const FIELD_HELPER: &str = "wizzy_native_field";
const LIST_PUSH_HELPER: &str = "wizzy_native_list_push";
const CLONE_HELPER: &str = "wizzy_native_clone_object";
const LIST_READ_HELPER: &str = "wizzy_native_list_read";
const LIST_WRITE_HELPER: &str = "wizzy_native_list_write";
const LIST_NEW_HELPER: &str = "wizzy_native_list_new";
const MAP_NEW_HELPER: &str = "wizzy_native_map_new";
const MAP_READ_HELPER: &str = "wizzy_native_map_read";
const MAP_WRITE_HELPER: &str = "wizzy_native_map_write";
const IS_VARIANT_HELPER: &str = "wizzy_native_is_variant";
const RELEASE_HELPER: &str = "wizzy_native_release";
const CLOSURE_HELPER: &str = "wizzy_native_closure";
const ITER_LEN_HELPER: &str = "wizzy_native_iter_len";
const ITER_ELEMENT_HELPER: &str = "wizzy_native_iter_element";
const TASK_JOIN_HELPER: &str = "wizzy_native_task_join";
const TREE_CONSTRUCT_HELPER: &str = "wizzy_native_tree_construct";
const STAGE_CALL_HELPER: &str = "wizzy_native_stage_call";
const SPAWN_HELPER: &str = "wizzy_native_spawn";
/// One register window per level; a deeper call enters its callee through the trampoline.
const NATIVE_MACHINE_DEPTH: u32 = 256;
/// One entry's share of a large stack; the thread's own low bound keeps a small stack safe.
const NATIVE_STACK_BUDGET: usize = 256 * 1024;
/// Windows reports a bound 28 KiB below the usable stack, so this leaves 4 KiB of margin.
const NATIVE_STACK_GUARD: usize = 32 * 1024;
/// Measured at most 20 KiB in the Windows debug build (`helpers_called_at_the_stack_floor_fit_in_the_reserve`).
const NATIVE_HELPER_HEADROOM: usize = 64 * 1024;
const NATIVE_MAX_DIRECT_FRAME: usize = 64 * 1024;
/// A frame's return address, saved frame pointer and alignment beyond what Cranelift reports.
const NATIVE_FRAME_SETUP: usize = 64;

/// Trees come last: the arena keeps their storage.
const OWNED_TAGS: [i64; 8] = [
    SLOT_OBJECT,
    SLOT_INT_LIST_OBJECT,
    SLOT_SHARED_INT_LIST_OBJECT,
    SLOT_INT_MAP_OBJECT,
    SLOT_SHARED_INT_MAP_OBJECT,
    SLOT_PACKED_OBJECT,
    SLOT_SHARED_PACKED_OBJECT,
    SLOT_TREE_OBJECT,
];
const HEAP_OWNED_TAGS: &[i64] = OWNED_TAGS.split_last().expect("owned tags").1;
/// The tags whose value a release only clears: nothing, a scalar or a tree.
const CLEARED_TAGS: [i64; 16] = [
    SLOT_UNINIT,
    SLOT_INT,
    SLOT_FLOAT,
    SLOT_BOOL,
    SLOT_UNIT,
    SLOT_TREE_OBJECT,
    SLOT_TREE_BORROWED,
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
const BORROWED_TAGS: [i64; 7] = [
    SLOT_BORROWED,
    SLOT_INT_LIST_BORROWED,
    SLOT_SHARED_INT_LIST_BORROWED,
    SLOT_INT_MAP_BORROWED,
    SLOT_SHARED_INT_MAP_BORROWED,
    SLOT_PACKED_BORROWED,
    SLOT_SHARED_PACKED_BORROWED,
];

const STATUS_FINISHED: u32 = 0;
const STATUS_YIELDED: u32 = 1;
const STATUS_INVALID_PC: u32 = 2;
const STATUS_VM_FALLBACK: u32 = 3;
const STATUS_CALL: u32 = 4;
const STATUS_SPAWN: u32 = 5;
/// A direct call's frame continues in its body's resumable entry at the exit pc.
const STATUS_HANDOFF: u32 = 6;
/// A loop region's list guard failed at the exit pc.
const STATUS_GUARD_FAILED: u32 = 7;

type NativeFn = unsafe extern "C" fn(*mut NativeState, *mut i64, *mut NativeExit);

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
    /// Trees copied from another arena into a state's arena.
    pub tree_copies: u64,
    /// The tree fields those copies appended.
    pub tree_copied_fields: u64,
    /// Resident tree arenas cleared before resuming compiled code.
    pub tree_arena_resets: u64,
    /// Dead tree fields cleared at resident resume points.
    pub tree_reclaimed_fields: u64,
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
}

impl NativeTrapKind {
    pub(super) fn message(self) -> &'static str {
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

#[derive(Clone, PartialEq, Debug)]
pub enum NativeOutcome {
    Returned(NativeValue),
    Trapped(NativeTrap),
    ResourceLimit(ResourceLimit),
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
    fn kind(self) -> ScalarType {
        match self {
            Self::Int(_) => ScalarType::Int,
            Self::Float(_) => ScalarType::Float,
            Self::Fixed(value) => ScalarType::Fixed(value.kind()),
            Self::Raw(value) => ScalarType::Raw(value.kind()),
            Self::Bool(_) => ScalarType::Bool,
            Self::Unit => ScalarType::Unit,
        }
    }

    pub(crate) fn of_guest(value: &GuestValue) -> Option<Self> {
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

    pub(crate) fn into_guest(self) -> GuestValue {
        match self {
            Self::Int(value) => GuestValue::Int(value),
            Self::Float(value) => GuestValue::Float(value),
            Self::Fixed(value) => GuestValue::Fixed(value),
            Self::Raw(value) => GuestValue::Raw(value),
            Self::Bool(value) => GuestValue::Bool(value),
            Self::Unit => GuestValue::Unit,
        }
    }

    fn bits(self) -> i64 {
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
#[derive(Default)]
struct NativeExit {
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
}

pub(super) enum NativeChunk {
    Returned(NativeValue),
    Trapped(NativeTrap),
    ResourceLimit(ResourceLimit),
    Yielded,
    VmFallback,
    /// The VM runs the failed guard's loop region for the rest of the activation.
    GuardFailed,
    Spawn {
        dst: Reg,
        src: Reg,
    },
}

pub struct NativeProgram {
    _module: JITModule,
    bodies: Vec<Option<CompiledBody>>,
    identities: Vec<CallableIdentity>,
    spans: Vec<Vec<crate::span::Span>>,
    hot_loop_complete: Vec<bool>,
    direct_bodies: Vec<bool>,
    closure_plans: Rc<HashMap<(u32, u32), Rc<ScalarClosurePlan>>>,
    tree_schemas: Rc<[TreeSchema]>,
    tree_schema_tags: Rc<[Vec<u8>]>,
    tree_field_pool: Rc<RefCell<TreeFieldPool>>,
    /// `machine_stride` slots per nesting level, allocated at the first entry.
    machine_windows: RefCell<Vec<i64>>,
    machine_stride: usize,
    /// The guard, the helper headroom and the largest direct frame emitted.
    stack_reserve: usize,
    /// A finished closure task's state, kept for the body's next task.
    closure_states: RefCell<Vec<Option<NativeState>>>,
    program_identity: Arc<()>,
}

impl NativeProgram {
    pub fn compile(program: &Program) -> Result<Self, String> {
        Self::compile_observed(program, &mut |_, _| {})
    }

    pub(super) fn belongs_to(&self, program: &Program) -> bool {
        Arc::ptr_eq(&self.program_identity, &program.identity)
    }

    pub fn supports(&self, body: BodyId) -> bool {
        self.bodies
            .get(body.0 as usize)
            .and_then(Option::as_ref)
            .is_some_and(|body| body.complete)
    }

    pub fn require_native_hot_paths(&self, program: &Program, root: BodyId) -> Result<(), String> {
        let mut reachable = vec![false; program.bodies.len()];
        let mut work = vec![root];
        while let Some(body_id) = work.pop() {
            let index = body_id.0 as usize;
            if index >= reachable.len() || std::mem::replace(&mut reachable[index], true) {
                continue;
            }
            let caller = program.body(body_id);
            for (pc, op) in caller.code.iter().copied().enumerate() {
                match op {
                    Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, _) => {
                        if let Some(body) = program.call_body(caller, pc, callee) {
                            work.push(body);
                        }
                    }
                    Op::Closure(_, body, _) => work.push(body),
                    _ => {}
                }
            }
        }

        let mut failures = Vec::new();
        for (index, body) in program.bodies.iter().enumerate() {
            if !reachable[index] {
                continue;
            }
            if !self.hot_loop_complete.get(index).copied().unwrap_or(false) {
                failures.push(format!(
                    "{} has a loop with a generic VM operation",
                    body.name
                ));
            }
            if !self.direct_bodies.get(index).copied().unwrap_or(false)
                && function_recurses(program, BodyId(index as u32))
            {
                failures.push(format!(
                    "{} has recursion without complete direct native lowering",
                    body.name
                ));
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }

    pub(super) fn supports_closure(&self, body: BodyId, captures: &[NativeValue]) -> bool {
        self.bodies
            .get(body.0 as usize)
            .and_then(Option::as_ref)
            .is_some_and(|compiled| {
                (compiled.closure_complete || compiled.complete)
                    && compiled.captures.len() == captures.len()
                    && compiled
                        .captures
                        .iter()
                        .copied()
                        .zip(captures.iter().copied().map(NativeValue::kind))
                        .all(|(expected, actual)| expected == actual)
            })
    }

    pub(super) fn start_closure_state(&self, body: BodyId) -> Result<NativeState, String> {
        let compiled = self.compiled(body)?;
        if !compiled.closure_complete && !compiled.complete {
            return Err(format!("body {} has no native closure lowering", body.0));
        }
        Ok(NativeState::new(
            body,
            compiled.registers,
            Rc::clone(&self.closure_plans),
            Rc::clone(&self.tree_schemas),
            Rc::clone(&self.tree_schema_tags),
            &self.tree_field_pool,
        ))
    }

    pub(super) fn start_closure(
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
        let preloads = &self.compiled(body)?.capture_preloads;
        for &(dst, capture) in preloads {
            state.write(dst, captures[capture]);
        }
        state.pc = preloads.len() as u32;
        Ok(state)
    }

    /// Keeps the state only when nothing it holds can outlive the task.
    pub(super) fn keep_closure_state(&self, state: NativeState) {
        let arena_idle = Rc::strong_count(&state.tree_arena.storage) == 1
            && state.tree_arena.storage.borrow().fields.capacity() == 0;
        let tasks_idle = state
            .task_arena
            .as_ref()
            .is_none_or(|arena| Rc::strong_count(arena) == 1);
        if state.owns_nothing() && state.started.is_empty() && arena_idle && tasks_idle {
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
            .filter(|body| !body.closure_complete || pc >= body.capture_preloads.len())
            .and_then(|body| body.entries.get(pc))
            .copied()
            .unwrap_or(false)
    }

    pub(super) fn guarded_region(&self, body: BodyId, pc: usize) -> Option<u32> {
        self.bodies
            .get(body.0 as usize)
            .and_then(Option::as_ref)
            .and_then(|body| body.guard_regions.get(pc).copied())
            .flatten()
    }

    pub fn run_scalar(&self, body: BodyId, args: &[NativeValue]) -> Result<NativeOutcome, String> {
        self.run_scalar_with_profile(body, args, ExecutionProfile::default())
    }

    pub fn run_scalar_with_profile(
        &self,
        body: BodyId,
        args: &[NativeValue],
        profile: ExecutionProfile,
    ) -> Result<NativeOutcome, String> {
        let mut state = self.start(body, args)?;
        let mut depth = CallDepth::new(profile);
        let root = match depth.admit() {
            Ok(owner) => owner,
            Err(refusal) => {
                return Ok(NativeOutcome::ResourceLimit(refusal.at(
                    TaskKey::ROOT,
                    FailureSite::HostEntry,
                    self.identities[body.0 as usize].clone(),
                )));
            }
        };
        let mut fuel = u32::MAX - 1;
        let result = loop {
            match self.run_chunk(&mut state, &mut depth, TaskKey::ROOT, fuel) {
                Ok((NativeChunk::Returned(value), _)) => break Ok(NativeOutcome::Returned(value)),
                Ok((NativeChunk::Trapped(trap), _)) => break Ok(NativeOutcome::Trapped(trap)),
                Ok((NativeChunk::ResourceLimit(limit), _)) => {
                    break Ok(NativeOutcome::ResourceLimit(limit));
                }
                Ok((NativeChunk::Yielded, _)) => fuel = u32::MAX,
                Ok((
                    NativeChunk::VmFallback | NativeChunk::GuardFailed | NativeChunk::Spawn { .. },
                    _,
                )) => {
                    break Err(format!(
                        "body {} exited an allegedly complete native lowering",
                        body.0
                    ));
                }
                Err(error) => break Err(error),
            }
        };
        state.retire_calls(&mut depth);
        depth.retire(root);
        result
    }

    pub(super) fn start(&self, body: BodyId, args: &[NativeValue]) -> Result<NativeState, String> {
        let compiled = self.compiled(body)?;
        if !compiled.complete {
            return Err(format!("body {} has no complete native lowering", body.0));
        }
        if args.len() != compiled.params.len() {
            return Err(format!(
                "body {} takes {} arguments, got {}",
                body.0,
                compiled.params.len(),
                args.len()
            ));
        }
        if let Some((index, (expected, actual))) = compiled
            .params
            .iter()
            .copied()
            .zip(args.iter().copied().map(NativeValue::kind))
            .enumerate()
            .find(|(_, (expected, actual))| expected != actual)
        {
            return Err(format!(
                "body {} argument {index} expects {}, got {}",
                body.0,
                expected.name(),
                actual.name()
            ));
        }
        let mut state = NativeState::new(
            body,
            compiled.registers,
            Rc::clone(&self.closure_plans),
            Rc::clone(&self.tree_schemas),
            Rc::clone(&self.tree_schema_tags),
            &self.tree_field_pool,
        );
        for (reg, value) in args.iter().copied().enumerate() {
            state.write(reg as Reg, value);
        }
        Ok(state)
    }

    pub(super) fn start_region(&self, body: BodyId) -> Result<NativeState, String> {
        let compiled = self.compiled(body)?;
        count_transition(|count| count.region_starts += 1);
        Ok(NativeState::new(
            body,
            compiled.registers,
            Rc::clone(&self.closure_plans),
            Rc::clone(&self.tree_schemas),
            Rc::clone(&self.tree_schema_tags),
            &self.tree_field_pool,
        ))
    }

    /// `observe` sees each body's generated function before Cranelift optimizes it.
    fn compile_observed(
        program: &Program,
        observe: &mut dyn FnMut(BodyId, &cranelift::codegen::ir::Function),
    ) -> Result<Self, String> {
        Self::compile_bounded(program, observe, NATIVE_MAX_DIRECT_FRAME)
    }

    fn compiled(&self, body: BodyId) -> Result<&CompiledBody, String> {
        self.bodies
            .get(body.0 as usize)
            .and_then(Option::as_ref)
            .ok_or_else(|| format!("body {} has no native lowering", body.0))
    }

    fn compile_bounded(
        program: &Program,
        observe: &mut dyn FnMut(BodyId, &cranelift::codegen::ir::Function),
        max_direct_frame: usize,
    ) -> Result<Self, String> {
        program
            .validate_enum_variant_arities()
            .map_err(|error| error.to_string())?;
        let mut excluded = vec![false; program.bodies.len()];
        loop {
            match Self::compile_excluding(program, observe, &excluded, max_direct_frame)? {
                Ok(native) => return Ok(native),
                Err(oversized) => {
                    for body in oversized {
                        excluded[body] = true;
                    }
                }
            }
        }
    }

    /// The compiled program, or the bodies whose direct-entry frames are too large to be direct.
    fn compile_excluding(
        program: &Program,
        observe: &mut dyn FnMut(BodyId, &cranelift::codegen::ir::Function),
        excluded: &[bool],
        max_direct_frame: usize,
    ) -> Result<Result<Self, Vec<usize>>, String> {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("native.prepare");
        let mut module = native_module()?;
        let helpers = declare_helpers(&mut module)?;
        let body_kinds: Vec<_> = program
            .bodies
            .iter()
            .map(|body| region_register_kinds(body, program))
            .collect();
        let closure_plans = scalar_closure_plans(program, &body_kinds);
        let facts = analyze_program(program, &body_kinds, excluded);
        let mut prepared = Vec::with_capacity(program.bodies.len());
        let mut hot_loop_complete = Vec::with_capacity(program.bodies.len());
        for (index, body) in program.bodies.iter().enumerate() {
            let kinds = body_kinds[index].clone();
            let (hot_loop, plan) = prepare_body(program, index, body, kinds, &facts.direct_bodies)?;
            hot_loop_complete.push(hot_loop);
            prepared.push(plan);
        }
        let declared = declare_body_functions(&mut module, program, &prepared, &facts)?;
        let CompiledFrames {
            direct_frames,
            guard_regions,
        } = compile_prepared_bodies(
            &mut module,
            &helpers,
            observe,
            program,
            &facts,
            &prepared,
            &declared,
        )?;
        let oversized: Vec<_> = direct_frames
            .iter()
            .enumerate()
            .filter(|(_, frame)| **frame > max_direct_frame)
            .map(|(index, _)| index)
            .collect();
        if !oversized.is_empty() {
            return Ok(Err(oversized));
        }
        let stack_reserve = NATIVE_STACK_GUARD
            + NATIVE_HELPER_HEADROOM
            + direct_frames.iter().copied().max().unwrap_or(0);
        module
            .finalize_definitions()
            .map_err(|error| error.to_string())?;

        let bodies: Vec<Option<CompiledBody>> = prepared
            .into_iter()
            .zip(declared.functions)
            .zip(&program.bodies)
            .zip(guard_regions)
            .map(|(((prepared, function), body), guard_regions)| {
                prepared
                    .map(|prepared| finished_body(&module, prepared, function, body, guard_regions))
            })
            .collect();
        Ok(Ok(Self {
            _module: module,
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
            direct_bodies: facts.direct_bodies,
            closure_plans,
            tree_schemas: facts.tree_schemas,
            tree_schema_tags: facts.tree_schema_tags,
            tree_field_pool: Rc::new(RefCell::new(TreeFieldPool::default())),
            machine_windows: RefCell::new(Vec::new()),
            machine_stride: declared.machine_stride,
            stack_reserve,
            closure_states: RefCell::new(program.bodies.iter().map(|_| None).collect()),
            program_identity: Arc::clone(&program.identity),
        }))
    }
}

impl fmt::Debug for NativeProgram {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeProgram")
            .finish_non_exhaustive()
    }
}

struct PreparedBody {
    kinds: Vec<Option<ScalarType>>,
    native: Vec<bool>,
    complete: bool,
    direct: bool,
    closure_complete: bool,
    captures: Vec<ScalarType>,
    capture_preloads: Vec<(Reg, usize)>,
    entries: Vec<bool>,
}

struct ProgramFacts {
    tree_schemas: Rc<[TreeSchema]>,
    tree_schema_tags: Rc<[Vec<u8>]>,
    guarded_returns: Vec<Vec<DirectGuardedReturn>>,
    direct_bodies: Vec<bool>,
    direct_tree_read_only: Vec<bool>,
    direct_parameter_kinds: Vec<Vec<DirectParameterKind>>,
    tree_results: Vec<bool>,
}

struct CompiledFrames {
    direct_frames: Vec<usize>,
    guard_regions: Vec<Vec<Option<u32>>>,
}

struct DeclaredFunctions {
    functions: Vec<Option<FuncId>>,
    direct_functions: Vec<Option<FuncId>>,
    machine_stride: usize,
}

impl ScalarType {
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

    fn name(self) -> &'static str {
        match self {
            Self::Int => "Int",
            Self::Float => "Float",
            Self::Fixed(kind) => kind.name(),
            Self::Raw(kind) => kind.name(),
            Self::Bool => "Bool",
            Self::Unit => "Unit",
        }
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

/// Starts a fresh transition count on the calling OS thread.
pub fn reset_transitions() {
    TRANSITIONS.set(NO_TRANSITIONS);
}

fn count_transition(update: impl FnOnce(&mut NativeTransitions)) {
    let mut transitions = TRANSITIONS.get();
    update(&mut transitions);
    TRANSITIONS.set(transitions);
}

fn native_module() -> Result<JITModule, String> {
    let mut jit = JITBuilder::with_isa(native_isa()?, default_libcall_names());
    jit.symbol(STRUCT_HELPER, construct_struct as *const u8);
    jit.symbol(STRUCT_PROJECT_HELPER, construct_project_struct as *const u8);
    jit.symbol(ENUM_HELPER, construct_enum as *const u8);
    jit.symbol(AGGREGATE_PAIR_HELPER, construct_aggregate_pair as *const u8);
    jit.symbol(FIELD_HELPER, select_field_object as *const u8);
    jit.symbol(LIST_PUSH_HELPER, list_push as *const u8);
    jit.symbol(CLONE_HELPER, clone_object as *const u8);
    jit.symbol(LIST_READ_HELPER, list_read as *const u8);
    jit.symbol(LIST_WRITE_HELPER, list_write as *const u8);
    jit.symbol(LIST_NEW_HELPER, list_new as *const u8);
    jit.symbol(MAP_NEW_HELPER, map_new as *const u8);
    jit.symbol(MAP_READ_HELPER, map_read as *const u8);
    jit.symbol(MAP_WRITE_HELPER, map_write as *const u8);
    jit.symbol(IS_VARIANT_HELPER, is_variant as *const u8);
    jit.symbol(RELEASE_HELPER, release_object as *const u8);
    jit.symbol(CLOSURE_HELPER, construct_closure as *const u8);
    jit.symbol(ITER_LEN_HELPER, iter_len as *const u8);
    jit.symbol(ITER_ELEMENT_HELPER, iter_element as *const u8);
    jit.symbol(TASK_JOIN_HELPER, task_join as *const u8);
    jit.symbol(TREE_CONSTRUCT_HELPER, construct_tree_at as *const u8);
    jit.symbol(STAGE_CALL_HELPER, continuation::stage_call as *const u8);
    jit.symbol(SPAWN_HELPER, continuation::start_task as *const u8);
    Ok(JITModule::new(jit))
}

fn scalar_closure_plans(
    program: &Program,
    body_kinds: &[Vec<Option<ScalarType>>],
) -> Rc<HashMap<(u32, u32), Rc<ScalarClosurePlan>>> {
    Rc::new(
        program
            .bodies
            .iter()
            .zip(body_kinds)
            .flat_map(|(outer, kinds)| body_closure_plans(outer, kinds, program))
            .collect(),
    )
}

fn analyze_program(
    program: &Program,
    body_kinds: &[Vec<Option<ScalarType>>],
    excluded: &[bool],
) -> ProgramFacts {
    let (tree_schemas, tree_schema_tags) = collect_tree_schemas(program, body_kinds);
    let tree_schemas: Rc<[TreeSchema]> = tree_schemas.into();
    let tree_schema_tags: Rc<[Vec<u8>]> = tree_schema_tags.into();
    let guarded_returns = program
        .bodies
        .iter()
        .map(|body| direct_guarded_returns(body, program, &tree_schemas, &tree_schema_tags))
        .collect::<Vec<_>>();
    let direct_bodies = direct_body_candidates(program, excluded);
    let direct_tree_read_only = direct_tree_read_only(program, &direct_bodies);
    let DirectParameterAnalysis {
        kinds: direct_parameter_kinds,
        tree_results,
    } = direct_parameter_analysis(program, &direct_bodies, &tree_schemas);
    ProgramFacts {
        tree_schemas,
        tree_schema_tags,
        guarded_returns,
        direct_bodies,
        direct_tree_read_only,
        direct_parameter_kinds,
        tree_results,
    }
}

fn prepare_body(
    program: &Program,
    index: usize,
    body: &Body,
    kinds: Vec<Option<ScalarType>>,
    direct_bodies: &[bool],
) -> Result<(bool, Option<PreparedBody>), String> {
    let ownership = crate::vm::memory::OwnershipFlow::new(program, body);
    let mut native = vec![false; body.code.len()];
    let mut retained_linear_calls = vec![false; body.code.len()];
    ownership.walk(program, body, |pc, classes| {
        native[pc] = op_is_native(
            pc,
            body,
            &kinds,
            program,
            direct_bodies,
            direct_bodies[index],
            classes,
        );
        retained_linear_calls[pc] =
            native[pc] && call_retains_linear_cleanup(body, program, pc, classes);
    });
    let hot_loop_complete = cyclic_instructions(body)
        .iter()
        .enumerate()
        .all(|(pc, cyclic)| !cyclic || native[pc]);
    if !native.iter().any(|supported| *supported) {
        return Ok((hot_loop_complete, None));
    }
    // Includes a parameter no instruction reads, such as a dictionary an implementation ignores.
    let scalar_complete = native.iter().all(|supported| *supported)
        && kinds[..body.param_count() as usize]
            .iter()
            .all(Option::is_some)
        && body.cells.is_empty()
        && body.code.iter().copied().all(|op| {
            native_regs(op, program)
                .into_iter()
                .all(|reg| body.scalar[reg as usize])
        });
    let capture_kinds = native_capture_kinds(body);
    let capture_preloads = native_capture_preloads(body);
    let complete = scalar_complete && capture_kinds.as_ref().is_some_and(Vec::is_empty);
    let closure_complete = scalar_complete
        && capture_kinds
            .as_ref()
            .is_some_and(|captures| !captures.is_empty())
        && capture_preloads.is_some();
    let entries = body_entries(
        body,
        program,
        index,
        &native,
        &retained_linear_calls,
        capture_preloads.as_deref(),
        (
            complete || closure_complete || direct_bodies[index],
            closure_complete,
        ),
    )?;
    if !entries.iter().any(|entry| *entry) {
        return Ok((hot_loop_complete, None));
    }
    Ok((
        hot_loop_complete,
        Some(PreparedBody {
            kinds,
            native,
            complete,
            direct: direct_bodies[index],
            closure_complete,
            captures: capture_kinds.unwrap_or_default(),
            capture_preloads: capture_preloads.unwrap_or_default(),
            entries,
        }),
    ))
}

fn declare_body_functions(
    module: &mut JITModule,
    program: &Program,
    prepared: &[Option<PreparedBody>],
    facts: &ProgramFacts,
) -> Result<DeclaredFunctions, String> {
    let direct_bodies = &facts.direct_bodies;
    let direct_parameter_kinds = &facts.direct_parameter_kinds;
    let mut signature = module.make_signature();
    let pointer = module.target_config().pointer_type();
    signature.params.push(AbiParam::new(pointer));
    signature.params.push(AbiParam::new(pointer));
    signature.params.push(AbiParam::new(pointer));
    let mut functions = Vec::with_capacity(prepared.len());
    for (index, body) in prepared.iter().enumerate() {
        let function = if body.is_some() {
            Some(
                module
                    .declare_function(&format!("wizzy_body_{index}"), Linkage::Local, &signature)
                    .map_err(|error| error.to_string())?,
            )
        } else {
            None
        };
        functions.push(function);
    }
    let mut direct_functions = Vec::with_capacity(prepared.len());
    for (index, body) in prepared.iter().enumerate() {
        let function = if body.is_some() && direct_bodies[index] {
            Some(
                module
                    .declare_function(
                        &format!("wizzy_direct_{index}"),
                        Linkage::Local,
                        &direct_signature(module, &direct_parameter_kinds[index]),
                    )
                    .map_err(|error| error.to_string())?,
            )
        } else {
            None
        };
        direct_functions.push(function);
    }
    let machine_stride = program
        .bodies
        .iter()
        .zip(&direct_functions)
        .filter(|(_, function)| function.is_some())
        .map(|(body, _)| body.registers as usize * 2)
        .max()
        .unwrap_or(0);
    Ok(DeclaredFunctions {
        functions,
        direct_functions,
        machine_stride,
    })
}

fn compile_prepared_bodies(
    module: &mut JITModule,
    helpers: &NativeHelpers,
    observe: &mut dyn FnMut(BodyId, &cranelift::codegen::ir::Function),
    program: &Program,
    facts: &ProgramFacts,
    prepared: &[Option<PreparedBody>],
    declared: &DeclaredFunctions,
) -> Result<CompiledFrames, String> {
    let DeclaredFunctions {
        functions,
        direct_functions,
        machine_stride,
    } = declared;
    let machine_stride = *machine_stride;
    let mut direct_frames = vec![0; program.bodies.len()];
    let mut guard_regions = vec![Vec::new(); program.bodies.len()];
    for (index, plan) in prepared.iter().enumerate() {
        let Some(plan) = plan else {
            continue;
        };
        let mut handoffs = Vec::new();
        for direct_entry in [true, false] {
            let function = if direct_entry {
                let Some(function) = direct_functions[index] else {
                    continue;
                };
                function
            } else {
                functions[index].expect("prepared body has a function")
            };
            let compiled = compile_body(
                module,
                helpers,
                observe,
                &BodyCompile {
                    id: BodyId(index as u32),
                    function,
                    direct_functions,
                    machine_stride,
                    direct_entry,
                    handoffs: &handoffs,
                    body: &program.bodies[index],
                    program,
                    tree_schemas: &facts.tree_schemas,
                    tree_schema_tags: &facts.tree_schema_tags,
                    direct_parameter_kinds: &facts.direct_parameter_kinds,
                    tree_results: &facts.tree_results,
                    guarded_returns: &facts.guarded_returns,
                    kinds: &plan.kinds,
                    native: &plan.native,
                    entries: &plan.entries,
                    direct: plan.direct,
                    tree_read_only: facts.direct_tree_read_only[index],
                },
            )?;
            handoffs = compiled.handoffs;
            if direct_entry {
                direct_frames[index] = compiled.frame;
            } else {
                guard_regions[index] = compiled.guard_regions;
            }
        }
    }
    Ok(CompiledFrames {
        direct_frames,
        guard_regions,
    })
}

fn finished_body(
    module: &JITModule,
    prepared: PreparedBody,
    function: Option<FuncId>,
    body: &Body,
    guard_regions: Vec<Option<u32>>,
) -> CompiledBody {
    let params = if prepared.complete {
        prepared.kinds[..body.param_count() as usize]
            .iter()
            .copied()
            .collect::<Option<Vec<_>>>()
            .expect("complete native parameters have exact scalar types")
    } else {
        Vec::new()
    };
    CompiledBody {
        // SAFETY: JIT-only. `compile_body` declared and
        // emitted this finalized code with the exact
        // `NativeFn` calling convention and signature. The
        // module owns the executable allocation for the
        // program's lifetime.
        entry: unsafe {
            mem::transmute::<*const u8, NativeFn>(
                module.get_finalized_function(function.expect("compiled body has a function")),
            )
        },
        params,
        registers: body.registers,
        result: result_kind(body, &prepared.kinds),
        complete: prepared.complete,
        closure_complete: prepared.closure_complete,
        captures: prepared.captures,
        capture_preloads: prepared.capture_preloads,
        entries: prepared.entries,
        guard_regions,
    }
}

fn native_isa() -> Result<cranelift::codegen::isa::OwnedTargetIsa, String> {
    let mut flags = settings::builder();
    flags
        .set("use_colocated_libcalls", "false")
        .map_err(|error| error.to_string())?;
    flags
        .set("is_pic", "false")
        .map_err(|error| error.to_string())?;
    flags
        .set("opt_level", "speed")
        .map_err(|error| error.to_string())?;
    // A frame larger than a guard page touches each page so the platform commits or reports overflow.
    flags
        .set("enable_probestack", "true")
        .map_err(|error| error.to_string())?;
    flags
        .set("probestack_strategy", "inline")
        .map_err(|error| error.to_string())?;
    // The invariant check on emitted code, kept in release builds too.
    flags
        .set("enable_verifier", "true")
        .map_err(|error| error.to_string())?;
    cranelift::native::builder()
        .map_err(ToString::to_string)?
        .finish(settings::Flags::new(flags))
        .map_err(|error| error.to_string())
}

fn body_closure_plans<'program>(
    outer: &'program Body,
    kinds: &'program [Option<ScalarType>],
    program: &'program Program,
) -> impl Iterator<Item = ((u32, u32), Rc<ScalarClosurePlan>)> + use<'program> {
    outer
        .code
        .iter()
        .copied()
        .enumerate()
        .filter_map(|(pc, op)| match op {
            Op::Closure(_, body, captures) => {
                scalar_closure_plan(outer, kinds, pc, body, captures, program)
                    .map(|plan| ((body.0, captures), Rc::new(plan)))
            }
            _ => None,
        })
}

fn body_entries(
    body: &Body,
    program: &Program,
    index: usize,
    native: &[bool],
    retained_linear_calls: &[bool],
    capture_preloads: Option<&[(Reg, usize)]>,
    (enters_at_start, closure_complete): (bool, bool),
) -> Result<Vec<bool>, String> {
    let mut entries = native_cycle_entries(body, native);
    if let Some(preloads) = capture_preloads {
        for (entry, computation) in entries.iter_mut().zip(native_computation_entries(
            body,
            program,
            native,
            preloads.len(),
        )) {
            *entry |= computation;
        }
    }
    if enters_at_start {
        entries[0] = true;
    }
    if closure_complete {
        let prefix = capture_preloads.expect("complete closure preloads").len();
        let entry = entries.get_mut(prefix).ok_or_else(|| {
            format!("body {index} has no instruction after its native capture preloads")
        })?;
        *entry = true;
    }
    for (pc, op) in body.code.iter().enumerate() {
        let entry = match op {
            Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), _, _, 0) => {
                native.get(pc + 1).copied().unwrap_or(false) || retained_linear_calls[pc]
            }
            Op::Spawn(..) => true,
            _ => false,
        };
        if native[pc] && entry {
            entries[pc] = true;
            if let Some(resume) = entries.get_mut(pc + 1)
                && (matches!(op, Op::Spawn(..)) || native[pc + 1])
            {
                *resume = true;
            }
        }
    }
    Ok(entries)
}

/// The lowest stack pointer for a direct call; `usize::MAX` with no known low bound, which forbids them.
fn direct_stack_floor(here: usize, low: Option<usize>, reserve: usize) -> usize {
    low.map_or(usize::MAX, |low| {
        here.saturating_sub(NATIVE_STACK_BUDGET)
            .max(low.saturating_add(reserve))
    })
}

#[cfg(test)]
mod tests;
