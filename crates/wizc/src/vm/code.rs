//! The bytecode: a register machine, specialised by static type.
//!
//! Registers are frame-local slots on one contiguous per-task value stack, and
//! arithmetic opcodes are chosen at compile time from the checked type
//! (`AddInt` vs `AddFloat`) — no tags to test, no inline caches, because Wizzy
//! is not a dynamic language ([docs/design/compiler-architecture.md]).
//!
//! Anything whose *meaning* is already settled — projecting through a path,
//! comparing values, formatting a hole, a builtin — is one opcode that calls
//! the same code the tree-walker calls. The VM changes how a program is
//! sequenced, never what it means.

use crate::ast::FormatSpec;
use crate::check::types::{BuiltinId, ConstId, EnumId, FnId, ModuleId, StructId};
use crate::span::Span;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct BodyId(pub u32);

/// A register: an index into the current frame's window.
pub type Reg = u32;

/// Where a place is rooted. Every assignable path starts at a binding.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Root {
    Local(u32),
    Capture(u32),
}

/// One step of a place: `p.x`, `xs[i]`, `m[k]`, `xs[a..b]`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Proj {
    Field(u32),
    /// A list index, held in a register because it is evaluated in order.
    Index(Reg),
    /// A map key, likewise.
    Key(Reg),
    Slice(Reg, Reg),
}

/// A parameter that copies out into a caller's place when the call returns.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Writeback {
    pub param: u32,
    pub root: Root,
    pub path: u32,
    /// The place, so a trap on the way out points where a trap on the way in
    /// would have.
    pub span: Span,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Callee {
    Fn(FnId),
    Builtin(BuiltinId),
    Struct(StructId),
    Variant(EnumId, u32),
    /// The callee is a function value in a register.
    Value(Reg),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Op {
    // ---- literals and moves ----
    Int(Reg, i64),
    Float(Reg, f64),
    Bool(Reg, bool),
    /// `dst`, index into the string pool.
    Str(Reg, u32),
    Unit(Reg),
    Move(Reg, Reg),
    FnRef(Reg, FnId),
    BuiltinRef(Reg, BuiltinId),
    StructCtorRef(Reg, StructId),
    VariantRef(Reg, EnumId, u32),
    ConstRef(Reg, ConstId),

    // ---- bindings ----
    /// Reads a binding, following a cell or a capture.
    Load(Reg, Root),
    /// Writes a binding, through a cell when the slot has one.
    Store(Root, Reg),

    // ---- arithmetic, chosen by static type ----
    AddInt(Reg, Reg, Reg),
    SubInt(Reg, Reg, Reg),
    MulInt(Reg, Reg, Reg),
    DivInt(Reg, Reg, Reg),
    RemInt(Reg, Reg, Reg),
    NegInt(Reg, Reg),
    AddFloat(Reg, Reg, Reg),
    SubFloat(Reg, Reg, Reg),
    MulFloat(Reg, Reg, Reg),
    DivFloat(Reg, Reg, Reg),
    RemFloat(Reg, Reg, Reg),
    NegFloat(Reg, Reg),
    Not(Reg, Reg),
    Eq(Reg, Reg, Reg),
    Ne(Reg, Reg, Reg),
    Lt(Reg, Reg, Reg),
    Le(Reg, Reg, Reg),
    Gt(Reg, Reg, Reg),
    Ge(Reg, Reg, Reg),

    // ---- control ----
    Jump(u32),
    JumpIfFalse(Reg, u32),
    JumpIfTrue(Reg, u32),
    Return(Reg),

    // ---- aggregates ----
    /// `dst`, first register of the run, how many.
    List(Reg, Reg, u32),
    Tuple(Reg, Reg, u32),
    Set(Reg),
    Deque(Reg),
    /// Keys and values interleaved; the count is the number of pairs.
    MapLit(Reg, Reg, u32),
    /// `dst`, body, index into the capture table.
    Closure(Reg, BodyId, u32),

    // ---- projection ----
    /// `dst`, base register, index into the path table. A missing map key
    /// reads as `None` — this is `m[k]` as an expression.
    ReadPath(Reg, Reg, u32),
    /// The same walk, but as a *place*: `&m[k]` reads the value itself, and a
    /// missing key is a trap rather than a `None`.
    ReadPlace(Reg, Reg, u32),
    /// Root, path, value — rewrites the binding through the path.
    WritePath(Root, u32, Reg),
    /// Root, path — walks a place for its trap alone. A place is checked
    /// where it is written and taken from only once the call is ready to run,
    /// so nothing can run in between and read the hole.
    CheckPlace(Root, u32),
    /// `dst`, root, path — the same walk, but it *moves* the value out and
    /// leaves a hole the writeback fills. `f(&x)` is ownership threading
    /// (`x = f(x_owned)`), so what the callee gets is uniquely held and
    /// mutating it in place is not a copy ([docs/design/memory.md]).
    TakePlace(Reg, Root, u32),
    /// A constant index into a tuple, struct, or enum payload. Never traps:
    /// the checker already proved the shape.
    Project(Reg, Reg, u32),

    // ---- calls ----
    /// `dst`, callee, first argument register, count, index into the
    /// writeback table (`0` is the empty entry).
    Call(Reg, Callee, Reg, u32, u32),
    /// A default argument, compiled as its own body in the callee's module.
    CallDefault(Reg, BodyId),

    // ---- strings ----
    /// `dst`, first part register, count — parts render in display form.
    Concat(Reg, Reg, u32),
    /// `dst`, source, index into the format-spec table.
    Format(Reg, Reg, u32),

    // ---- enums, iteration, and traps ----
    /// `dst` is true when `src` is that variant.
    IsVariant(Reg, Reg, EnumId, u32),
    Some(Reg, Reg),
    None(Reg),
    /// The number of elements a `for` will visit.
    IterLen(Reg, Reg),
    /// The element at an index: a list item, or a `(key, value)` pair.
    IterElem(Reg, Reg, Reg),
    /// `a..=b` counts to `b`, so its exclusive end is one past it — and that
    /// addition can overflow.
    IncRangeEnd(Reg, Reg),
    Panic(Reg),

    // ---- structured concurrency ----
    /// Starts the thunk in `src` on a new green thread, attached to the
    /// innermost open scope.
    Spawn(Reg, Reg),
    ScopeEnter,
    /// Waits for every task the innermost scope started. Re-runs when it
    /// parks, so waiting needs no separate resume point.
    ScopeExit,
}

/// One compiled body: a function, a test, a constant, a default, or a closure.
#[derive(Debug)]
pub struct Body {
    pub name: String,
    pub module: ModuleId,
    pub span: Span,
    /// For a closure body, the expression it came from — a closure value
    /// carries its site so any backend can find it again.
    pub site: Option<(ModuleId, crate::ast::ExprId)>,
    pub params: u32,
    pub registers: u32,
    /// Slots that a non-escaping closure shares, so they live in cells.
    pub cells: Vec<u32>,
    pub code: Vec<Op>,
    /// One span per opcode, so a panic points at source.
    pub spans: Vec<Span>,
}

#[derive(Default, Debug)]
pub struct Program {
    pub bodies: Vec<Body>,
    pub fns: Vec<BodyId>,
    pub tests: Vec<BodyId>,
    pub consts: Vec<BodyId>,
    pub strings: Vec<String>,
    pub specs: Vec<FormatSpec>,
    pub paths: Vec<Vec<Proj>>,
    pub captures: Vec<Vec<CaptureSrc>>,
    pub writebacks: Vec<Vec<Writeback>>,
    /// Closure site → body, so calling a closure value finds its code.
    pub closure_bodies: std::collections::HashMap<(u32, u32), BodyId>,
}

/// Where one capture of a closure comes from, and how it is held.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaptureSrc {
    /// Shares the enclosing frame's cell — a non-escaping closure, which may
    /// mutate what it captured.
    LocalShared(u32),
    /// A fresh cell around the current value — escaping, but mutated inside.
    LocalBoxed(u32),
    /// An immutable copy taken at creation — the ordinary escaping case.
    LocalCopy(u32),
    CaptureShared(u32),
    CaptureBoxed(u32),
    CaptureCopy(u32),
}

impl Program {
    pub fn body(&self, id: BodyId) -> &Body {
        &self.bodies[id.0 as usize]
    }

    pub fn intern_string(&mut self, text: &str) -> u32 {
        if let Some(index) = self.strings.iter().position(|s| s == text) {
            return index as u32;
        }
        self.strings.push(text.to_string());
        self.strings.len() as u32 - 1
    }

    pub fn intern_spec(&mut self, spec: FormatSpec) -> u32 {
        if let Some(index) = self.specs.iter().position(|s| *s == spec) {
            return index as u32;
        }
        self.specs.push(spec);
        self.specs.len() as u32 - 1
    }

    pub fn intern_path(&mut self, path: Vec<Proj>) -> u32 {
        self.paths.push(path);
        self.paths.len() as u32 - 1
    }

    pub fn intern_captures(&mut self, captures: Vec<CaptureSrc>) -> u32 {
        self.captures.push(captures);
        self.captures.len() as u32 - 1
    }

    pub fn intern_writebacks(&mut self, writebacks: Vec<Writeback>) -> u32 {
        if writebacks.is_empty() {
            return 0;
        }
        self.writebacks.push(writebacks);
        self.writebacks.len() as u32 - 1
    }
}
