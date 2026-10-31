use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::mem;
use std::rc::Rc;
use std::sync::Arc;

use cranelift::jit::{JITBuilder, JITModule};
use cranelift::module::{Linkage, Module, default_libcall_names};
use cranelift::prelude::{AbiParam, Configurable, settings};

use crate::execution::{
    CallDepth, CallableIdentity, ExecutionProfile, FailureSite, ResourceLimit, TaskKey,
};
use crate::numeric::{FixedInt, FloatKind, IntKind, RawFloat};
use crate::vm::Program;
use crate::vm::code::{BodyId, Callee, Op, Reg, ScalarType};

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

use aggregates::{TreeFieldPool, TreeSchema};
use compile::{BodyCompile, CompiledBody, compile_body, declare_helpers, direct_signature};
use eligibility::{
    DirectParameterAnalysis, call_retains_linear_cleanup, direct_body_candidates,
    direct_parameter_analysis, direct_tree_read_only, native_capture_kinds,
    native_capture_preloads, op_is_native, regional_kinds, result_kind, scalar_closure_plan,
};
use fusion::{collect_tree_schemas, direct_guarded_returns};
use helpers::{
    clone_object, construct_aggregate_pair, construct_closure, construct_enum,
    construct_project_struct, construct_struct, construct_tree_at, is_variant, iter_elem, iter_len,
    list_new, list_push, list_read, list_write, map_new, map_read, map_write, release_object,
    select_field_object, task_join,
};
pub(crate) use helpers::{native_value, scalar_ref};
pub(crate) use objects::{NativeObject, NativePendingHandle, NativeSlot};
use regions::{
    cyclic_instructions, function_recurses, native_computation_entries, native_cycle_entries,
};
use registers::native_regs;
pub(crate) use state::NativeState;
use tasks::ScalarClosurePlan;
pub(crate) use tasks::{NativeScalarTask, NativeTaskStatus};

type NativeFn = unsafe extern "C" fn(*mut NativeState, *mut i64, *mut NativeExit);

/// Times native execution handed control to Rust or the VM, on the calling OS
/// thread since the last reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NativeTransitions {
    /// Guest calls compiled code handed to the call trampoline.
    pub call_exits: u64,
    /// Spawns compiled code handed to the VM.
    pub spawn_exits: u64,
    /// Chunks that ended in a VM fallback.
    pub vm_fallbacks: u64,
    /// Native states started at a VM frame's region entry.
    pub region_starts: u64,
    /// Native states started for a child task's first chunk, before the
    /// child has a VM frame.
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
    #[cfg_attr(all(windows, target_env = "gnu"), allow(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static TRANSITIONS: Cell<NativeTransitions> = const { Cell::new(NO_TRANSITIONS) };
}

/// The transitions counted on the calling OS thread since the last reset.
pub fn transitions() -> NativeTransitions {
    TRANSITIONS.get()
}

/// Starts a fresh transition count on the calling OS thread.
pub fn reset_transitions() {
    TRANSITIONS.set(NativeTransitions::default());
}

fn count_transition(update: impl FnOnce(&mut NativeTransitions)) {
    let mut transitions = TRANSITIONS.get();
    update(&mut transitions);
    TRANSITIONS.set(transitions);
}

const EXIT_VALUE: i32 = std::mem::offset_of!(NativeExit, value) as i32;
const EXIT_PC: i32 = std::mem::offset_of!(NativeExit, pc) as i32;
const EXIT_TRAP: i32 = std::mem::offset_of!(NativeExit, trap) as i32;
const EXIT_FUEL: i32 = std::mem::offset_of!(NativeExit, fuel) as i32;
const EXIT_STATUS: i32 = std::mem::offset_of!(NativeExit, status) as i32;
const EXIT_KIND: i32 = std::mem::offset_of!(NativeExit, kind) as i32;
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
/// `SLOT_FIXED + IntKind as i64` for an integer domain of at most 64 bits
/// other than `Int`, and `SLOT_RAW + FloatKind as i64` for a raw float.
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
const ITER_ELEM_HELPER: &str = "wizzy_native_iter_elem";
const TASK_JOIN_HELPER: &str = "wizzy_native_task_join";
const TREE_CONSTRUCT_HELPER: &str = "wizzy_native_tree_construct";
const STAGE_CALL_HELPER: &str = "wizzy_native_stage_call";
const SPAWN_HELPER: &str = "wizzy_native_spawn";
/// Direct calls nest at most this deep in one entry into compiled code, one
/// register window each; a deeper call enters its callee through the
/// trampoline.
const NATIVE_MACHINE_DEPTH: u32 = 256;
/// The most host stack one entry into compiled code takes for direct calls,
/// a quarter of the 1 MiB thread the host-stack tests use. It caps one entry's
/// share of a large stack; the thread's own low bound, not this figure, is
/// what keeps a small stack safe.
const NATIVE_STACK_BUDGET: usize = 256 * 1024;
/// Stack kept free above the thread's low bound for the guard pages and the
/// platform's own overflow handling. On Windows the reported bound is the
/// reservation's base, below the last page, the guard page and the 20 KiB
/// stack guarantee Rust sets on every thread: 28 KiB, so 4 KiB of margin.
const NATIVE_STACK_GUARD: usize = 32 * 1024;
/// Stack kept free for the deepest runtime helper a direct frame calls between
/// two floor checks (`stage_call`, the tree and heap helpers). Measured in the
/// debug build on Windows, those helpers at the floor need more than 4 KiB and
/// at most 20 KiB (`helpers_called_at_the_stack_floor_fit_in_the_reserve`).
const NATIVE_HELPER_HEADROOM: usize = 64 * 1024;
/// The largest direct-entry frame a body may have and still be a direct body.
const NATIVE_MAX_DIRECT_FRAME: usize = 64 * 1024;
/// A frame's return address and saved frame pointer, and alignment, beyond
/// what Cranelift reports below the frame pointer.
const NATIVE_FRAME_SETUP: usize = 64;

/// The lowest stack pointer at which compiled code entered at `here` makes a
/// direct call: no more than the budget below the entry, and never within
/// `reserve` of the thread's low bound, so a callee frame and the helpers it
/// calls always fit. With no known low bound, no direct call is made.
fn direct_stack_floor(here: usize, low: Option<usize>, reserve: usize) -> usize {
    low.map_or(usize::MAX, |low| {
        here.saturating_sub(NATIVE_STACK_BUDGET)
            .max(low.saturating_add(reserve))
    })
}
const STATUS_FINISHED: u32 = 0;

/// The tags of the values a state must release. Trees come last: the arena
/// keeps their storage.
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
/// The owned tags whose storage the arena does not keep.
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

fn owned_tag(tag: i64) -> bool {
    OWNED_TAGS.contains(&tag)
}
const STATUS_YIELDED: u32 = 1;
const STATUS_INVALID_PC: u32 = 2;
const STATUS_VM_FALLBACK: u32 = 3;
const STATUS_CALL: u32 = 4;
const STATUS_SPAWN: u32 = 5;
/// A direct call's frame continues in its body's resumable entry at the exit
/// pc, where the instruction can use the state's register window.
const STATUS_HANDOFF: u32 = 6;
/// A loop region's list guard failed at the exit pc.
const STATUS_GUARD_FAILED: u32 = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

    pub(crate) fn message(self) -> &'static str {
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeTrap {
    pub body: BodyId,
    pub pc: u32,
    pub kind: NativeTrapKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NativeOutcome {
    Returned(NativeValue),
    Trapped(NativeTrap),
    ResourceLimit(ResourceLimit),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NativeValue {
    Int(i64),
    Float(f64),
    /// A fixed-width integer of at most 64 bits.
    Fixed(FixedInt),
    Raw(RawFloat),
    Bool(bool),
    Unit,
}

impl NativeValue {
    fn kind(self) -> ScalarKind {
        match self {
            NativeValue::Int(_) => ScalarKind::Int,
            NativeValue::Float(_) => ScalarKind::Float,
            NativeValue::Fixed(value) => ScalarKind::Fixed(value.kind()),
            NativeValue::Raw(value) => ScalarKind::Raw(value.kind()),
            NativeValue::Bool(_) => ScalarKind::Bool,
            NativeValue::Unit => ScalarKind::Unit,
        }
    }

    fn bits(self) -> i64 {
        match self {
            NativeValue::Int(value) => value,
            NativeValue::Float(value) => value.to_bits() as i64,
            NativeValue::Fixed(value) => value.word(),
            NativeValue::Raw(value) => value.bits() as i64,
            NativeValue::Bool(value) => i64::from(value),
            NativeValue::Unit => 0,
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
    kind: u32,
    trap_body: u32,
    target: u32,
    dst: u32,
    start: u32,
    count: u32,
}

pub(crate) enum NativeChunk {
    Returned(NativeValue),
    Trapped(NativeTrap),
    ResourceLimit(ResourceLimit),
    Yielded,
    VmFallback,
    /// A VM fallback at a guarded loop entry whose list guard failed: the VM
    /// runs that loop region for the rest of the activation.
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
    /// The register windows of direct calls during one entry into compiled
    /// code, `machine_stride` slots for each level of nesting, allocated at the
    /// first entry.
    machine_windows: RefCell<Vec<i64>>,
    machine_stride: usize,
    /// The stack a direct call needs free above the thread's low bound: the
    /// guard, the helper headroom and the largest direct frame emitted.
    stack_reserve: usize,
    /// A finished closure task's state for each body, kept for the body's next
    /// task once nothing it held can outlive it.
    closure_states: RefCell<Vec<Option<NativeState>>>,
    program_identity: Arc<()>,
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
    // A frame larger than a guard page touches each page in order, so the
    // platform commits stack, or reports overflow, before it is used.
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
        .map_err(|error| error.to_string())?
        .finish(settings::Flags::new(flags))
        .map_err(|error| error.to_string())
}

impl NativeProgram {
    pub fn compile(program: &Program) -> Result<Self, String> {
        Self::compile_observed(program, &mut |_, _| {})
    }

    /// Compiles `program`, showing `observe` each body's generated function
    /// before Cranelift optimizes it. A body whose direct entry needs a frame
    /// larger than `NATIVE_MAX_DIRECT_FRAME` stops being a direct body, and the
    /// program compiles again without it (`compile_bounded`).
    fn compile_observed(
        program: &Program,
        observe: &mut dyn FnMut(BodyId, &cranelift::codegen::ir::Function),
    ) -> Result<Self, String> {
        Self::compile_bounded(program, observe, NATIVE_MAX_DIRECT_FRAME)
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

    /// The compiled program, or the bodies whose direct-entry frames are too
    /// large to be direct.
    fn compile_excluding(
        program: &Program,
        observe: &mut dyn FnMut(BodyId, &cranelift::codegen::ir::Function),
        excluded: &[bool],
        max_direct_frame: usize,
    ) -> Result<Result<Self, Vec<usize>>, String> {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("native.prepare");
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
        jit.symbol(ITER_ELEM_HELPER, iter_elem as *const u8);
        jit.symbol(TASK_JOIN_HELPER, task_join as *const u8);
        jit.symbol(TREE_CONSTRUCT_HELPER, construct_tree_at as *const u8);
        jit.symbol(STAGE_CALL_HELPER, continuation::stage_call as *const u8);
        jit.symbol(SPAWN_HELPER, continuation::start_task as *const u8);
        let mut module = JITModule::new(jit);
        let helpers = declare_helpers(&mut module)?;
        let body_kinds: Vec<_> = program
            .bodies
            .iter()
            .map(|body| regional_kinds(body, program))
            .collect();
        let closure_plans = Rc::new(
            program
                .bodies
                .iter()
                .zip(&body_kinds)
                .flat_map(|(outer, kinds)| {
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
                })
                .collect(),
        );
        let (tree_schemas, tree_schema_tags) = collect_tree_schemas(program, &body_kinds);
        let tree_schemas: Rc<[TreeSchema]> = tree_schemas.into();
        let tree_schema_tags: Rc<[Vec<u8>]> = tree_schema_tags.into();
        let guarded_returns = program
            .bodies
            .iter()
            .map(|body| direct_guarded_returns(body, program, &tree_schemas, &tree_schema_tags))
            .collect::<Vec<_>>();
        let mut prepared = Vec::with_capacity(program.bodies.len());
        let mut hot_loop_complete = Vec::with_capacity(program.bodies.len());
        let direct_bodies = direct_body_candidates(program, excluded);
        let direct_tree_read_only = direct_tree_read_only(program, &direct_bodies);
        let DirectParameterAnalysis {
            kinds: direct_parameter_kinds,
            tree_results,
        } = direct_parameter_analysis(program, &direct_bodies, &tree_schemas);

        for (index, body) in program.bodies.iter().enumerate() {
            let kinds = body_kinds[index].clone();
            let ownership = crate::vm::memory::OwnershipFlow::new(program, body);
            let mut native = vec![false; body.code.len()];
            let mut retained_linear_calls = vec![false; body.code.len()];
            ownership.walk(program, body, |pc, classes| {
                native[pc] = op_is_native(
                    pc,
                    body,
                    &kinds,
                    program,
                    &direct_bodies,
                    direct_bodies[index],
                    classes,
                );
                retained_linear_calls[pc] =
                    native[pc] && call_retains_linear_cleanup(body, program, pc, classes);
            });
            hot_loop_complete.push(
                cyclic_instructions(body)
                    .iter()
                    .enumerate()
                    .all(|(pc, cyclic)| !cyclic || native[pc]),
            );
            if !native.iter().any(|supported| *supported) {
                prepared.push(None);
                continue;
            }
            // A complete body is entered with every parameter as a scalar,
            // including one no instruction reads, such as a dictionary a
            // receiverless requirement's implementation ignores.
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
            let complete = scalar_complete
                && capture_kinds
                    .as_ref()
                    .is_some_and(|captures| captures.is_empty());
            let closure_complete = scalar_complete
                && capture_kinds
                    .as_ref()
                    .is_some_and(|captures| !captures.is_empty())
                && capture_preloads.is_some();
            let mut entries = native_cycle_entries(body, &native);
            if let Some(preloads) = &capture_preloads {
                for (entry, computation) in entries.iter_mut().zip(native_computation_entries(
                    body,
                    program,
                    &native,
                    preloads.len(),
                )) {
                    *entry |= computation;
                }
            }
            if complete || closure_complete || direct_bodies[index] {
                entries[0] = true;
            }
            if closure_complete {
                let prefix = capture_preloads
                    .as_ref()
                    .expect("complete closure preloads")
                    .len();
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
            if !entries.iter().any(|entry| *entry) {
                prepared.push(None);
                continue;
            }
            prepared.push(Some((
                kinds,
                native,
                complete,
                direct_bodies[index],
                closure_complete,
                capture_kinds.unwrap_or_default(),
                capture_preloads.unwrap_or_default(),
                entries,
            )));
        }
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
                        .declare_function(
                            &format!("wizzy_body_{index}"),
                            Linkage::Local,
                            &signature,
                        )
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
                            &direct_signature(&module, &direct_parameter_kinds[index]),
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
        let mut direct_frames = vec![0; program.bodies.len()];
        let mut guard_regions = vec![Vec::new(); program.bodies.len()];
        for (index, plan) in prepared.iter().enumerate() {
            let Some((kinds, native, _, direct, _, _, _, entries)) = plan else {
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
                    &mut module,
                    &helpers,
                    observe,
                    BodyCompile {
                        id: BodyId(index as u32),
                        function,
                        direct_functions: &direct_functions,
                        machine_stride,
                        direct_entry,
                        handoffs: &handoffs,
                        body: &program.bodies[index],
                        program,
                        tree_schemas: &tree_schemas,
                        tree_schema_tags: &tree_schema_tags,
                        direct_parameter_kinds: &direct_parameter_kinds,
                        tree_results: &tree_results,
                        guarded_returns: &guarded_returns,
                        kinds,
                        native,
                        entries,
                        direct: *direct,
                        tree_read_only: direct_tree_read_only[index],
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
            .zip(functions)
            .zip(&program.bodies)
            .zip(guard_regions)
            .map(|(((compiled, function), body), guard_regions)| {
                compiled.map(
                    |(
                        kinds,
                        _,
                        complete,
                        _direct_complete,
                        closure_complete,
                        captures,
                        capture_preloads,
                        entries,
                    )| {
                        let params = if complete {
                            kinds[..body.param_count() as usize]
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
                                    module.get_finalized_function(
                                        function.expect("compiled body has a function"),
                                    ),
                                )
                            },
                            params,
                            registers: body.registers,
                            result: result_kind(body, &kinds),
                            complete,
                            closure_complete,
                            captures,
                            capture_preloads,
                            entries,
                            guard_regions,
                        }
                    },
                )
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
            direct_bodies,
            closure_plans,
            tree_schemas,
            tree_schema_tags,
            tree_field_pool: Rc::new(RefCell::new(TreeFieldPool::default())),
            machine_windows: RefCell::new(Vec::new()),
            machine_stride,
            stack_reserve,
            closure_states: RefCell::new(program.bodies.iter().map(|_| None).collect()),
            program_identity: Arc::clone(&program.identity),
        }))
    }

    pub(crate) fn belongs_to(&self, program: &Program) -> bool {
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

    pub(crate) fn supports_closure(&self, body: BodyId, captures: &[NativeValue]) -> bool {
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

    pub(crate) fn start_closure_state(&self, body: BodyId) -> Result<NativeState, String> {
        let compiled = self.compiled(body)?;
        if !compiled.closure_complete && !compiled.complete {
            return Err(format!("body {} has no native closure lowering", body.0));
        }
        Ok(NativeState::new(
            body,
            compiled.registers,
            self.closure_plans.clone(),
            self.tree_schemas.clone(),
            self.tree_schema_tags.clone(),
            &self.tree_field_pool,
        ))
    }

    pub(crate) fn start_closure(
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

    /// Keeps a closure task's finished state for its body's next task when it
    /// holds nothing that can outlive the task: no call, no object, no started
    /// task, and a tree arena that no aggregate shares and that holds no buffer.
    pub(crate) fn keep_closure_state(&self, state: NativeState) {
        let arena_idle = Rc::strong_count(&state.tree_storage) == 1
            && state.tree_storage.borrow().fields.capacity() == 0;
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

    /// The loop region `pc` lies in, when that region runs list guards.
    pub(crate) fn guarded_region(&self, body: BodyId, pc: usize) -> Option<u32> {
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

    pub(crate) fn start(&self, body: BodyId, args: &[NativeValue]) -> Result<NativeState, String> {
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
            self.closure_plans.clone(),
            self.tree_schemas.clone(),
            self.tree_schema_tags.clone(),
            &self.tree_field_pool,
        );
        for (reg, value) in args.iter().copied().enumerate() {
            state.write(reg as Reg, value);
        }
        Ok(state)
    }

    pub(crate) fn start_region(&self, body: BodyId) -> Result<NativeState, String> {
        let compiled = self.compiled(body)?;
        count_transition(|count| count.region_starts += 1);
        Ok(NativeState::new(
            body,
            compiled.registers,
            self.closure_plans.clone(),
            self.tree_schemas.clone(),
            self.tree_schema_tags.clone(),
            &self.tree_field_pool,
        ))
    }

    fn compiled(&self, body: BodyId) -> Result<&CompiledBody, String> {
        self.bodies
            .get(body.0 as usize)
            .and_then(Option::as_ref)
            .ok_or_else(|| format!("body {} has no native lowering", body.0))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScalarKind {
    Int,
    Float,
    Fixed(IntKind),
    Raw(FloatKind),
    Bool,
    Unit,
}

impl From<ScalarType> for ScalarKind {
    fn from(value: ScalarType) -> Self {
        match value {
            ScalarType::Int => ScalarKind::Int,
            ScalarType::Float => ScalarKind::Float,
            ScalarType::Fixed(kind) => ScalarKind::Fixed(kind),
            ScalarType::Raw(kind) => ScalarKind::Raw(kind),
            ScalarType::Bool => ScalarKind::Bool,
            ScalarType::Unit => ScalarKind::Unit,
        }
    }
}

impl ScalarKind {
    fn tag(self) -> i64 {
        match self {
            ScalarKind::Int => SLOT_INT,
            ScalarKind::Float => SLOT_FLOAT,
            ScalarKind::Fixed(kind) => SLOT_FIXED + kind as i64,
            ScalarKind::Raw(kind) => SLOT_RAW + kind as i64,
            ScalarKind::Bool => SLOT_BOOL,
            ScalarKind::Unit => SLOT_UNIT,
        }
    }

    fn from_tag(tag: i64) -> Option<Self> {
        Some(match tag {
            SLOT_INT => ScalarKind::Int,
            SLOT_FLOAT => ScalarKind::Float,
            SLOT_BOOL => ScalarKind::Bool,
            SLOT_UNIT => ScalarKind::Unit,
            _ => {
                if let Some(kind) = IntKind::ALL.into_iter().find(|kind| {
                    kind.bits() <= 64 && *kind != IntKind::I64 && tag == SLOT_FIXED + *kind as i64
                }) {
                    ScalarKind::Fixed(kind)
                } else if tag == SLOT_RAW {
                    ScalarKind::Raw(FloatKind::F32)
                } else if tag == SLOT_RAW + 1 {
                    ScalarKind::Raw(FloatKind::F64)
                } else {
                    return None;
                }
            }
        })
    }

    fn name(self) -> &'static str {
        match self {
            ScalarKind::Int => "Int",
            ScalarKind::Float => "Float",
            ScalarKind::Fixed(kind) => kind.name(),
            ScalarKind::Raw(kind) => kind.name(),
            ScalarKind::Bool => "Bool",
            ScalarKind::Unit => "Unit",
        }
    }

    fn decode(self, value: i64) -> NativeValue {
        match self {
            ScalarKind::Int => NativeValue::Int(value),
            ScalarKind::Float => NativeValue::Float(f64::from_bits(value as u64)),
            ScalarKind::Fixed(kind) => NativeValue::Fixed(FixedInt::from_word(kind, value)),
            ScalarKind::Raw(kind) => NativeValue::Raw(RawFloat::from_bits(kind, value as u64)),
            ScalarKind::Bool => NativeValue::Bool(value != 0),
            ScalarKind::Unit => NativeValue::Unit,
        }
    }
}

#[cfg(test)]
mod tests;
