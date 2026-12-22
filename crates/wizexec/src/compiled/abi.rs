//! The contract between compiled code and the runtime it calls ([ADR-0236]): the object header, the
//! value forms compiled code holds, the task context it reads, the status every call returns, and the
//! signatures of the shared runtime entries.

use std::cell::Cell;
use std::mem::{offset_of, size_of};

/// Bump the suffix for incompatible layouts, helper signatures or calling conventions.
#[macro_export]
macro_rules! compiled_symbol {
    ($name:ident) => {
        concat!(stringify!($name), "_abi3")
    };
}

/// An object's entry in the executable's layout table.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct LayoutId(pub u32);

pub const DICTIONARY_SLOT: i32 = size_of::<Header>() as i32;
pub const DICTIONARY_WITNESSES: i32 = DICTIONARY_SLOT + size_of::<u64>() as i32;

impl LayoutId {
    pub const ABSENT: Self = Self(u32::MAX);
}

/// A failure site's entry in the executable's site table: its body and source position.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SiteId(pub u32);

impl SiteId {
    /// An adapter contributes no guest frame. Its caller supplies the source location.
    pub const CALLER: Self = Self(u32::MAX);
}

/// The first 16 bytes of every object a register, field or element points to.
#[repr(C, align(8))]
#[derive(Debug)]
pub struct Header {
    /// Compiled code increments and decrements it in place; the decrement that reaches zero calls [`Free`].
    pub count: Cell<u64>,
    pub layout: LayoutId,
    /// An enum value's variant; zero for every other object.
    pub tag: u32,
}

/// The count a static object starts at, which no run can release to zero.
pub const STATIC_COUNT: u64 = 1 << 62;

#[repr(C)]
#[derive(Debug)]
pub struct Closure {
    pub header: Header,
    pub code: *const (),
}

/// A function value at a type other than its own: a call converts between `source`, the type of
/// `target`, and the type it is held at.
#[repr(C)]
#[derive(Debug)]
pub struct Bridge {
    pub closure: Closure,
    pub target: *mut Closure,
    pub source: LayoutId,
}

pub const BRIDGE_TARGET: u32 = offset_of!(Bridge, target) as u32;

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TaskState {
    Running,
    Done,
    Cancelled,
    Taken,
    Exited,
}

#[repr(C)]
#[derive(Debug)]
pub struct Task {
    pub(super) header: Header,
    pub(super) slot: u32,
    pub(super) state: TaskState,
    pub(super) generation: u64,
    pub(super) result: [std::mem::MaybeUninit<u64>; 3],
}

pub const TASK_RESULT: i32 = offset_of!(Task, result) as i32;
pub type CallbackEntry =
    unsafe extern "C" fn(*mut Context, *mut Closure, *mut u8, *const u8) -> Status;

pub type SpawnEntry = unsafe extern "C" fn(*mut Context, *mut Closure, *mut u8) -> Status;
#[repr(u32)]
#[derive(Clone, Copy, Debug)]
pub enum ScopeAction {
    Enter,
    Exit,
    Unwind,
}

pub const CLOSURE_CODE: i32 = offset_of!(Closure, code) as i32;

/// A `List` or `Bytes` value: a window over a counted buffer, which slicing shares.
#[repr(C)]
#[derive(Debug)]
pub struct Sequence {
    pub buffer: *mut Buffer,
    pub start: u64,
    pub len: u64,
}

/// A sequence's storage; its elements follow at their width from [`BUFFER_ELEMENTS`].
#[repr(C)]
#[derive(Debug)]
pub struct Buffer {
    pub header: Header,
    pub len: u64,
    pub capacity: u64,
}

/// Ordered tables keep an index before their entries. A deque starts at `front`
/// and wraps at capacity. A heap occupies the first `len` entries.
#[repr(C)]
#[derive(Debug)]
pub struct Store {
    pub header: Header,
    pub len: usize,
    pub capacity: usize,
    pub used: usize,
    pub front: usize,
    pub buckets: usize,
}

/// Immutable UTF-8 text; its bytes follow from [`TEXT_BYTES`].
#[repr(C)]
#[derive(Debug)]
pub struct Text {
    pub header: Header,
    pub len: u64,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug)]
pub enum Admission {
    Guest,
    Cleanup,
    Synthetic,
}

#[repr(C)]
#[derive(Debug)]
pub struct Caller {
    pub previous: *const Self,
    pub site: SiteId,
}

/// What a task's compiled code reads and writes of its task; one per task, at a fixed address while it lives.
#[repr(C)]
#[derive(Debug)]
pub struct Context {
    /// Calls this task has entered and not left, which each body's entry checks against `depth_limit`.
    pub depth: u32,
    pub depth_limit: u32,
    /// Consumed at entry before any other call or checkpoint.
    pub admission: Admission,
    /// Nonzero when a checkpoint has something to deliver: a cancellation, a scope's failure or a signal.
    pub interrupt: u32,
    pub(super) retired: u32,
    pub(super) dirty: bool,
    /// Back edges and calls left before the task yields its turn.
    pub fuel: u32,
    /// The lowest stack address code on this task's stack may grow to before it must refuse to go deeper.
    pub floor: usize,
    pub(super) stack_cursor: usize,
    pub(super) memory: *const (),
    /// The runtime's task, opaque to compiled code.
    pub task: *mut (),
    pub(super) caller: *const Caller,
    pub(super) yielder: *const (),
    pub constants: *mut Constant,
    /// Module, span start and span end for an indirect call to a host builtin.
    pub indirect_source: [u32; 3],
}

impl Context {
    pub const fn new() -> Self {
        Self {
            depth: 0,
            depth_limit: 0,
            admission: Admission::Guest,
            interrupt: 0,
            retired: 0,
            dirty: false,
            fuel: 0,
            floor: usize::MAX,
            stack_cursor: 0,
            memory: std::ptr::null(),
            task: std::ptr::null_mut(),
            caller: std::ptr::null(),
            yielder: std::ptr::null(),
            constants: std::ptr::null_mut(),
            indirect_source: [0; 3],
        }
    }
}

impl Default for Context {
    fn default() -> Self {
        Self::new()
    }
}

/// What every body and every runtime entry that can fail returns: [`RETURNED`], or [`UNWINDING`] with
/// the failure held by the context's task.
pub type Status = u32;
pub const RETURNED: Status = 0;
pub const UNWINDING: Status = 1;

pub const STORE_LEN: i32 = offset_of!(Store, len) as i32;
pub const STORE_USED: i32 = offset_of!(Store, used) as i32;
pub const HEADER_COUNT: i32 = offset_of!(Header, count) as i32;
pub const HEADER_LAYOUT: i32 = offset_of!(Header, layout) as i32;
pub const HEADER_TAG: i32 = offset_of!(Header, tag) as i32;
pub const SEQUENCE_BUFFER: i32 = offset_of!(Sequence, buffer) as i32;
pub const SEQUENCE_START: i32 = offset_of!(Sequence, start) as i32;
pub const SEQUENCE_LEN: i32 = offset_of!(Sequence, len) as i32;
pub const BUFFER_LEN: i32 = offset_of!(Buffer, len) as i32;
pub const BUFFER_CAPACITY: i32 = offset_of!(Buffer, capacity) as i32;
pub const BUFFER_ELEMENTS: i32 = size_of::<Buffer>() as i32;
pub const TEXT_LEN: i32 = offset_of!(Text, len) as i32;
pub const TEXT_BYTES: i32 = size_of::<Text>() as i32;
pub const INDIRECT_SOURCE: i32 = offset_of!(Context, indirect_source) as i32;
pub const CONTEXT_CALLER: i32 = offset_of!(Context, caller) as i32;
pub const CONTEXT_DEPTH: i32 = offset_of!(Context, depth) as i32;
pub const CONTEXT_DEPTH_LIMIT: i32 = offset_of!(Context, depth_limit) as i32;
pub const CONTEXT_ADMISSION: i32 = offset_of!(Context, admission) as i32;
pub const CONTEXT_RETIRED: i32 = offset_of!(Context, retired) as i32;
pub const CONTEXT_INTERRUPT: i32 = offset_of!(Context, interrupt) as i32;
pub const CONTEXT_FUEL: i32 = offset_of!(Context, fuel) as i32;
pub const CONTEXT_STACK_CURSOR: i32 = offset_of!(Context, stack_cursor) as i32;
pub const CONTEXT_MEMORY: i32 = offset_of!(Context, memory) as i32;
pub const MEMORY_REMAINING: i32 = crate::execution::GuestMemory::REMAINING;
pub const MEMORY_MINIMUM: i32 = crate::execution::GuestMemory::MINIMUM;
pub const CONTEXT_FLOOR: i32 = offset_of!(Context, floor) as i32;

const _: () = assert!(size_of::<Header>() == 16);
const _: () = assert!(size_of::<Sequence>() == 24);
const _: () = assert!(BUFFER_ELEMENTS % 16 == 0 && TEXT_BYTES % 8 == 0);

pub type Entry = unsafe extern "C" fn(*mut Context) -> Status;

#[repr(C)]
#[derive(Debug)]
pub struct Launch {
    pub entry: Entry,
    pub frame: usize,
    pub constants: usize,
    pub record_bytes: usize,
    pub table: *const super::layouts::StaticTable,
}

#[repr(C)]
#[derive(Default, Debug)]
pub struct Constant {
    pub state: u32,
    pub owner: *mut Header,
    pub words: [u64; 3],
    pub(super) failure: Option<Box<super::failure::Failure>>,
}

pub const READY: u32 = 1;
pub const RAISED: u32 = 2;
pub const CONTEXT_CONSTANTS: i32 = offset_of!(Context, constants) as i32;
pub const CONSTANT_STATE: i32 = offset_of!(Constant, state) as i32;
pub const CONSTANT_OWNER: i32 = offset_of!(Constant, owner) as i32;
pub const CONSTANT_WORDS: i32 = offset_of!(Constant, words) as i32;

/// A new object including its header, or null with the failure pending.
pub type Alloc = unsafe extern "C" fn(*mut Context, LayoutId, u64) -> *mut Header;
/// The object whose count reached zero: its children released by its layout and its memory reused.
pub type Free = unsafe extern "C" fn(*mut Context, *mut Header);
pub type Close = unsafe extern "C" fn(*mut Context, *mut Header) -> Status;
/// A copy of a shared object for writing, its children retained, replacing one count of the original.
pub type Separate = unsafe extern "C" fn(*mut Context, *mut Header) -> *mut Header;
/// Room for `additional` elements after the window of a sequence its caller owns, the buffer made unique.
pub type Reserve = unsafe extern "C" fn(*mut Context, *mut Sequence, LayoutId, u64) -> Status;
pub type Panic = unsafe extern "C" fn(*mut Context, *mut Text, SiteId) -> Status;
/// A failure the runtime words: overflow, division by zero, an index out of range, a failed narrowing.
pub type Trap = unsafe extern "C" fn(*mut Context, u32, SiteId) -> Status;
pub type MemoryExceeded = unsafe extern "C" fn(*mut Context, usize, SiteId) -> Status;
pub type DepthExceeded = unsafe extern "C" fn(*mut Context, SiteId) -> Status;
/// A frame the unwinding failure passes through, in the order the frames return.
pub type Trace = unsafe extern "C" fn(*mut Context, SiteId);
/// A cleanup's own failure, set aside into the unwinding failure's suppressed list.
pub type Suppress = unsafe extern "C" fn(*mut Context);
/// The delivery the context's `interrupt` announced, or a yield when its fuel ran out. The last argument is 1 at the
/// entry of a guest call, where a scope failure or deadlock is delivered before the call, so at the caller's site.
pub type Checkpoint = unsafe extern "C" fn(*mut Context, SiteId, Admission) -> Status;
/// A host operation through the generic bridge: arguments and result laid out by the builtin's signature.
pub type HostCall = unsafe extern "C" fn(
    *mut Context,
    u32,
    *const super::bridge::Arguments,
    *mut u8,
    SiteId,
) -> Status;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum TrapKind {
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
    FloatRemOverflow,
    InvalidVariant,
    InvalidPanicMessage,
    InvalidIterator,
}

impl TrapKind {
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
            Self::FloatRemOverflow => "Float overflow in `%`",
            Self::InvalidVariant => crate::interp::value::INVALID_VARIANT,
            Self::Unreachable => crate::execution::INVALID_CONTROL_FLOW,
            Self::InvalidPanicMessage => crate::execution::INVALID_PANIC_MESSAGE,
            Self::InvalidIterator => crate::execution::INVALID_ITERATOR,
        }
    }

    pub(crate) fn from_raw(raw: u32) -> Option<Self> {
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
            13 => Self::FloatRemOverflow,
            14 => Self::InvalidVariant,
            15 => Self::InvalidPanicMessage,
            16 => Self::InvalidIterator,
            _ => return None,
        })
    }
}
