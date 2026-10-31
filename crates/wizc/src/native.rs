use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::mem;
use std::rc::Rc;
use std::sync::Arc;

use cranelift::codegen::ir::{FuncRef, MemFlagsData, UserFuncName};
use cranelift::frontend::{Switch, Variable};
use cranelift::jit::{JITBuilder, JITModule};
use cranelift::module::{DataDescription, Linkage, Module, default_libcall_names};
use cranelift::prelude::*;

use crate::check::types::{EnumId, StructId};
use crate::check::world::Builtin;
use crate::execution::{
    CallDepth, CallableIdentity, ExecutionProfile, FailureSite, ResourceLimit, TaskKey,
};
use crate::numeric::{FixedInt, FloatKind, IntKind, NumKind, NumOp, RawFloat};
use crate::vm::Program;
use crate::vm::code::{
    Body, BodyId, Callee, CaptureSrc, Mode as OperandMode, Op, Operand, Place, Proj, Reg, Root,
    ScalarType,
};

mod aggregates;
mod calls;
mod continuation;
mod dataflow;
mod helpers;
#[cfg(debug_assertions)]
mod invariants;
#[cfg(test)]
mod list_guard_tests;
mod objects;
mod preparation;
mod sign;
mod stack;
mod state;
mod tasks;

pub(crate) use aggregates::TreeAggregate;
use aggregates::{PackedKind, PackedNode, TreeFieldPool, TreeSchema};
use calls::{NativeCall, emit_call, emit_owns_heap_value, emit_tag_in};
use dataflow::{
    entry_reaches_without_write, forward, kills, op_successors, reaching_writes,
    unique_reaching_assignment,
};
use helpers::{
    clone_object, construct_aggregate_pair, construct_closure, construct_enum,
    construct_project_struct, construct_struct, construct_tree_at, construction_tags, is_variant,
    iter_elem, iter_len, list_new, list_push, list_read, list_write, map_new, map_read, map_write,
    release_object, select_field_object, task_join,
};
pub(crate) use helpers::{native_value, scalar_ref};
pub(crate) use objects::{NativeObject, NativePendingHandle, NativeSlot};
use preparation::{borrowed_list_origin, register_kinds, scalar_kind_at};
use sign::{RangeGuards, SignFacts};
pub(crate) use state::NativeState;
use state::{
    IMMUTABLE_MEMORY, STATE_TREE_VIEW, TREE_ENABLED, TREE_FIELD_CAPACITY, TREE_FIELD_LEN,
    TREE_FIELDS, TREE_SCHEMA_ID, TREE_SCHEMA_NESTED, TREE_SCHEMA_SCALAR_FIELDS, TREE_SCHEMA_TAG,
    TREE_SCHEMA_VARIANT, TREE_SCHEMAS, VIEW_CAPACITY, VIEW_DATA, VIEW_DIRTY, VIEW_LEN, VIEW_ROOT,
};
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

struct CompiledBody {
    entry: NativeFn,
    params: Vec<ScalarKind>,
    registers: u32,
    result: Option<ScalarKind>,
    complete: bool,
    closure_complete: bool,
    captures: Vec<ScalarKind>,
    capture_preloads: Vec<(Reg, usize)>,
    entries: Vec<bool>,
    /// The loop region of each instruction whose region carries list guards.
    guard_regions: Vec<Option<u32>>,
}

struct NativeHelpers {
    construct_struct: cranelift::module::FuncId,
    construct_project: cranelift::module::FuncId,
    construct_enum: cranelift::module::FuncId,
    construct_pair: cranelift::module::FuncId,
    field: cranelift::module::FuncId,
    list_push: cranelift::module::FuncId,
    clone_object: cranelift::module::FuncId,
    list_read: cranelift::module::FuncId,
    list_write: cranelift::module::FuncId,
    list_new: cranelift::module::FuncId,
    map_new: cranelift::module::FuncId,
    map_read: cranelift::module::FuncId,
    map_write: cranelift::module::FuncId,
    is_variant: cranelift::module::FuncId,
    release: cranelift::module::FuncId,
    closure: cranelift::module::FuncId,
    iter_len: cranelift::module::FuncId,
    iter_elem: cranelift::module::FuncId,
    task_join: cranelift::module::FuncId,
    tree_construct: cranelift::module::FuncId,
    stage_call: cranelift::module::FuncId,
    spawn: cranelift::module::FuncId,
}

#[derive(Clone, Copy)]
struct NativeHelperRefs {
    construct_struct: FuncRef,
    construct_project: FuncRef,
    construct_enum: FuncRef,
    construct_pair: FuncRef,
    field: FuncRef,
    list_push: FuncRef,
    clone_object: FuncRef,
    list_read: FuncRef,
    list_write: FuncRef,
    list_new: FuncRef,
    map_new: FuncRef,
    map_read: FuncRef,
    map_write: FuncRef,
    is_variant: FuncRef,
    release: FuncRef,
    closure: FuncRef,
    iter_len: FuncRef,
    iter_elem: FuncRef,
    task_join: FuncRef,
    tree_construct: FuncRef,
    stage_call: FuncRef,
    spawn: FuncRef,
}

#[derive(Clone, Copy)]
struct EmitContext<'a> {
    state: Value,
    regs: &'a NativeRegisters,
    exit: Value,
    tree_fields: Option<Value>,
    helpers: NativeHelperRefs,
    body: &'a Body,
    guarded_lists: &'a [Option<Reg>],
    guarded_borrows: &'a [bool],
    /// Registers that can hold the same compact object as another register: a
    /// parameter, a borrow, or the local a borrow names.
    aliasable: &'a [bool],
    sign: &'a SignFacts,
    guards: &'a RangeGuards,
    program: &'a Program,
    field_paths: &'a HashMap<u32, (cranelift::codegen::ir::GlobalValue, u32)>,
    tree_schemas: &'a [TreeSchema],
    tree_schema_tags: &'a [Vec<u8>],
    direct_parameter_kinds: &'a [Vec<DirectParameterKind>],
    tree_results: &'a [bool],
    guarded_returns: &'a [Vec<DirectGuardedReturn>],
    kinds: &'a [Option<ScalarKind>],
    spill_at: &'a [Vec<bool>],
    fused_structs: &'a [Option<FusedStruct>],
    fused_pairs: &'a [Option<FusedAggregatePair>],
    fused_tree_wrappers: &'a [Option<FusedTreeWrapper>],
    fused_list_reads: &'a [bool],
    /// Each direct body's direct call entry.
    direct_functions: &'a [Option<FuncRef>],
    /// In a direct call entry, the calls it may still admit inline.
    allowance: Option<Value>,
    machine_stride: usize,
    entries: &'a [bool],
    direct: bool,
}

#[derive(Clone, Copy)]
struct FusedStruct {
    project: Reg,
    construct: Reg,
    local: Reg,
    start: Reg,
    count: u32,
    id: StructId,
    field: u32,
    /// A scalar copy between the store and the load, emitted after the fused operation.
    shuffle: Option<usize>,
    /// The instruction after the projection it absorbs.
    next: usize,
}

#[derive(Clone, Copy)]
struct FusedAggregatePair {
    first_dst: Reg,
    intermediate: Reg,
    final_dst: Reg,
    source: Reg,
    first: PackedKind,
    second: PackedKind,
}

#[derive(Clone, Copy)]
struct FusedTreeWrapper {
    inner_dst: Reg,
    intermediate: Reg,
    final_dst: Reg,
    start: Reg,
    count: u32,
    schema: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum DirectPredicate {
    ScalarEq {
        param: u32,
        value: NativeValue,
    },
    Variant {
        param: u32,
        id: EnumId,
        variant: u32,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum DirectConstant {
    Scalar(NativeValue),
    EmptyTree(u32),
}

#[derive(Clone, PartialEq)]
struct DirectGuardedReturn {
    conditions: Vec<DirectCondition>,
    path_conditions: Vec<DirectCondition>,
    result: DirectConstant,
}

#[derive(Clone, Copy, PartialEq)]
struct DirectCondition {
    branch: usize,
    predicate: DirectPredicate,
    expected: bool,
}

#[derive(Clone, Copy)]
enum DirectAbstract {
    Unknown,
    Param(u32),
    Scalar(NativeValue),
    EmptyTree(u32),
    Predicate(DirectPredicate),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirectParameterKind {
    Scalar(ScalarKind),
    Tree,
    Tagged,
}

struct NativeRegisters {
    base: Value,
    values: Vec<Variable>,
    tags: Vec<Variable>,
    fuel: Variable,
    body_id: BodyId,
    /// The registers an exit at each instruction publishes: every live register
    /// and every register that may own a value.
    published: Vec<Vec<bool>>,
    unwind: Vec<Vec<bool>>,
    /// Whether this is a direct call's entry, which returns its result in
    /// machine registers and marks every other exit with an opaque tag.
    direct_entry: bool,
    handoffs: RefCell<Vec<usize>>,
}

struct NativeRegisterInit<'a> {
    base: Value,
    exit: Value,
    body_id: BodyId,
    count: u32,
    published: Vec<Vec<bool>>,
    unwind: Vec<Vec<bool>>,
    direct_entry: Option<DirectEntry<'a>>,
}

/// What a direct call passes its callee: the remaining fuel and each
/// parameter's value, with its tag unless the parameter's kind fixes it.
struct DirectEntry<'a> {
    fuel: Value,
    arguments: &'a [Value],
    kinds: &'a [DirectParameterKind],
}

impl NativeRegisters {
    fn new(builder: &mut FunctionBuilder<'_>, init: NativeRegisterInit<'_>) -> Self {
        let NativeRegisterInit {
            base,
            exit,
            body_id,
            count,
            published,
            unwind,
            direct_entry,
        } = init;
        let mut values = Vec::with_capacity(count as usize);
        let mut tags = Vec::with_capacity(count as usize);
        let mut arguments = direct_entry
            .as_ref()
            .map(|entry| entry.arguments.iter().copied());
        for reg in 0..count {
            let value_var = builder.declare_var(types::I64);
            let tag_var = builder.declare_var(types::I64);
            let (value, tag) = match (&direct_entry, &mut arguments) {
                (Some(entry), Some(arguments)) => match entry.kinds.get(reg as usize) {
                    Some(kind) => {
                        let value = arguments.next().expect("a direct argument per parameter");
                        let tag = match kind {
                            DirectParameterKind::Scalar(kind) => {
                                builder.ins().iconst(types::I64, kind.tag())
                            }
                            DirectParameterKind::Tree => {
                                builder.ins().iconst(types::I64, SLOT_TREE_OBJECT)
                            }
                            DirectParameterKind::Tagged => {
                                arguments.next().expect("a tagged direct argument")
                            }
                        };
                        (value, tag)
                    }
                    None => (
                        builder.ins().iconst(types::I64, 0),
                        builder.ins().iconst(types::I64, SLOT_UNINIT),
                    ),
                },
                _ => (
                    builder.ins().load(
                        types::I64,
                        MemFlagsData::trusted(),
                        base,
                        register_offset(reg),
                    ),
                    builder.ins().load(
                        types::I64,
                        MemFlagsData::trusted(),
                        base,
                        initialized_offset(reg),
                    ),
                ),
            };
            builder.def_var(value_var, value);
            builder.def_var(tag_var, tag);
            values.push(value_var);
            tags.push(tag_var);
        }
        let fuel = builder.declare_var(types::I32);
        let initial_fuel = match &direct_entry {
            Some(entry) => entry.fuel,
            None => builder
                .ins()
                .load(types::I32, MemFlagsData::trusted(), exit, EXIT_FUEL),
        };
        builder.def_var(fuel, initial_fuel);
        Self {
            base,
            values,
            tags,
            fuel,
            body_id,
            published,
            unwind,
            direct_entry: direct_entry.is_some(),
            handoffs: RefCell::new(Vec::new()),
        }
    }

    /// Hands a direct call's frame to its body's resumable entry at `pc`.
    fn handoff_if(
        &self,
        builder: &mut FunctionBuilder<'_>,
        condition: Value,
        exit: Value,
        pc: usize,
    ) {
        debug_assert!(self.direct_entry);
        let handoff = builder.create_block();
        let continued = builder.create_block();
        builder.set_cold_block(handoff);
        builder.ins().brif(condition, handoff, &[], continued, &[]);
        builder.switch_to_block(handoff);
        self.spill_published(builder, pc);
        self.spill_fuel(builder, exit);
        let pc_value = builder.ins().iconst(types::I32, pc as i64);
        store_exit(builder, exit, EXIT_PC, pc_value);
        let status = builder.ins().iconst(types::I32, STATUS_HANDOFF as i64);
        store_exit(builder, exit, EXIT_STATUS, status);
        self.return_control(builder);
        builder.switch_to_block(continued);
        let mut handoffs = self.handoffs.borrow_mut();
        if !handoffs.contains(&pc) {
            handoffs.push(pc);
        }
    }

    fn value(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) -> Value {
        builder.use_var(self.values[reg as usize])
    }

    fn tag(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) -> Value {
        builder.use_var(self.tags[reg as usize])
    }

    fn set(&self, builder: &mut FunctionBuilder<'_>, reg: Reg, value: Value, tag: Value) {
        builder.def_var(self.values[reg as usize], value);
        builder.def_var(self.tags[reg as usize], tag);
    }

    fn clear(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) {
        let tag = builder.ins().iconst(types::I64, SLOT_UNINIT);
        builder.def_var(self.tags[reg as usize], tag);
    }

    fn spill(&self, builder: &mut FunctionBuilder<'_>, selected: impl IntoIterator<Item = Reg>) {
        let mut seen = vec![false; self.values.len()];
        for reg in selected {
            if std::mem::replace(&mut seen[reg as usize], true) {
                continue;
            }
            let value = self.value(builder, reg);
            let tag = self.tag(builder, reg);
            builder.ins().store(
                MemFlagsData::trusted(),
                value,
                self.base,
                register_offset(reg),
            );
            builder.ins().store(
                MemFlagsData::trusted(),
                tag,
                self.base,
                initialized_offset(reg),
            );
        }
    }

    fn spill_published(&self, builder: &mut FunctionBuilder<'_>, pc: usize) {
        self.spill_live(builder, &self.published[pc]);
    }

    fn spill_live(&self, builder: &mut FunctionBuilder<'_>, live: &[bool]) {
        debug_assert_eq!(live.len(), self.values.len());
        for (reg, live) in live.iter().copied().enumerate() {
            if live {
                self.spill(builder, [reg as Reg]);
            } else {
                let tag = builder.ins().iconst(types::I64, SLOT_UNINIT);
                builder.ins().store(
                    MemFlagsData::trusted(),
                    tag,
                    self.base,
                    initialized_offset(reg as Reg),
                );
            }
        }
    }

    fn spill_return(&self, builder: &mut FunctionBuilder<'_>, live: &[bool], params: u32) {
        let mut retained = live.to_vec();
        retained[..params as usize].fill(true);
        self.spill_live(builder, &retained);
    }

    fn return_control(&self, builder: &mut FunctionBuilder<'_>) {
        if self.direct_entry {
            let value = builder.ins().iconst(types::I64, 0);
            let opaque = builder.ins().iconst(types::I64, SLOT_OPAQUE);
            builder.ins().return_(&[value, opaque]);
        } else {
            builder.ins().return_(&[]);
        }
    }

    /// Returns a direct call's result with its tag, and the fuel left above it.
    fn return_value(&self, builder: &mut FunctionBuilder<'_>, value: Value, tag: Value) {
        debug_assert!(self.direct_entry);
        let fuel = self.fuel(builder);
        let fuel = builder.ins().uextend(types::I64, fuel);
        let fuel = builder.ins().ishl_imm_u(fuel, 32);
        let metadata = builder.ins().bor(tag, fuel);
        builder.ins().return_(&[value, metadata]);
    }

    fn store_trap_body(&self, builder: &mut FunctionBuilder<'_>, exit: Value) {
        let body = builder.ins().iconst(types::I32, self.body_id.0 as i64);
        store_exit(builder, exit, EXIT_TRAP_BODY, body);
    }

    fn reload(&self, builder: &mut FunctionBuilder<'_>, selected: impl IntoIterator<Item = Reg>) {
        let mut seen = vec![false; self.values.len()];
        for reg in selected {
            if std::mem::replace(&mut seen[reg as usize], true) {
                continue;
            }
            let value = builder.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                self.base,
                register_offset(reg),
            );
            let tag = builder.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                self.base,
                initialized_offset(reg),
            );
            builder.def_var(self.values[reg as usize], value);
            builder.def_var(self.tags[reg as usize], tag);
        }
    }

    fn fuel(&self, builder: &mut FunctionBuilder<'_>) -> Value {
        builder.use_var(self.fuel)
    }

    fn set_fuel(&self, builder: &mut FunctionBuilder<'_>, value: Value) {
        builder.def_var(self.fuel, value);
    }

    fn spill_fuel(&self, builder: &mut FunctionBuilder<'_>, exit: Value) {
        let fuel = self.fuel(builder);
        store_exit(builder, exit, EXIT_FUEL, fuel);
    }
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

fn result_kind(body: &Body, kinds: &[Option<ScalarKind>]) -> Option<ScalarKind> {
    let mut result = None;
    for op in &body.code {
        let Op::Return(reg) = *op else {
            continue;
        };
        let kind = kinds[reg as usize]?;
        match result {
            Some(existing) if existing != kind => return None,
            _ => result = Some(kind),
        }
    }
    result
}

fn regional_kinds(body: &Body, program: &Program) -> Vec<Option<ScalarKind>> {
    let mut kinds = register_kinds(body, program);
    for op in &body.code {
        let dst = match *op {
            Op::VariantRef(dst, _, _)
            | Op::Call(
                dst,
                Callee::Fn(_) | Callee::Dictionary(_) | Callee::Struct(_) | Callee::Variant(_, _),
                _,
                _,
                _,
            ) => dst,
            _ => continue,
        };
        kinds[dst as usize] = None;
    }
    kinds
}

fn native_capture_kinds(body: &Body) -> Option<Vec<ScalarKind>> {
    let count = body
        .code
        .iter()
        .filter_map(|op| match *op {
            Op::Load(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Capture(index),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
            ) => Some(index as usize + 1),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    let mut captures = vec![None; count];
    for op in &body.code {
        let Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Capture(index),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) = *op
        else {
            continue;
        };
        let kind = body.scalar_types[dst as usize]?.into();
        match captures[index as usize] {
            Some(existing) if existing != kind => return None,
            _ => captures[index as usize] = Some(kind),
        }
    }
    captures.into_iter().collect()
}

fn native_capture_preloads(body: &Body) -> Option<Vec<(Reg, usize)>> {
    let mut loads = Vec::new();
    let mut prefix = true;
    for op in &body.code {
        match *op {
            Op::Load(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Capture(index),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
            ) if prefix => loads.push((dst, index as usize)),
            Op::Load(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Capture(_),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
            ) => return None,
            _ => prefix = false,
        }
    }
    Some(loads)
}

fn scalar_closure_plan(
    outer: &Body,
    kinds: &[Option<ScalarKind>],
    pc: usize,
    body: BodyId,
    captures: u32,
    program: &Program,
) -> Option<ScalarClosurePlan> {
    let sources = program.captures.get(captures as usize)?;
    let captures = sources
        .iter()
        .map(|source| match *source {
            CaptureSrc::Snapshot(Operand {
                place:
                    Place {
                        root: Root::Local(reg),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            }) => Some((reg, false)),
            CaptureSrc::Snapshot(Operand {
                place:
                    Place {
                        root: Root::Local(reg),
                        path: 0,
                    },
                mode: OperandMode::Move,
            }) => Some((reg, true)),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let captures = captures
        .into_iter()
        .map(|(reg, moved)| {
            (!outer.cells.contains(&reg))
                .then(|| scalar_kind_at(outer, program, kinds, pc, reg))
                .flatten()
                .map(|kind| (reg, moved, kind))
        })
        .collect::<Option<Vec<_>>>()?;
    let (module, site) = program.body(body).site?;
    Some(ScalarClosurePlan {
        body,
        module,
        site,
        copy: program.copy_of.contains_key(&body),
        captures,
        result_scalar: program.body(body).result_scalar,
    })
}

/// Bodies with direct calls and operations, except terminal panic tails that
/// hand their complete frames back to the VM; oversized frames are excluded.
fn direct_body_candidates(program: &Program, excluded: &[bool]) -> Vec<bool> {
    fn terminal_tail(body: &Body, pc: usize) -> bool {
        let mut message = match body.code[pc] {
            Op::Panic(_) | Op::Unreachable => return true,
            Op::Str(dst, _) => dst,
            _ => return false,
        };
        for next in pc + 1..body.code.len() {
            if !fallthrough_only(body, next) {
                return false;
            }
            match body.code[next] {
                Op::Panic(src) => return src == message,
                Op::Assign(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Move,
                    },
                ) if src == message => message = dst,
                _ => return false,
            }
        }
        false
    }
    fn shape(op: Op, body: &Body, program: &Program) -> bool {
        let local = |reg: Reg| !body.cells.contains(&reg);
        match op {
            Op::Number(_, index) => native_number(program, index).is_some(),
            Op::Numeric(.., numeric) | Op::NumericUnary(.., numeric) => native_numeric(numeric),
            Op::Int(..)
            | Op::Float(..)
            | Op::Bool(..)
            | Op::Unit(..)
            | Op::Assign(
                _,
                Operand {
                    mode: OperandMode::Copy | OperandMode::Move,
                    ..
                },
            )
            | Op::Release(..)
            | Op::AddInt(..)
            | Op::SubInt(..)
            | Op::MulInt(..)
            | Op::DivInt(..)
            | Op::RemInt(..)
            | Op::AddIntImm(..)
            | Op::SubIntImm(..)
            | Op::MulIntImm(..)
            | Op::DivIntImm(..)
            | Op::RemIntImm(..)
            | Op::NegInt(..)
            | Op::AddFloat(..)
            | Op::SubFloat(..)
            | Op::MulFloat(..)
            | Op::DivFloat(..)
            | Op::NegFloat(..)
            | Op::Not(..)
            | Op::Jump(..)
            | Op::JumpIfFalse(..)
            | Op::JumpIfTrue(..)
            | Op::JumpIfIntGe(..)
            | Op::IncrementInt(..)
            | Op::Eq(..)
            | Op::Ne(..)
            | Op::Lt(..)
            | Op::Le(..)
            | Op::Gt(..)
            | Op::Ge(..) => true,
            Op::Load(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Borrow,
                },
            ) => local(src) && body.scalar[src as usize] && body.scalar[dst as usize],
            Op::Load(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => local(src),
            Op::Load(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path,
                        },
                    mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
                },
            ) => local(dst) && local(src) && selected_field(program, path).is_some() && dst != src,
            Op::Store(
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
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => local(dst),
            Op::VariantRef(dst, id, variant) => {
                local(dst) && program.enum_variant_arity(id, variant) == Some(0)
            }
            Op::Call(dst, Callee::Struct(_) | Callee::Variant(_, _), start, count, 0) => {
                local(dst)
                    && start
                        .checked_add(count)
                        .is_some_and(|end| (start..end).all(local))
            }
            Op::Call(dst, Callee::Fn(_) | Callee::Dictionary(_), start, count, 0) => {
                local(dst)
                    && start
                        .checked_add(count)
                        .is_some_and(|end| (start..end).all(local))
            }
            Op::IsVariant(dst, src, _, _) => local(dst) && local(src),
            Op::Return(reg) => local(reg),
            _ => false,
        }
    }

    let mut direct: Vec<_> = program
        .bodies
        .iter()
        .zip(excluded)
        .map(|(body, excluded)| {
            !excluded
                && body.cells.is_empty()
                && !body.has_linear()
                && body
                    .code
                    .iter()
                    .copied()
                    .enumerate()
                    .all(|(pc, op)| shape(op, body, program) || terminal_tail(body, pc))
        })
        .collect();
    loop {
        let mut changed = false;
        for (index, body) in program.bodies.iter().enumerate() {
            if !direct[index] {
                continue;
            }
            let calls_supported = body.code.iter().enumerate().all(|(pc, op)| match *op {
                Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, 0) => program
                    .call_body(body, pc, callee)
                    .is_some_and(|target| direct[target.0 as usize]),
                _ => true,
            });
            if !calls_supported {
                direct[index] = false;
                changed = true;
            }
        }
        if !changed {
            return direct;
        }
    }
}

fn direct_tree_read_only(program: &Program, direct_bodies: &[bool]) -> Vec<bool> {
    let mut read_only = direct_bodies.to_vec();
    loop {
        let mut changed = false;
        for (index, body) in program.bodies.iter().enumerate() {
            if !read_only[index] {
                continue;
            }
            let writes = body.code.iter().copied().enumerate().any(|(pc, op)| {
                if aggregate_construction(op, program).is_some() {
                    return true;
                }
                match op {
                    Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, _) => {
                        program
                            .call_body(body, pc, callee)
                            .is_none_or(|target| !read_only[target.0 as usize])
                    }
                    Op::Call(..) => true,
                    Op::CallDefault(_, body) => !read_only[body.0 as usize],
                    Op::Spawn(..) => true,
                    _ => false,
                }
            });
            if writes {
                read_only[index] = false;
                changed = true;
            }
        }
        if !changed {
            return read_only;
        }
    }
}

struct DirectParameterAnalysis {
    kinds: Vec<Vec<DirectParameterKind>>,
    /// Whether every return of a direct body delivers a tree.
    tree_results: Vec<bool>,
}

/// The instruction before `pc` is its only predecessor.
fn fallthrough_only(body: &Body, pc: usize) -> bool {
    body.code
        .iter()
        .enumerate()
        .filter(|(at, _)| op_successors(body, *at).contains(&pc))
        .map(|(at, _)| at)
        .eq(std::iter::once(pc - 1))
}

/// The variant a match arm has proved `src` to be at `pc`: the arm's
/// `IsVariant` and `JumpIfFalse` lead straight into `pc`.
fn tested_variant(body: &Body, pc: usize, src: Reg) -> Option<PackedKind> {
    let test_pc = pc.checked_sub(2)?;
    let Op::IsVariant(test, tested, id, variant) = body.code[test_pc] else {
        return None;
    };
    let Op::JumpIfFalse(condition, target) = body.code[test_pc + 1] else {
        return None;
    };
    (tested == src
        && test != src
        && condition == test
        && target as usize != pc
        && fallthrough_only(body, test_pc + 1)
        && fallthrough_only(body, pc))
    .then_some(PackedKind::Enum(id, variant))
}

/// Whether projecting `field` out of `src` at `pc` yields a tree: the compiler
/// proved no scalar result, and no schema the source can have holds a scalar
/// in that field. A match arm's variant test narrows the schemas to its
/// variant's; otherwise every unnested schema with the field counts.
fn projection_is_tree(
    body: &Body,
    schemas: &[TreeSchema],
    pc: usize,
    src: Reg,
    field: u32,
) -> bool {
    let tested = tested_variant(body, pc, src);
    body.scalar_results[pc].is_none()
        && schemas.iter().all(|schema| {
            schema.nested != u32::MAX
                || field >= schema.fields
                || tested.is_some_and(|kind| schema.kind() != kind)
                || !schema.scalar_field(field)
        })
}

fn field_path(program: &Program, path: u32) -> Option<&[Proj]> {
    let fields = program.paths.get(path as usize)?;
    (!fields.is_empty() && fields.iter().all(|field| matches!(field, Proj::Field(_))))
        .then_some(fields)
}

fn selected_field(program: &Program, path: u32) -> Option<u32> {
    match program.paths.get(path as usize)?.as_slice() {
        [Proj::Field(field)] => Some(*field),
        _ => None,
    }
}

fn direct_parameter_analysis(
    program: &Program,
    direct_bodies: &[bool],
    schemas: &[TreeSchema],
) -> DirectParameterAnalysis {
    fn states(
        body_id: BodyId,
        program: &Program,
        schemas: &[TreeSchema],
        parameters: &[Vec<DirectParameterKind>],
        results: &[bool],
    ) -> Vec<Option<Vec<bool>>> {
        let body = program.body(body_id);
        let mut entry = vec![false; body.registers as usize];
        for (reg, kind) in parameters[body_id.0 as usize].iter().copied().enumerate() {
            entry[reg] = kind == DirectParameterKind::Tree;
        }
        let transfer = |pc: usize, _: usize, input: &Vec<bool>| {
            let mut outgoing = input.clone();
            match body.code[pc] {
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
                )
                | Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Borrow,
                    },
                ) => {
                    outgoing[dst as usize] = outgoing[src as usize];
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
                )
                | Op::Load(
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
                    outgoing[dst as usize] = outgoing[src as usize];
                    outgoing[src as usize] = false;
                }
                Op::Store(
                    Place {
                        root: Root::Local(dst),
                        path: 0,
                    },
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                ) => {
                    outgoing[dst as usize] = outgoing[src as usize];
                }
                Op::Store(
                    Place {
                        root: Root::Local(dst),
                        path: 0,
                    },
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    },
                ) => {
                    outgoing[dst as usize] = outgoing[src as usize];
                    outgoing[src as usize] = false;
                }
                Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path,
                            },
                        mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
                    },
                ) if path != 0 => {
                    outgoing[dst as usize] = outgoing[src as usize]
                        && selected_field(program, path)
                            .is_some_and(|field| projection_is_tree(body, schemas, pc, src, field));
                }
                Op::VariantRef(dst, id, variant) => {
                    outgoing[dst as usize] = program.enum_variant_arity(id, variant) == Some(0);
                }
                Op::Call(dst, Callee::Struct(_) | Callee::Variant(_, _), _, _, 0) => {
                    outgoing[dst as usize] = true;
                }
                Op::Call(dst, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, 0) => {
                    outgoing[dst as usize] = program
                        .call_body(body, pc, callee)
                        .is_some_and(|target| results[target.0 as usize]);
                }
                Op::Release(reg) => outgoing[reg as usize] = false,
                op => {
                    for reg in kills(op, program) {
                        outgoing[reg as usize] = false;
                    }
                }
            }
            outgoing
        };
        let join = |_: usize, _: bool, current: &mut Vec<bool>, next: &Vec<bool>| {
            let mut changed = false;
            for (current, next) in current.iter_mut().zip(next) {
                if *current && !*next {
                    *current = false;
                    changed = true;
                }
            }
            changed
        };
        forward(body, entry, transfer, join).states(transfer)
    }

    fn tree_argument(
        body_id: BodyId,
        mut before: usize,
        mut reg: Reg,
        program: &Program,
        schemas: &[TreeSchema],
        parameters: &[Vec<DirectParameterKind>],
        results: &[bool],
    ) -> bool {
        let mut visiting = Vec::new();
        let body = program.body(body_id);
        for _ in 0..body.code.len().max(1) {
            if visiting.contains(&(body_id, before, reg)) {
                return false;
            }
            visiting.push((body_id, before, reg));
            let Some((pc, op)) = unique_reaching_assignment(body, program, before, reg) else {
                return reaching_writes(body, program, before, reg).is_empty()
                    && entry_reaches_without_write(body, program, before, reg)
                    && (reg < body.param_count())
                    && parameters[body_id.0 as usize][reg as usize] == DirectParameterKind::Tree;
            };
            match op {
                Op::VariantRef(_, id, variant) => {
                    return program.enum_variant_arity(id, variant) == Some(0);
                }
                Op::Call(_, Callee::Struct(_) | Callee::Variant(_, _), _, _, 0) => {
                    return true;
                }
                Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, 0) => {
                    return program
                        .call_body(body, pc, callee)
                        .is_some_and(|target| results[target.0 as usize]);
                }
                Op::Load(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path,
                            },
                        mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
                    },
                ) if path != 0 => {
                    let Some(field) = selected_field(program, path) else {
                        return false;
                    };
                    if !projection_is_tree(body, schemas, pc, src, field) {
                        return false;
                    }
                    before = pc;
                    reg = src;
                }
                Op::Assign(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Move,
                    },
                )
                | Op::Store(
                    Place {
                        root: Root::Local(_),
                        path: 0,
                    },
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Move,
                    },
                ) => {
                    before = pc;
                    reg = src;
                }
                Op::Load(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(local),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
                    },
                ) => {
                    before = pc;
                    reg = local;
                }
                _ => return false,
            }
        }
        false
    }

    let mut parameters = program
        .bodies
        .iter()
        .enumerate()
        .map(|(body_id, body)| {
            (0..body.param_count())
                .map(|reg| match body.scalar_types[reg as usize] {
                    Some(kind) => DirectParameterKind::Scalar(kind.into()),
                    None if direct_bodies[body_id] => DirectParameterKind::Tree,
                    None => DirectParameterKind::Tagged,
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut results = direct_bodies.to_vec();
    loop {
        let analyses = program
            .bodies
            .iter()
            .enumerate()
            .map(|(body, _)| states(BodyId(body as u32), program, schemas, &parameters, &results))
            .collect::<Vec<_>>();
        let mut changed = false;
        for (body_id, body) in program.bodies.iter().enumerate() {
            if results[body_id] {
                let mut saw_return = false;
                let tree_result = body.code.iter().enumerate().all(|(pc, op)| {
                    let Op::Return(reg) = *op else {
                        return true;
                    };
                    let Some(state) = analyses[body_id][pc].as_ref() else {
                        return true;
                    };
                    saw_return = true;
                    state[reg as usize]
                });
                if !saw_return || !tree_result {
                    results[body_id] = false;
                    changed = true;
                }
            }
        }
        for (target, body) in program.bodies.iter().enumerate() {
            for param in 0..body.param_count() as usize {
                if parameters[target][param] != DirectParameterKind::Tree {
                    continue;
                }
                let mut saw_call = false;
                let mut all_tree = true;
                for (caller, caller_body) in program.bodies.iter().enumerate() {
                    for (pc, op) in caller_body.code.iter().copied().enumerate() {
                        let Op::Call(
                            _,
                            callee @ (Callee::Fn(_) | Callee::Dictionary(_)),
                            start,
                            count,
                            0,
                        ) = op
                        else {
                            continue;
                        };
                        if program.call_body(caller_body, pc, callee) != Some(BodyId(target as u32))
                            || param >= count as usize
                        {
                            continue;
                        }
                        if analyses[caller][pc].is_none() {
                            continue;
                        }
                        saw_call = true;
                        let argument_tree = tree_argument(
                            BodyId(caller as u32),
                            pc,
                            start + param as u32,
                            program,
                            schemas,
                            &parameters,
                            &results,
                        );
                        all_tree &= argument_tree;
                    }
                }
                if !saw_call || !all_tree {
                    parameters[target][param] = DirectParameterKind::Tagged;
                    changed = true;
                }
            }
        }
        if !changed {
            return DirectParameterAnalysis {
                kinds: parameters,
                tree_results: results,
            };
        }
    }
}

fn op_is_native(
    pc: usize,
    body: &Body,
    kinds: &[Option<ScalarKind>],
    program: &Program,
    direct_bodies: &[bool],
    direct_body: bool,
    classes: &[crate::vm::code::OwnershipClass],
) -> bool {
    let op = body.code[pc];
    if body.result_ownership[pc] == crate::vm::code::OwnershipClass::Linear {
        return false;
    }
    if native_regs(op, program)
        .into_iter()
        .any(|reg| classes[reg as usize] == crate::vm::code::OwnershipClass::Linear)
    {
        return false;
    }
    let local = |reg: Reg| !body.cells.contains(&reg);
    match op {
        Op::Number(_, index) => native_number(program, index).is_some(),
        Op::Numeric(.., numeric) | Op::NumericUnary(.., numeric) => native_numeric(numeric),
        Op::Cleanup(dst, plan) => {
            local(dst)
                && program.cleanups[plan as usize].vacancies.is_empty()
                && program.cleanups[plan as usize]
                    .entries
                    .iter()
                    .all(|drop| local(drop.slot))
        }
        Op::Int(..)
        | Op::Float(..)
        | Op::Bool(..)
        | Op::Unit(..)
        | Op::Assign(
            _,
            Operand {
                mode: OperandMode::Copy | OperandMode::Move,
                ..
            },
        )
        | Op::Release(..)
        | Op::AddInt(..)
        | Op::SubInt(..)
        | Op::MulInt(..)
        | Op::DivInt(..)
        | Op::RemInt(..)
        | Op::AddIntImm(..)
        | Op::SubIntImm(..)
        | Op::MulIntImm(..)
        | Op::DivIntImm(..)
        | Op::RemIntImm(..)
        | Op::NegInt(..)
        | Op::AddFloat(..)
        | Op::SubFloat(..)
        | Op::MulFloat(..)
        | Op::DivFloat(..)
        | Op::NegFloat(..)
        | Op::Not(..)
        | Op::Jump(..)
        | Op::JumpIfFalse(..)
        | Op::JumpIfTrue(..)
        | Op::JumpIfIntGe(..)
        | Op::IncrementInt(..) => true,
        Op::Load(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        ) => local(src),
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        ) if list_index(program, path).is_some() => {
            local(dst)
                && local(src)
                && kinds[dst as usize] == Some(ScalarKind::Int)
                && list_index(program, path).is_some_and(local)
        }
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        ) => local(dst) && local(src) && field_path(program, path).is_some() && dst != src,
        Op::Store(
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
                mode: OperandMode::Copy | OperandMode::Move,
            },
        ) => local(dst),
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Capture(_),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => kinds[dst as usize].is_some() && native_capture_preloads(body).is_some(),
        Op::CheckPlace(Root::Local(root), path) => {
            local(root)
                && (path_is_empty(program, path) || list_index(program, path).is_some_and(local))
        }
        Op::ReadPath(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy,
            },
        ) => {
            local(dst)
                && local(src)
                && (list_index(program, path).is_some_and(local)
                    || (map_key(program, path).is_some_and(local)
                        && map_read_option(body, pc, dst).is_some()))
        }
        Op::WritePath(
            Place {
                root: Root::Local(root),
                path,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(value),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => {
            local(root)
                && local(value)
                && (list_index(program, path).is_some_and(local)
                    || map_key(program, path).is_some_and(local))
        }
        Op::List(dst, _, 0) => local(dst),
        Op::Closure(dst, closure, captures) => {
            local(dst) && scalar_closure_plan(body, kinds, pc, closure, captures, program).is_some()
        }
        Op::Spawn(dst, src) => local(dst) && local(src),
        Op::IterLen(dst, src) => local(dst) && local(src),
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
        ) => local(dst) && local(src) && local(at),
        Op::VariantRef(dst, id, variant) => {
            local(dst) && program.enum_variant_arity(id, variant) == Some(0)
        }
        Op::Call(dst, Callee::Struct(_), start, count, 0) => {
            local(dst)
                && start
                    .checked_add(count)
                    .is_some_and(|end| (start..end).all(local))
        }
        Op::Call(dst, Callee::Variant(_, _), start, count, 0) => {
            local(dst)
                && start
                    .checked_add(count)
                    .is_some_and(|end| (start..end).all(local))
        }
        Op::Call(dst, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), start, count, 0) => {
            local(dst)
                && start
                    .checked_add(count)
                    .is_some_and(|end| (start..end).all(local))
                && program
                    .call_body(body, pc, callee)
                    .is_some_and(|target| direct_bodies[target.0 as usize])
        }
        Op::Call(dst, Callee::Builtin(id), start, 2, writebacks) => {
            local(dst)
                && start.checked_add(1).is_some_and(local)
                && program
                    .builtins
                    .get(id.0 as usize)
                    .map(|builtin| &builtin.kind)
                    == Some(&Builtin::ListPush)
                && list_push_writeback(program, writebacks).is_some_and(local)
        }
        Op::Call(dst, Callee::Builtin(id), _, 0, 0) => {
            local(dst)
                && program
                    .builtins
                    .get(id.0 as usize)
                    .map(|builtin| &builtin.kind)
                    == Some(&Builtin::MapNew)
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0)
            if program
                .builtins
                .get(id.0 as usize)
                .map(|builtin| &builtin.kind)
                == Some(&Builtin::CountOnes) =>
        {
            local(dst)
                && local(start)
                && kinds.get(dst as usize) == Some(&Some(ScalarKind::Int))
                && matches!(
                    kinds.get(start as usize),
                    Some(Some(ScalarKind::Int | ScalarKind::Fixed(_)))
                )
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0) => {
            local(dst)
                && local(start)
                && program
                    .builtins
                    .get(id.0 as usize)
                    .map(|builtin| &builtin.kind)
                    == Some(&Builtin::TaskJoin)
        }
        Op::IsVariant(dst, src, _, _) => local(dst) && local(src),
        Op::Eq(..) | Op::Ne(..) | Op::Lt(..) | Op::Le(..) | Op::Gt(..) | Op::Ge(..) => true,
        Op::Return(reg) => direct_body || kinds.get(reg as usize).is_some_and(Option::is_some),
        _ => false,
    }
}

fn path_is_empty(program: &Program, path: u32) -> bool {
    program.paths.get(path as usize).is_some_and(Vec::is_empty)
}

fn list_index(program: &Program, path: u32) -> Option<Reg> {
    match program.paths.get(path as usize)?.as_slice() {
        [Proj::Index(reg)] => Some(*reg),
        _ => None,
    }
}

fn map_key(program: &Program, path: u32) -> Option<Reg> {
    match program.paths.get(path as usize)?.as_slice() {
        [Proj::Key(reg)] => Some(*reg),
        _ => None,
    }
}

fn map_read_option(body: &Body, pc: usize, result: Reg) -> Option<EnumId> {
    for op in body.code.iter().skip(pc + 1) {
        match *op {
            Op::Release(reg) if reg != result => {}
            Op::IsVariant(_, src, id, _) if src == result => return Some(id),
            _ => return None,
        }
    }
    None
}

fn path_regs(program: &Program, path: u32) -> Option<Vec<Reg>> {
    let path = program.paths.get(path as usize)?;
    path.iter()
        .map(|projection| match projection {
            Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => Some(*reg),
            Proj::Field(_) => None,
        })
        .collect()
}

fn list_push_writeback(program: &Program, writebacks: u32) -> Option<Reg> {
    let [writeback] = program.writebacks.get(writebacks as usize)?.as_slice() else {
        return None;
    };
    let Root::Local(root) = writeback.source.place.root else {
        return None;
    };
    (writeback.param == 0
        && writeback.source.mode == OperandMode::Move
        && path_is_empty(program, writeback.source.place.path))
    .then_some(root)
}

fn native_regs(op: Op, program: &Program) -> Vec<Reg> {
    match op {
        Op::Cleanup(dst, plan) => std::iter::once(dst)
            .chain(
                program.cleanups[plan as usize]
                    .entries
                    .iter()
                    .map(|drop| drop.slot),
            )
            .collect(),
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                ..
            },
        ) if path != 0 => std::iter::once(dst)
            .chain(std::iter::once(src))
            .chain(path_regs(program, path).into_iter().flatten())
            .collect(),
        Op::Int(dst, _) | Op::Float(dst, _) | Op::Bool(dst, _) | Op::Unit(dst) => vec![dst],
        Op::Assign(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        )
        | Op::AddIntImm(dst, src, _)
        | Op::SubIntImm(dst, src, _)
        | Op::MulIntImm(dst, src, _)
        | Op::DivIntImm(dst, src, _)
        | Op::RemIntImm(dst, src, _)
        | Op::NegInt(dst, src)
        | Op::NegFloat(dst, src)
        | Op::NumericUnary(dst, src, _)
        | Op::Not(dst, src) => vec![dst, src],
        Op::Release(reg) => vec![reg],
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        ) => vec![dst, src],
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Capture(_),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => vec![dst],
        Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        ) => vec![dst, src],
        Op::CheckPlace(Root::Local(root), path) => std::iter::once(root)
            .chain(path_regs(program, path).into_iter().flatten())
            .collect(),
        Op::ReadPath(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy,
            },
        ) => std::iter::once(dst)
            .chain(std::iter::once(src))
            .chain(path_regs(program, path).into_iter().flatten())
            .collect(),
        Op::WritePath(
            Place {
                root: Root::Local(root),
                path,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(value),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => std::iter::once(root)
            .chain(std::iter::once(value))
            .chain(path_regs(program, path).into_iter().flatten())
            .collect(),
        Op::List(dst, _, 0) => vec![dst],
        Op::Closure(dst, _, captures) => std::iter::once(dst)
            .chain(
                program
                    .captures
                    .get(captures as usize)
                    .into_iter()
                    .flatten()
                    .filter_map(|source| match source {
                        CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Local(reg),
                                    path: 0,
                                },
                            mode: OperandMode::Copy,
                        })
                        | CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Local(reg),
                                    path: 0,
                                },
                            mode: OperandMode::Move,
                        }) => Some(*reg),
                        _ => None,
                    }),
            )
            .collect(),
        Op::Spawn(dst, src) => vec![dst, src],
        Op::IterLen(dst, src) => vec![dst, src],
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
        ) => vec![dst, src, at],
        Op::VariantRef(dst, _, _) => vec![dst],
        Op::IsVariant(dst, src, _, _) => vec![dst, src],
        Op::Call(dst, Callee::Struct(_), start, count, 0) => {
            std::iter::once(dst).chain(start..start + count).collect()
        }
        Op::Call(dst, Callee::Variant(_, _), start, count, 0) => {
            std::iter::once(dst).chain(start..start + count).collect()
        }
        Op::Call(dst, Callee::Builtin(id), start, 2, writebacks)
            if program
                .builtins
                .get(id.0 as usize)
                .map(|builtin| &builtin.kind)
                == Some(&Builtin::ListPush) =>
        {
            std::iter::once(dst)
                .chain(start.checked_add(1))
                .chain(list_push_writeback(program, writebacks))
                .collect()
        }
        Op::Call(dst, Callee::Builtin(_), start, count, writebacks) => std::iter::once(dst)
            .chain(start..start + count)
            .chain(list_push_writeback(program, writebacks))
            .collect(),
        Op::AddInt(dst, a, b)
        | Op::SubInt(dst, a, b)
        | Op::MulInt(dst, a, b)
        | Op::DivInt(dst, a, b)
        | Op::RemInt(dst, a, b)
        | Op::AddFloat(dst, a, b)
        | Op::SubFloat(dst, a, b)
        | Op::MulFloat(dst, a, b)
        | Op::DivFloat(dst, a, b)
        | Op::Numeric(dst, a, b, _)
        | Op::Eq(dst, a, b)
        | Op::Ne(dst, a, b)
        | Op::Lt(dst, a, b)
        | Op::Le(dst, a, b)
        | Op::Gt(dst, a, b)
        | Op::Ge(dst, a, b) => vec![dst, a, b],
        Op::Jump(_) => Vec::new(),
        Op::JumpIfFalse(reg, _)
        | Op::JumpIfTrue(reg, _)
        | Op::IncrementInt(reg, _)
        | Op::Return(reg) => vec![reg],
        Op::JumpIfIntGe(value, limit, _) => vec![value, limit],
        _ => Vec::new(),
    }
}

fn call_retains_linear_cleanup(
    body: &Body,
    program: &Program,
    pc: usize,
    classes: &[crate::vm::code::OwnershipClass],
) -> bool {
    use crate::vm::code::{OwnershipClass, PlanKind};
    let Some(&Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), start, count, 0)) =
        body.code.get(pc)
    else {
        return false;
    };
    let Some(end) = start.checked_add(count) else {
        return false;
    };
    let Some(plan) = body
        .unwind
        .get(pc)
        .and_then(|id| program.cleanups.get(*id as usize))
    else {
        return false;
    };
    let plan = match plan.kind {
        PlanKind::Scope => plan,
        PlanKind::PendingCall { resume } => {
            let Some(plan) = program.cleanups.get(resume as usize) else {
                return false;
            };
            plan
        }
    };
    plan.kind == PlanKind::Scope
        && plan.entries.iter().any(|drop| {
            !(start..end).contains(&drop.slot)
                && classes.get(drop.slot as usize) == Some(&OwnershipClass::Linear)
        })
}

fn native_cycle_entries(body: &Body, supported: &[bool]) -> Vec<bool> {
    let mut cycle = vec![false; supported.len()];
    for start in 0..supported.len() {
        if !supported[start] {
            continue;
        }
        let mut seen = vec![false; supported.len()];
        let mut work = op_successors(body, start);
        while let Some(pc) = work.pop() {
            if pc == start {
                cycle[start] = true;
                break;
            }
            if pc >= supported.len() || !supported[pc] || std::mem::replace(&mut seen[pc], true) {
                continue;
            }
            work.extend(op_successors(body, pc));
        }
    }
    let mut entries = vec![false; supported.len()];
    for (pc, &is_supported) in supported.iter().enumerate() {
        if !is_supported {
            continue;
        }
        for successor in op_successors(body, pc) {
            if successor <= pc && cycle.get(successor) == Some(&true) {
                entries[successor] = true;
            }
        }
    }
    entries
}

fn native_computation_entries(
    body: &Body,
    program: &Program,
    native: &[bool],
    capture_prefix: usize,
) -> Vec<bool> {
    let successors: Vec<_> = (0..body.code.len())
        .map(|pc| {
            op_successors(body, pc)
                .into_iter()
                .filter(|&successor| successor < body.code.len())
                .collect::<Vec<_>>()
        })
        .collect();
    let mut predecessors = vec![Vec::new(); body.code.len()];
    for (pc, successors) in successors.iter().enumerate() {
        for &successor in successors {
            predecessors[successor].push(pc);
        }
    }
    let mut reachable = vec![false; body.code.len()];
    let mut work = vec![0];
    while let Some(pc) = work.pop() {
        if std::mem::replace(&mut reachable[pc], true) {
            continue;
        }
        work.extend(&successors[pc]);
    }
    let staging = |pc: usize, op| match op {
        Op::Int(..)
        | Op::Float(..)
        | Op::Bool(..)
        | Op::Unit(..)
        | Op::Release(..)
        | Op::Jump(..)
        | Op::Return(..) => true,
        Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), start, count, 0) => {
            use crate::vm::code::{OwnershipClass, ParamMode};
            let params = match callee {
                Callee::Fn(_) => program
                    .call_body(body, pc, callee)
                    .map(|target| program.body(target).params.as_slice()),
                _ => program.call_params(callee),
            };
            let Some(params) = params else {
                return true;
            };
            if params.len() != count as usize {
                return true;
            }
            let mut counted = false;
            for (i, param) in params.iter().enumerate() {
                if param.mode == ParamMode::ByValue && param.ownership == OwnershipClass::Counted {
                    counted = true;
                    let source = u32::try_from(i).ok().and_then(|i| start.checked_add(i));
                    if source.and_then(|source| body.params.get(source as usize)) != Some(param) {
                        return true;
                    }
                }
            }
            !counted
        }
        Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), _, _, _) => true,
        Op::Load(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path,
                    },
                mode: OperandMode::Borrow,
            },
        ) if path_is_empty(program, path) => false,
        Op::Assign(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path,
                    },
                ..
            },
        )
        | Op::Load(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path,
                    },
                ..
            },
        ) => path_is_empty(program, path),
        Op::Store(
            Place {
                root: Root::Local(_),
                path: destination,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path: source,
                    },
                ..
            },
        ) => path_is_empty(program, destination) && path_is_empty(program, source),
        _ => false,
    };
    let mut computation: Vec<_> = body
        .code
        .iter()
        .enumerate()
        .map(|(pc, op)| reachable[pc] && native[pc] && pc >= capture_prefix && !staging(pc, *op))
        .collect();
    work.extend((0..body.code.len()).filter(|pc| computation[*pc]));
    while let Some(pc) = work.pop() {
        for &predecessor in &predecessors[pc] {
            if reachable[predecessor]
                && native[predecessor]
                && predecessor >= capture_prefix
                && !computation[predecessor]
            {
                computation[predecessor] = true;
                work.push(predecessor);
            }
        }
    }
    computation
        .iter()
        .enumerate()
        .map(|(pc, computation)| {
            *computation
                && (pc == capture_prefix
                    || predecessors[pc]
                        .iter()
                        .any(|predecessor| reachable[*predecessor] && !native[*predecessor]))
        })
        .collect()
}

fn cyclic_instructions(body: &Body) -> Vec<bool> {
    let mut cycle = vec![false; body.code.len()];
    for (start, is_cyclic) in cycle.iter_mut().enumerate() {
        let mut seen = vec![false; body.code.len()];
        let mut work = op_successors(body, start);
        while let Some(pc) = work.pop() {
            if pc == start {
                *is_cyclic = true;
                break;
            }
            if pc >= body.code.len() || std::mem::replace(&mut seen[pc], true) {
                continue;
            }
            work.extend(op_successors(body, pc));
        }
    }
    cycle
}

fn function_recurses(program: &Program, start: BodyId) -> bool {
    let mut seen = vec![false; program.bodies.len()];
    let mut work = function_callees(program, start);
    while let Some(body) = work.pop() {
        if body == start {
            return true;
        }
        let index = body.0 as usize;
        if index >= seen.len() || std::mem::replace(&mut seen[index], true) {
            continue;
        }
        work.extend(function_callees(program, body));
    }
    false
}

fn function_callees(program: &Program, body: BodyId) -> Vec<BodyId> {
    let caller = program.body(body);
    caller
        .code
        .iter()
        .enumerate()
        .filter_map(|(pc, op)| match *op {
            Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, _) => {
                program.call_body(caller, pc, callee)
            }
            _ => None,
        })
        .collect()
}

fn preserved_registers(body: &Body, program: &Program) -> Vec<Vec<bool>> {
    fn transfer(body: &Body, program: &Program, op: Op, input: &[bool]) -> Vec<bool> {
        let result = op.assigned_reg().map(|dst| {
            let owned = match op {
                Op::Int(..)
                | Op::Float(..)
                | Op::Bool(..)
                | Op::Unit(..)
                | Op::AddInt(..)
                | Op::SubInt(..)
                | Op::MulInt(..)
                | Op::DivInt(..)
                | Op::RemInt(..)
                | Op::AddIntImm(..)
                | Op::SubIntImm(..)
                | Op::MulIntImm(..)
                | Op::DivIntImm(..)
                | Op::RemIntImm(..)
                | Op::NegInt(..)
                | Op::AddFloat(..)
                | Op::SubFloat(..)
                | Op::MulFloat(..)
                | Op::DivFloat(..)
                | Op::RemFloat(..)
                | Op::NegFloat(..)
                | Op::Numeric(..)
                | Op::NumericUnary(..)
                | Op::Not(..)
                | Op::Eq(..)
                | Op::Ne(..)
                | Op::Lt(..)
                | Op::Le(..)
                | Op::Gt(..)
                | Op::Ge(..)
                | Op::IncrementInt(..)
                | Op::IterLen(..) => false,
                Op::Assign(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Move,
                    },
                )
                | Op::Load(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Move,
                    },
                )
                | Op::Store(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy | OperandMode::Move,
                    },
                ) => input[src as usize],
                Op::Load(
                    _,
                    Operand {
                        place: Place { path: 0, .. },
                        mode: OperandMode::Borrow,
                    },
                ) => false,
                _ => !body.scalar[dst as usize],
            };
            (dst, owned)
        });
        let mut state = input.to_vec();
        match op {
            Op::Assign(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            )
            | Op::Load(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            )
            | Op::Store(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => state[src as usize] = false,
            Op::Release(reg) => state[reg as usize] = false,
            Op::List(_, start, count) | Op::Tuple(_, start, count) => {
                for reg in start..start + count {
                    state[reg as usize] = false;
                }
            }
            Op::MapLit(_, start, count, _) => {
                for reg in start..start + count * 2 {
                    state[reg as usize] = false;
                }
            }
            Op::Closure(_, _, captures) => {
                for source in &program.captures[captures as usize] {
                    if let CaptureSrc::Snapshot(Operand {
                        place:
                            Place {
                                root: Root::Local(reg),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    }) = *source
                    {
                        state[reg as usize] = false;
                    }
                }
            }
            Op::Spawn(_, src) => state[src as usize] = false,
            Op::Some(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => {
                state[src as usize] = false;
            }
            Op::WritePath(
                Place { root: _, path: _ },
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => state[src as usize] = false,
            Op::Call(_, Callee::Builtin(id), _, 1, 0)
                if program
                    .builtins
                    .get(id.0 as usize)
                    .map(|builtin| &builtin.kind)
                    == Some(&Builtin::TaskJoin) => {}
            Op::Call(_, _, start, count, writebacks) => {
                for reg in start..start + count {
                    state[reg as usize] = false;
                }
                for writeback in &program.writebacks[writebacks as usize] {
                    if let Root::Local(root) = writeback.source.place.root {
                        state[root as usize] = !body.scalar[root as usize];
                    }
                }
            }
            _ => {}
        }
        if let Some((dst, owned)) = result {
            state[dst as usize] = owned;
        }
        state
    }

    let registers = body.registers as usize;
    let mut entry = vec![false; registers];
    for (slot, scalar) in entry
        .iter_mut()
        .zip(&body.scalar)
        .take(body.param_count() as usize)
    {
        *slot = !*scalar;
    }
    for &reg in &body.cells {
        entry[reg as usize] = true;
    }
    let step =
        |pc: usize, _: usize, input: &Vec<bool>| transfer(body, program, body.code[pc], input);
    let fixpoint = forward(body, entry, step, |_, _, current, incoming| {
        let mut changed = false;
        for (slot, incoming) in current.iter_mut().zip(incoming) {
            changed |= *incoming && !*slot;
            *slot |= *incoming;
        }
        changed
    });
    let mut states: Vec<Vec<bool>> = fixpoint
        .states(step)
        .into_iter()
        .map(|state| state.unwrap_or_else(|| vec![false; registers]))
        .collect();
    for state in &mut states {
        for &reg in &body.cells {
            state[reg as usize] = true;
        }
    }
    states
}

/// The registers every path from entry to each instruction leaves holding a
/// value: parameters and assignments, less what an instruction consumes.
fn initialized_registers(body: &Body, program: &Program) -> Vec<Option<Vec<bool>>> {
    let mut entry = vec![false; body.registers as usize];
    entry[..body.param_count() as usize].fill(true);
    let transfer = |pc: usize, _: usize, input: &Vec<bool>| {
        let op = body.code[pc];
        let mut output = input.clone();
        for reg in kills(op, program) {
            output[reg as usize] = false;
        }
        if let Some(dst) = op.assigned_reg() {
            output[dst as usize] = true;
        }
        output
    };
    let join = |_: usize, _: bool, current: &mut Vec<bool>, incoming: &Vec<bool>| {
        let mut changed = false;
        for (current, incoming) in current.iter_mut().zip(incoming) {
            changed |= *current && !*incoming;
            *current &= *incoming;
        }
        changed
    };
    forward(body, entry, transfer, join).states(transfer)
}

fn abnormal_cleanup_publication(
    body: &Body,
    program: &Program,
    owners: &[Vec<bool>],
    initialized: &[Option<Vec<bool>>],
) -> Result<Vec<Vec<bool>>, String> {
    let mut publication = owners.to_vec();
    for (pc, state) in initialized.iter().enumerate() {
        let Some(state) = state else { continue };
        let plan = body
            .unwind
            .get(pc)
            .and_then(|&plan| program.cleanups.get(plan as usize))
            .ok_or_else(|| format!("instruction {pc} has no declared unwind plan"))?;
        for vacancy in &plan.vacancies {
            let path = program
                .paths
                .get(vacancy.path as usize)
                .ok_or_else(|| format!("instruction {pc} has no declared vacancy path"))?;
            for projection in path {
                let reg = match *projection {
                    Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => reg as usize,
                    Proj::Field(_) => continue,
                };
                if state.get(reg) != Some(&true) {
                    return Err(format!(
                        "instruction {pc} vacancy operand {reg} is not initialized"
                    ));
                }
                publication[pc][reg] = true;
            }
        }
    }
    Ok(publication)
}

/// Whether a path from `producer` to `before` that keeps `reg` passes a native
/// region entry: native code entered there holds `reg` as the VM passed it.
fn entry_intervenes(
    body: &Body,
    program: &Program,
    entries: &[bool],
    producer: usize,
    before: usize,
    reg: Reg,
) -> bool {
    let mut seen = vec![[false; 2]; body.code.len()];
    let mut work: Vec<_> = op_successors(body, producer)
        .into_iter()
        .map(|pc| (pc, false))
        .collect();
    while let Some((pc, entered)) = work.pop() {
        let Some(&entry) = entries.get(pc) else {
            continue;
        };
        let entered = entered || entry;
        if pc == before && entered {
            return true;
        }
        if std::mem::replace(&mut seen[pc][usize::from(entered)], true)
            || kills(body.code[pc], program).contains(&reg)
        {
            continue;
        }
        work.extend(
            op_successors(body, pc)
                .into_iter()
                .map(|next| (next, entered)),
        );
    }
    false
}

fn guaranteed_tree_value(
    body: &Body,
    program: &Program,
    entries: &[bool],
    mut before: usize,
    mut reg: Reg,
) -> bool {
    for _ in 0..body.code.len() {
        let Some((pc, op)) = unique_reaching_assignment(body, program, before, reg) else {
            return false;
        };
        if entry_intervenes(body, program, entries, pc, before, reg) {
            return false;
        }
        match op {
            Op::VariantRef(..)
            | Op::Call(_, Callee::Struct(_) | Callee::Variant(_, _), _, _, 0) => return true,
            Op::Assign(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => {
                before = pc;
                reg = src;
            }
            Op::Load(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(local),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => {
                let Some((store_pc, store)) = unique_reaching_assignment(body, program, pc, local)
                else {
                    return false;
                };
                if entry_intervenes(body, program, entries, store_pc, pc, local) {
                    return false;
                }
                let source = match store {
                    Op::Store(
                        Place {
                            root: Root::Local(_),
                            path: 0,
                        },
                        Operand {
                            place:
                                Place {
                                    root: Root::Local(source),
                                    path: 0,
                                },
                            mode: OperandMode::Copy | OperandMode::Move,
                        },
                    ) => source,
                    _ => return false,
                };
                before = store_pc;
                reg = source;
            }
            _ => return false,
        }
    }
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ListGuard {
    owner: Reg,
    minimum_len: u64,
}

/// The unchecked list accesses of a body and the guards that license them.
/// A loop region is a strongly connected component of the body; native code
/// runs a region's guards wherever it enters the region.
struct ListGuards {
    regions: Vec<usize>,
    /// Indexed by region.
    guards: Vec<Vec<ListGuard>>,
    /// The owner whose guard licenses the unchecked access at each instruction.
    lists: Vec<Option<Reg>>,
    /// Borrows that feed an unchecked read.
    borrows: Vec<bool>,
}

/// The strongly connected component of every instruction (Tarjan).
fn loop_regions(body: &Body) -> Vec<usize> {
    let len = body.code.len();
    let mut order = vec![usize::MAX; len];
    let mut low = vec![0; len];
    let mut regions = vec![usize::MAX; len];
    let mut open = Vec::new();
    let mut visited = 0;
    let mut count = 0;
    for root in 0..len {
        if order[root] != usize::MAX {
            continue;
        }
        order[root] = visited;
        low[root] = visited;
        visited += 1;
        open.push(root);
        let mut work = vec![(root, op_successors(body, root).into_iter())];
        while let Some((pc, successors)) = work.last_mut() {
            let pc = *pc;
            if let Some(next) = successors.next() {
                if next >= len {
                    continue;
                }
                if order[next] == usize::MAX {
                    order[next] = visited;
                    low[next] = visited;
                    visited += 1;
                    open.push(next);
                    work.push((next, op_successors(body, next).into_iter()));
                } else if regions[next] == usize::MAX {
                    low[pc] = low[pc].min(order[next]);
                }
                continue;
            }
            work.pop();
            if let Some((parent, _)) = work.last() {
                low[*parent] = low[*parent].min(low[pc]);
            }
            if low[pc] == order[pc] {
                while let Some(member) = open.pop() {
                    regions[member] = count;
                    if member == pc {
                        break;
                    }
                }
                count += 1;
            }
        }
    }
    regions
}

/// Whether `op` may leave `owner` other than the unique integer list its guard
/// checked. A borrow, a place check and an element store through a list index
/// keep the guard; any other instruction naming the owner ends it.
fn invalidates_list_root(op: Op, owner: Reg, program: &Program) -> bool {
    match op {
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Borrow,
            },
        ) if src == owner => dst == owner,
        Op::CheckPlace(..) => false,
        Op::WritePath(
            Place {
                root: Root::Local(root),
                path,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(value),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) if root == owner => {
            value == owner || list_index(program, path).is_none_or(|index| index == owner)
        }
        _ => kills(op, program).contains(&owner) || native_regs(op, program).contains(&owner),
    }
}

/// An access skips its checks only inside a loop region where no native
/// instruction invalidates its owner; instructions the VM runs leave native
/// code, which comes back only through a guarded entry.
fn native_list_guards(
    body: &Body,
    program: &Program,
    native: &[bool],
    sign: &SignFacts,
) -> ListGuards {
    let len = body.code.len();
    let regions = loop_regions(body);
    let mut members = vec![0_usize; len];
    for &region in &regions {
        members[region] += 1;
    }
    let mut guards = vec![Vec::<ListGuard>::new(); len];
    let mut lists = vec![None; len];
    let mut borrows = vec![false; len];
    for (pc, op) in body.code.iter().copied().enumerate() {
        if !native[pc] {
            continue;
        }
        let (owner, path, borrow) = match op {
            Op::ReadPath(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path,
                        },
                    mode: OperandMode::Copy,
                },
            ) => {
                let Some((at, owner)) = borrowed_list_origin(body, program, pc, src) else {
                    continue;
                };
                (owner, path, Some(at))
            }
            Op::WritePath(
                Place {
                    root: Root::Local(owner),
                    path,
                },
                Operand {
                    place:
                        Place {
                            root: Root::Local(_),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => (owner, path, None),
            _ => continue,
        };
        let region = regions[pc];
        if members[region] < 2 || borrow.is_some_and(|at| regions[at] != region) {
            continue;
        }
        let Some(index) = list_index(program, path) else {
            continue;
        };
        let Some(minimum_len) = sign
            .upper_bound_at(pc, index)
            .and_then(|maximum| maximum.checked_add(1))
        else {
            continue;
        };
        let invalidated = body.code.iter().enumerate().any(|(at, candidate)| {
            regions[at] == region && native[at] && invalidates_list_root(*candidate, owner, program)
        });
        if invalidated {
            continue;
        }
        if let Some(guard) = guards[region].iter_mut().find(|guard| guard.owner == owner) {
            guard.minimum_len = guard.minimum_len.max(minimum_len);
        } else {
            guards[region].push(ListGuard { owner, minimum_len });
        }
        lists[pc] = Some(owner);
        if let Some(at) = borrow {
            borrows[at] = true;
        }
    }
    ListGuards {
        regions,
        guards,
        lists,
        borrows,
    }
}

/// Where native execution can resume: an entry, the continuation of a native
/// call or spawn, and the target of a native jump.
fn native_resume_points(body: &Body, native: &[bool], entries: &[bool]) -> Vec<bool> {
    let mut resumable = entries.to_vec();
    for (pc, op) in body.code.iter().enumerate() {
        if native[pc]
            && matches!(
                op,
                Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), _, _, 0)
            )
        {
            resumable[pc] = true;
        }
        if native[pc]
            && matches!(
                op,
                Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), _, _, 0) | Op::Spawn(..)
            )
            && let Some(continuation) = resumable.get_mut(pc + 1)
        {
            *continuation = true;
        }
        if native[pc]
            && let Op::Jump(target) | Op::IncrementInt(_, target) = *op
            && let Some(target) = resumable.get_mut(target as usize)
        {
            *target = true;
        }
    }
    resumable
}

/// The instructions where native code enters a guarded loop region: a resume
/// point inside it, or the target of a native edge from outside it.
fn guarded_loop_entries(
    body: &Body,
    native: &[bool],
    resumable: &[bool],
    list_guards: &ListGuards,
) -> Vec<bool> {
    let ListGuards {
        regions, guards, ..
    } = list_guards;
    let guarded = |pc: usize| !guards[regions[pc]].is_empty();
    let mut entries: Vec<_> = resumable
        .iter()
        .enumerate()
        .map(|(pc, resumable)| *resumable && guarded(pc))
        .collect();
    for pc in (0..body.code.len()).filter(|pc| native[*pc]) {
        for successor in op_successors(body, pc) {
            if successor < entries.len() && regions[successor] != regions[pc] && guarded(successor)
            {
                entries[successor] = true;
            }
        }
    }
    entries
}

fn fused_aggregate_pairs(
    body: &Body,
    native: &[bool],
    entries: &[bool],
    covered: &mut [bool],
) -> (Vec<Option<FusedAggregatePair>>, Vec<bool>) {
    fn unary(op: Op) -> Option<(Reg, Reg, PackedKind)> {
        match op {
            Op::Call(dst, Callee::Struct(id), start, 1, 0) => {
                Some((dst, start, PackedKind::Struct(id)))
            }
            Op::Call(dst, Callee::Variant(id, variant), start, 1, 0) => {
                Some((dst, start, PackedKind::Enum(id, variant)))
            }
            _ => None,
        }
    }

    let mut fused = vec![None; body.code.len()];
    let mut skipped = vec![false; body.code.len()];
    for pc in 0..body.code.len().saturating_sub(2) {
        let Some((first_dst, source, first)) = unary(body.code[pc]) else {
            continue;
        };
        let Op::Assign(
            intermediate,
            Operand {
                place:
                    Place {
                        root: Root::Local(moved),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) = body.code[pc + 1]
        else {
            continue;
        };
        let Some((final_dst, second_source, second)) = unary(body.code[pc + 2]) else {
            continue;
        };
        let mut registers = [first_dst, intermediate, final_dst, source];
        registers.sort_unstable();
        if moved != first_dst
            || second_source != intermediate
            || registers.windows(2).any(|pair| pair[0] == pair[1])
            || (pc..=pc + 2).any(|at| !native[at] || covered[at])
            || entries[pc + 1]
            || entries[pc + 2]
            || !fallthrough_only(body, pc + 1)
            || !fallthrough_only(body, pc + 2)
        {
            continue;
        }
        fused[pc] = Some(FusedAggregatePair {
            first_dst,
            intermediate,
            final_dst,
            source,
            first,
            second,
        });
        covered[pc..=pc + 2].fill(true);
        skipped[pc + 1] = true;
        skipped[pc + 2] = true;
    }
    (fused, skipped)
}

fn aggregate_construction(op: Op, program: &Program) -> Option<(Reg, Reg, u32, PackedKind)> {
    match op {
        Op::Call(dst, Callee::Struct(id), start, count, 0) => {
            Some((dst, start, count, PackedKind::Struct(id)))
        }
        Op::Call(dst, Callee::Variant(id, variant), start, count, 0) => {
            Some((dst, start, count, PackedKind::Enum(id, variant)))
        }
        Op::VariantRef(dst, id, variant) if program.enum_variant_arity(id, variant) == Some(0) => {
            Some((dst, 0, 0, PackedKind::Enum(id, variant)))
        }
        _ => None,
    }
}

fn collect_tree_schemas(
    program: &Program,
    body_kinds: &[Vec<Option<ScalarKind>>],
) -> (Vec<TreeSchema>, Vec<Vec<u8>>) {
    let mut schemas = Vec::new();
    let mut schema_tags = Vec::new();
    for (body, kinds) in program.bodies.iter().zip(body_kinds) {
        for (pc, op) in body.code.iter().copied().enumerate() {
            let Some((_, start, fields, kind)) = aggregate_construction(op, program) else {
                continue;
            };
            let tags = construction_tags(body, program, kinds, pc, start, fields);
            if TreeAggregate::simple_schema(&schemas, &schema_tags, kind, &tags).is_none() {
                schemas.push(TreeSchema::simple(kind, &tags).expect("field count fits"));
                schema_tags.push(tags);
            }
        }
    }
    for (body, kinds) in program.bodies.iter().zip(body_kinds) {
        for (pc, ops) in body.code.windows(3).enumerate() {
            let Some((inner_dst, inner_start, inner_fields, inner_kind)) =
                aggregate_construction(ops[0], program)
            else {
                continue;
            };
            let Op::Assign(
                intermediate,
                Operand {
                    place:
                        Place {
                            root: Root::Local(moved),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) = ops[1]
            else {
                continue;
            };
            let Some((_, outer_start, 1, outer_kind)) = aggregate_construction(ops[2], program)
            else {
                continue;
            };
            if moved != inner_dst || outer_start != intermediate {
                continue;
            }
            let tags = construction_tags(body, program, kinds, pc, inner_start, inner_fields);
            let inner = TreeAggregate::simple_schema(&schemas, &schema_tags, inner_kind, &tags)
                .expect("simple tree schema was collected first");
            let schema = TreeSchema::wrapper(outer_kind, inner);
            if !schemas.contains(&schema) {
                schemas.push(schema);
                schema_tags.push(vec![SLOT_TREE_OBJECT as u8]);
            }
        }
    }
    (schemas, schema_tags)
}

#[allow(
    clippy::too_many_arguments,
    reason = "the fuser takes the body's kind proofs, its eligibility and the schema table"
)]
fn fused_tree_wrappers(
    body: &Body,
    program: &Program,
    kinds: &[Option<ScalarKind>],
    native: &[bool],
    entries: &[bool],
    schemas: &[TreeSchema],
    schema_tags: &[Vec<u8>],
    covered: &mut [bool],
) -> (Vec<Option<FusedTreeWrapper>>, Vec<bool>) {
    let mut fused = vec![None; body.code.len()];
    let mut skipped = vec![false; body.code.len()];
    for pc in 0..body.code.len().saturating_sub(2) {
        let Some((inner_dst, start, count, inner_kind)) =
            aggregate_construction(body.code[pc], program)
        else {
            continue;
        };
        let Op::Assign(
            intermediate,
            Operand {
                place:
                    Place {
                        root: Root::Local(moved),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) = body.code[pc + 1]
        else {
            continue;
        };
        let Some((final_dst, outer_start, 1, outer_kind)) =
            aggregate_construction(body.code[pc + 2], program)
        else {
            continue;
        };
        let outputs = [inner_dst, intermediate, final_dst];
        if moved != inner_dst
            || outer_start != intermediate
            || outputs[0] == outputs[1]
            || outputs[0] == outputs[2]
            || outputs[1] == outputs[2]
            || (start..start + count).any(|reg| outputs.contains(&reg))
            || (pc..=pc + 2).any(|at| !native[at] || covered[at])
            || entries[pc + 1]
            || entries[pc + 2]
            || !fallthrough_only(body, pc + 1)
            || !fallthrough_only(body, pc + 2)
        {
            continue;
        }
        let tags = construction_tags(body, program, kinds, pc, start, count);
        let inner = TreeAggregate::simple_schema(schemas, schema_tags, inner_kind, &tags)
            .expect("inner tree schema exists");
        let expected = TreeSchema::wrapper(outer_kind, inner);
        let schema = schemas
            .iter()
            .position(|candidate| *candidate == expected)
            .and_then(|schema| u32::try_from(schema).ok())
            .expect("fused tree schema exists");
        fused[pc] = Some(FusedTreeWrapper {
            inner_dst,
            intermediate,
            final_dst,
            start,
            count,
            schema,
        });
        covered[pc..=pc + 2].fill(true);
        skipped[pc + 1] = true;
        skipped[pc + 2] = true;
    }
    (fused, skipped)
}

fn direct_guarded_returns(
    body: &Body,
    program: &Program,
    schemas: &[TreeSchema],
    schema_tags: &[Vec<u8>],
) -> Vec<DirectGuardedReturn> {
    #[derive(Clone)]
    struct State {
        pc: usize,
        registers: Vec<DirectAbstract>,
        locals: Vec<DirectAbstract>,
        conditions: Vec<DirectCondition>,
    }

    fn scalar_eq(a: DirectAbstract, b: DirectAbstract) -> Option<DirectPredicate> {
        match (a, b) {
            (DirectAbstract::Param(param), DirectAbstract::Scalar(value))
            | (DirectAbstract::Scalar(value), DirectAbstract::Param(param)) => {
                Some(DirectPredicate::ScalarEq { param, value })
            }
            _ => None,
        }
    }

    let mut registers = vec![DirectAbstract::Unknown; body.registers as usize];
    for param in 0..body.param_count() {
        registers[param as usize] = DirectAbstract::Param(param);
    }
    let mut pending = vec![State {
        pc: 0,
        registers,
        locals: vec![DirectAbstract::Unknown; body.registers as usize],
        conditions: Vec::new(),
    }];
    let mut summaries = Vec::new();
    let mut transitions = 0;
    let transition_limit = body.code.len().saturating_mul(32).max(32);
    while let Some(mut state) = pending.pop() {
        while let Some(op) = body.code.get(state.pc).copied() {
            transitions += 1;
            if transitions > transition_limit || state.conditions.len() > 3 {
                break;
            }
            let next = state.pc + 1;
            match op {
                Op::Int(dst, value) => {
                    state.registers[dst as usize] = DirectAbstract::Scalar(NativeValue::Int(value));
                }
                Op::Bool(dst, value) => {
                    state.registers[dst as usize] =
                        DirectAbstract::Scalar(NativeValue::Bool(value));
                }
                Op::Unit(dst) => {
                    state.registers[dst as usize] = DirectAbstract::Scalar(NativeValue::Unit);
                }
                Op::VariantRef(dst, id, variant)
                    if program.enum_variant_arity(id, variant) == Some(0) =>
                {
                    let schema = TreeAggregate::simple_schema(
                        schemas,
                        schema_tags,
                        PackedKind::Enum(id, variant),
                        &[],
                    )
                    .expect("zero-field enum has a tree schema");
                    state.registers[dst as usize] = DirectAbstract::EmptyTree(schema);
                }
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
                    state.registers[dst as usize] = state.registers[src as usize];
                }
                Op::Load(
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
                    state.registers[dst as usize] = state.locals[src as usize];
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
                    state.registers[dst as usize] = state.registers[src as usize];
                    state.registers[src as usize] = DirectAbstract::Unknown;
                }
                Op::Store(
                    Place {
                        root: Root::Local(dst),
                        path: 0,
                    },
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                ) => {
                    state.locals[dst as usize] = state.registers[src as usize];
                }
                Op::Store(
                    Place {
                        root: Root::Local(dst),
                        path: 0,
                    },
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    },
                ) => {
                    state.locals[dst as usize] = state.registers[src as usize];
                    state.registers[src as usize] = DirectAbstract::Unknown;
                }
                Op::Load(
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
                    state.registers[dst as usize] = state.locals[src as usize];
                    state.locals[src as usize] = DirectAbstract::Unknown;
                }
                Op::Eq(dst, a, b) => {
                    state.registers[dst as usize] =
                        scalar_eq(state.registers[a as usize], state.registers[b as usize])
                            .map_or(DirectAbstract::Unknown, DirectAbstract::Predicate);
                }
                Op::IsVariant(dst, src, id, variant) => {
                    state.registers[dst as usize] = match state.registers[src as usize] {
                        DirectAbstract::Param(param) => {
                            DirectAbstract::Predicate(DirectPredicate::Variant {
                                param,
                                id,
                                variant,
                            })
                        }
                        _ => DirectAbstract::Unknown,
                    };
                }
                Op::Release(reg) => {
                    state.registers[reg as usize] = DirectAbstract::Unknown;
                }
                Op::Jump(target) => {
                    state.pc = target as usize;
                    continue;
                }
                Op::JumpIfFalse(reg, target) | Op::JumpIfTrue(reg, target) => {
                    let DirectAbstract::Predicate(predicate) = state.registers[reg as usize] else {
                        break;
                    };
                    let taken_value = matches!(op, Op::JumpIfTrue(..));
                    let mut taken = state.clone();
                    taken.pc = target as usize;
                    taken.conditions.push(DirectCondition {
                        branch: state.pc,
                        predicate,
                        expected: taken_value,
                    });
                    pending.push(taken);
                    state.conditions.push(DirectCondition {
                        branch: state.pc,
                        predicate,
                        expected: !taken_value,
                    });
                }
                Op::Return(reg) => {
                    let result = match state.registers[reg as usize] {
                        DirectAbstract::Scalar(value) => DirectConstant::Scalar(value),
                        DirectAbstract::EmptyTree(schema) => DirectConstant::EmptyTree(schema),
                        _ => break,
                    };
                    let path_conditions = state.conditions.clone();
                    let positive_variants = state
                        .conditions
                        .iter()
                        .filter_map(
                            |condition| match (&condition.predicate, condition.expected) {
                                (DirectPredicate::Variant { param, id, variant }, true) => {
                                    Some((*param, *id, *variant))
                                }
                                _ => None,
                            },
                        )
                        .collect::<Vec<_>>();
                    state.conditions.retain(|condition| {
                        condition.expected
                            || !matches!(
                                &condition.predicate,
                                DirectPredicate::Variant { param, id, variant }
                                    if positive_variants.iter().any(
                                        |(positive_param, positive_id, positive_variant)| {
                                            param == positive_param
                                                && id == positive_id
                                                && variant != positive_variant
                                        }
                                    )
                            )
                    });
                    let summary = DirectGuardedReturn {
                        conditions: state.conditions,
                        path_conditions,
                        result,
                    };
                    let safe_negative_variants = summary.conditions.iter().all(|condition| {
                        condition.expected
                            || !matches!(condition.predicate, DirectPredicate::Variant { .. })
                            || summary.conditions.iter().any(|positive| {
                                positive.expected
                                    && matches!(
                                        (&condition.predicate, &positive.predicate),
                                        (
                                            DirectPredicate::Variant { param, .. },
                                            DirectPredicate::Variant {
                                                param: positive,
                                                ..
                                            }
                                        ) if param == positive
                                    )
                            })
                    });
                    if safe_negative_variants && !summaries.contains(&summary) {
                        summaries.push(summary);
                    }
                    break;
                }
                _ => break,
            }
            state.pc = next;
        }
    }
    summaries
}

fn fused_struct_projects(
    body: &Body,
    program: &Program,
    kinds: &[Option<ScalarKind>],
    native: &[bool],
    entries: &[bool],
    covered: &mut [bool],
) -> (Vec<Option<FusedStruct>>, Vec<bool>) {
    fn scalar_shuffle(
        body: &Body,
        program: &Program,
        kinds: &[Option<ScalarKind>],
        pc: usize,
        forbidden: [Reg; 2],
    ) -> bool {
        let (dst, src) = match body.code[pc] {
            Op::Assign(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            )
            | Op::Load(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            )
            | Op::Store(
                Place {
                    root: Root::Local(dst),
                    path: 0,
                },
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => (dst, src),
            _ => return false,
        };
        !forbidden.contains(&dst)
            && !forbidden.contains(&src)
            && !body.cells.contains(&dst)
            && !body.cells.contains(&src)
            && scalar_kind_at(body, program, kinds, pc, src).is_some()
    }

    let mut fused = vec![None; body.code.len()];
    let mut skipped = vec![false; body.code.len()];
    for pc in 0..body.code.len() {
        if covered[pc] {
            continue;
        }
        let Op::Call(construct, Callee::Struct(id), start, count, 0) = body.code[pc] else {
            continue;
        };
        let Some(store_pc) = pc.checked_add(1) else {
            continue;
        };
        let Some(Op::Store(
            Place {
                root: Root::Local(local),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(stored),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        )) = body.code.get(store_pc).copied()
        else {
            continue;
        };
        if stored != construct {
            continue;
        }

        for middle in 0..=1 {
            let project_pc = pc + 2 + middle;
            let Some(Op::Load(
                project,
                Operand {
                    place:
                        Place {
                            root: Root::Local(source),
                            path,
                        },
                    mode: OperandMode::Move,
                },
            )) = body.code.get(project_pc).copied()
            else {
                continue;
            };
            let Some(field) = selected_field(program, path) else {
                continue;
            };
            let release_pc = project_pc + 1;
            if source != local
                || field >= count
                || body.code.get(release_pc) != Some(&Op::Release(local))
                || [construct, local].contains(&project)
                || (pc..=release_pc).any(|at| !native[at] || covered[at])
                || (store_pc..=release_pc).any(|at| entries[at] || !fallthrough_only(body, at))
                || (middle == 1 && !scalar_shuffle(body, program, kinds, pc + 2, [local, project]))
            {
                continue;
            }
            fused[pc] = Some(FusedStruct {
                project,
                construct,
                local,
                start,
                count,
                id,
                field,
                shuffle: (middle == 1).then_some(pc + 2),
                next: release_pc + 1,
            });
            covered[pc..=release_pc].fill(true);
            skipped[store_pc..=release_pc].fill(true);
            break;
        }
    }
    (fused, skipped)
}

fn declare_helpers(module: &mut JITModule) -> Result<NativeHelpers, String> {
    let pointer = module.target_config().pointer_type();
    let mut construct = module.make_signature();
    construct.params.push(AbiParam::new(pointer));
    for _ in 0..4 {
        construct.params.push(AbiParam::new(types::I32));
    }
    construct.returns.push(AbiParam::new(types::I32));

    let mut field = module.make_signature();
    field.params.push(AbiParam::new(pointer));
    field.params.push(AbiParam::new(types::I32));
    field.params.push(AbiParam::new(types::I32));
    field.params.push(AbiParam::new(pointer));
    field.params.push(AbiParam::new(types::I32));
    field.params.push(AbiParam::new(types::I32));
    field.returns.push(AbiParam::new(types::I32));

    let mut construct_project = module.make_signature();
    construct_project.params.push(AbiParam::new(pointer));
    for _ in 0..7 {
        construct_project.params.push(AbiParam::new(types::I32));
    }
    construct_project.returns.push(AbiParam::new(types::I32));

    let mut construct_enum = module.make_signature();
    construct_enum.params.push(AbiParam::new(pointer));
    for _ in 0..5 {
        construct_enum.params.push(AbiParam::new(types::I32));
    }
    construct_enum.returns.push(AbiParam::new(types::I32));

    let mut construct_pair = module.make_signature();
    construct_pair.params.push(AbiParam::new(pointer));
    for _ in 0..10 {
        construct_pair.params.push(AbiParam::new(types::I32));
    }
    construct_pair.returns.push(AbiParam::new(types::I32));

    let mut three_registers = module.make_signature();
    three_registers.params.push(AbiParam::new(pointer));
    for _ in 0..3 {
        three_registers.params.push(AbiParam::new(types::I32));
    }
    three_registers.returns.push(AbiParam::new(types::I32));

    let mut clone_object = module.make_signature();
    clone_object.params.push(AbiParam::new(pointer));
    clone_object.params.push(AbiParam::new(types::I32));
    clone_object.params.push(AbiParam::new(types::I32));
    clone_object.returns.push(AbiParam::new(types::I32));

    let mut new_object = module.make_signature();
    new_object.params.push(AbiParam::new(pointer));
    new_object.params.push(AbiParam::new(types::I32));
    new_object.returns.push(AbiParam::new(types::I32));

    let mut tree_construct = module.make_signature();
    tree_construct.params.push(AbiParam::new(pointer));
    tree_construct.params.push(AbiParam::new(pointer));
    for _ in 0..5 {
        tree_construct.params.push(AbiParam::new(types::I32));
    }
    tree_construct.returns.push(AbiParam::new(types::I32));

    let mut stage_call = module.make_signature();
    stage_call.params.push(AbiParam::new(pointer));
    stage_call.params.push(AbiParam::new(pointer));
    for _ in 0..6 {
        stage_call.params.push(AbiParam::new(types::I32));
    }
    stage_call.params.push(AbiParam::new(pointer));
    for _ in 0..3 {
        stage_call.params.push(AbiParam::new(types::I32));
    }

    Ok(NativeHelpers {
        construct_struct: module
            .declare_function(STRUCT_HELPER, Linkage::Import, &construct)
            .map_err(|error| error.to_string())?,
        construct_project: module
            .declare_function(STRUCT_PROJECT_HELPER, Linkage::Import, &construct_project)
            .map_err(|error| error.to_string())?,
        construct_enum: module
            .declare_function(ENUM_HELPER, Linkage::Import, &construct_enum)
            .map_err(|error| error.to_string())?,
        construct_pair: module
            .declare_function(AGGREGATE_PAIR_HELPER, Linkage::Import, &construct_pair)
            .map_err(|error| error.to_string())?,
        field: module
            .declare_function(FIELD_HELPER, Linkage::Import, &field)
            .map_err(|error| error.to_string())?,
        list_push: module
            .declare_function(LIST_PUSH_HELPER, Linkage::Import, &construct)
            .map_err(|error| error.to_string())?,
        clone_object: module
            .declare_function(CLONE_HELPER, Linkage::Import, &clone_object)
            .map_err(|error| error.to_string())?,
        list_read: module
            .declare_function(LIST_READ_HELPER, Linkage::Import, &construct)
            .map_err(|error| error.to_string())?,
        list_write: module
            .declare_function(LIST_WRITE_HELPER, Linkage::Import, &three_registers)
            .map_err(|error| error.to_string())?,
        list_new: module
            .declare_function(LIST_NEW_HELPER, Linkage::Import, &new_object)
            .map_err(|error| error.to_string())?,
        map_new: module
            .declare_function(MAP_NEW_HELPER, Linkage::Import, &new_object)
            .map_err(|error| error.to_string())?,
        map_read: module
            .declare_function(MAP_READ_HELPER, Linkage::Import, &construct)
            .map_err(|error| error.to_string())?,
        map_write: module
            .declare_function(MAP_WRITE_HELPER, Linkage::Import, &construct)
            .map_err(|error| error.to_string())?,
        is_variant: module
            .declare_function(IS_VARIANT_HELPER, Linkage::Import, &construct)
            .map_err(|error| error.to_string())?,
        release: module
            .declare_function(RELEASE_HELPER, Linkage::Import, &new_object)
            .map_err(|error| error.to_string())?,
        closure: module
            .declare_function(CLOSURE_HELPER, Linkage::Import, &three_registers)
            .map_err(|error| error.to_string())?,
        iter_len: module
            .declare_function(ITER_LEN_HELPER, Linkage::Import, &clone_object)
            .map_err(|error| error.to_string())?,
        iter_elem: module
            .declare_function(ITER_ELEM_HELPER, Linkage::Import, &three_registers)
            .map_err(|error| error.to_string())?,
        task_join: module
            .declare_function(TASK_JOIN_HELPER, Linkage::Import, &clone_object)
            .map_err(|error| error.to_string())?,
        tree_construct: module
            .declare_function(TREE_CONSTRUCT_HELPER, Linkage::Import, &tree_construct)
            .map_err(|error| error.to_string())?,
        stage_call: module
            .declare_function(STAGE_CALL_HELPER, Linkage::Import, &stage_call)
            .map_err(|error| error.to_string())?,
        spawn: module
            .declare_function(SPAWN_HELPER, Linkage::Import, &three_registers)
            .map_err(|error| error.to_string())?,
    })
}

/// A direct call's entry: the state, the fuel and call allowance left, each
/// argument's value and, for a tagged parameter, its tag, then the
/// callee's register window and the exit record, which only exits use. It
/// returns the result and a word holding the result's tag and the fuel left
/// above it. Direct calls happen only between compiled bodies, so they pass
/// everything they can in registers.
fn direct_signature(module: &JITModule, kinds: &[DirectParameterKind]) -> Signature {
    let pointer = module.target_config().pointer_type();
    let mut signature = Signature::new(isa::CallConv::Tail);
    signature.params.push(AbiParam::new(pointer));
    signature.params.push(AbiParam::new(types::I32));
    signature.params.push(AbiParam::new(types::I32));
    for kind in kinds {
        signature.params.push(AbiParam::new(types::I64));
        if *kind == DirectParameterKind::Tagged {
            signature.params.push(AbiParam::new(types::I64));
        }
    }
    signature.params.push(AbiParam::new(pointer));
    signature.params.push(AbiParam::new(pointer));
    signature.returns.push(AbiParam::new(types::I64));
    signature.returns.push(AbiParam::new(types::I64));
    signature
}

struct BodyCompile<'a> {
    id: BodyId,
    function: cranelift::module::FuncId,
    direct_functions: &'a [Option<cranelift::module::FuncId>],
    machine_stride: usize,
    /// Whether this compiles the body's direct call entry rather than its
    /// resumable entry.
    direct_entry: bool,
    /// Where the body's direct call entry hands its frame to the resumable
    /// entry, which must resume there.
    handoffs: &'a [usize],
    body: &'a Body,
    program: &'a Program,
    tree_schemas: &'a [TreeSchema],
    tree_schema_tags: &'a [Vec<u8>],
    direct_parameter_kinds: &'a [Vec<DirectParameterKind>],
    tree_results: &'a [bool],
    guarded_returns: &'a [Vec<DirectGuardedReturn>],
    kinds: &'a [Option<ScalarKind>],
    native: &'a [bool],
    entries: &'a [bool],
    direct: bool,
    tree_read_only: bool,
}

/// A compiled function: the instructions a direct entry handed to the
/// resumable entry, the direct frame's size, and each instruction's guarded
/// loop region.
struct CompiledFunction {
    handoffs: Vec<usize>,
    frame: usize,
    guard_regions: Vec<Option<u32>>,
}

/// The registers of `body` that can share a compact object with another
/// register: parameters, which a caller may pass as borrows of one owner, and
/// the destination and owner of every borrow.
fn aliasable_registers(body: &Body) -> Vec<bool> {
    let mut aliasable = vec![false; body.registers as usize];
    aliasable[..body.param_count() as usize].fill(true);
    for op in &body.code {
        if let Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(owner),
                        path: 0,
                    },
                mode: OperandMode::Borrow,
            },
        ) = *op
        {
            aliasable[dst as usize] = true;
            aliasable[owner as usize] = true;
        }
    }
    aliasable
}

fn compile_body(
    module: &mut JITModule,
    helpers: &NativeHelpers,
    observe: &mut dyn FnMut(BodyId, &cranelift::codegen::ir::Function),
    plan: BodyCompile<'_>,
) -> Result<CompiledFunction, String> {
    let BodyCompile {
        id: body_id,
        function: id,
        direct_functions,
        machine_stride,
        direct_entry,
        handoffs,
        body,
        program,
        tree_schemas,
        tree_schema_tags,
        direct_parameter_kinds,
        tree_results,
        guarded_returns,
        kinds,
        native,
        entries,
        direct,
        tree_read_only,
    } = plan;
    let sign = SignFacts::analyze(body, program);
    let guards = RangeGuards::analyze(body, program);
    let list_guards = native_list_guards(body, program, native, &sign);
    let aliasable = aliasable_registers(body);
    let mut resumable = native_resume_points(body, native, entries);
    let mut handoffs = handoffs.to_vec();
    for &pc in &handoffs {
        resumable[pc] = true;
    }
    let guarded_entries = guarded_loop_entries(body, native, &resumable, &list_guards);
    // A direct body lowers constructions as trees, which neither fused struct
    // projections nor fused pairs describe.
    let mut covered = vec![false; body.code.len()];
    let (fused_structs, struct_skipped) = if direct {
        (vec![None; body.code.len()], vec![false; body.code.len()])
    } else {
        fused_struct_projects(body, program, kinds, native, entries, &mut covered)
    };
    let (fused_pairs, pair_skipped) = if direct {
        (vec![None; body.code.len()], vec![false; body.code.len()])
    } else {
        fused_aggregate_pairs(body, native, entries, &mut covered)
    };
    let (fused_tree_wrappers, wrapper_skipped) = if direct {
        fused_tree_wrappers(
            body,
            program,
            kinds,
            native,
            entries,
            tree_schemas,
            tree_schema_tags,
            &mut covered,
        )
    } else {
        (vec![None; body.code.len()], vec![false; body.code.len()])
    };
    let mut skipped: Vec<_> = struct_skipped
        .into_iter()
        .zip(pair_skipped)
        .zip(wrapper_skipped)
        .map(|((structure, pair), wrapper)| structure || pair || wrapper)
        .collect();
    let mut fused_list_reads = vec![false; body.code.len()];
    for pc in 0..body.code.len().saturating_sub(1) {
        let Op::ReadPath(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy,
            },
        ) = body.code[pc]
        else {
            continue;
        };
        if native[pc]
            && native[pc + 1]
            && !covered[pc]
            && !covered[pc + 1]
            && !entries[pc + 1]
            && list_index(program, path).is_some()
            && body.code[pc + 1] == Op::Release(src)
            && dst != src
            && matches!(
                unique_reaching_assignment(body, program, pc, src),
                Some((
                    _,
                    Op::Load(
                        _,
                        Operand {
                            place: Place { path: 0, .. },
                            mode: OperandMode::Move
                        }
                    )
                ))
            )
        {
            fused_list_reads[pc] = true;
            skipped[pc + 1] = true;
            covered[pc] = true;
            covered[pc + 1] = true;
        }
    }
    let live_in = crate::vm::memory::live_in(program, body);
    let preserved = preserved_registers(body, program);
    let initialized = initialized_registers(body, program);
    let unwind = abnormal_cleanup_publication(body, program, &preserved, &initialized)?;
    let spill_at: Vec<Vec<bool>> =
        live_in
            .iter()
            .zip(&preserved)
            .enumerate()
            .map(|(pc, (live, preserved))| {
                live.iter()
                    .zip(preserved)
                    .enumerate()
                    .map(|(reg, (live, preserved))| {
                        *live
                            || *preserved
                            || (body.params.get(reg).is_some_and(|param| {
                                param.mode == crate::vm::code::ParamMode::Inout
                            }) && initialized[pc].as_ref().is_some_and(|state| state[reg]))
                    })
                    .collect()
            })
            .collect();
    let pointer = module.target_config().pointer_type();
    let signature = if direct_entry {
        direct_signature(module, &direct_parameter_kinds[body_id.0 as usize])
    } else {
        let mut signature = module.make_signature();
        signature.params.push(AbiParam::new(pointer));
        signature.params.push(AbiParam::new(pointer));
        signature.params.push(AbiParam::new(pointer));
        signature
    };
    let mut context = module.make_context();
    context.func.signature = signature;
    context.func.name = UserFuncName::user(0, id.as_u32());
    let mut field_paths = HashMap::new();
    for (pc, op) in body.code.iter().enumerate() {
        let Op::Load(
            _,
            Operand {
                place: Place { path, .. },
                ..
            },
        ) = op
        else {
            continue;
        };
        if !native[pc] || field_paths.contains_key(path) {
            continue;
        }
        let Some(fields) = field_path(program, *path) else {
            continue;
        };
        let count = u32::try_from(fields.len()).map_err(|_| "field path count exceeds u32")?;
        let bytes = fields
            .len()
            .checked_mul(size_of::<u32>())
            .ok_or("field path byte count overflow")?;
        let mut contents = Vec::with_capacity(bytes);
        for field in fields {
            let Proj::Field(field) = field else {
                unreachable!()
            };
            contents.extend_from_slice(&field.to_ne_bytes());
        }
        let data = module
            .declare_anonymous_data(false, false)
            .map_err(|error| error.to_string())?;
        let mut description = DataDescription::new();
        description.define(contents.into_boxed_slice());
        description.set_align(align_of::<u32>() as u64);
        module
            .define_data(data, &description)
            .map_err(|error| error.to_string())?;
        let global = module.declare_data_in_func(data, &mut context.func);
        // Data segments are mapped apart from code, so the address is absolute.
        if let cranelift::codegen::ir::GlobalValueData::Symbol { colocated, .. } =
            &mut context.func.global_values[global]
        {
            *colocated = false;
        }
        field_paths.insert(*path, (global, count));
    }
    let mut function_context = cranelift::frontend::FunctionBuilderContext::new();
    {
        let mut builder = FunctionBuilder::new(&mut context.func, &mut function_context);
        let entry = builder.create_block();
        let mut leaders: Vec<_> = entries
            .iter()
            .zip(&guarded_entries)
            .zip(&resumable)
            .map(|((entry, guarded), resumable)| *entry || *guarded || *resumable)
            .collect();
        if !leaders.is_empty() {
            leaders[0] = true;
        }
        for (pc, op) in body.code.iter().copied().enumerate() {
            match op {
                Op::Jump(target) | Op::IncrementInt(_, target) => {
                    leaders[target as usize] = true;
                    if let Some(leader) = leaders.get_mut(pc + 1) {
                        *leader = true;
                    }
                }
                Op::JumpIfFalse(_, target)
                | Op::JumpIfTrue(_, target)
                | Op::JumpIfIntGe(_, _, target) => {
                    leaders[target as usize] = true;
                    leaders[pc + 1] = true;
                }
                Op::Return(_) | Op::Panic(_) | Op::Unreachable => {
                    if let Some(leader) = leaders.get_mut(pc + 1) {
                        *leader = true;
                    }
                }
                Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), _, _, 0) | Op::Spawn(..) => {
                    if let Some(leader) = leaders.get_mut(pc + 1) {
                        *leader = true;
                    }
                }
                _ => {}
            }
            if !native[pc] {
                leaders[pc] = true;
                if let Some(leader) = leaders.get_mut(pc + 1) {
                    *leader = true;
                }
            }
        }
        for (pc, fused) in fused_tree_wrappers.iter().enumerate() {
            if fused.is_some()
                && let Some(continuation) = leaders.get_mut(pc + 3)
            {
                *continuation = true;
            }
        }
        let mut current = None;
        let blocks: Vec<_> = leaders
            .into_iter()
            .map(|leader| {
                if leader || current.is_none() {
                    current = Some(builder.create_block());
                }
                current.expect("the first instruction starts a block")
            })
            .collect();
        let entry_blocks: Vec<_> = resumable
            .iter()
            .zip(&guarded_entries)
            .map(|(resumable, guarded)| {
                (!direct_entry && (*resumable || *guarded)).then(|| builder.create_block())
            })
            .collect();
        let guarded_blocks: Vec<_> = entry_blocks
            .iter()
            .zip(&guarded_entries)
            .map(|(block, guarded)| block.filter(|_| *guarded))
            .collect();
        let mut headers = vec![false; body.code.len()];
        for (pc, op) in body.code.iter().copied().enumerate() {
            if let Op::Jump(target)
            | Op::IncrementInt(_, target)
            | Op::JumpIfFalse(_, target)
            | Op::JumpIfTrue(_, target)
            | Op::JumpIfIntGe(_, _, target) = op
                && target as usize <= pc
            {
                headers[target as usize] = true;
            }
        }
        let preheaders: Vec<_> = headers
            .iter()
            .map(|header| header.then(|| builder.create_block()))
            .collect();
        let targets = Targets {
            blocks: &blocks,
            preheaders: &preheaders,
            guarded: &guarded_blocks,
            regions: &list_guards.regions,
        };
        builder.switch_to_block(entry);
        builder.append_block_params_for_function_params(entry);
        let state = builder.block_params(entry)[0];
        let tree_fields = if direct && tree_read_only {
            let view = builder.ins().iadd_imm_s(state, i64::from(STATE_TREE_VIEW));
            Some(
                builder
                    .ins()
                    .load(pointer, MemFlagsData::trusted(), view, TREE_FIELDS),
            )
        } else {
            None
        };
        let params = builder.block_params(entry).to_vec();
        let (register_base, exit) = if direct_entry {
            (params[params.len() - 2], params[params.len() - 1])
        } else {
            (params[1], params[2])
        };
        let allowance = direct_entry.then(|| params[2]);
        let regs = NativeRegisters::new(
            &mut builder,
            NativeRegisterInit {
                base: register_base,
                exit,
                body_id,
                count: body.registers,
                published: spill_at,
                unwind,
                direct_entry: direct_entry.then(|| DirectEntry {
                    fuel: params[1],
                    arguments: &params[3..params.len() - 2],
                    kinds: &direct_parameter_kinds[body_id.0 as usize],
                }),
            },
        );
        let spill_at = &regs.published;
        let helper_refs = NativeHelperRefs {
            construct_struct: module.declare_func_in_func(helpers.construct_struct, builder.func),
            construct_project: module.declare_func_in_func(helpers.construct_project, builder.func),
            construct_enum: module.declare_func_in_func(helpers.construct_enum, builder.func),
            construct_pair: module.declare_func_in_func(helpers.construct_pair, builder.func),
            field: module.declare_func_in_func(helpers.field, builder.func),
            list_push: module.declare_func_in_func(helpers.list_push, builder.func),
            clone_object: module.declare_func_in_func(helpers.clone_object, builder.func),
            list_read: module.declare_func_in_func(helpers.list_read, builder.func),
            list_write: module.declare_func_in_func(helpers.list_write, builder.func),
            list_new: module.declare_func_in_func(helpers.list_new, builder.func),
            map_new: module.declare_func_in_func(helpers.map_new, builder.func),
            map_read: module.declare_func_in_func(helpers.map_read, builder.func),
            map_write: module.declare_func_in_func(helpers.map_write, builder.func),
            is_variant: module.declare_func_in_func(helpers.is_variant, builder.func),
            release: module.declare_func_in_func(helpers.release, builder.func),
            closure: module.declare_func_in_func(helpers.closure, builder.func),
            iter_len: module.declare_func_in_func(helpers.iter_len, builder.func),
            iter_elem: module.declare_func_in_func(helpers.iter_elem, builder.func),
            task_join: module.declare_func_in_func(helpers.task_join, builder.func),
            tree_construct: module.declare_func_in_func(helpers.tree_construct, builder.func),
            stage_call: module.declare_func_in_func(helpers.stage_call, builder.func),
            spawn: module.declare_func_in_func(helpers.spawn, builder.func),
        };
        let direct_functions = direct_functions
            .iter()
            .copied()
            .map(|function| {
                function.map(|function| {
                    let reference = module.declare_func_in_func(function, builder.func);
                    // The JIT allocates each function's code wherever memory is
                    // free, so a direct call may need more than a near reach.
                    builder.func.dfg.ext_funcs[reference].colocated = false;
                    reference
                })
            })
            .collect::<Vec<_>>();
        let emit = EmitContext {
            state,
            regs: &regs,
            exit,
            tree_fields,
            helpers: helper_refs,
            body,
            guarded_lists: &list_guards.lists,
            guarded_borrows: &list_guards.borrows,
            aliasable: &aliasable,
            sign: &sign,
            guards: &guards,
            program,
            field_paths: &field_paths,
            tree_schemas,
            tree_schema_tags,
            direct_parameter_kinds,
            tree_results,
            guarded_returns,
            kinds,
            spill_at,
            fused_structs: &fused_structs,
            fused_pairs: &fused_pairs,
            fused_tree_wrappers: &fused_tree_wrappers,
            fused_list_reads: &fused_list_reads,
            direct_functions: &direct_functions,
            allowance,
            machine_stride,
            entries,
            direct,
        };
        if blocks.is_empty() {
            return Err(format!("body {} has no instructions", body_id.0));
        }
        if direct_entry {
            builder.ins().jump(preheaders[0].unwrap_or(blocks[0]), &[]);
        } else {
            let invalid = builder.create_block();
            let pc = builder
                .ins()
                .load(types::I32, MemFlagsData::trusted(), exit, EXIT_PC);
            let mut dispatch = Switch::new();
            for (pc, block) in entry_blocks.iter().enumerate() {
                if let Some(block) = block.filter(|_| resumable[pc]) {
                    dispatch.set_entry(pc as u128, block);
                }
            }
            dispatch.emit(&mut builder, pc, invalid);

            builder.switch_to_block(invalid);
            let status = builder.ins().iconst(types::I32, STATUS_INVALID_PC as i64);
            store_exit(&mut builder, exit, EXIT_STATUS, status);
            regs.return_control(&mut builder);
        }

        for (pc, block) in entry_blocks.iter().copied().enumerate() {
            let Some(block) = block else {
                continue;
            };
            builder.switch_to_block(block);
            for reg in 0..body.registers {
                if let Some(initialized) = &initialized[pc]
                    && initialized[reg as usize]
                    && spill_at[pc][reg as usize]
                    && let Some(kind) = direct_scalar_kind_at(emit, pc, reg)
                {
                    let tag = builder.ins().iconst(types::I64, kind.tag());
                    let value = load_reg(&mut builder, &regs, reg);
                    store_tagged(&mut builder, &regs, reg, value, tag);
                }
            }
            if guarded_entries[pc] {
                for guard in &list_guards.guards[list_guards.regions[pc]] {
                    emit_int_list_guard(&mut builder, emit, pc, *guard);
                }
            }
            builder
                .ins()
                .jump(preheaders[pc].unwrap_or(blocks[pc]), &[]);
        }

        for (pc, op) in body.code.iter().copied().enumerate() {
            if skipped[pc] {
                continue;
            }
            if pc == 0 || blocks[pc - 1] != blocks[pc] {
                if let Some(preheader) = preheaders[pc] {
                    builder.switch_to_block(preheader);
                    builder.ins().jump(blocks[pc], &[]);
                }
                builder.switch_to_block(blocks[pc]);
            }
            if native[pc] {
                emit_op(&mut builder, op, pc, targets, emit)?;
            } else {
                emit_vm_fallback(&mut builder, &regs, exit, pc);
            }
        }
        builder.seal_all_blocks();
        builder.finalize(module.target_config());
        handoffs = regs.handoffs.take();
    }
    remove_trivial_block_params(&mut context.func);
    observe(body_id, &context.func);
    module
        .define_function(id, &mut context)
        .map_err(|error| format!("{error:?}"))?;
    let frame = context
        .compiled_code()
        .and_then(|code| code.buffer.frame_layout())
        .map_or(0, |layout| layout.frame_to_fp_offset as usize);
    let guard_regions = list_guards
        .regions
        .iter()
        .map(|&region| {
            (!list_guards.guards[region].is_empty())
                .then(|| u32::try_from(region).expect("a body's loop regions fit u32"))
        })
        .collect();
    Ok(CompiledFunction {
        handoffs,
        frame: frame + NATIVE_FRAME_SETUP,
        guard_regions,
    })
}

/// Removes each block parameter that every edge sets to one value, or to one
/// constant, apart from edges that pass the parameter back to itself. Sealing
/// every block after emission leaves such trivial phis behind, and a loop
/// header that kept them would carry loop-invariant registers and tags across
/// its back edge. A branch on a constant becomes a jump first, and the blocks
/// it no longer reaches go, so an edge that never runs cannot keep a phi.
fn remove_trivial_block_params(function: &mut cranelift::codegen::ir::Function) {
    use cranelift::codegen::cursor::{Cursor, FuncCursor};
    use cranelift::codegen::ir::{BlockArg, Inst, InstBuilder, InstructionData, Opcode, ValueDef};

    let constant = |function: &cranelift::codegen::ir::Function, value: Value| {
        let dfg = &function.dfg;
        match dfg.value_def(dfg.resolve_aliases(value)) {
            ValueDef::Result(inst, 0) => match dfg.insts[inst] {
                InstructionData::UnaryImm {
                    opcode: Opcode::Iconst,
                    imm,
                } => Some(imm.bits()),
                _ => None,
            },
            _ => None,
        }
    };
    let blocks: Vec<_> = function.layout.blocks().collect();
    for &block in &blocks {
        let Some(inst) = function.layout.last_inst(block) else {
            continue;
        };
        let InstructionData::Brif {
            arg,
            blocks: [then, otherwise],
            ..
        } = function.dfg.insts[inst]
        else {
            continue;
        };
        let Some(condition) = constant(function, arg) else {
            continue;
        };
        let call = if condition != 0 { then } else { otherwise };
        let pool = &function.dfg.value_lists;
        let target = call.block(pool);
        let arguments: Vec<BlockArg> = call.args(pool).collect();
        function.replace(inst).jump(target, &arguments);
    }
    let mut reachable = HashSet::new();
    let mut work: Vec<_> = function.layout.entry_block().into_iter().collect();
    while let Some(block) = work.pop() {
        if !reachable.insert(block) {
            continue;
        }
        let dfg = &function.dfg;
        for inst in function.layout.block_insts(block) {
            for call in dfg.insts[inst].branch_destination(&dfg.jump_tables, &dfg.exception_tables)
            {
                work.push(call.block(&dfg.value_lists));
            }
        }
    }
    for block in blocks {
        if reachable.contains(&block) {
            continue;
        }
        while let Some(inst) = function.layout.last_inst(block) {
            function.layout.remove_inst(inst);
        }
        function.layout.remove_block(block);
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Source {
        Value(Value),
        Constant(i64),
    }

    let entry = function.layout.entry_block();
    loop {
        let mut edges: HashMap<Block, Vec<(Inst, usize)>> = HashMap::new();
        for block in function.layout.blocks() {
            for inst in function.layout.block_insts(block) {
                let dfg = &function.dfg;
                for (index, call) in dfg.insts[inst]
                    .branch_destination(&dfg.jump_tables, &dfg.exception_tables)
                    .iter()
                    .enumerate()
                {
                    edges
                        .entry(call.block(&dfg.value_lists))
                        .or_default()
                        .push((inst, index));
                }
            }
        }
        let mut changed = false;
        let blocks: Vec<_> = function.layout.blocks().collect();
        for block in blocks {
            let Some(incoming) = edges.get(&block).filter(|_| Some(block) != entry) else {
                continue;
            };
            let params = function.dfg.block_params(block).to_vec();
            for (index, param) in params.into_iter().enumerate().rev() {
                let dfg = &function.dfg;
                let mut single = None;
                let trivial = incoming.iter().all(|&(inst, edge)| {
                    let call = dfg.insts[inst]
                        .branch_destination(&dfg.jump_tables, &dfg.exception_tables)[edge];
                    let Some(BlockArg::Value(argument)) = call.args(&dfg.value_lists).nth(index)
                    else {
                        return false;
                    };
                    let argument = dfg.resolve_aliases(argument);
                    if argument == param {
                        return true;
                    }
                    let source = match dfg.value_def(argument) {
                        ValueDef::Result(inst, 0) => match dfg.insts[inst] {
                            InstructionData::UnaryImm {
                                opcode: Opcode::Iconst,
                                imm,
                            } => Source::Constant(imm.bits()),
                            _ => Source::Value(argument),
                        },
                        _ => Source::Value(argument),
                    };
                    *single.get_or_insert(source) == source
                });
                let Some(source) = single.filter(|_| trivial) else {
                    continue;
                };
                for &(inst, edge) in incoming {
                    let dfg = &mut function.dfg;
                    dfg.insts[inst]
                        .branch_destination_mut(&mut dfg.jump_tables, &mut dfg.exception_tables)
                        [edge]
                        .remove(index, &mut dfg.value_lists);
                }
                let ty = function.dfg.value_type(param);
                function.dfg.remove_block_param(param);
                let replacement = match source {
                    Source::Value(value) => value,
                    Source::Constant(bits) => FuncCursor::new(function)
                        .at_first_insertion_point(block)
                        .ins()
                        .iconst(ty, bits),
                };
                function.dfg.change_to_alias(param, replacement);
                changed = true;
            }
        }
        if !changed {
            return;
        }
    }
}

fn emit_op(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    pc: usize,
    targets: Targets<'_>,
    context: EmitContext<'_>,
) -> Result<(), String> {
    let EmitContext {
        state,
        regs,
        exit,
        helpers,
        program,
        kinds,
        fused_structs,
        ..
    } = context;
    // A fused instruction continues after the last instruction it covers.
    let continue_at = |builder: &mut FunctionBuilder<'_>, at: usize| -> Result<(), String> {
        let block = targets
            .get(pc, at)
            .ok_or_else(|| format!("instruction {pc} falls off the end of its body"))?;
        if block != targets.blocks[pc] {
            builder.ins().jump(block, &[]);
        }
        Ok(())
    };
    let next = |builder: &mut FunctionBuilder<'_>| continue_at(builder, pc + 1);
    if let Some(fused) = context.fused_tree_wrappers[pc] {
        emit_tree_construct_schema(
            builder,
            context,
            pc,
            fused.final_dst,
            fused.start,
            fused.count,
            fused.schema,
        );
        clear_reg(builder, regs, fused.inner_dst);
        clear_reg(builder, regs, fused.intermediate);
        let continuation = targets
            .get(pc, pc + 3)
            .ok_or_else(|| format!("fused aggregate at {pc} falls off the end of its body"))?;
        builder.ins().jump(continuation, &[]);
        return Ok(());
    }
    if let Some(fused) = context.fused_pairs[pc] {
        let encode = |kind| match kind {
            PackedKind::Struct(id) => (0_i64, id.0 as i64, 0_i64),
            PackedKind::Enum(id, variant) => (1_i64, id.0 as i64, variant as i64),
        };
        let (first_tag, first_id, first_variant) = encode(fused.first);
        let (second_tag, second_id, second_variant) = encode(fused.second);
        let args = [
            state,
            builder.ins().iconst(types::I32, fused.final_dst as i64),
            builder.ins().iconst(types::I32, fused.source as i64),
            builder.ins().iconst(types::I32, fused.first_dst as i64),
            builder.ins().iconst(types::I32, fused.intermediate as i64),
            builder.ins().iconst(types::I32, first_tag),
            builder.ins().iconst(types::I32, first_id),
            builder.ins().iconst(types::I32, first_variant),
            builder.ins().iconst(types::I32, second_tag),
            builder.ins().iconst(types::I32, second_id),
            builder.ins().iconst(types::I32, second_variant),
        ];
        let affected = [
            fused.final_dst,
            fused.source,
            fused.first_dst,
            fused.intermediate,
        ];
        let slow = builder.create_block();
        let candidate = builder.create_block();
        let fast = builder.create_block();
        let joined = builder.create_block();
        let tag = load_tag(builder, regs, fused.source);
        let packed = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_PACKED_OBJECT);
        builder.ins().brif(packed, candidate, &[], slow, &[]);

        builder.switch_to_block(candidate);
        let view = load_reg(builder, regs, fused.source);
        let pointer = builder.func.dfg.value_type(state);
        let view_pointer = resize_integer(builder, view, pointer);
        let len = builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), view_pointer, VIEW_LEN);
        let capacity = builder.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            view_pointer,
            VIEW_CAPACITY,
        );
        let root = builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), view_pointer, VIEW_ROOT);
        let next_len = builder.ins().iadd_imm_s(len, 2);
        let room = builder
            .ins()
            .icmp(IntCC::UnsignedLessThanOrEqual, next_len, capacity);
        let handle_room = builder.ins().icmp_imm_s(
            IntCC::UnsignedLessThanOrEqual,
            next_len,
            i64::from(u32::MAX),
        );
        let room = builder.ins().band(room, handle_room);
        let root_valid = builder.ins().icmp(IntCC::UnsignedLessThan, root, len);
        let room = builder.ins().band(room, root_valid);
        builder.ins().brif(room, fast, &[], slow, &[]);

        builder.switch_to_block(fast);
        let data = builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), view_pointer, VIEW_DATA);
        let offset = resize_integer(builder, len, pointer);
        let offset = builder
            .ins()
            .imul_imm_s(offset, size_of::<PackedNode>() as i64);
        let first = builder.ins().iadd(data, offset);
        let second = builder
            .ins()
            .iadd_imm_s(first, size_of::<PackedNode>() as i64);
        let len32 = builder.ins().ireduce(types::I32, len);
        let first_child = builder.ins().ireduce(types::I32, root);
        for (node, tag, id, variant, child) in [
            (first, first_tag, first_id, first_variant, first_child),
            (second, second_tag, second_id, second_variant, len32),
        ] {
            for (offset, value) in [
                (0, builder.ins().iconst(types::I32, tag)),
                (4, builder.ins().iconst(types::I32, id)),
                (8, builder.ins().iconst(types::I32, variant)),
                (12, child),
            ] {
                builder
                    .ins()
                    .store(MemFlagsData::trusted(), value, node, offset);
            }
        }
        builder
            .ins()
            .store(MemFlagsData::trusted(), next_len, view_pointer, VIEW_LEN);
        let next_root = builder.ins().iadd_imm_s(next_len, -1);
        builder
            .ins()
            .store(MemFlagsData::trusted(), next_root, view_pointer, VIEW_ROOT);
        let dirty = builder.ins().iconst(types::I64, 1);
        builder
            .ins()
            .store(MemFlagsData::trusted(), dirty, view_pointer, VIEW_DIRTY);
        clear_reg(builder, regs, fused.source);
        clear_reg(builder, regs, fused.first_dst);
        clear_reg(builder, regs, fused.intermediate);
        let packed = builder.ins().iconst(types::I64, SLOT_PACKED_OBJECT);
        store_tagged(builder, regs, fused.final_dst, view, packed);
        builder.ins().jump(joined, &[]);

        builder.switch_to_block(slow);
        emit_helper_call(
            builder,
            regs,
            &affected,
            helpers.construct_pair,
            &args,
            exit,
            pc,
        );
        builder.ins().jump(joined, &[]);

        builder.switch_to_block(joined);
        continue_at(builder, pc + 3)?;
        return Ok(());
    }
    match op {
        Op::Int(dst, value) => {
            let value = builder.ins().iconst(types::I64, value);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::Float(dst, value) => {
            let value = builder.ins().iconst(types::I64, value.to_bits() as i64);
            store_reg(builder, regs, dst, value, ScalarKind::Float);
            next(builder)?;
        }
        Op::Bool(dst, value) => {
            let value = builder.ins().iconst(types::I64, i64::from(value));
            store_reg(builder, regs, dst, value, ScalarKind::Bool);
            next(builder)?;
        }
        Op::Unit(dst) => {
            let zero = builder.ins().iconst(types::I64, 0);
            store_reg(builder, regs, dst, zero, ScalarKind::Unit);
            next(builder)?;
        }
        Op::VariantRef(dst, id, variant) => {
            if context.program.enum_variant_arity(id, variant) != Some(0) {
                return Err("native VariantRef requires a declared payload-free value".into());
            }
            if context.direct {
                emit_tree_construct(
                    builder,
                    context,
                    pc,
                    dst,
                    0,
                    0,
                    PackedKind::Enum(id, variant),
                );
                next(builder)?;
                return Ok(());
            }
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, 0),
                builder.ins().iconst(types::I32, 0),
                builder.ins().iconst(types::I32, id.0 as i64),
                builder.ins().iconst(types::I32, variant as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst],
                helpers.construct_enum,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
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
            copy_reg(builder, context, pc, dst, src, false);
            next(builder)?;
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
            copy_reg(builder, context, pc, dst, src, true);
            next(builder)?;
        }
        Op::Release(reg) => {
            emit_release_register(builder, context, pc, reg);
            next(builder)?;
        }
        Op::Cleanup(dst, plan) => {
            for drop in &program.cleanups[plan as usize].entries {
                let tag = load_tag(builder, regs, drop.slot);
                let opaque = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OPAQUE);
                fallback_if(builder, regs, opaque, exit, pc);
            }
            for drop in &program.cleanups[plan as usize].entries {
                emit_release_register(builder, context, pc, drop.slot);
            }
            let zero = builder.ins().iconst(types::I64, 0);
            store_reg(builder, regs, dst, zero, ScalarKind::Unit);
            next(builder)?;
        }
        Op::Load(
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
            copy_reg(builder, context, pc, dst, src, false);
            next(builder)?;
        }
        Op::Load(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Capture(_),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => {
            next(builder)?;
        }
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Borrow,
            },
        ) => {
            if kinds[src as usize].is_some() {
                copy_reg(builder, context, pc, dst, src, false);
            } else if context.guarded_borrows[pc] {
                let view = load_reg(builder, regs, src);
                let tag = load_tag(builder, regs, src);
                let shared =
                    builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_OBJECT);
                let shared_borrowed = builder
                    .ins()
                    .iconst(types::I64, SLOT_SHARED_INT_LIST_BORROWED);
                let borrowed = builder.ins().iconst(types::I64, SLOT_INT_LIST_BORROWED);
                let borrowed = builder.ins().select(shared, shared_borrowed, borrowed);
                store_tagged(builder, regs, dst, view, borrowed);
            } else {
                borrow_reg(builder, regs, exit, pc, dst, src);
            }
            next(builder)?;
        }
        Op::Load(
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
            copy_reg(builder, context, pc, dst, src, true);
            next(builder)?;
        }
        Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => {
            copy_reg(builder, context, pc, dst, src, false);
            next(builder)?;
        }
        Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => {
            copy_reg(builder, context, pc, dst, src, true);
            next(builder)?;
        }
        Op::CheckPlace(Root::Local(_), path) if path_is_empty(program, path) => {
            next(builder)?;
        }
        Op::CheckPlace(Root::Local(root), path) => {
            let index = list_index(program, path)
                .ok_or_else(|| format!("instruction {pc} lost list-place eligibility"))?;
            emit_int_list_check(builder, context, pc, root, index);
            next(builder)?;
        }
        Op::ReadPath(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy,
            },
        ) => {
            if let Some(index) = list_index(program, path) {
                emit_int_list_read(builder, context, pc, dst, src, index);
            } else {
                let key = map_key(program, path)
                    .ok_or_else(|| format!("instruction {pc} lost map-read eligibility"))?;
                let option = map_read_option(context.body, pc, dst)
                    .ok_or_else(|| format!("instruction {pc} lost its option result"))?;
                let args = [
                    state,
                    builder.ins().iconst(types::I32, dst as i64),
                    builder.ins().iconst(types::I32, src as i64),
                    builder.ins().iconst(types::I32, key as i64),
                    builder.ins().iconst(types::I32, option.0 as i64),
                ];
                emit_helper_call(
                    builder,
                    regs,
                    &[dst, src, key],
                    helpers.map_read,
                    &args,
                    exit,
                    pc,
                );
            }
            continue_at(
                builder,
                pc + if context.fused_list_reads[pc] { 2 } else { 1 },
            )?;
        }
        Op::WritePath(
            Place {
                root: Root::Local(root),
                path,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(value),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => {
            if let Some(index) = list_index(program, path) {
                emit_int_list_write(builder, context, pc, root, index, value);
            } else {
                let key = map_key(program, path)
                    .ok_or_else(|| format!("instruction {pc} lost map-write eligibility"))?;
                emit_int_map_write(builder, context, pc, root, key, value);
            }
            next(builder)?;
        }
        Op::List(dst, _, 0) => {
            let args = [state, builder.ins().iconst(types::I32, dst as i64)];
            emit_helper_call(builder, regs, &[dst], helpers.list_new, &args, exit, pc);
            next(builder)?;
        }
        Op::Closure(dst, body, captures) => {
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, body.0 as i64),
                builder.ins().iconst(types::I32, captures as i64),
            ];
            let affected = native_regs(op, program);
            emit_helper_call(builder, regs, &affected, helpers.closure, &args, exit, pc);
            next(builder)?;
        }
        Op::Spawn(dst, src) => {
            regs.spill(builder, [dst, src]);
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, src as i64),
                builder.ins().iconst(types::I32, pc as i64),
            ];
            let call = builder.ins().call(helpers.spawn, &args);
            let status = builder.inst_results(call)[0];
            let refused = builder
                .ins()
                .icmp_imm_s(IntCC::NotEqual, status, HELPER_SUCCESS as i64);
            let handed = builder.create_block();
            let started = builder.create_block();
            builder.set_cold_block(handed);
            builder.ins().brif(refused, handed, &[], started, &[]);

            builder.switch_to_block(handed);
            regs.spill_live(builder, &context.spill_at[pc]);
            regs.spill_fuel(builder, exit);
            for (offset, value) in [
                (EXIT_PC, pc as i64),
                (EXIT_DST, dst as i64),
                (EXIT_START, src as i64),
                (EXIT_STATUS, STATUS_SPAWN as i64),
            ] {
                let value = builder.ins().iconst(types::I32, value);
                store_exit(builder, exit, offset, value);
            }
            regs.return_control(builder);

            builder.switch_to_block(started);
            regs.reload(builder, [dst, src]);
            next(builder)?;
        }
        Op::IterLen(dst, src) => {
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, src as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst, src],
                helpers.iter_len,
                &args,
                exit,
                pc,
            );
            next(builder)?;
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
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, src as i64),
                builder.ins().iconst(types::I32, at as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst, src, at],
                helpers.iter_elem,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::Call(dst, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), start, count, 0) => {
            let body = &program
                .call_body(context.body, pc, callee)
                .ok_or_else(|| format!("instruction {pc} has an invalid function"))?;
            context.direct_functions[body.0 as usize]
                .ok_or_else(|| format!("instruction {pc} lost its native target"))?;
            if program.body(*body).param_count() != count {
                return Err(format!("instruction {pc} has an invalid argument run"));
            }
            let continuation = targets
                .get(pc, pc + 1)
                .ok_or_else(|| format!("instruction {pc} falls off the end of its body"))?;
            emit_call(
                builder,
                context,
                NativeCall {
                    pc,
                    dst,
                    start,
                    count,
                    target: *body,
                },
                continuation,
            );
            return Ok(());
        }
        Op::Call(dst, Callee::Struct(id), start, count, 0) => {
            if context.direct {
                emit_tree_construct(
                    builder,
                    context,
                    pc,
                    dst,
                    start,
                    count,
                    PackedKind::Struct(id),
                );
                next(builder)?;
                return Ok(());
            }
            if let Some(fused) = fused_structs[pc] {
                debug_assert_eq!(fused.construct, dst);
                debug_assert_eq!(fused.start, start);
                debug_assert_eq!(fused.count, count);
                debug_assert_eq!(fused.id, id);
                let args = [
                    state,
                    builder.ins().iconst(types::I32, fused.project as i64),
                    builder.ins().iconst(types::I32, fused.construct as i64),
                    builder.ins().iconst(types::I32, fused.local as i64),
                    builder.ins().iconst(types::I32, start as i64),
                    builder.ins().iconst(types::I32, count as i64),
                    builder.ins().iconst(types::I32, id.0 as i64),
                    builder.ins().iconst(types::I32, fused.field as i64),
                ];
                let affected: Vec<_> = [fused.project, fused.construct, fused.local]
                    .into_iter()
                    .chain(start..start + count)
                    .collect();
                emit_helper_call(
                    builder,
                    regs,
                    &affected,
                    helpers.construct_project,
                    &args,
                    exit,
                    pc,
                );
                if let Some(shuffle) = fused.shuffle {
                    emit_scalar_shuffle(builder, context, shuffle);
                }
                continue_at(builder, fused.next)?;
                return Ok(());
            }
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, start as i64),
                builder.ins().iconst(types::I32, count as i64),
                builder.ins().iconst(types::I32, id.0 as i64),
            ];
            let affected: Vec<_> = std::iter::once(dst).chain(start..start + count).collect();
            emit_helper_call(
                builder,
                regs,
                &affected,
                helpers.construct_struct,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::Call(dst, Callee::Variant(id, variant), start, count, 0) => {
            if context.direct {
                emit_tree_construct(
                    builder,
                    context,
                    pc,
                    dst,
                    start,
                    count,
                    PackedKind::Enum(id, variant),
                );
                next(builder)?;
                return Ok(());
            }
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, start as i64),
                builder.ins().iconst(types::I32, count as i64),
                builder.ins().iconst(types::I32, id.0 as i64),
                builder.ins().iconst(types::I32, variant as i64),
            ];
            let affected: Vec<_> = std::iter::once(dst).chain(start..start + count).collect();
            emit_helper_call(
                builder,
                regs,
                &affected,
                helpers.construct_enum,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::Call(dst, Callee::Builtin(_), start, 2, writebacks) => {
            let writeback = list_push_writeback(program, writebacks)
                .ok_or_else(|| format!("instruction {pc} lost list-push eligibility"))?;
            let value = start
                .checked_add(1)
                .ok_or_else(|| format!("instruction {pc} has an invalid argument run"))?;
            emit_int_list_push(builder, context, pc, dst, writeback, value, writeback);
            next(builder)?;
        }
        Op::Call(dst, Callee::Builtin(id), _, 0, 0)
            if program
                .builtins
                .get(id.0 as usize)
                .map(|builtin| &builtin.kind)
                == Some(&Builtin::MapNew) =>
        {
            let args = [state, builder.ins().iconst(types::I32, dst as i64)];
            emit_helper_call(builder, regs, &[dst], helpers.map_new, &args, exit, pc);
            next(builder)?;
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0)
            if program
                .builtins
                .get(id.0 as usize)
                .map(|builtin| &builtin.kind)
                == Some(&Builtin::CountOnes) =>
        {
            let value = load_reg(builder, regs, start);
            // A narrow signed word is sign-extended; count only its own width.
            let value = match kinds[start as usize] {
                Some(ScalarKind::Fixed(kind)) if kind.bits() < 64 => {
                    builder.ins().band_imm_u(value, (1i64 << kind.bits()) - 1)
                }
                _ => value,
            };
            let count = builder.ins().popcnt(value);
            store_reg(builder, regs, dst, count, ScalarKind::Int);
            next(builder)?;
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0)
            if program
                .builtins
                .get(id.0 as usize)
                .map(|builtin| &builtin.kind)
                == Some(&Builtin::TaskJoin) =>
        {
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, start as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst, start],
                helpers.task_join,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        ) if list_index(program, path).is_some() => {
            let index = list_index(program, path).expect("an eligible list element");
            let (_, element) = emit_int_list_check(builder, context, pc, src, index);
            let value = builder
                .ins()
                .load(types::I64, MemFlagsData::trusted(), element, 0);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode,
            },
        ) if path != 0 => {
            let fields = field_path(program, path)
                .ok_or_else(|| format!("instruction {pc} lost field eligibility"))?;
            let [Proj::Field(field)] = fields else {
                emit_field_path_helper(builder, context, pc, dst, src, path, mode);
                next(builder)?;
                return Ok(());
            };
            let source_tag = load_tag(builder, regs, src);
            let tree = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_tag, SLOT_TREE_OBJECT);
            let fast = builder.create_block();
            let slow = builder.create_block();
            let joined = builder.create_block();
            let scalar_schemas = context
                .tree_schemas
                .iter()
                .enumerate()
                .filter(|(_, schema)| {
                    schema.nested == u32::MAX
                        && *field < schema.fields
                        && schema.scalar_field(*field)
                })
                .map(|(schema, _)| schema)
                .collect::<Vec<_>>();
            if context.body.scalar_results[pc].is_none() && !scalar_schemas.is_empty() {
                let tagged = builder.create_block();
                builder.ins().brif(tree, tagged, &[], slow, &[]);
                builder.switch_to_block(tagged);
                let handle = load_reg(builder, regs, src);
                let scalar =
                    emit_tree_field_is_scalar(builder, context, handle, *field, &scalar_schemas);
                builder.ins().brif(scalar, slow, &[], fast, &[]);
            } else {
                builder.ins().brif(tree, fast, &[], slow, &[]);
            }
            builder.switch_to_block(fast);
            emit_tree_project(builder, context, pc, dst, src, *field);
            builder.ins().jump(joined, &[]);
            builder.switch_to_block(slow);
            emit_field_path_helper(builder, context, pc, dst, src, path, mode);
            builder.ins().jump(joined, &[]);
            builder.switch_to_block(joined);
            next(builder)?;
        }
        Op::IsVariant(dst, src, id, variant) => {
            let source_tag = load_tag(builder, regs, src);
            let owned = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_tag, SLOT_TREE_OBJECT);
            let borrowed = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_tag, SLOT_TREE_BORROWED);
            let tree = builder.ins().bor(owned, borrowed);
            let fast = builder.create_block();
            let slow = builder.create_block();
            let joined = builder.create_block();
            builder.ins().brif(tree, fast, &[], slow, &[]);

            builder.switch_to_block(fast);
            emit_tree_is_variant(builder, context, dst, src, id, variant);
            builder.ins().jump(joined, &[]);

            builder.switch_to_block(slow);
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, src as i64),
                builder.ins().iconst(types::I32, id.0 as i64),
                builder.ins().iconst(types::I32, variant as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst, src],
                helpers.is_variant,
                &args,
                exit,
                pc,
            );
            builder.ins().jump(joined, &[]);
            builder.switch_to_block(joined);
            next(builder)?;
        }
        Op::AddInt(dst, a, b) => {
            let a = load_reg(builder, regs, a);
            let b = load_reg(builder, regs, b);
            let (value, overflow) = builder.ins().sadd_overflow(a, b);
            trap_if(builder, context, overflow, pc, NativeTrapKind::AddOverflow);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::SubInt(dst, a, b) => {
            let a = load_reg(builder, regs, a);
            let b = load_reg(builder, regs, b);
            let (value, overflow) = builder.ins().ssub_overflow(a, b);
            trap_if(builder, context, overflow, pc, NativeTrapKind::SubOverflow);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::MulInt(dst, a, b) => {
            let a = load_reg(builder, regs, a);
            let b = load_reg(builder, regs, b);
            let (value, overflow) = builder.ins().smul_overflow(a, b);
            trap_if(builder, context, overflow, pc, NativeTrapKind::MulOverflow);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::AddIntImm(dst, src, immediate) => {
            let value = load_reg(builder, regs, src);
            let proven = u64::try_from(immediate).ok().is_some_and(|immediate| {
                context
                    .sign
                    .upper_bound_at(pc, src)
                    .and_then(|bound| bound.checked_add(immediate))
                    .is_some_and(|bound| bound <= i64::MAX as u64)
            });
            let value = if proven {
                builder.ins().iadd_imm_s(value, immediate)
            } else {
                let immediate = builder.ins().iconst(types::I64, immediate);
                let (value, overflow) = builder.ins().sadd_overflow(value, immediate);
                trap_if(builder, context, overflow, pc, NativeTrapKind::AddOverflow);
                value
            };
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::SubIntImm(dst, src, immediate) => {
            let value = load_reg(builder, regs, src);
            let immediate = builder.ins().iconst(types::I64, immediate);
            let (value, overflow) = builder.ins().ssub_overflow(value, immediate);
            trap_if(builder, context, overflow, pc, NativeTrapKind::SubOverflow);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::MulIntImm(dst, src, immediate) => {
            let value = load_reg(builder, regs, src);
            let proven = u64::try_from(immediate).ok().is_some_and(|immediate| {
                context
                    .sign
                    .upper_bound_at(pc, src)
                    .and_then(|bound| bound.checked_mul(immediate))
                    .is_some_and(|bound| bound <= i64::MAX as u64)
            });
            let value = if proven {
                builder.ins().imul_imm_s(value, immediate)
            } else {
                let immediate = builder.ins().iconst(types::I64, immediate);
                let (value, overflow) = builder.ins().smul_overflow(value, immediate);
                trap_if(builder, context, overflow, pc, NativeTrapKind::MulOverflow);
                value
            };
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::DivInt(dst, a, b) => {
            emit_div(builder, context, pc, dst, (a, b), false);
            next(builder)?;
        }
        Op::RemInt(dst, a, b) => {
            emit_div(builder, context, pc, dst, (a, b), true);
            next(builder)?;
        }
        Op::DivIntImm(dst, src, value) => {
            emit_div_imm(builder, context, pc, dst, (src, value), false);
            next(builder)?;
        }
        Op::RemIntImm(dst, src, value) => {
            emit_div_imm(builder, context, pc, dst, (src, value), true);
            next(builder)?;
        }
        Op::NegInt(dst, src) => {
            let value = load_reg(builder, regs, src);
            let minimum = builder.ins().iconst(types::I64, i64::MIN);
            let overflow = builder.ins().icmp(IntCC::Equal, value, minimum);
            trap_if(builder, context, overflow, pc, NativeTrapKind::NegOverflow);
            let value = builder.ins().ineg(value);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::AddFloat(dst, a, b) => {
            emit_float(builder, context, pc, dst, (a, b), FloatOp::Add);
            next(builder)?;
        }
        Op::SubFloat(dst, a, b) => {
            emit_float(builder, context, pc, dst, (a, b), FloatOp::Sub);
            next(builder)?;
        }
        Op::MulFloat(dst, a, b) => {
            emit_float(builder, context, pc, dst, (a, b), FloatOp::Mul);
            next(builder)?;
        }
        Op::DivFloat(dst, a, b) => {
            emit_float(builder, context, pc, dst, (a, b), FloatOp::Div);
            next(builder)?;
        }
        Op::NegFloat(dst, src) => {
            let value = load_float(builder, regs, src);
            let value = builder.ins().fneg(value);
            store_float(builder, regs, dst, value);
            next(builder)?;
        }
        Op::Number(dst, index) => {
            let number = native_number(program, index)
                .ok_or_else(|| format!("native Number {index} is not a machine word"))?;
            let value = builder.ins().iconst(types::I64, number.bits());
            store_reg(builder, regs, dst, value, number.kind());
            next(builder)?;
        }
        Op::Numeric(dst, a, b, numeric) => {
            emit_numeric(builder, context, pc, dst, (a, Some(b)), numeric);
            next(builder)?;
        }
        Op::NumericUnary(dst, src, numeric) => {
            emit_numeric(builder, context, pc, dst, (src, None), numeric);
            next(builder)?;
        }
        Op::Not(dst, src) => {
            let value = load_reg(builder, regs, src);
            let value = builder.ins().icmp_imm_s(IntCC::Equal, value, 0);
            let value = builder.ins().uextend(types::I64, value);
            store_reg(builder, regs, dst, value, ScalarKind::Bool);
            next(builder)?;
        }
        Op::Eq(dst, a, b) | Op::Ne(dst, a, b) => {
            let value = emit_equality(builder, context, pc, a, b, matches!(op, Op::Ne(..)));
            let value = builder.ins().uextend(types::I64, value);
            store_reg(builder, regs, dst, value, ScalarKind::Bool);
            next(builder)?;
        }
        Op::Lt(dst, a, b) | Op::Le(dst, a, b) | Op::Gt(dst, a, b) | Op::Ge(dst, a, b) => {
            let (integer, float) = match op {
                Op::Lt(..) => (IntCC::SignedLessThan, FloatCC::LessThan),
                Op::Le(..) => (IntCC::SignedLessThanOrEqual, FloatCC::LessThanOrEqual),
                Op::Gt(..) => (IntCC::SignedGreaterThan, FloatCC::GreaterThan),
                Op::Ge(..) => (IntCC::SignedGreaterThanOrEqual, FloatCC::GreaterThanOrEqual),
                _ => unreachable!(),
            };
            let value = emit_ordering(builder, context, pc, a, b, integer, float);
            let value = builder.ins().uextend(types::I64, value);
            store_reg(builder, regs, dst, value, ScalarKind::Bool);
            next(builder)?;
        }
        Op::Jump(target) => {
            let target_block = targets.branch(pc, target)?;
            if target as usize <= pc {
                emit_backedge(
                    builder,
                    regs,
                    exit,
                    target_block,
                    target,
                    &context.spill_at[target as usize],
                );
            } else {
                builder.ins().jump(target_block, &[]);
            }
        }
        Op::JumpIfFalse(reg, target) | Op::JumpIfTrue(reg, target) => {
            let target = targets.branch(pc, target)?;
            let fallthrough = targets
                .get(pc, pc + 1)
                .ok_or_else(|| format!("branch {pc} falls off the end of its body"))?;
            {
                let value = load_reg(builder, regs, reg);
                let condition = if matches!(op, Op::JumpIfTrue(..)) {
                    IntCC::NotEqual
                } else {
                    IntCC::Equal
                };
                let taken = builder.ins().icmp_imm_s(condition, value, 0);
                builder.ins().brif(taken, target, &[], fallthrough, &[]);
            }
        }
        Op::JumpIfIntGe(value, limit, target) => {
            let value = load_reg(builder, regs, value);
            let limit = load_reg(builder, regs, limit);
            let taken = builder
                .ins()
                .icmp(IntCC::SignedGreaterThanOrEqual, value, limit);
            let fallthrough = targets
                .get(pc, pc + 1)
                .ok_or_else(|| format!("branch {pc} falls off the end of its body"))?;
            builder
                .ins()
                .brif(taken, targets.branch(pc, target)?, &[], fallthrough, &[]);
        }
        Op::IncrementInt(reg, target) => {
            let value = load_reg(builder, regs, reg);
            let value = if context.guards.step_fits(pc, reg) {
                builder.ins().iadd_imm_s(value, 1)
            } else {
                let one = builder.ins().iconst(types::I64, 1);
                let (value, overflow) = builder.ins().sadd_overflow(value, one);
                trap_if(builder, context, overflow, pc, NativeTrapKind::AddOverflow);
                value
            };
            store_reg(builder, regs, reg, value, ScalarKind::Int);
            emit_backedge(
                builder,
                regs,
                exit,
                targets.branch(pc, target)?,
                target,
                &context.spill_at[target as usize],
            );
        }
        Op::Return(reg) if regs.direct_entry => {
            emit_direct_return(builder, context, pc, reg);
        }
        Op::Return(reg) => {
            let value = load_reg(builder, regs, reg);

            regs.spill_return(builder, &context.spill_at[pc], context.body.param_count());
            regs.spill_fuel(builder, exit);
            store_exit(builder, exit, EXIT_VALUE, value);
            let zero = builder.ins().iconst(types::I32, 0);
            store_exit(builder, exit, EXIT_TRAP, zero);
            let pc = builder.ins().iconst(types::I32, pc as i64);
            store_exit(builder, exit, EXIT_PC, pc);
            let kind = load_tag(builder, regs, reg);
            let kind = builder.ins().ireduce(types::I32, kind);
            store_exit(builder, exit, EXIT_KIND, kind);
            let status = builder.ins().iconst(types::I32, STATUS_FINISHED as i64);
            store_exit(builder, exit, EXIT_STATUS, status);
            regs.return_control(builder);
        }
        _ => return Err(format!("instruction {pc} lost scalar eligibility")),
    }
    let _ = kinds;
    Ok(())
}

fn tree_field_pointer(
    builder: &mut FunctionBuilder<'_>,
    state: Value,
    cached_fields: Option<Value>,
    handle: Value,
    field: u32,
) -> Value {
    let pointer = builder.func.dfg.value_type(state);
    let fields = cached_fields.unwrap_or_else(|| {
        let view = builder.ins().iadd_imm_s(state, i64::from(STATE_TREE_VIEW));
        builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), view, TREE_FIELDS)
    });
    let start = builder.ins().ireduce(types::I32, handle);
    let index = builder.ins().iadd_imm_s(start, field as i64);
    let index = resize_integer(builder, index, pointer);
    let offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
    builder.ins().iadd(fields, offset)
}

fn tree_schema_pointer(builder: &mut FunctionBuilder<'_>, state: Value, handle: Value) -> Value {
    let pointer = builder.func.dfg.value_type(state);
    let view = builder.ins().iadd_imm_s(state, i64::from(STATE_TREE_VIEW));
    let schemas = builder
        .ins()
        .load(pointer, IMMUTABLE_MEMORY, view, TREE_SCHEMAS);
    let schema = builder.ins().ushr_imm_u(handle, 32);
    let schema = resize_integer(builder, schema, pointer);
    let offset = builder
        .ins()
        .imul_imm_s(schema, size_of::<TreeSchema>() as i64);
    builder.ins().iadd(schemas, offset)
}

fn direct_scalar_kind_at(
    context: EmitContext<'_>,
    mut before: usize,
    mut reg: Reg,
) -> Option<ScalarKind> {
    for _ in 0..context.body.code.len().max(1) {
        // A cell register holds the cell; the scalar kind is its content's.
        if context.body.cells.contains(&reg) {
            return None;
        }
        if let Some(kind) = context.kinds[reg as usize]
            .or_else(|| scalar_kind_at(context.body, context.program, context.kinds, before, reg))
        {
            return Some(kind);
        }
        let (pc, op) = unique_reaching_assignment(context.body, context.program, before, reg)?;
        if let Some(kind) = context.body.scalar_results.get(pc).copied().flatten() {
            return Some(kind.into());
        }
        match op {
            Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, _) => {
                let body = context.program.call_body(context.body, pc, callee)?;
                return context
                    .program
                    .body(body)
                    .result_scalar
                    .map(ScalarKind::from);
            }
            Op::Assign(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => {
                before = pc;
                reg = src;
            }
            Op::Load(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(local),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => {
                let (store, op) =
                    unique_reaching_assignment(context.body, context.program, pc, local)?;
                let source = match op {
                    Op::Store(
                        Place {
                            root: Root::Local(_),
                            path: 0,
                        },
                        Operand {
                            place:
                                Place {
                                    root: Root::Local(source),
                                    path: 0,
                                },
                            mode: OperandMode::Copy | OperandMode::Move,
                        },
                    ) => source,
                    _ => return None,
                };
                before = store;
                reg = source;
            }
            _ => return None,
        }
    }
    None
}

fn direct_static_tree_body(
    body: BodyId,
    parameters: &[Vec<DirectParameterKind>],
    guarded_returns: &[Vec<DirectGuardedReturn>],
) -> bool {
    parameters[body.0 as usize].contains(&DirectParameterKind::Tree)
        || guarded_returns[body.0 as usize]
            .iter()
            .any(|summary| matches!(summary.result, DirectConstant::EmptyTree(_)))
}

/// Whether the tree `handle` names one of `scalar_schemas`, the schemas whose
/// `field` holds a scalar.
fn emit_tree_field_is_scalar(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    handle: Value,
    field: u32,
    scalar_schemas: &[usize],
) -> Value {
    if scalar_schemas.len() <= 4 {
        let schema = builder.ins().ushr_imm_u(handle, 32);
        let mut scalar = builder.ins().iconst(types::I8, 0);
        for &candidate in scalar_schemas {
            let same = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, schema, candidate as i64);
            scalar = builder.ins().bor(scalar, same);
        }
        return scalar;
    }
    let schema = tree_schema_pointer(builder, context.state, handle);
    let fields = builder.ins().load(
        types::I64,
        IMMUTABLE_MEMORY,
        schema,
        TREE_SCHEMA_SCALAR_FIELDS,
    );
    let bit = builder.ins().band_imm_u(fields, 1_i64 << field.min(63));
    builder.ins().icmp_imm_s(IntCC::NotEqual, bit, 0)
}

fn emit_tree_project(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    field: u32,
) {
    let handle = load_reg(builder, context.regs, src);
    let result_kind = context.body.scalar_results[pc].map(ScalarKind::from);
    let projected_tag = result_kind.map_or(SLOT_TREE_OBJECT, ScalarKind::tag);
    if field != 0 || result_kind.is_some() {
        let field_pointer =
            tree_field_pointer(builder, context.state, context.tree_fields, handle, field);
        let value = builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), field_pointer, 0);
        let tag = builder.ins().iconst(types::I64, projected_tag);
        store_tagged(builder, context.regs, dst, value, tag);
        return;
    }
    let nested_candidates = context
        .tree_schemas
        .iter()
        .enumerate()
        .filter_map(|(schema, candidate)| {
            (candidate.nested != u32::MAX).then_some((schema, candidate.nested))
        })
        .collect::<Vec<_>>();
    let nested = if nested_candidates.len() <= 4 {
        let schema = builder.ins().ushr_imm_u(handle, 32);
        let mut nested = builder.ins().iconst(types::I32, u32::MAX as i64);
        for (candidate, target) in nested_candidates {
            let same = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, schema, candidate as i64);
            let target = builder.ins().iconst(types::I32, i64::from(target));
            nested = builder.ins().select(same, target, nested);
        }
        nested
    } else {
        let schema = tree_schema_pointer(builder, context.state, handle);
        builder
            .ins()
            .load(types::I32, IMMUTABLE_MEMORY, schema, TREE_SCHEMA_NESTED)
    };
    let has_nested = builder
        .ins()
        .icmp_imm_s(IntCC::NotEqual, nested, u32::MAX as i64);
    let project_nested = builder.create_block();
    let project_field = builder.create_block();
    let joined = builder.create_block();
    builder
        .ins()
        .brif(has_nested, project_nested, &[], project_field, &[]);

    builder.switch_to_block(project_nested);
    let root = builder.ins().band_imm_u(handle, u32::MAX as i64);
    let nested = builder.ins().uextend(types::I64, nested);
    let nested = builder.ins().ishl_imm_u(nested, 32);
    let value = builder.ins().bor(root, nested);
    let tag = builder.ins().iconst(types::I64, SLOT_TREE_OBJECT);
    store_tagged(builder, context.regs, dst, value, tag);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(project_field);
    let field_pointer =
        tree_field_pointer(builder, context.state, context.tree_fields, handle, field);
    let value = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), field_pointer, 0);
    let tag = builder.ins().iconst(types::I64, projected_tag);
    store_tagged(builder, context.regs, dst, value, tag);
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(joined);
}

fn emit_tree_variant_match(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    handle: Value,
    id: EnumId,
    variant: u32,
) -> Value {
    let candidates = context
        .tree_schemas
        .iter()
        .enumerate()
        .filter_map(|(schema, candidate)| {
            (candidate.kind() == PackedKind::Enum(id, variant)).then_some(schema)
        })
        .collect::<Vec<_>>();
    if candidates.len() <= 4 {
        let schema = builder.ins().ushr_imm_u(handle, 32);
        let mut matches = builder.ins().iconst(types::I8, 0);
        for candidate in candidates {
            let same = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, schema, candidate as i64);
            matches = builder.ins().bor(matches, same);
        }
        return matches;
    }
    let schema = tree_schema_pointer(builder, context.state, handle);
    let schema_tag = builder
        .ins()
        .load(types::I32, IMMUTABLE_MEMORY, schema, TREE_SCHEMA_TAG);
    let schema_id = builder
        .ins()
        .load(types::I32, IMMUTABLE_MEMORY, schema, TREE_SCHEMA_ID);
    let schema_variant =
        builder
            .ins()
            .load(types::I32, IMMUTABLE_MEMORY, schema, TREE_SCHEMA_VARIANT);
    let is_enum = builder.ins().icmp_imm_s(IntCC::Equal, schema_tag, 1);
    let same_id = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, schema_id, i64::from(id.0));
    let same_variant = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, schema_variant, i64::from(variant));
    let matches = builder.ins().band(is_enum, same_id);
    builder.ins().band(matches, same_variant)
}

fn emit_tree_is_variant(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    dst: Reg,
    src: Reg,
    id: EnumId,
    variant: u32,
) {
    let handle = load_reg(builder, context.regs, src);
    let matches = emit_tree_variant_match(builder, context, handle, id, variant);
    let matches = builder.ins().uextend(types::I64, matches);
    store_reg(builder, context.regs, dst, matches, ScalarKind::Bool);
}

fn emit_field_path_helper(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    path: u32,
    mode: OperandMode,
) {
    let (data, count) = context.field_paths[&path];
    let pointer = builder.func.dfg.value_type(context.state);
    let fields = builder.ins().symbol_value(pointer, data);
    let args = [
        context.state,
        builder.ins().iconst(types::I32, dst as i64),
        builder.ins().iconst(types::I32, src as i64),
        fields,
        builder.ins().iconst(types::I32, count as i64),
        builder
            .ins()
            .iconst(types::I32, i64::from(mode == OperandMode::Move)),
    ];
    emit_helper_call(
        builder,
        context.regs,
        &[dst, src],
        context.helpers.field,
        &args,
        context.exit,
        pc,
    );
}

fn emit_tree_construct(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    start: Reg,
    count: u32,
    kind: PackedKind,
) {
    let tags = construction_tags(
        context.body,
        context.program,
        context.kinds,
        pc,
        start,
        count,
    );
    let schema =
        TreeAggregate::simple_schema(context.tree_schemas, context.tree_schema_tags, kind, &tags)
            .expect("native aggregate construction has a tree schema");
    emit_tree_construct_schema(builder, context, pc, dst, start, count, schema);
}

fn emit_tree_construct_schema(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    start: Reg,
    count: u32,
    schema: u32,
) {
    let EmitContext {
        state,
        regs,
        exit,
        helpers,
        body,
        tree_schemas,
        tree_schema_tags,
        program,
        entries,
        ..
    } = context;
    let storage_schema =
        TreeAggregate::storage_schema(tree_schemas, schema).expect("tree storage schema exists");
    let expected_tags = &tree_schema_tags[storage_schema as usize];
    debug_assert_eq!(expected_tags.len(), count as usize);
    let pointer = builder.func.dfg.value_type(state);
    let view = builder.ins().iadd_imm_s(state, i64::from(STATE_TREE_VIEW));
    let field_len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, TREE_FIELD_LEN);
    let field_capacity = builder.ins().load(
        types::I64,
        MemFlagsData::trusted(),
        view,
        TREE_FIELD_CAPACITY,
    );
    let enabled = builder
        .ins()
        .load(types::I64, IMMUTABLE_MEMORY, view, TREE_ENABLED);
    let enabled = builder.ins().icmp_imm_s(IntCC::NotEqual, enabled, 0);
    let next_field_len = builder.ins().iadd_imm_s(field_len, count as i64);
    let field_room = builder.ins().icmp(
        IntCC::UnsignedLessThanOrEqual,
        next_field_len,
        field_capacity,
    );
    let handle_room = builder.ins().icmp_imm_s(
        IntCC::UnsignedLessThanOrEqual,
        next_field_len,
        i64::from(u32::MAX),
    );
    let field_room = builder.ins().band(field_room, handle_room);
    let mut valid = builder.ins().iconst(types::I8, 1);
    for (reg, expected) in (start..start + count).zip(expected_tags.iter().copied()) {
        if expected != SLOT_TREE_OBJECT as u8
            || guaranteed_tree_value(body, program, entries, pc, reg)
        {
            continue;
        }
        let tag = load_tag(builder, regs, reg);
        let field_valid = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, i64::from(expected));
        valid = builder.ins().band(valid, field_valid);
    }
    let fast_enough = builder.ins().band(field_room, valid);
    let fast_enough = builder.ins().band(fast_enough, enabled);
    let fast = builder.create_block();
    let slow = builder.create_block();
    let joined = builder.create_block();
    builder.ins().brif(fast_enough, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    let fields = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, TREE_FIELDS);
    for (offset, reg) in (start..start + count).enumerate() {
        let index = builder.ins().iadd_imm_s(field_len, offset as i64);
        let index = resize_integer(builder, index, pointer);
        let byte_offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
        let field = builder.ins().iadd(fields, byte_offset);
        let value = load_reg(builder, regs, reg);
        builder
            .ins()
            .store(MemFlagsData::trusted(), value, field, 0);
    }
    builder.ins().store(
        MemFlagsData::trusted(),
        next_field_len,
        view,
        TREE_FIELD_LEN,
    );
    for reg in start..start + count {
        clear_reg(builder, regs, reg);
    }
    let root = if count == 0 {
        builder.ins().iconst(types::I64, u32::MAX as i64)
    } else {
        field_len
    };
    let schema_bits = builder
        .ins()
        .iconst(types::I64, ((u64::from(schema)) << 32) as i64);
    let handle = builder.ins().bor(root, schema_bits);
    let tree_tag = builder.ins().iconst(types::I64, SLOT_TREE_OBJECT);
    store_tagged(builder, regs, dst, handle, tree_tag);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    let args = [
        state,
        regs.base,
        builder.ins().iconst(types::I32, body.registers as i64),
        builder.ins().iconst(types::I32, dst as i64),
        builder.ins().iconst(types::I32, start as i64),
        builder.ins().iconst(types::I32, count as i64),
        builder.ins().iconst(types::I32, schema as i64),
    ];
    let affected: Vec<_> = std::iter::once(dst).chain(start..start + count).collect();
    emit_register_helper_call(
        builder,
        regs,
        &affected,
        helpers.tree_construct,
        &args,
        exit,
        pc,
    );
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

fn emit_direct_predicate(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    start: Reg,
    predicate: DirectPredicate,
) -> Value {
    let EmitContext { regs, .. } = context;
    match predicate {
        DirectPredicate::ScalarEq { param, value } => {
            let source = start + param;
            let source_value = load_reg(builder, regs, source);
            let same_value = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_value, value.bits());
            if direct_scalar_kind_at(context, pc, source) == Some(value.kind()) {
                return same_value;
            }
            let source_tag = load_tag(builder, regs, source);
            let same_tag = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_tag, value.kind().tag());
            builder.ins().band(same_value, same_tag)
        }
        DirectPredicate::Variant { param, id, variant } => {
            let source = start + param;
            let tag = load_tag(builder, regs, source);
            let owned = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT);
            let borrowed = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_BORROWED);
            let tree = builder.ins().bor(owned, borrowed);
            let read_schema = builder.create_block();
            let joined = builder.create_block();
            let result = builder.append_block_param(joined, types::I8);
            let not_tree = builder.ins().iconst(types::I8, 0);
            builder
                .ins()
                .brif(tree, read_schema, &[], joined, &[not_tree.into()]);

            builder.switch_to_block(read_schema);
            let handle = load_reg(builder, regs, source);
            let matches = emit_tree_variant_match(builder, context, handle, id, variant);
            builder.ins().jump(joined, &[matches.into()]);

            builder.switch_to_block(joined);
            result
        }
    }
}

fn emit_vm_fallback(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
) {
    emit_vm_exit(builder, regs, exit, pc, STATUS_VM_FALLBACK);
}

/// Leaves compiled code for the VM to run `pc`, with `status` saying why.
fn emit_vm_exit(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
    status: u32,
) {
    regs.spill_published(builder, pc);
    regs.spill_fuel(builder, exit);
    let pc = builder.ins().iconst(types::I32, pc as i64);
    store_exit(builder, exit, EXIT_PC, pc);
    let status = builder.ins().iconst(types::I32, status as i64);
    store_exit(builder, exit, EXIT_STATUS, status);
    regs.return_control(builder);
}

/// Calls a helper that works on the state's own register window. A direct
/// call's frame lives in its machine window, so there it hands itself to the
/// resumable entry before anything changes.
fn emit_helper_call(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    affected: &[Reg],
    helper: FuncRef,
    args: &[Value],
    exit: Value,
    pc: usize,
) {
    if regs.direct_entry {
        let always = builder.ins().iconst(types::I8, 1);
        regs.handoff_if(builder, always, exit, pc);
        return;
    }
    emit_register_helper_call(builder, regs, affected, helper, args, exit, pc);
}

/// A direct call's return: the result in machine registers when the frame
/// owns nothing else and the result is one its caller can hold, and the
/// trampoline's return from the resumable entry otherwise.
fn emit_direct_return(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    reg: Reg,
) {
    let EmitContext {
        regs, exit, body, ..
    } = context;
    let value = load_reg(builder, regs, reg);
    let tag = load_tag(builder, regs, reg);
    let deliverable = match (
        body.result_scalar,
        context.tree_results[regs.body_id.0 as usize],
    ) {
        (Some(kind), _) => {
            builder
                .ins()
                .icmp_imm_s(IntCC::Equal, tag, ScalarKind::from(kind).tag())
        }
        (None, true) => builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT),
        (None, false) => emit_tag_in(builder, tag, &OWNED_TAGS),
    };
    let undeliverable = builder.ins().icmp_imm_s(IntCC::Equal, deliverable, 0);
    regs.handoff_if(builder, undeliverable, exit, pc);
    for other in 0..body.registers {
        if other == reg
            || !regs.published[pc][other as usize]
            || direct_scalar_kind_at(context, pc, other).is_some()
        {
            continue;
        }
        let tag = load_tag(builder, regs, other);
        let owns = emit_owns_heap_value(builder, tag);
        regs.handoff_if(builder, owns, exit, pc);
    }
    regs.return_value(builder, value, tag);
}

fn emit_register_helper_call(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    affected: &[Reg],
    helper: FuncRef,
    args: &[Value],
    exit: Value,
    pc: usize,
) {
    regs.spill(builder, affected.iter().copied());
    let call = builder.ins().call(helper, args);
    let status = builder.inst_results(call)[0];
    let failed = builder
        .ins()
        .icmp_imm_s(IntCC::NotEqual, status, HELPER_SUCCESS as i64);
    fallback_if(builder, regs, failed, exit, pc);
    regs.reload(builder, affected.iter().copied());
}

/// The registers a helper call must publish and read back when it may change
/// whether the compact object in one of `operands` is shared: the operands,
/// and every live register that can hold the same object, which the helper
/// retags in memory.
fn object_aliases(context: EmitContext<'_>, pc: usize, operands: &[Reg]) -> Vec<Reg> {
    let mut affected = operands.to_vec();
    for (reg, live) in context.regs.published[pc].iter().copied().enumerate() {
        let reg = reg as Reg;
        if live && context.aliasable[reg as usize] && !affected.contains(&reg) {
            affected.push(reg);
        }
    }
    affected
}

fn emit_clone_object(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
) {
    let EmitContext {
        state,
        regs,
        exit,
        helpers,
        ..
    } = context;
    let args = [
        state,
        builder.ins().iconst(types::I32, dst as i64),
        builder.ins().iconst(types::I32, src as i64),
    ];
    emit_helper_call(
        builder,
        regs,
        &object_aliases(context, pc, &[dst, src]),
        helpers.clone_object,
        &args,
        exit,
        pc,
    );
}

fn borrow_reg(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
    dst: Reg,
    src: Reg,
) {
    let tag = load_tag(builder, regs, src);
    let uninitialized = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_UNINIT);
    let opaque = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OPAQUE);
    let unsupported = builder.ins().bor(uninitialized, opaque);
    fallback_if(builder, regs, unsupported, exit, pc);

    let object = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OBJECT);
    let borrowed = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_BORROWED);
    let int_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
    let int_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_BORROWED);
    let shared_int_object =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_OBJECT);
    let shared_int_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_BORROWED);
    let map_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_OBJECT);
    let map_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_BORROWED);
    let shared_map_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_MAP_OBJECT);
    let shared_map_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_MAP_BORROWED);
    let packed_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_PACKED_OBJECT);
    let packed_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_PACKED_BORROWED);
    let shared_packed_object =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_PACKED_OBJECT);
    let shared_packed_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_PACKED_BORROWED);
    let tree_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT);
    let tree_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_BORROWED);
    let object_like = builder.ins().bor(object, borrowed);
    let int_list = builder.ins().bor(int_object, int_borrowed);
    let shared_int_list = builder.ins().bor(shared_int_object, shared_int_borrowed);
    let int_list = builder.ins().bor(int_list, shared_int_list);
    let object_like = builder.ins().bor(object_like, int_list);
    let int_map = builder.ins().bor(map_object, map_borrowed);
    let shared_map = builder.ins().bor(shared_map_object, shared_map_borrowed);
    let int_map = builder.ins().bor(int_map, shared_map);
    let object_like = builder.ins().bor(object_like, int_map);
    let packed = builder.ins().bor(packed_object, packed_borrowed);
    let shared_packed = builder
        .ins()
        .bor(shared_packed_object, shared_packed_borrowed);
    let packed = builder.ins().bor(packed, shared_packed);
    let object_like = builder.ins().bor(object_like, packed);
    let tree = builder.ins().bor(tree_object, tree_borrowed);
    let object_like = builder.ins().bor(object_like, tree);
    let objects = builder.create_block();
    let scalars = builder.create_block();
    let joined = builder.create_block();
    builder.ins().brif(object_like, objects, &[], scalars, &[]);

    builder.switch_to_block(objects);
    let handle = load_reg(builder, regs, src);
    let borrowed = builder.ins().iconst(types::I64, SLOT_BORROWED);
    let int_borrowed = builder.ins().iconst(types::I64, SLOT_INT_LIST_BORROWED);
    let shared_int_borrowed = builder
        .ins()
        .iconst(types::I64, SLOT_SHARED_INT_LIST_BORROWED);
    let map_borrowed_tag = builder.ins().iconst(types::I64, SLOT_INT_MAP_BORROWED);
    let shared_map_borrowed_tag = builder
        .ins()
        .iconst(types::I64, SLOT_SHARED_INT_MAP_BORROWED);
    let packed_borrowed_tag = builder.ins().iconst(types::I64, SLOT_PACKED_BORROWED);
    let shared_packed_borrowed_tag = builder
        .ins()
        .iconst(types::I64, SLOT_SHARED_PACKED_BORROWED);
    let tree_borrowed_tag = builder.ins().iconst(types::I64, SLOT_TREE_BORROWED);
    let int_borrowed = builder
        .ins()
        .select(shared_int_list, shared_int_borrowed, int_borrowed);
    let borrowed = builder.ins().select(int_list, int_borrowed, borrowed);
    let map_borrowed_tag =
        builder
            .ins()
            .select(shared_map, shared_map_borrowed_tag, map_borrowed_tag);
    let borrowed = builder.ins().select(int_map, map_borrowed_tag, borrowed);
    let packed_borrowed_tag = builder.ins().select(
        shared_packed,
        shared_packed_borrowed_tag,
        packed_borrowed_tag,
    );
    let borrowed = builder.ins().select(packed, packed_borrowed_tag, borrowed);
    let borrowed = builder.ins().select(tree, tree_borrowed_tag, borrowed);
    store_tagged(builder, regs, dst, handle, borrowed);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(scalars);
    let value = load_reg(builder, regs, src);
    store_tagged(builder, regs, dst, value, tag);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

fn emit_list_index(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    sign: &SignFacts,
    pc: usize,
    index: Reg,
    len: Value,
) -> (Value, Value) {
    let value = load_reg(builder, regs, index);
    let out_of_bounds = match sign.upper_bound_at(pc, index) {
        Some(maximum) => {
            builder
                .ins()
                .icmp_imm_s(IntCC::UnsignedLessThanOrEqual, len, maximum as i64)
        }
        None => {
            let negative = builder.ins().icmp_imm_s(IntCC::SignedLessThan, value, 0);
            let past_end = builder
                .ins()
                .icmp(IntCC::UnsignedGreaterThanOrEqual, value, len);
            builder.ins().bor(negative, past_end)
        }
    };
    (value, out_of_bounds)
}

/// A loop region's guard: the owner holds an integer list, shared or not, of at
/// least the length the region's accesses need.
fn emit_int_list_guard(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    guard: ListGuard,
) {
    let EmitContext {
        state, regs, exit, ..
    } = context;
    let tag = load_tag(builder, regs, guard.owner);
    let list = emit_tag_in(
        builder,
        tag,
        &[SLOT_INT_LIST_OBJECT, SLOT_SHARED_INT_LIST_OBJECT],
    );
    let unsupported = builder.ins().icmp_imm_s(IntCC::Equal, list, 0);
    exit_if(builder, regs, unsupported, exit, pc, STATUS_GUARD_FAILED);
    let view = load_reg(builder, regs, guard.owner);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let too_short =
        builder
            .ins()
            .icmp_imm_s(IntCC::UnsignedLessThan, len, guard.minimum_len as i64);
    exit_if(builder, regs, too_short, exit, pc, STATUS_GUARD_FAILED);
}

fn emit_int_list_check(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    object: Reg,
    index: Reg,
) -> (Value, Value) {
    let EmitContext {
        state,
        regs,
        exit,
        sign,
        kinds,
        ..
    } = context;
    let tag = load_tag(builder, regs, object);
    let unique = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
    let shared = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_OBJECT);
    let supported = builder.ins().bor(unique, shared);
    let unsupported = builder.ins().icmp_imm_s(IntCC::Equal, supported, 0);
    fallback_if(builder, regs, unsupported, exit, pc);

    if kinds[index as usize] != Some(ScalarKind::Int) {
        let index_tag = load_tag(builder, regs, index);
        let unsupported = builder
            .ins()
            .icmp_imm_s(IntCC::NotEqual, index_tag, SLOT_INT);
        fallback_if(builder, regs, unsupported, exit, pc);
    }

    let view = load_reg(builder, regs, object);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let (index, out_of_bounds) = emit_list_index(builder, regs, sign, pc, index, len);
    fallback_if(builder, regs, out_of_bounds, exit, pc);

    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let index = resize_integer(builder, index, pointer);
    let offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
    (view, builder.ins().iadd(data, offset))
}

fn emit_release_register(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    reg: Reg,
) {
    let EmitContext {
        regs,
        state,
        helpers,
        exit,
        ..
    } = context;
    if direct_scalar_kind_at(context, pc, reg).is_some()
        || (context.guarded_borrows.contains(&true)
            && unique_reaching_assignment(context.body, context.program, pc, reg)
                .is_some_and(|(at, _)| context.guarded_borrows[at]))
    {
        clear_reg(builder, regs, reg);
        return;
    }
    let tag = load_tag(builder, regs, reg);
    let cleared = emit_tag_in(builder, tag, &CLEARED_TAGS);
    let borrowed = emit_tag_in(builder, tag, &BORROWED_TAGS);
    let cleared = builder.ins().bor(cleared, borrowed);
    let fast = builder.create_block();
    let slow = builder.create_block();
    let joined = builder.create_block();
    builder.ins().brif(cleared, fast, &[], slow, &[]);
    builder.switch_to_block(fast);
    clear_reg(builder, regs, reg);
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(slow);
    let args = [state, builder.ins().iconst(types::I32, reg as i64)];
    emit_helper_call(builder, regs, &[reg], helpers.release, &args, exit, pc);
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(joined);
}

fn emit_int_list_read(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    index: Reg,
) {
    let EmitContext {
        state,
        regs,
        exit,
        sign,
        guarded_lists,
        helpers,
        kinds,
        ..
    } = context;
    if context.fused_list_reads[pc] {
        let args = [
            state,
            builder.ins().iconst(types::I32, dst as i64),
            builder.ins().iconst(types::I32, src as i64),
            builder.ins().iconst(types::I32, index as i64),
            builder.ins().iconst(types::I32, 1),
        ];
        emit_helper_call(
            builder,
            regs,
            &[dst, src, index],
            helpers.list_read,
            &args,
            exit,
            pc,
        );
        return;
    }
    if let Some(owner) = guarded_lists[pc] {
        let view = load_reg(builder, regs, owner);
        let pointer = builder.func.dfg.value_type(state);
        let view = resize_integer(builder, view, pointer);
        let data = builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
        let index = load_reg(builder, regs, index);
        let index = resize_integer(builder, index, pointer);
        let offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
        let element = builder.ins().iadd(data, offset);
        let value = builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), element, 0);
        store_reg(builder, regs, dst, value, ScalarKind::Int);
        return;
    }
    let slow = builder.create_block();
    let candidate = builder.create_block();
    let fast = builder.create_block();
    let joined = builder.create_block();
    let tag = load_tag(builder, regs, src);
    let borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_BORROWED);
    let shared_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_BORROWED);
    let borrowed = builder.ins().bor(borrowed, shared_borrowed);
    let valid = if kinds[index as usize] == Some(ScalarKind::Int) {
        borrowed
    } else {
        let index_tag = load_tag(builder, regs, index);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, index_tag, SLOT_INT);
        builder.ins().band(borrowed, integer)
    };
    builder.ins().brif(valid, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let view = load_reg(builder, regs, src);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let (index_value, out_of_bounds) = emit_list_index(builder, regs, sign, pc, index, len);
    let ready = builder.ins().icmp_imm_s(IntCC::Equal, out_of_bounds, 0);
    builder.ins().brif(ready, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let offset = resize_integer(builder, index_value, pointer);
    let offset = builder.ins().imul_imm_s(offset, size_of::<i64>() as i64);
    let element = builder.ins().iadd(data, offset);
    let value = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), element, 0);
    store_reg(builder, regs, dst, value, ScalarKind::Int);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    let args = [
        state,
        builder.ins().iconst(types::I32, dst as i64),
        builder.ins().iconst(types::I32, src as i64),
        builder.ins().iconst(types::I32, index as i64),
    ];
    let affected = [dst, src, index];
    let args = [
        args[0],
        args[1],
        args[2],
        args[3],
        builder.ins().iconst(types::I32, 0),
    ];
    emit_helper_call(builder, regs, &affected, helpers.list_read, &args, exit, pc);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

fn emit_int_list_write(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    root: Reg,
    index: Reg,
    value: Reg,
) {
    let EmitContext {
        state,
        regs,
        exit,
        sign,
        guarded_lists,
        helpers,
        kinds,
        ..
    } = context;
    let slow = builder.create_block();
    let fast = builder.create_block();
    let joined = builder.create_block();
    let write_helper = |builder: &mut FunctionBuilder<'_>| {
        let args = [
            state,
            builder.ins().iconst(types::I32, root as i64),
            builder.ins().iconst(types::I32, index as i64),
            builder.ins().iconst(types::I32, value as i64),
        ];
        emit_helper_call(
            builder,
            regs,
            &object_aliases(context, pc, &[root, index, value]),
            helpers.list_write,
            &args,
            exit,
            pc,
        );
        builder.ins().jump(joined, &[]);
    };
    // The guard licenses the bounds; whether the list is shared is the
    // owner's own tag, which every helper that can share it reloads.
    if let Some(owner) = guarded_lists[pc] {
        let tag = load_tag(builder, regs, owner);
        let unique = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
        builder.set_cold_block(slow);
        builder.ins().brif(unique, fast, &[], slow, &[]);

        builder.switch_to_block(fast);
        let view = load_reg(builder, regs, owner);
        let pointer = builder.func.dfg.value_type(state);
        let view = resize_integer(builder, view, pointer);
        let data = builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
        let index = load_reg(builder, regs, index);
        let index = resize_integer(builder, index, pointer);
        let offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
        let element = builder.ins().iadd(data, offset);
        let new_value = load_reg(builder, regs, value);
        builder
            .ins()
            .store(MemFlagsData::trusted(), new_value, element, 0);
        clear_reg(builder, regs, value);
        builder.ins().jump(joined, &[]);

        builder.switch_to_block(slow);
        write_helper(builder);
        builder.switch_to_block(joined);
        return;
    }
    let candidate = builder.create_block();
    let tag = load_tag(builder, regs, root);
    let owned = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
    let mut valid = owned;
    if kinds[index as usize] != Some(ScalarKind::Int) {
        let index_tag = load_tag(builder, regs, index);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, index_tag, SLOT_INT);
        valid = builder.ins().band(valid, integer);
    }
    if kinds[value as usize] != Some(ScalarKind::Int) {
        let value_tag = load_tag(builder, regs, value);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, value_tag, SLOT_INT);
        valid = builder.ins().band(valid, integer);
    }
    builder.ins().brif(valid, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let view = load_reg(builder, regs, root);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let (index_value, out_of_bounds) = emit_list_index(builder, regs, sign, pc, index, len);
    let ready = builder.ins().icmp_imm_s(IntCC::Equal, out_of_bounds, 0);
    builder.ins().brif(ready, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let offset = resize_integer(builder, index_value, pointer);
    let offset = builder.ins().imul_imm_s(offset, size_of::<i64>() as i64);
    let element = builder.ins().iadd(data, offset);
    let new_value = load_reg(builder, regs, value);
    builder
        .ins()
        .store(MemFlagsData::trusted(), new_value, element, 0);
    clear_reg(builder, regs, value);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    write_helper(builder);
    builder.switch_to_block(joined);
}

fn emit_int_map_write(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    root: Reg,
    key: Reg,
    value: Reg,
) {
    let EmitContext {
        state,
        regs,
        exit,
        sign,
        helpers,
        kinds,
        ..
    } = context;
    let slow = builder.create_block();
    let candidate = builder.create_block();
    let dense = builder.create_block();
    let existing = builder.create_block();
    let update = builder.create_block();
    let append = builder.create_block();
    let append_ready = builder.create_block();
    let fast_done = builder.create_block();
    let joined = builder.create_block();

    let tag = load_tag(builder, regs, root);
    let mut supported = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_OBJECT);
    for (reg, kind) in [(key, ScalarKind::Int), (value, ScalarKind::Int)] {
        if kinds[reg as usize] != Some(kind) {
            let tag = load_tag(builder, regs, reg);
            let scalar = builder.ins().icmp_imm_s(IntCC::Equal, tag, kind.tag());
            supported = builder.ins().band(supported, scalar);
        }
    }
    builder.ins().brif(supported, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let view = load_reg(builder, regs, root);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let key_value = load_reg(builder, regs, key);
    let negative = builder
        .ins()
        .icmp_imm_s(IntCC::SignedLessThan, key_value, 0);
    let past_dense = builder
        .ins()
        .icmp(IntCC::UnsignedGreaterThan, key_value, len);
    let invalid = builder.ins().bor(negative, past_dense);
    let ready = builder.ins().icmp_imm_s(IntCC::Equal, invalid, 0);
    builder.ins().brif(ready, dense, &[], slow, &[]);

    builder.switch_to_block(dense);
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let index = resize_integer(builder, key_value, pointer);
    let offset = builder.ins().imul_imm_s(index, 2 * size_of::<i64>() as i64);
    let entry = builder.ins().iadd(data, offset);
    let in_range = builder.ins().icmp(IntCC::UnsignedLessThan, key_value, len);
    builder.ins().brif(in_range, existing, &[], append, &[]);

    builder.switch_to_block(existing);
    let stored_key = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), entry, 0);
    let matching = builder.ins().icmp(IntCC::Equal, stored_key, key_value);
    builder.ins().brif(matching, update, &[], slow, &[]);

    builder.switch_to_block(update);
    let new_value = load_reg(builder, regs, value);
    builder.ins().store(
        MemFlagsData::trusted(),
        new_value,
        entry,
        size_of::<i64>() as i32,
    );
    builder.ins().jump(fast_done, &[]);

    builder.switch_to_block(append);
    let capacity = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_CAPACITY);
    let has_capacity = builder.ins().icmp(IntCC::UnsignedLessThan, len, capacity);
    builder
        .ins()
        .brif(has_capacity, append_ready, &[], slow, &[]);

    builder.switch_to_block(append_ready);
    builder
        .ins()
        .store(MemFlagsData::trusted(), key_value, entry, 0);
    let new_value = load_reg(builder, regs, value);
    builder.ins().store(
        MemFlagsData::trusted(),
        new_value,
        entry,
        size_of::<i64>() as i32,
    );
    let next_len = builder.ins().iadd_imm_s(len, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), next_len, view, VIEW_LEN);
    let dirty = builder.ins().iconst(types::I64, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), dirty, view, VIEW_DIRTY);
    builder.ins().jump(fast_done, &[]);

    builder.switch_to_block(fast_done);
    clear_reg(builder, regs, value);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    let capacity = sign
        .upper_bound_at(pc, key)
        .and_then(|maximum| maximum.checked_add(1))
        .unwrap_or(0);
    let args = [
        state,
        builder.ins().iconst(types::I32, root as i64),
        builder.ins().iconst(types::I32, key as i64),
        builder.ins().iconst(types::I32, value as i64),
        builder.ins().iconst(types::I32, capacity as i64),
    ];
    emit_helper_call(
        builder,
        regs,
        &object_aliases(context, pc, &[root, key, value]),
        helpers.map_write,
        &args,
        exit,
        pc,
    );
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

fn emit_int_list_push(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    list: Reg,
    value: Reg,
    writeback: Reg,
) {
    let EmitContext {
        state,
        regs,
        exit,
        helpers,
        kinds,
        ..
    } = context;
    let value_is_int = kinds[value as usize] == Some(ScalarKind::Int);
    let slow = builder.create_block();
    let candidate = builder.create_block();
    let fast = builder.create_block();
    let joined = builder.create_block();

    let list_tag = load_tag(builder, regs, list);
    let owned = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, list_tag, SLOT_INT_LIST_OBJECT);
    let valid = if value_is_int {
        owned
    } else {
        let value_tag = load_tag(builder, regs, value);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, value_tag, SLOT_INT);
        builder.ins().band(owned, integer)
    };
    builder.ins().brif(valid, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let view = load_reg(builder, regs, list);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let capacity = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_CAPACITY);
    let room = builder.ins().icmp(IntCC::UnsignedLessThan, len, capacity);
    builder.ins().brif(room, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let offset = resize_integer(builder, len, pointer);
    let offset = builder.ins().imul_imm_s(offset, size_of::<i64>() as i64);
    let element = builder.ins().iadd(data, offset);
    let value_bits = load_reg(builder, regs, value);
    builder
        .ins()
        .store(MemFlagsData::trusted(), value_bits, element, 0);
    let next_len = builder.ins().iadd_imm_s(len, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), next_len, view, VIEW_LEN);
    let dirty = builder.ins().iconst(types::I64, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), dirty, view, VIEW_DIRTY);
    if list != writeback {
        clear_reg(builder, regs, list);
        let object = builder.ins().iconst(types::I64, SLOT_INT_LIST_OBJECT);
        store_tagged(builder, regs, writeback, view, object);
    }
    clear_reg(builder, regs, value);
    let zero = builder.ins().iconst(types::I64, 0);
    store_reg(builder, regs, dst, zero, ScalarKind::Unit);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    let args = [
        state,
        builder.ins().iconst(types::I32, dst as i64),
        builder.ins().iconst(types::I32, list as i64),
        builder.ins().iconst(types::I32, value as i64),
        builder.ins().iconst(types::I32, writeback as i64),
    ];
    let affected = object_aliases(context, pc, &[dst, list, value, writeback]);
    emit_helper_call(builder, regs, &affected, helpers.list_push, &args, exit, pc);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

fn resize_integer(builder: &mut FunctionBuilder<'_>, value: Value, ty: Type) -> Value {
    match builder.func.dfg.value_type(value).bits().cmp(&ty.bits()) {
        std::cmp::Ordering::Less => builder.ins().uextend(ty, value),
        std::cmp::Ordering::Equal => value,
        std::cmp::Ordering::Greater => builder.ins().ireduce(ty, value),
    }
}

fn emit_equality(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    a: Reg,
    b: Reg,
    negated: bool,
) -> Value {
    let EmitContext {
        regs, exit, kinds, ..
    } = context;
    let kind = kinds[a as usize];
    if let Some(kind) = kind {
        if kind == ScalarKind::Float {
            let a = load_float(builder, regs, a);
            let b = load_float(builder, regs, b);
            return builder.ins().fcmp(
                if negated {
                    FloatCC::NotEqual
                } else {
                    FloatCC::Equal
                },
                a,
                b,
            );
        }
        let a = load_reg(builder, regs, a);
        let b = load_reg(builder, regs, b);
        return builder.ins().icmp(
            if negated {
                IntCC::NotEqual
            } else {
                IntCC::Equal
            },
            a,
            b,
        );
    }
    let a_tag = load_tag(builder, regs, a);
    let b_tag = load_tag(builder, regs, b);
    let matching = builder.ins().icmp(IntCC::Equal, a_tag, b_tag);
    let mut scalar = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_INT);
    for tag in [SLOT_FLOAT, SLOT_BOOL, SLOT_UNIT] {
        let matches = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, tag);
        scalar = builder.ins().bor(scalar, matches);
    }
    let supported = builder.ins().band(matching, scalar);
    let unsupported = builder.ins().icmp_imm_s(IntCC::Equal, supported, 0);
    fallback_if(builder, regs, unsupported, exit, pc);

    let floating = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_FLOAT);
    let floats = builder.create_block();
    let integers = builder.create_block();
    let joined = builder.create_block();
    builder.append_block_param(joined, types::I8);
    builder.ins().brif(floating, floats, &[], integers, &[]);

    builder.switch_to_block(floats);
    let a_float = load_float(builder, regs, a);
    let b_float = load_float(builder, regs, b);
    let value = builder.ins().fcmp(
        if negated {
            FloatCC::NotEqual
        } else {
            FloatCC::Equal
        },
        a_float,
        b_float,
    );
    let value = [value.into()];
    builder.ins().jump(joined, &value);

    builder.switch_to_block(integers);
    let a = load_reg(builder, regs, a);
    let b = load_reg(builder, regs, b);
    let value = builder.ins().icmp(
        if negated {
            IntCC::NotEqual
        } else {
            IntCC::Equal
        },
        a,
        b,
    );
    let value = [value.into()];
    builder.ins().jump(joined, &value);

    builder.switch_to_block(joined);
    builder.block_params(joined)[0]
}

fn emit_ordering(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    a: Reg,
    b: Reg,
    integer: IntCC,
    float: FloatCC,
) -> Value {
    let EmitContext {
        regs, exit, kinds, ..
    } = context;
    let kind = kinds[a as usize];
    match kind {
        Some(ScalarKind::Int) => {
            let a = load_reg(builder, regs, a);
            let b = load_reg(builder, regs, b);
            return builder.ins().icmp(integer, a, b);
        }
        Some(ScalarKind::Float) => {
            let a = load_float(builder, regs, a);
            let b = load_float(builder, regs, b);
            return builder.ins().fcmp(float, a, b);
        }
        Some(ScalarKind::Fixed(kind)) => {
            let a = load_reg(builder, regs, a);
            let b = load_reg(builder, regs, b);
            let condition = if kind.signed() {
                integer
            } else {
                integer.unsigned()
            };
            return builder.ins().icmp(condition, a, b);
        }
        _ => {}
    }
    let a_tag = load_tag(builder, regs, a);
    let b_tag = load_tag(builder, regs, b);
    let different = builder.ins().icmp(IntCC::NotEqual, a_tag, b_tag);
    let integer_tag = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_INT);
    let float_tag = builder.ins().icmp_imm_s(IntCC::Equal, a_tag, SLOT_FLOAT);
    let scalar = builder.ins().bor(integer_tag, float_tag);
    let unsupported_tag = builder.ins().icmp_imm_s(IntCC::Equal, scalar, 0);
    let unsupported = builder.ins().bor(different, unsupported_tag);
    fallback_if(builder, regs, unsupported, exit, pc);

    let floats = builder.create_block();
    let integers = builder.create_block();
    let joined = builder.create_block();
    builder.append_block_param(joined, types::I8);
    builder.ins().brif(float_tag, floats, &[], integers, &[]);

    builder.switch_to_block(floats);
    let a_float = load_float(builder, regs, a);
    let b_float = load_float(builder, regs, b);
    let value = builder.ins().fcmp(float, a_float, b_float);
    let value = [value.into()];
    builder.ins().jump(joined, &value);

    builder.switch_to_block(integers);
    let a = load_reg(builder, regs, a);
    let b = load_reg(builder, regs, b);
    let value = builder.ins().icmp(integer, a, b);
    let value = [value.into()];
    builder.ins().jump(joined, &value);

    builder.switch_to_block(joined);
    builder.block_params(joined)[0]
}

fn emit_backedge(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    target: Block,
    target_pc: u32,
    live: &[bool],
) {
    let fuel = regs.fuel(builder);
    let remaining = builder.ins().iadd_imm_s(fuel, -1);
    regs.set_fuel(builder, remaining);
    let exhausted = builder.ins().icmp_imm_s(IntCC::Equal, remaining, 0);
    let yielded = builder.create_block();
    let continued = builder.create_block();
    builder.ins().brif(exhausted, yielded, &[], continued, &[]);

    builder.switch_to_block(yielded);
    regs.spill_live(builder, live);
    regs.spill_fuel(builder, exit);
    let pc = builder.ins().iconst(types::I32, target_pc as i64);
    store_exit(builder, exit, EXIT_PC, pc);
    let status = builder.ins().iconst(types::I32, STATUS_YIELDED as i64);
    store_exit(builder, exit, EXIT_STATUS, status);
    regs.return_control(builder);

    builder.switch_to_block(continued);
    builder.ins().jump(target, &[]);
}

fn emit_div(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    operands: (Reg, Reg),
    remainder: bool,
) {
    let (lhs, rhs) = operands;
    let lhs = load_reg(builder, context.regs, lhs);
    let rhs = load_reg(builder, context.regs, rhs);
    emit_checked_div(builder, context, pc, dst, (lhs, rhs), remainder);
}

#[derive(Clone, Copy)]
enum FloatOp {
    Add,
    Sub,
    Mul,
    Div,
}

fn emit_float(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    operands: (Reg, Reg),
    operation: FloatOp,
) {
    let regs = context.regs;
    let (a, b) = operands;
    let a = load_float(builder, regs, a);
    let b = load_float(builder, regs, b);
    if matches!(operation, FloatOp::Div) {
        let zero = builder.ins().f64const(Ieee64::with_bits(0));
        let zero = builder.ins().fcmp(FloatCC::Equal, b, zero);
        trap_if(builder, context, zero, pc, NativeTrapKind::DivByZero);
    }
    let value = match operation {
        FloatOp::Add => builder.ins().fadd(a, b),
        FloatOp::Sub => builder.ins().fsub(a, b),
        FloatOp::Mul => builder.ins().fmul(a, b),
        FloatOp::Div => builder.ins().fdiv(a, b),
    };
    let kind = match operation {
        FloatOp::Add => NativeTrapKind::FloatAddOverflow,
        FloatOp::Sub => NativeTrapKind::FloatSubOverflow,
        FloatOp::Mul => NativeTrapKind::FloatMulOverflow,
        FloatOp::Div => NativeTrapKind::FloatDivOverflow,
    };
    let bits = builder
        .ins()
        .bitcast(types::I64, MemFlagsData::new(), value);
    let exponent = builder
        .ins()
        .iconst(types::I64, 0x7ff0_0000_0000_0000_u64 as i64);
    let masked = builder.ins().band(bits, exponent);
    let non_finite = builder.ins().icmp(IntCC::Equal, masked, exponent);
    trap_if(builder, context, non_finite, pc, kind);
    store_reg(builder, regs, dst, bits, ScalarKind::Float);
}

fn emit_div_imm(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    operand: (Reg, i64),
    remainder: bool,
) {
    let EmitContext { regs, sign, .. } = context;
    let (src, immediate) = operand;
    let lhs = load_reg(builder, regs, src);
    let magnitude = immediate.unsigned_abs();
    if magnitude.is_power_of_two() {
        let mask = builder.ins().iconst(types::I64, (magnitude - 1) as i64);
        let nonnegative = sign.nonnegative_at(pc, src);
        let (adjusted, bias) = if nonnegative {
            (lhs, builder.ins().iconst(types::I64, 0))
        } else {
            let shift = builder.ins().iconst(types::I64, 63);
            let sign = builder.ins().sshr(lhs, shift);
            let bias = builder.ins().band(sign, mask);
            (builder.ins().iadd(lhs, bias), bias)
        };
        let value = if remainder {
            let masked = builder.ins().band(adjusted, mask);
            builder.ins().isub(masked, bias)
        } else {
            let shift = builder
                .ins()
                .iconst(types::I64, magnitude.trailing_zeros() as i64);
            let quotient = builder.ins().sshr(adjusted, shift);
            if immediate < 0 {
                if immediate == -1 {
                    let overflow = builder.ins().icmp_imm_s(IntCC::Equal, lhs, i64::MIN);
                    trap_if(builder, context, overflow, pc, NativeTrapKind::DivOverflow);
                }
                builder.ins().ineg(quotient)
            } else {
                quotient
            }
        };
        store_reg(builder, regs, dst, value, ScalarKind::Int);
        return;
    }
    let rhs = builder.ins().iconst(types::I64, immediate);
    emit_checked_div(builder, context, pc, dst, (lhs, rhs), remainder);
}

/// A pooled constant as the native scalar it is, when it fits a machine word.
fn native_number(program: &Program, index: u32) -> Option<NativeValue> {
    let number = program.numbers.get(index as usize)?;
    let value = match *number {
        crate::vm::code::Number::Fixed(value) => crate::interp::value::Value::Fixed(value),
        crate::vm::code::Number::Raw(value) => crate::interp::value::Value::Raw(value),
    };
    scalar_ref(&value)
}

/// Whether a numeric instruction lowers: its domain fits a machine word, and
/// a raw float remainder, which Cranelift has no instruction for, stays on
/// the VM.
fn native_numeric(numeric: crate::vm::code::Numeric) -> bool {
    match numeric.kind {
        NumKind::Raw(_) => numeric.op != NumOp::Rem,
        kind => ScalarType::of(kind).is_some(),
    }
}

/// An integer word brought back to its domain's canonical form: the low
/// `bits` sign- or zero-extended.
fn canonical_word(builder: &mut FunctionBuilder<'_>, kind: IntKind, value: Value) -> Value {
    let narrow = match kind.bits() {
        8 => types::I8,
        16 => types::I16,
        32 => types::I32,
        _ => return value,
    };
    let low = builder.ins().ireduce(narrow, value);
    if kind.signed() {
        builder.ins().sextend(types::I64, low)
    } else {
        builder.ins().uextend(types::I64, low)
    }
}

/// Fixed-width and raw float arithmetic and bits. A result outside the
/// domain, a zero divisor or a shift count outside the width hands the
/// instruction back to the VM, which reports the panic with its domain.
fn emit_numeric(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    (a, b): (Reg, Option<Reg>),
    numeric: crate::vm::code::Numeric,
) {
    let EmitContext { regs, exit, .. } = context;
    let kind = match numeric.kind {
        NumKind::Raw(kind) => {
            emit_raw(builder, regs, dst, (a, b), numeric.op, kind);
            return;
        }
        NumKind::Int(kind) => kind,
    };
    let lhs = load_reg(builder, regs, a);
    let rhs = b.map(|b| load_reg(builder, regs, b));
    let rhs = || rhs.expect("a binary operand");
    let wide = kind.bits() == 64;
    let mut outside = None;
    let value = match numeric.op {
        NumOp::Add | NumOp::Sub | NumOp::Mul if wide && kind.signed() => {
            let (value, overflow) = match numeric.op {
                NumOp::Add => builder.ins().sadd_overflow(lhs, rhs()),
                NumOp::Sub => builder.ins().ssub_overflow(lhs, rhs()),
                _ => builder.ins().smul_overflow(lhs, rhs()),
            };
            outside = Some(overflow);
            value
        }
        NumOp::Add | NumOp::Sub | NumOp::Mul if wide => {
            let (value, overflow) = match numeric.op {
                NumOp::Add => builder.ins().uadd_overflow(lhs, rhs()),
                NumOp::Sub => builder.ins().usub_overflow(lhs, rhs()),
                _ => builder.ins().umul_overflow(lhs, rhs()),
            };
            outside = Some(overflow);
            value
        }
        NumOp::Add | NumOp::Sub | NumOp::Mul | NumOp::Neg => {
            let value = match numeric.op {
                NumOp::Add => builder.ins().iadd(lhs, rhs()),
                NumOp::Sub => builder.ins().isub(lhs, rhs()),
                NumOp::Mul => builder.ins().imul(lhs, rhs()),
                _ => builder.ins().ineg(lhs),
            };
            let canonical = canonical_word(builder, kind, value);
            outside = Some(builder.ins().icmp(IntCC::NotEqual, canonical, value));
            value
        }
        NumOp::Div | NumOp::Rem => {
            let zero = builder.ins().icmp_imm_s(IntCC::Equal, rhs(), 0);
            fallback_if(builder, regs, zero, exit, pc);
            if kind.signed() {
                let value = if numeric.op == NumOp::Div {
                    builder.ins().sdiv(lhs, rhs())
                } else {
                    builder.ins().srem(lhs, rhs())
                };
                let canonical = canonical_word(builder, kind, value);
                outside = Some(builder.ins().icmp(IntCC::NotEqual, canonical, value));
                value
            } else if numeric.op == NumOp::Div {
                builder.ins().udiv(lhs, rhs())
            } else {
                builder.ins().urem(lhs, rhs())
            }
        }
        NumOp::BitAnd => builder.ins().band(lhs, rhs()),
        NumOp::BitOr => builder.ins().bor(lhs, rhs()),
        NumOp::BitXor => builder.ins().bxor(lhs, rhs()),
        NumOp::BitNot => {
            let value = builder.ins().bnot(lhs);
            canonical_word(builder, kind, value)
        }
        NumOp::Shl | NumOp::Shr => {
            let count = rhs();
            let invalid = builder.ins().icmp_imm_u(
                IntCC::UnsignedGreaterThanOrEqual,
                count,
                i64::from(kind.bits()),
            );
            fallback_if(builder, regs, invalid, exit, pc);
            match (numeric.op, kind.signed()) {
                (NumOp::Shl, _) => {
                    let value = builder.ins().ishl(lhs, count);
                    canonical_word(builder, kind, value)
                }
                (_, true) => builder.ins().sshr(lhs, count),
                (_, false) => builder.ins().ushr(lhs, count),
            }
        }
    };
    if let Some(outside) = outside {
        fallback_if(builder, regs, outside, exit, pc);
    }
    let stored = match kind {
        IntKind::I64 => ScalarKind::Int,
        kind => ScalarKind::Fixed(kind),
    };
    store_reg(builder, regs, dst, value, stored);
}

/// IEEE 754 arithmetic in the value's width; a NaN result becomes the
/// canonical quiet NaN ([ADR-0157]).
fn emit_raw(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    dst: Reg,
    (a, b): (Reg, Option<Reg>),
    op: NumOp,
    kind: FloatKind,
) {
    let (float, word) = match kind {
        FloatKind::F32 => (types::F32, types::I32),
        FloatKind::F64 => (types::F64, types::I64),
    };
    let load = |builder: &mut FunctionBuilder<'_>, reg: Reg| {
        let bits = load_reg(builder, regs, reg);
        let bits = if word == types::I64 {
            bits
        } else {
            builder.ins().ireduce(word, bits)
        };
        builder.ins().bitcast(float, MemFlagsData::new(), bits)
    };
    let lhs = load(builder, a);
    let value = match op {
        NumOp::Neg => builder.ins().fneg(lhs),
        _ => {
            let rhs = load(builder, b.expect("a binary operand"));
            match op {
                NumOp::Add => builder.ins().fadd(lhs, rhs),
                NumOp::Sub => builder.ins().fsub(lhs, rhs),
                NumOp::Mul => builder.ins().fmul(lhs, rhs),
                NumOp::Div => builder.ins().fdiv(lhs, rhs),
                _ => unreachable!("only arithmetic lowers on a raw float"),
            }
        }
    };
    let nan = builder.ins().fcmp(FloatCC::Unordered, value, value);
    let bits = builder.ins().bitcast(word, MemFlagsData::new(), value);
    let bits = if word == types::I64 {
        bits
    } else {
        builder.ins().uextend(types::I64, bits)
    };
    let canonical = builder
        .ins()
        .iconst(types::I64, kind.canonical_nan() as i64);
    let bits = builder.ins().select(nan, canonical, bits);
    store_reg(builder, regs, dst, bits, ScalarKind::Raw(kind));
}

fn emit_checked_div(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    operands: (Value, Value),
    remainder: bool,
) {
    let (lhs, rhs) = operands;
    let zero = builder.ins().icmp_imm_s(IntCC::Equal, rhs, 0);
    trap_if(
        builder,
        context,
        zero,
        pc,
        if remainder {
            NativeTrapKind::RemByZero
        } else {
            NativeTrapKind::DivByZero
        },
    );
    let minimum = builder.ins().iconst(types::I64, i64::MIN);
    let negative_one = builder.ins().iconst(types::I64, -1);
    let minimum = builder.ins().icmp(IntCC::Equal, lhs, minimum);
    let negative_one = builder.ins().icmp(IntCC::Equal, rhs, negative_one);
    let overflow = builder.ins().band(minimum, negative_one);
    let value = if remainder {
        let wrapped = builder.create_block();
        let ordinary = builder.create_block();
        let joined = builder.create_block();
        builder.append_block_param(joined, types::I64);
        builder.ins().brif(overflow, wrapped, &[], ordinary, &[]);
        builder.switch_to_block(wrapped);
        let zero = builder.ins().iconst(types::I64, 0);
        let zero = [zero.into()];
        builder.ins().jump(joined, &zero);
        builder.switch_to_block(ordinary);
        let value = builder.ins().srem(lhs, rhs);
        let value = [value.into()];
        builder.ins().jump(joined, &value);
        builder.switch_to_block(joined);
        builder.block_params(joined)[0]
    } else {
        trap_if(builder, context, overflow, pc, NativeTrapKind::DivOverflow);
        builder.ins().sdiv(lhs, rhs)
    };
    store_reg(builder, context.regs, dst, value, ScalarKind::Int);
}

/// Terminal traps publish owners and operands of their active cleanup plan.
fn trap_if(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    condition: Value,
    pc: usize,
    kind: NativeTrapKind,
) {
    let EmitContext { regs, exit, .. } = context;
    let trapped = builder.create_block();
    let continued = builder.create_block();
    builder.ins().brif(condition, trapped, &[], continued, &[]);
    builder.switch_to_block(trapped);
    regs.spill_live(builder, &regs.unwind[pc]);
    regs.spill_fuel(builder, exit);
    regs.store_trap_body(builder, exit);
    let kind = builder.ins().iconst(types::I32, kind as i64);
    store_exit(builder, exit, EXIT_TRAP, kind);
    let pc = builder.ins().iconst(types::I32, pc as i64);
    store_exit(builder, exit, EXIT_PC, pc);
    let status = builder.ins().iconst(types::I32, STATUS_FINISHED as i64);
    store_exit(builder, exit, EXIT_STATUS, status);
    regs.return_control(builder);
    builder.switch_to_block(continued);
}

fn fallback_if(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    condition: Value,
    exit: Value,
    pc: usize,
) {
    exit_if(builder, regs, condition, exit, pc, STATUS_VM_FALLBACK);
}

fn exit_if(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    condition: Value,
    exit: Value,
    pc: usize,
    status: u32,
) {
    let fallback = builder.create_block();
    let continued = builder.create_block();
    builder.ins().brif(condition, fallback, &[], continued, &[]);
    builder.switch_to_block(fallback);
    emit_vm_exit(builder, regs, exit, pc, status);
    builder.switch_to_block(continued);
}

/// The register copy a fused struct projection absorbed, lowered as `emit_op` lowers it.
fn emit_scalar_shuffle(builder: &mut FunctionBuilder<'_>, context: EmitContext<'_>, pc: usize) {
    let (dst, src, take) = match context.body.code[pc] {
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
        )
        | Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        )
        | Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => (dst, src, false),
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
        )
        | Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        )
        | Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => (dst, src, true),
        op => unreachable!("fused struct projections absorb only register copies, not {op:?}"),
    };
    copy_reg(builder, context, pc, dst, src, take);
}

fn copy_reg(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    take: bool,
) {
    let EmitContext { regs, exit, .. } = context;

    let kind = direct_scalar_kind_at(context, pc, src);
    if kind.is_none() && !take {
        let cloned = builder.create_block();
        let scalar = builder.create_block();
        let joined = builder.create_block();
        let tag = load_tag(builder, regs, src);
        let scalar_tag = builder.ins().iadd_imm_s(tag, -SLOT_INT);
        let scalar_source = builder
            .ins()
            .icmp_imm_s(IntCC::UnsignedLessThan, scalar_tag, 4);
        let tree_source = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT);
        let direct_source = builder.ins().bor(scalar_source, tree_source);
        let dst_tag = load_tag(builder, regs, dst);
        let generic_object = builder.ins().icmp_imm_s(IntCC::Equal, dst_tag, SLOT_OBJECT);
        let int_list = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_INT_LIST_OBJECT);
        let shared_int_list =
            builder
                .ins()
                .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_SHARED_INT_LIST_OBJECT);
        let int_map = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_INT_MAP_OBJECT);
        let shared_int_map =
            builder
                .ins()
                .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_SHARED_INT_MAP_OBJECT);
        let owned = builder.ins().bor(generic_object, int_list);
        let owned = builder.ins().bor(owned, shared_int_list);
        let owned = builder.ins().bor(owned, int_map);
        let owned = builder.ins().bor(owned, shared_int_map);
        let destination_clear = builder.ins().icmp_imm_s(IntCC::Equal, owned, 0);
        let direct_source = builder.ins().band(direct_source, destination_clear);
        builder.ins().brif(direct_source, scalar, &[], cloned, &[]);

        builder.switch_to_block(scalar);
        let value = load_reg(builder, regs, src);
        store_tagged(builder, regs, dst, value, tag);
        builder.ins().jump(joined, &[]);

        builder.switch_to_block(cloned);
        emit_clone_object(builder, context, pc, dst, src);
        builder.ins().jump(joined, &[]);

        builder.switch_to_block(joined);
        return;
    }
    if let Some(kind) = kind {
        let value = load_reg(builder, regs, src);
        if take {
            clear_reg(builder, regs, src);
        }
        store_reg(builder, regs, dst, value, kind);
        return;
    }
    let tag = load_tag(builder, regs, src);
    let uninitialized = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_UNINIT);
    let opaque = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OPAQUE);
    let unsupported = builder.ins().bor(uninitialized, opaque);
    let object = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OBJECT);
    let borrowed = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_BORROWED);
    let int_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
    let int_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_BORROWED);
    let shared_int_object =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_OBJECT);
    let shared_int_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_BORROWED);
    let int_map_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_OBJECT);
    let int_map_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_BORROWED);
    let shared_int_map_object =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_MAP_OBJECT);
    let shared_int_map_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_MAP_BORROWED);
    let tree_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT);
    let tree_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_BORROWED);
    let object = builder.ins().bor(object, int_object);
    let object = builder.ins().bor(object, shared_int_object);
    let object = builder.ins().bor(object, int_map_object);
    let object = builder.ins().bor(object, shared_int_map_object);
    let object = builder.ins().bor(object, tree_object);
    let borrowed = builder.ins().bor(borrowed, int_borrowed);
    let borrowed = builder.ins().bor(borrowed, shared_int_borrowed);
    let borrowed = builder.ins().bor(borrowed, int_map_borrowed);
    let borrowed = builder.ins().bor(borrowed, shared_int_map_borrowed);
    let borrowed = builder.ins().bor(borrowed, tree_borrowed);
    let unsupported = if take {
        builder.ins().bor(unsupported, borrowed)
    } else {
        let unsupported = builder.ins().bor(unsupported, object);
        builder.ins().bor(unsupported, borrowed)
    };
    fallback_if(builder, regs, unsupported, exit, pc);
    let value = load_reg(builder, regs, src);
    if take {
        clear_reg(builder, regs, src);
    }
    store_tagged(builder, regs, dst, value, tag);
}

/// Where native control lands: a loop region's guarded entry when the edge
/// enters that region from outside it, a loop header's preheader when the edge
/// runs forward to it, and the target's own block otherwise. Every way into a
/// loop except its back edges meets in the preheader, so the header carries
/// only what the loop changes.
#[derive(Clone, Copy)]
struct Targets<'a> {
    blocks: &'a [Block],
    preheaders: &'a [Option<Block>],
    guarded: &'a [Option<Block>],
    regions: &'a [usize],
}

impl Targets<'_> {
    fn get(&self, from: usize, to: usize) -> Option<Block> {
        let block = *self.blocks.get(to)?;
        Some(match self.guarded[to] {
            Some(entry) if self.regions[from] != self.regions[to] => entry,
            _ if to > from => self.preheaders[to].unwrap_or(block),
            _ => block,
        })
    }

    fn branch(&self, from: usize, target: u32) -> Result<Block, String> {
        self.get(from, target as usize)
            .ok_or_else(|| format!("branch target {target} is outside its body"))
    }
}

fn load_reg(builder: &mut FunctionBuilder<'_>, regs: &NativeRegisters, reg: Reg) -> Value {
    regs.value(builder, reg)
}

fn load_tag(builder: &mut FunctionBuilder<'_>, regs: &NativeRegisters, reg: Reg) -> Value {
    regs.tag(builder, reg)
}

fn load_float(builder: &mut FunctionBuilder<'_>, regs: &NativeRegisters, reg: Reg) -> Value {
    let bits = load_reg(builder, regs, reg);
    builder.ins().bitcast(types::F64, MemFlagsData::new(), bits)
}

fn store_float(builder: &mut FunctionBuilder<'_>, regs: &NativeRegisters, reg: Reg, value: Value) {
    let bits = builder
        .ins()
        .bitcast(types::I64, MemFlagsData::new(), value);
    store_reg(builder, regs, reg, bits, ScalarKind::Float);
}

fn store_reg(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    reg: Reg,
    value: Value,
    kind: ScalarKind,
) {
    let tag = builder.ins().iconst(types::I64, kind.tag());
    store_tagged(builder, regs, reg, value, tag);
}

fn store_tagged(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    reg: Reg,
    value: Value,
    tag: Value,
) {
    regs.set(builder, reg, value, tag);
}

fn clear_reg(builder: &mut FunctionBuilder<'_>, regs: &NativeRegisters, reg: Reg) {
    regs.clear(builder, reg);
}

fn store_exit(builder: &mut FunctionBuilder<'_>, exit: Value, offset: i32, value: Value) {
    builder
        .ins()
        .store(MemFlagsData::trusted(), value, exit, offset);
}

fn register_offset(reg: Reg) -> i32 {
    i32::try_from(reg as i64 * size_of::<i64>() as i64 * 2)
        .expect("a body register offset fits i32")
}

fn initialized_offset(reg: Reg) -> i32 {
    register_offset(reg) + size_of::<i64>() as i32
}

#[cfg(test)]
mod tests;
