//! The machine: one dispatch loop over an explicit frame stack.
//!
//! Guest frames are data, not Rust stack frames — a call pushes a window onto
//! one contiguous register stack and keeps looping. That is what makes a
//! context switch nothing but returning to the loop, which is how green threads
//! will work without any assembly ([docs/design/concurrency.md]).

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::io::Write;
use std::rc::Rc;

use crate::ast::BinOp;
use crate::check::types::{ConstId, FnId, ModuleId};
use crate::check::{Checked, world};
use crate::interp::builtins::Host;
use crate::interp::value::{
    Capture, ChanState, ClosureValue, MapKey, TaskResult, Value, WzMap, WzSet, checked_float,
    compare_values, float_binary, format_value, render_display, values_equal,
};
use crate::interp::{Panic, StackEntry};
use crate::span::Span;
use crate::vm::code::*;

/// Reductions a green thread runs before the scheduler takes its turn back.
/// Counted at call entries and loop back-edges, BEAM-style: straight-line code
/// between them is finite, so latency is bounded without a per-opcode cost
/// ([docs/design/concurrency.md]).
const FUEL: u32 = 4000;

const DEADLOCK: &str = "every task is blocked: the program cannot make progress";

fn chan_of(handle: &Value) -> Rc<RefCell<ChanState>> {
    match handle {
        Value::Chan(state) => Rc::clone(state),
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

/// One `Op::Call`'s operands, together: where the result goes, what is being
/// called, which registers hold the arguments, and how many of them are
/// written back.
///
/// They travel as a group because they are one instruction's payload. Passed
/// one by one they pushed `call` past the argument count clippy warns at, and
/// the warning was answered with an `#[allow]` — the lint was right, and the
/// argument window was an unnamed `(Reg, u32)` besides.
#[derive(Clone, Copy)]
struct Invocation {
    dst: Reg,
    callee: Callee,
    /// The first argument register, and how many follow it.
    start: Reg,
    count: u32,
    writebacks: u32,
}

/// Where a frame's result goes when it returns.
#[derive(Clone, Copy)]
struct Ret {
    dst: Reg,
    caller_base: usize,
    writebacks: u32,
    /// Whether this frame appears in a reported stack trace.
    named: bool,
}

#[derive(Clone)]
pub enum Slot {
    Uninit,
    Direct(Value),
    Cell(Rc<RefCell<Value>>),
}

struct Frame {
    body: BodyId,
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
}

/// Everything a parked green thread has to remember. A context switch is three
/// vector swaps, because guest frames are data rather than Rust stack frames.
struct Saved {
    frames: Vec<Frame>,
    regs: Vec<Slot>,
    stack: Vec<StackEntry>,
    fuel: u32,
}

/// Where a live scheduler slot is. A finished thread has no slot at all —
/// its answer moved into the handle callers hold.
enum TaskState {
    Running,
    Ready(Saved),
    Blocked(Saved),
    Cancelled,
}

struct Task {
    state: TaskState,
    /// The scope that waits for it. `main` is the one task without one.
    scope: Option<usize>,
    /// Scopes this task has opened, innermost last.
    open: Vec<usize>,
    /// Threads parked in `join()` on this one.
    joiners: Vec<u32>,
    /// The handle callers hold. It outlives this slot, which is why the slot
    /// can be recycled the moment the thread retires.
    handle: Rc<RefCell<TaskResult>>,
}

/// One `scope { }` block: the tasks it started, and the failure that killed it.
struct Scope {
    owner: usize,
    children: Vec<usize>,
    live: usize,
    failure: Option<Box<Panic>>,
}

pub struct Vm<'a> {
    program: &'a Program,
    checked: &'a Checked,
    args: Vec<String>,
    out: &'a mut dyn Write,
    consts: Vec<Option<Value>>,
    stack: Vec<StackEntry>,
    frames: Vec<Frame>,
    regs: Vec<Slot>,
    rng: u64,
    /// Scheduler slots. A retired thread's slot is emptied and reused, so a
    /// program that spawns forever does not grow forever.
    tasks: Vec<Option<Task>>,
    free_tasks: Vec<usize>,
    scopes: Vec<Option<Scope>>,
    free_scopes: Vec<usize>,
    current: usize,
    ready: VecDeque<usize>,
    fuel: u32,
    /// Depth of host-stack re-entrancy: a constant's initializer, or a
    /// builtin that calls back into Wizzy, runs a nested loop — and a
    /// nested loop is on Rust's stack, so it cannot be parked.
    nested: u32,
    /// The builtin whose callback is running, for the message that says so.
    in_builtin: Option<&'static str>,
    /// The outermost frame's registers, kept for a session that continues.
    saved_regs: Vec<Slot>,
}

impl<'a> Vm<'a> {
    pub fn new(
        program: &'a Program,
        checked: &'a Checked,
        args: Vec<String>,
        seed: u64,
        out: &'a mut dyn Write,
    ) -> Self {
        Vm {
            program,
            checked,
            args,
            out,
            consts: vec![None; checked.world.consts.len()],
            stack: Vec::new(),
            frames: Vec::new(),
            regs: Vec::new(),
            rng: seed,
            tasks: vec![Some(Task {
                state: TaskState::Running,
                scope: None,
                open: Vec::new(),
                joiners: Vec::new(),
                handle: Rc::new(RefCell::new(TaskResult::Running(0))),
            })],
            free_tasks: Vec::new(),
            scopes: Vec::new(),
            free_scopes: Vec::new(),
            current: 0,
            ready: VecDeque::new(),
            fuel: FUEL,
            nested: 0,
            in_builtin: None,
            saved_regs: Vec::new(),
        }
    }

    pub fn call_named_fn(&mut self, id: FnId) -> Trap<Value> {
        let info = self.checked.world.fn_info(id);
        let (module, span, name) = (info.module, info.span, info.name.clone());
        let body = self.program.fns[id.0 as usize];
        self.stack.push(StackEntry { name, module, span });
        let result = self.run_root(body);
        self.stack.pop();
        result
    }

    /// Runs one entry of a session: the *new* instructions of `fn main()`,
    /// on the registers the last entry left behind.
    ///
    /// A session's `main` only ever grows at the end, and the checker numbers
    /// slots in declaration order, so an entry's instructions are a suffix and
    /// its bindings are the registers past the ones already filled. That is
    /// what makes a REPL a query over the same compiler rather than a second
    /// implementation of it ([crate::api]).
    pub fn resume_main(&mut self, id: FnId, from: usize, regs: Vec<Slot>) -> Trap<Vec<Slot>> {
        let info = self.checked.world.fn_info(id);
        let (module, span, name) = (info.module, info.span, info.name.clone());
        let body = self.program.fns[id.0 as usize];
        let registers = self.program.body(body).registers as usize;
        self.stack.push(StackEntry { name, module, span });

        self.regs = regs;
        self.regs.resize_with(registers, || Slot::Uninit);
        let cells: HashSet<u32> = self.program.body(body).cells.iter().copied().collect();
        self.frames.push(Frame {
            body,
            base: 0,
            pc: from,
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: false,
            captures: Vec::new(),
            cells,
        });
        loop {
            match self.step() {
                Ok(Some(_)) if self.frames.is_empty() => break,
                Ok(_) => {}
                Err(panic) => {
                    while !self.frames.is_empty() {
                        self.pop_frame();
                    }
                    self.stack.pop();
                    return Err(panic);
                }
            }
        }
        self.stack.pop();
        Ok(std::mem::take(&mut self.saved_regs))
    }

    pub fn call_test(&mut self, index: usize) -> Trap<()> {
        let info = &self.checked.world.tests[index];
        let (module, span) = (info.module, info.span);
        let name = format!("test \"{}\"", info.name);
        let body = self.program.tests[index];
        self.stack.push(StackEntry { name, module, span });
        self.run_root(body)?;
        self.stack.pop();
        Ok(())
    }

    // ---- frames ----

    fn push_frame(
        &mut self,
        body: BodyId,
        args: Vec<Value>,
        captures: Vec<Capture>,
        ret: Ret,
        site: Site,
    ) -> Trap<()> {
        if self.stack.len() > crate::interp::eval::MAX_CALL_DEPTH {
            return Err(self.raise_boxed(
                site.module,
                site.span,
                "call depth limit reached".to_string(),
            ));
        }
        let Ret {
            dst,
            caller_base,
            writebacks,
            named,
        } = ret;
        self.fuel = self.fuel.saturating_sub(1);
        let info = self.program.body(body);
        let base = self.regs.len();
        let cells: HashSet<u32> = info.cells.iter().copied().collect();
        for _ in 0..info.registers {
            self.regs.push(Slot::Uninit);
        }
        self.frames.push(Frame {
            body,
            base,
            pc: 0,
            dst,
            caller_base,
            captures,
            cells,
            writebacks,
            named,
        });
        for (index, value) in args.into_iter().enumerate() {
            self.write_slot(base, index as u32, value);
        }
        Ok(())
    }

    fn write_slot(&mut self, base: usize, slot: u32, value: Value) {
        let is_cell = self
            .frames
            .last()
            .is_some_and(|frame| frame.base == base && frame.cells.contains(&slot));
        let entry = &mut self.regs[base + slot as usize];
        match entry {
            Slot::Cell(cell) => *cell.borrow_mut() = value,
            _ if is_cell => *entry = Slot::Cell(Rc::new(RefCell::new(value))),
            _ => *entry = Slot::Direct(value),
        }
    }

    fn read_reg(&self, base: usize, reg: Reg) -> Value {
        match &self.regs[base + reg as usize] {
            Slot::Direct(value) => value.clone(),
            Slot::Cell(cell) => cell.borrow().clone(),
            Slot::Uninit => unreachable!("the checker guarantees definite assignment"),
        }
    }

    fn set_reg(&mut self, base: usize, reg: Reg, value: Value) {
        let entry = &mut self.regs[base + reg as usize];
        match entry {
            Slot::Cell(cell) => *cell.borrow_mut() = value,
            _ => *entry = Slot::Direct(value),
        }
    }

    /// Moves a register's value out, leaving a hole.
    ///
    /// Only for a register the compiler knows is dead: an argument window
    /// after the call reads it, a place after ownership passes to the callee.
    fn take_reg(&mut self, base: usize, reg: Reg) -> Value {
        match &mut self.regs[base + reg as usize] {
            Slot::Direct(value) => std::mem::replace(value, Value::unit()),
            Slot::Cell(cell) => std::mem::replace(&mut *cell.borrow_mut(), Value::unit()),
            Slot::Uninit => unreachable!("the checker guarantees definite assignment"),
        }
    }

    fn take_root(&mut self, frame: usize, root: Root) -> Value {
        let f = &self.frames[frame];
        match root {
            Root::Local(slot) => {
                let base = f.base;
                self.take_reg(base, slot)
            }
            Root::Capture(index) => match &f.captures[index as usize] {
                Capture::Cell(cell) => std::mem::replace(&mut *cell.borrow_mut(), Value::unit()),
                Capture::Snapshot(value) => value.clone(),
            },
        }
    }

    fn read_root(&self, frame: usize, root: Root) -> Value {
        let f = &self.frames[frame];
        match root {
            Root::Local(slot) => self.read_reg(f.base, slot),
            Root::Capture(index) => f.captures[index as usize].read(),
        }
    }

    fn write_root(&mut self, root: Root, value: Value) {
        let index = self.frames.len() - 1;
        let base = self.frames[index].base;
        match root {
            Root::Local(slot) => self.write_slot(base, slot, value),
            Root::Capture(capture) => match &self.frames[index].captures[capture as usize] {
                Capture::Cell(cell) => *cell.borrow_mut() = value,
                Capture::Snapshot(_) => unreachable!("the checker rejects snapshot mutation"),
            },
        }
    }

    // ---- the loop ----

    /// Runs one body as the program's first green thread, and keeps the
    /// scheduler turning until that thread is done.
    fn run_root(&mut self, body: BodyId) -> Trap<Value> {
        let info = self.program.body(body);
        let (module, span) = (info.module, info.span);
        self.push_frame(
            body,
            Vec::new(),
            Vec::new(),
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: false,
            },
            Site { module, span },
        )?;
        loop {
            match self.step() {
                Ok(Some(value)) if self.frames.is_empty() => {
                    if self.current == 0 {
                        return Ok(value);
                    }
                    let site = Site { module, span };
                    self.finish_task(value, site)?;
                }
                Ok(_) => {}
                Err(panic) => {
                    if self.current == 0 {
                        while !self.frames.is_empty() {
                            self.pop_frame();
                        }
                        return Err(panic);
                    }
                    self.fail_task(panic)?;
                }
            }
        }
    }

    /// A nested run: a constant's initializer, evaluated on the current
    /// thread's frame stack and never parked.
    fn run_nested(&mut self, body: BodyId) -> Trap<Value> {
        let depth = self.frames.len();
        let info = self.program.body(body);
        let (module, span) = (info.module, info.span);
        self.push_frame(
            body,
            Vec::new(),
            Vec::new(),
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: false,
            },
            Site { module, span },
        )?;
        self.nested += 1;
        loop {
            let step = self.step();
            match step {
                Ok(Some(value)) if self.frames.len() == depth => {
                    self.nested -= 1;
                    return Ok(value);
                }
                Ok(_) => {}
                Err(panic) => {
                    // Unwind to where this call started, so a caught-free panic
                    // still leaves the machine consistent.
                    while self.frames.len() > depth {
                        self.pop_frame();
                    }
                    self.nested -= 1;
                    return Err(panic);
                }
            }
        }
    }

    fn pop_frame(&mut self) -> Frame {
        let frame = self.frames.pop().expect("a frame");
        if frame.base == 0 && frame.caller_base == usize::MAX {
            // A session continues where this frame stopped, so its bindings
            // outlive it.
            self.saved_regs = self.regs.clone();
        }
        self.regs.truncate(frame.base);
        if frame.named {
            self.stack.pop();
        }
        frame
    }

    /// Executes one instruction. `Some(value)` means a frame returned.
    fn step(&mut self) -> Trap<Option<Value>> {
        let index = self.frames.len() - 1;
        let (body, base, pc) = {
            let frame = &self.frames[index];
            (frame.body, frame.base, frame.pc)
        };
        let info = self.program.body(body);
        let op = info.code[pc];
        let span = info.spans[pc];
        let module = info.module;
        if self.fuel == 0 {
            self.fuel = FUEL;
            // The scheduler's turn, and the point where a scope that lost a
            // child delivers that failure to its owner.
            if self.nested == 0 {
                if let Some(panic) = self.pending_failure() {
                    return Err(panic);
                }
                self.park(false, Site { module, span })?;
                return Ok(None);
            }
        }
        self.frames[index].pc += 1;

        match op {
            Op::Int(dst, n) => self.set_reg(base, dst, Value::Int(n)),
            Op::Float(dst, f) => self.set_reg(
                base,
                dst,
                Value::Float(checked_float(f).expect("lowering admits only finite Float literals")),
            ),
            Op::Bool(dst, b) => self.set_reg(base, dst, Value::Bool(b)),
            Op::Str(dst, index) => {
                let text = Value::str(&self.program.strings[index as usize]);
                self.set_reg(base, dst, text);
            }
            Op::Unit(dst) => self.set_reg(base, dst, Value::unit()),
            Op::Move(dst, src) => {
                let value = self.read_reg(base, src);
                self.set_reg(base, dst, value);
            }
            Op::FnRef(dst, id) => self.set_reg(base, dst, Value::Fn(id)),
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
                        payload: Rc::new(Vec::new()),
                    }
                } else {
                    Value::VariantCtor(enm, variant)
                };
                self.set_reg(base, dst, value);
            }
            Op::ConstRef(dst, id) => {
                let value = self.const_value(id)?;
                self.set_reg(base, dst, value);
            }
            Op::Load(dst, root) => {
                let value = self.read_root(index, root);
                self.set_reg(base, dst, value);
            }
            Op::Store(root, src) => {
                let value = self.read_reg(base, src);
                self.write_root(root, value);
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
            Op::NegInt(dst, src) => {
                let Value::Int(n) = self.read_reg(base, src) else {
                    unreachable!()
                };
                match n.checked_neg() {
                    Some(v) => self.set_reg(base, dst, Value::Int(v)),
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
                let Value::Float(f) = self.read_reg(base, src) else {
                    unreachable!()
                };
                self.set_reg(
                    base,
                    dst,
                    Value::Float(checked_float(-f).expect("negation stays finite")),
                );
            }
            Op::Not(dst, src) => {
                let Value::Bool(b) = self.read_reg(base, src) else {
                    unreachable!()
                };
                self.set_reg(base, dst, Value::Bool(!b));
            }
            Op::Eq(dst, a, b) => {
                let same = values_equal(&self.read_reg(base, a), &self.read_reg(base, b));
                self.set_reg(base, dst, Value::Bool(same));
            }
            Op::Ne(dst, a, b) => {
                let same = values_equal(&self.read_reg(base, a), &self.read_reg(base, b));
                self.set_reg(base, dst, Value::Bool(!same));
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
                if !matches!(self.read_reg(base, cond), Value::Bool(true)) {
                    self.frames[index].pc = target as usize;
                }
            }
            Op::JumpIfTrue(cond, target) => {
                if matches!(self.read_reg(base, cond), Value::Bool(true)) {
                    self.frames[index].pc = target as usize;
                }
            }
            Op::Return(src) => {
                let value = self.read_reg(base, src);
                return Ok(Some(self.finish_frame(value)?));
            }

            Op::List(dst, start, count) => {
                let items = self.collect(base, start, count, false);
                self.set_reg(base, dst, Value::List(Rc::new(items)));
            }
            Op::Tuple(dst, start, count) => {
                let items = self.collect(base, start, count, false);
                self.set_reg(base, dst, Value::Tuple(Rc::new(items)));
            }
            Op::Set(dst) => {
                self.set_reg(base, dst, Value::Set(Rc::new(WzSet::default())));
            }
            Op::Deque(dst) => {
                self.set_reg(base, dst, Value::Deque(Rc::new(VecDeque::new())));
            }
            Op::MapLit(dst, start, pairs) => {
                let mut map = WzMap::default();
                for pair in 0..pairs {
                    let key = self.read_reg(base, start + pair * 2);
                    let value = self.read_reg(base, start + pair * 2 + 1);
                    let key = MapKey::of(&key).expect("the checker proved this key hashes");
                    map.insert(key, value);
                }
                self.set_reg(base, dst, Value::Map(Rc::new(map)));
            }
            Op::Closure(dst, body, captures) => {
                let value = self.make_closure(index, body, captures);
                self.set_reg(base, dst, value);
            }

            Op::ReadPath(dst, src, path) => {
                let value = self.read_reg(base, src);
                let value = self.project(value, path, base, Site { module, span }, false)?;
                self.set_reg(base, dst, value);
            }
            Op::ReadPlace(dst, src, path) => {
                let value = self.read_reg(base, src);
                let value = self.project(value, path, base, Site { module, span }, true)?;
                self.set_reg(base, dst, value);
            }
            Op::CheckPlace(root, path) => {
                let value = self.read_root(index, root);
                self.project(value, path, base, Site { module, span }, true)?;
            }
            Op::TakePlace(dst, root, path) => {
                let mut target = self.take_root(index, root);
                let projs = self.program.paths[path as usize].clone();
                let taken = self.take_projected(&mut target, &projs, base, Site { module, span });
                self.write_root(root, target);
                self.set_reg(base, dst, taken?);
            }
            Op::WritePath(root, path, src) => {
                let new = self.read_reg(base, src);
                self.write_place(index, root, path, new, base, Site { module, span })?;
            }
            Op::Project(dst, src, field) => {
                let value = match self.read_reg(base, src) {
                    Value::Struct { fields, .. } => fields[field as usize].clone(),
                    Value::Tuple(items) | Value::List(items) => items[field as usize].clone(),
                    Value::Enum { payload, .. } => payload[field as usize].clone(),
                    other => unreachable!("projection of {other:?} survived checking"),
                };
                self.set_reg(base, dst, value);
            }

            Op::Spawn(dst, src) => {
                let thunk = self.read_reg(base, src);
                let task = self.start_task(thunk, Site { module, span })?;
                self.set_reg(base, dst, task);
            }
            Op::ScopeEnter => self.open_scope(),
            Op::ScopeExit => {
                self.close_scope(Site { module, span })?;
                return Ok(None);
            }

            Op::Call(dst, callee, start, argc, writebacks) => {
                return self.call(
                    index,
                    base,
                    Invocation {
                        dst,
                        callee,
                        start,
                        count: argc,
                        writebacks,
                    },
                    Site { module, span },
                );
            }
            Op::CallDefault(dst, body) => {
                let info = self.program.body(body);
                let (module, span) = (info.module, info.span);
                self.push_frame(
                    body,
                    Vec::new(),
                    Vec::new(),
                    Ret {
                        dst,
                        caller_base: base,
                        writebacks: 0,
                        named: false,
                    },
                    Site { module, span },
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
                let hit = matches!(
                    self.read_reg(base, src),
                    Value::Enum { id, variant: v, .. } if id == enm && v == variant
                );
                self.set_reg(base, dst, Value::Bool(hit));
            }
            Op::Some(dst, src) => {
                let inner = self.read_reg(base, src);
                let value = Value::Enum {
                    id: self.checked.world.option,
                    variant: 0,
                    payload: Rc::new(vec![inner]),
                };
                self.set_reg(base, dst, value);
            }
            Op::None(dst) => {
                let value = Value::Enum {
                    id: self.checked.world.option,
                    variant: 1,
                    payload: Rc::new(Vec::new()),
                };
                self.set_reg(base, dst, value);
            }
            Op::IterLen(dst, src) => {
                let len = match self.read_reg(base, src) {
                    Value::List(items) => items.len(),
                    Value::Map(map) => map.len(),
                    Value::Set(set) => set.len(),
                    Value::Deque(deque) => deque.len(),
                    other => unreachable!("iterating {other:?} survived checking"),
                };
                self.set_reg(base, dst, Value::Int(len as i64));
            }
            Op::IterElem(dst, src, at) => {
                let Value::Int(at) = self.read_reg(base, at) else {
                    unreachable!()
                };
                let value = match self.read_reg(base, src) {
                    Value::List(items) => items[at as usize].clone(),
                    Value::Map(map) => {
                        let (key, value) = map.iter().nth(at as usize).expect("in range");
                        Value::Tuple(Rc::new(vec![key.to_value(), value.clone()]))
                    }
                    Value::Set(set) => set.iter().nth(at as usize).expect("in range").to_value(),
                    Value::Deque(deque) => deque[at as usize].clone(),
                    other => unreachable!("iterating {other:?} survived checking"),
                };
                self.set_reg(base, dst, value);
            }
            Op::IncRangeEnd(dst, src) => {
                let Value::Int(end) = self.read_reg(base, src) else {
                    unreachable!()
                };
                match end.checked_add(1) {
                    Some(v) => self.set_reg(base, dst, Value::Int(v)),
                    None => {
                        return Err(self.raise_boxed(
                            module,
                            span,
                            "Int overflow in `..=`".to_string(),
                        ));
                    }
                }
            }
            Op::Panic(message) => {
                let Value::Str(text) = self.read_reg(base, message) else {
                    unreachable!()
                };
                return Err(self.raise_boxed(module, span, text.to_string()));
            }
        }
        Ok(None)
    }

    /// Pops the returning frame, copies inout parameters back, and hands the
    /// value to the caller.
    fn finish_frame(&mut self, value: Value) -> Trap<Value> {
        let frame = self.frames.last().expect("a frame");
        let (base, dst, caller_base, writebacks) =
            (frame.base, frame.dst, frame.caller_base, frame.writebacks);
        let finals: Vec<(Root, u32, Span, Value)> = self.program.writebacks[writebacks as usize]
            .iter()
            .map(|w| (w.root, w.path, w.span, self.read_reg(base, w.param)))
            .collect();
        self.pop_frame();
        if caller_base == usize::MAX {
            return Ok(value);
        }
        for (root, path, at, final_value) in finals {
            let frame = self.frames.len() - 1;
            let caller_frame = self.frames.last().expect("caller");
            let caller = caller_frame.base;
            let module = self.program.body(caller_frame.body).module;
            // The callee can invalidate the place it was handed — shortening
            // the list the inout argument pointed into — so writing back is a
            // second chance to trap, not a formality.
            self.write_place(
                frame,
                root,
                path,
                final_value,
                caller,
                Site { module, span: at },
            )?;
        }
        self.set_reg(caller_base, dst, value.clone());
        Ok(value)
    }

    /// Empties the argument window into the call.
    ///
    /// A window register is dead the moment the call reads it — writebacks
    /// read the *callee's* parameters — so moving keeps an argument uniquely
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

    fn compare(
        &mut self,
        base: usize,
        dst: Reg,
        a: Reg,
        b: Reg,
        test: fn(std::cmp::Ordering) -> bool,
    ) {
        let ordering = compare_values(&self.read_reg(base, a), &self.read_reg(base, b));
        self.set_reg(base, dst, Value::Bool(test(ordering)));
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
        let (Value::Int(x), Value::Int(y)) = (self.read_reg(base, a), self.read_reg(base, b))
        else {
            unreachable!("Int operands survived checking")
        };
        match op(x, y) {
            Some(value) => {
                self.set_reg(base, dst, Value::Int(value));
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
        let (Value::Int(x), Value::Int(y)) = (self.read_reg(base, a), self.read_reg(base, b))
        else {
            unreachable!("Int operands survived checking")
        };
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
                self.set_reg(base, dst, Value::Int(value));
                Ok(())
            }
            None => {
                let what = if remainder { "%" } else { "/" };
                Err(self.raise_boxed(module, span, format!("Int overflow in `{what}`")))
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
        let (Value::Float(x), Value::Float(y)) = (self.read_reg(base, a), self.read_reg(base, b))
        else {
            unreachable!("Float operands survived checking")
        };
        let value = float_binary(op, x, y)
            .map_err(|message| self.raise_boxed(site.module, site.span, message.into()))?;
        self.set_reg(base, dst, Value::Float(value));
        Ok(())
    }

    fn make_closure(&mut self, frame: usize, body: BodyId, captures: u32) -> Value {
        let info = self.program.body(body);
        let (module, expr) = info.site.expect("a closure body knows its site");
        let sources = self.program.captures[captures as usize].clone();
        let base = self.frames[frame].base;
        let captured = sources
            .iter()
            .map(|source| match source {
                CaptureSrc::LocalShared(slot) => match &self.regs[base + *slot as usize] {
                    Slot::Cell(cell) => Capture::Cell(Rc::clone(cell)),
                    _ => unreachable!("shared capture slots live in cells"),
                },
                CaptureSrc::LocalBoxed(slot) => {
                    Capture::Cell(Rc::new(RefCell::new(self.read_reg(base, *slot))))
                }
                CaptureSrc::LocalCopy(slot) => Capture::Snapshot(self.read_reg(base, *slot)),
                CaptureSrc::CaptureShared(index) => {
                    match &self.frames[frame].captures[*index as usize] {
                        Capture::Cell(cell) => Capture::Cell(Rc::clone(cell)),
                        Capture::Snapshot(_) => unreachable!("shared sources live in cells"),
                    }
                }
                CaptureSrc::CaptureBoxed(index) => Capture::Cell(Rc::new(RefCell::new(
                    self.frames[frame].captures[*index as usize].read(),
                ))),
                CaptureSrc::CaptureCopy(index) => {
                    Capture::Snapshot(self.frames[frame].captures[*index as usize].read())
                }
            })
            .collect();
        Value::Closure(Rc::new(ClosureValue {
            module,
            expr,
            captures: captured,
        }))
    }

    // ---- projection ----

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
                (Proj::Field(index), Value::Struct { fields, .. }) => {
                    fields[*index as usize].clone()
                }
                (Proj::Index(reg), Value::List(items)) => {
                    let Value::Int(at) = self.read_reg(base, *reg) else {
                        unreachable!()
                    };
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
                (Proj::Key(reg), Value::Map(map)) => {
                    let key = self.read_reg(base, *reg);
                    let key = MapKey::of(&key).expect("the checker proved this key hashes");
                    match (map.get(&key), as_place) {
                        (Some(found), true) => found.clone(),
                        (Some(found), false) => Value::Enum {
                            id: self.checked.world.option,
                            variant: 0,
                            payload: Rc::new(vec![found.clone()]),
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
                            payload: Rc::new(Vec::new()),
                        },
                    }
                }
                (Proj::Slice(start, end), Value::List(items)) => {
                    let (a, b) = self.slice_bounds(base, (*start, *end), items.len(), site)?;
                    Value::List(Rc::new(items[a..b].to_vec()))
                }
                (Proj::Slice(start, end), Value::Str(text)) => {
                    let (a, b) = self.slice_bounds(base, (*start, *end), text.len(), site)?;
                    if !text.is_char_boundary(a) || !text.is_char_boundary(b) {
                        return Err(self.raise_boxed(
                            module,
                            span,
                            "string slice does not fall on character boundaries".to_string(),
                        ));
                    }
                    Value::str(&text[a..b])
                }
                (proj, other) => unreachable!("{proj:?} of {other:?} survived checking"),
            };
        }
        Ok(value)
    }

    fn slice_bounds(
        &mut self,
        base: usize,
        bounds: (Reg, Reg),
        len: usize,
        site: Site,
    ) -> Trap<(usize, usize)> {
        let (start, end) = bounds;
        let Site { module, span } = site;
        let (Value::Int(start), Value::Int(end)) =
            (self.read_reg(base, start), self.read_reg(base, end))
        else {
            unreachable!("slice bounds are Int")
        };
        if start < 0 || end < start || (end as usize) > len {
            return Err(self.raise_boxed(
                module,
                span,
                format!("slice {start}..{end} is out of bounds (length {len})"),
            ));
        }
        Ok((start as usize, end as usize))
    }

    /// Rewrites the value at a place.
    ///
    /// The value comes out of its root first, so what the walk uniquifies is
    /// held nowhere else and each hop costs nothing — writing through a place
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
    ) -> Trap<()> {
        let mut target = self.take_root(frame, root);
        let projs = self.program.paths[path as usize].clone();
        let done = self.write_projected(&mut target, &projs, new, base, site);
        self.write_root(root, target);
        done
    }

    /// Moves the value at a path out of `target`, leaving a hole behind.
    ///
    /// Every hop on the way is uniquified exactly once — the design's
    /// uniquify-chain — so a nested `&a.b[i].c` costs one clone per shared
    /// hop rather than a copy-out and copy-in of every level.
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
            (Proj::Field(index), Value::Struct { fields, .. }) => {
                let fields = Rc::make_mut(fields);
                self.take_projected(&mut fields[*index as usize], rest, base, site)
            }
            (Proj::Index(reg), Value::List(items)) => {
                let Value::Int(at) = self.read_reg(base, *reg) else {
                    unreachable!()
                };
                let len = items.len();
                match usize::try_from(at).ok().filter(|i| *i < len) {
                    Some(index) => {
                        let items = Rc::make_mut(items);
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
                let map = Rc::make_mut(map);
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
            // A slice is where ownership threading stops: `xs[a..b]` builds a
            // fresh list either way, so there is nothing to move out of the
            // original and the writeback splices the result back in.
            (Proj::Slice(start, end), Value::List(items)) => {
                let len = items.len();
                let (a, b) = self.slice_bounds(base, (*start, *end), len, site)?;
                if rest.is_empty() {
                    return Ok(Value::List(Rc::new(items[a..b].to_vec())));
                }
                let mut inner = Value::List(Rc::new(items[a..b].to_vec()));
                let taken = self.take_projected(&mut inner, rest, base, site)?;
                let Value::List(segment) = inner else {
                    unreachable!()
                };
                let items = Rc::make_mut(items);
                items.splice(a..b, segment.iter().cloned());
                Ok(taken)
            }
            (Proj::Slice(start, end), Value::Str(text)) => {
                let (a, b) = self.slice_bounds(base, (*start, *end), text.len(), site)?;
                if !text.is_char_boundary(a) || !text.is_char_boundary(b) {
                    return Err(self.raise_boxed(
                        module,
                        span,
                        "string slice does not fall on character boundaries".to_string(),
                    ));
                }
                Ok(Value::str(&text[a..b]))
            }
            (proj, value) => unreachable!("{proj:?} through {value:?} survived checking"),
        }
    }

    fn write_projected(
        &mut self,
        target: &mut Value,
        projs: &[Proj],
        new: Value,
        base: usize,
        site: Site,
    ) -> Trap<()> {
        let Site { module, span } = site;
        let Some((first, rest)) = projs.split_first() else {
            *target = new;
            return Ok(());
        };
        match (first, target) {
            (Proj::Field(index), Value::Struct { fields, .. }) => {
                let fields = Rc::make_mut(fields);
                self.write_projected(&mut fields[*index as usize], rest, new, base, site)
            }
            (Proj::Index(reg), Value::List(items)) => {
                let Value::Int(at) = self.read_reg(base, *reg) else {
                    unreachable!()
                };
                let len = items.len();
                match usize::try_from(at).ok().filter(|i| *i < len) {
                    Some(index) => {
                        let items = Rc::make_mut(items);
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
                let map = Rc::make_mut(map);
                if rest.is_empty() {
                    map.insert(key, new);
                    return Ok(());
                }
                match map.get(&key) {
                    Some(existing) => {
                        let mut inner = existing.clone();
                        self.write_projected(&mut inner, rest, new, base, site)?;
                        map.insert(key, inner);
                        Ok(())
                    }
                    None => {
                        Err(self.raise_boxed(module, span, "no value for this key".to_string()))
                    }
                }
            }
            (Proj::Slice(start, end), Value::List(items)) => {
                let len = items.len();
                let (a, b) = self.slice_bounds(base, (*start, *end), len, site)?;
                if rest.is_empty() {
                    let Value::List(segment) = new else {
                        unreachable!("slice assignment type survived checking")
                    };
                    let items = Rc::make_mut(items);
                    items.splice(a..b, segment.iter().cloned());
                    return Ok(());
                }
                let mut inner = Value::List(Rc::new(items[a..b].to_vec()));
                self.write_projected(&mut inner, rest, new, base, site)?;
                let Value::List(segment) = inner else {
                    unreachable!()
                };
                let items = Rc::make_mut(items);
                items.splice(a..b, segment.iter().cloned());
                Ok(())
            }
            (proj, other) => unreachable!("{proj:?} of {other:?} survived checking"),
        }
    }

    // ---- calls ----

    fn call(
        &mut self,
        frame: usize,
        base: usize,
        call: Invocation,
        site: Site,
    ) -> Trap<Option<Value>> {
        let Site { module, span } = site;
        let Invocation {
            dst,
            callee,
            start,
            count,
            writebacks,
        } = call;
        let restartable = match callee {
            Callee::Builtin(id) => blocking(self.checked.world.builtin(id).kind),
            _ => false,
        };
        let args = self.collect(base, start, count, restartable);
        match callee {
            Callee::Fn(id) => {
                let body = self.program.fns[id.0 as usize];
                let name = self.checked.world.fn_info(id).name.clone();
                self.stack.push(StackEntry { name, module, span });
                self.push_frame(
                    body,
                    args,
                    Vec::new(),
                    Ret {
                        dst,
                        caller_base: base,
                        writebacks,
                        named: true,
                    },
                    site,
                )?;
                Ok(None)
            }
            Callee::Builtin(id) => {
                let kind = self.checked.world.builtin(id).kind;
                if let Some(outcome) = self.concurrency(kind, &args, site) {
                    if let Some(value) = outcome? {
                        self.set_reg(base, dst, value);
                    }
                    return Ok(None);
                }
                let name = self.checked.world.builtin(id).name;
                let outer = self.in_builtin.replace(name);
                let host: &mut dyn Host = self;
                let called = host.builtin(kind, args, module, span);
                self.in_builtin = outer;
                let (result, writeback) = called?;
                if let Some(new_first) = writeback {
                    let entry = self.program.writebacks[writebacks as usize]
                        .first()
                        .copied()
                        .expect("an inout builtin has a place");
                    self.write_place(frame, entry.root, entry.path, new_first, base, site)?;
                }
                self.set_reg(base, dst, result);
                Ok(None)
            }
            Callee::Struct(id) => {
                self.set_reg(
                    base,
                    dst,
                    Value::Struct {
                        id,
                        fields: Rc::new(args),
                    },
                );
                Ok(None)
            }
            Callee::Variant(enm, variant) => {
                self.set_reg(
                    base,
                    dst,
                    Value::Enum {
                        id: enm,
                        variant,
                        payload: Rc::new(args),
                    },
                );
                Ok(None)
            }
            Callee::Value(reg) => {
                let value = self.read_reg(base, reg);
                if let Some(result) = self.enter_value(value, args, dst, base, site)? {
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
        dst: Reg,
        base: usize,
        site: Site,
    ) -> Trap<Option<Value>> {
        let Site { module, span } = site;
        match value {
            Value::Fn(id) => {
                let body = self.program.fns[id.0 as usize];
                let name = self.checked.world.fn_info(id).name.clone();
                self.stack.push(StackEntry { name, module, span });
                self.push_frame(
                    body,
                    args,
                    Vec::new(),
                    Ret {
                        dst,
                        caller_base: base,
                        writebacks: 0,
                        named: true,
                    },
                    site,
                )?;
                Ok(None)
            }
            Value::Closure(closure) => {
                let key = (closure.module.0, closure.expr.0);
                let body = self.program.closure_bodies[&key];
                self.stack.push(StackEntry {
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
                    },
                    site,
                )?;
                Ok(None)
            }
            Value::Builtin(id) => {
                let kind = self.checked.world.builtin(id).kind;
                if let Some(outcome) = self.concurrency(kind, &args, site) {
                    return outcome;
                }
                let name = self.checked.world.builtin(id).name;
                let outer = self.in_builtin.replace(name);
                let host: &mut dyn Host = self;
                let called = host.builtin(kind, args, module, span);
                self.in_builtin = outer;
                Ok(Some(called?.0))
            }
            Value::StructCtor(id) => Ok(Some(Value::Struct {
                id,
                fields: Rc::new(args),
            })),
            Value::VariantCtor(enm, variant) => Ok(Some(Value::Enum {
                id: enm,
                variant,
                payload: Rc::new(args),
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

    fn scope(&self, id: usize) -> &Scope {
        self.scopes[id].as_ref().expect("an open scope")
    }

    fn scope_mut(&mut self, id: usize) -> &mut Scope {
        self.scopes[id].as_mut().expect("an open scope")
    }

    fn take_state(&mut self) -> Saved {
        Saved {
            frames: std::mem::take(&mut self.frames),
            regs: std::mem::take(&mut self.regs),
            stack: std::mem::take(&mut self.stack),
            fuel: self.fuel,
        }
    }

    fn install(&mut self, saved: Saved) {
        self.frames = saved.frames;
        self.regs = saved.regs;
        self.stack = saved.stack;
        self.fuel = saved.fuel;
    }

    /// Re-runs the current instruction when this thread wakes. Every blocking
    /// op is written to be restartable, so a wake-up needs no resume point and
    /// a spurious one costs nothing.
    fn retry(&mut self) {
        self.frames.last_mut().expect("a frame").pc -= 1;
    }

    fn runnable(&self) -> bool {
        self.ready.iter().any(|id| {
            self.tasks[*id]
                .as_ref()
                .is_some_and(|task| matches!(task.state, TaskState::Ready(_)))
        })
    }

    /// Whether any of these slots still holds a thread that could act.
    fn any_live(&self, slots: &[u32]) -> bool {
        slots.iter().any(|id| self.tasks[*id as usize].is_some())
    }

    fn park(&mut self, blocked: bool, site: Site) -> Trap<()> {
        if self.nested > 0 {
            // No builtin calls back into Wizzy any more, so the only nested
            // run left is a constant's initializer.
            let message = "cannot suspend while evaluating a constant".to_string();
            return Err(self.raise_boxed(site.module, site.span, message));
        }
        if blocked && !self.runnable() {
            return Err(self.raise_boxed(site.module, site.span, DEADLOCK.to_string()));
        }
        let saved = self.take_state();
        let current = self.current;
        self.task_mut(current).state = if blocked {
            TaskState::Blocked(saved)
        } else {
            self.ready.push_back(current);
            TaskState::Ready(saved)
        };
        self.schedule(site)
    }

    fn schedule(&mut self, site: Site) -> Trap<()> {
        while let Some(id) = self.ready.pop_front() {
            let Some(task) = self.tasks[id].as_mut() else {
                continue;
            };
            if !matches!(task.state, TaskState::Ready(_)) {
                continue;
            }
            let TaskState::Ready(saved) = std::mem::replace(&mut task.state, TaskState::Running)
            else {
                unreachable!("just matched")
            };
            self.install(saved);
            self.current = id;
            return Ok(());
        }
        Err(self.raise_boxed(site.module, site.span, DEADLOCK.to_string()))
    }

    fn wake(&mut self, id: usize) {
        let Some(task) = self.tasks[id].as_mut() else {
            return;
        };
        if !matches!(task.state, TaskState::Blocked(_)) {
            return;
        }
        let TaskState::Blocked(saved) = std::mem::replace(&mut task.state, TaskState::Running)
        else {
            unreachable!("just matched")
        };
        task.state = TaskState::Ready(saved);
        self.ready.push_back(id);
    }

    fn wake_all(&mut self, ids: Vec<u32>) {
        for id in ids {
            self.wake(id as usize);
        }
    }

    fn start_task(&mut self, thunk: Value, site: Site) -> Trap<Value> {
        let parent = self.current;
        let scope = *self
            .task(parent)
            .open
            .last()
            .expect("the checker requires an enclosing scope");
        let handle = Rc::new(RefCell::new(TaskResult::Cancelled));
        let id = match self.free_tasks.pop() {
            Some(id) => id,
            None => {
                self.tasks.push(None);
                self.tasks.len() - 1
            }
        };
        *handle.borrow_mut() = TaskResult::Running(id as u32);
        self.tasks[id] = Some(Task {
            state: TaskState::Running,
            scope: Some(scope),
            open: Vec::new(),
            joiners: Vec::new(),
            handle: Rc::clone(&handle),
        });
        let s = self.scope_mut(scope);
        s.children.push(id);
        s.live += 1;

        let saved = self.take_state();
        self.frames = Vec::new();
        self.regs = Vec::new();
        // The child inherits the spawn site's trace, so a panic inside it
        // reads as one story.
        self.stack = saved.stack.clone();
        self.fuel = FUEL;
        self.current = id;
        let entered = self.enter_task(thunk, site);
        let child = self.take_state();
        self.install(saved);
        self.current = parent;
        if let Err(panic) = entered {
            // The scope must not keep waiting for a task that never started.
            self.retire(id);
            self.free_task(id);
            return Err(panic);
        }
        self.task_mut(id).state = TaskState::Ready(child);
        self.ready.push_back(id);
        Ok(Value::Task(handle))
    }

    /// Pushes a spawned thunk's frame as the root of a fresh green thread.
    fn enter_task(&mut self, thunk: Value, site: Site) -> Trap<()> {
        let ret = Ret {
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: false,
        };
        match thunk {
            Value::Closure(closure) => {
                let key = (closure.module.0, closure.expr.0);
                let body = self.program.closure_bodies[&key];
                self.push_frame(body, Vec::new(), closure.captures.clone(), ret, site)
            }
            other => unreachable!("`spawn` always lowers to a closure, found {other:?}"),
        }
    }

    fn open_scope(&mut self) {
        let scope = Scope {
            owner: self.current,
            children: Vec::new(),
            live: 0,
            failure: None,
        };
        let id = match self.free_scopes.pop() {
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
        self.free_scopes.push(id);
    }

    fn free_task(&mut self, id: usize) {
        self.tasks[id] = None;
        self.free_tasks.push(id);
    }

    /// Leaves the innermost scope, once every task it started has finished.
    /// `false` means the thread parked and the op will run again.
    fn close_scope(&mut self, site: Site) -> Trap<bool> {
        if let Some(panic) = self.pending_failure() {
            return Err(panic);
        }
        let current = self.current;
        let scope = *self.task(current).open.last().expect("a scope to close");
        if self.scope(scope).live > 0 {
            self.retry();
            self.park(true, site)?;
            return Ok(false);
        }
        self.task_mut(current).open.pop();
        self.free_scope(scope);
        Ok(true)
    }

    /// Cancellation is level-triggered: a scope whose child failed raises in
    /// its owner at the owner's *next* checkpoint, not only at scope exit, so
    /// a thread parked somewhere else still learns about it.
    fn pending_failure(&mut self) -> Option<Box<Panic>> {
        let open = self.task(self.current).open.clone();
        let hit = open
            .iter()
            .position(|scope| self.scope(*scope).failure.is_some())?;
        // Leaving through a failed scope abandons everything nested in it.
        for scope in &open[hit..] {
            for child in self.scope(*scope).children.clone() {
                self.cancel_task(child);
            }
        }
        let current = self.current;
        self.task_mut(current).open.truncate(hit);
        let panic = self.scope_mut(open[hit]).failure.take();
        for scope in &open[hit..] {
            self.free_scope(*scope);
        }
        panic
    }

    /// Takes a finished thread out of its scope's ledger and wakes whoever is
    /// waiting on that scope.
    fn retire(&mut self, id: usize) {
        let Some(scope) = self.task(id).scope else {
            return;
        };
        let entry = self.scope_mut(scope);
        entry.live -= 1;
        entry.children.retain(|child| *child != id);
        let owner = self.scope(scope).owner;
        self.wake(owner);
    }

    fn finish_task(&mut self, value: Value, site: Site) -> Trap<()> {
        let id = self.current;
        self.regs.clear();
        self.stack.clear();
        *self.task(id).handle.borrow_mut() = TaskResult::Done(value);
        let joiners = std::mem::take(&mut self.task_mut(id).joiners);
        self.wake_all(joiners);
        self.retire(id);
        self.free_task(id);
        self.schedule(site)
    }

    fn fail_task(&mut self, panic: Box<Panic>) -> Trap<()> {
        let id = self.current;
        let site = Site {
            module: panic.module,
            span: panic.span,
        };
        self.frames.clear();
        self.regs.clear();
        self.stack.clear();
        let scope = self.task(id).scope.expect("a spawned task has a scope");
        self.end_task(id);
        // The first failure owns the scope; siblings are cancelled at once, so
        // there is never a second one to aggregate with.
        if self.scope(scope).failure.is_none() {
            self.scope_mut(scope).failure = Some(panic);
        }
        for child in self.scope(scope).children.clone() {
            self.cancel_task(child);
        }
        let owner = self.scope(scope).owner;
        self.wake(owner);
        self.schedule(site)
    }

    fn cancel_task(&mut self, id: usize) {
        let Some(task) = self.tasks[id].as_ref() else {
            return;
        };
        if !matches!(task.state, TaskState::Ready(_) | TaskState::Blocked(_)) {
            return;
        }
        self.end_task(id);
    }

    /// Ends a thread that will never produce a value: its own scopes go with
    /// it, so nothing it started outlives the frame that started it.
    fn end_task(&mut self, id: usize) {
        *self.task(id).handle.borrow_mut() = TaskResult::Cancelled;
        self.task_mut(id).state = TaskState::Cancelled;
        for scope in std::mem::take(&mut self.task_mut(id).open) {
            for child in self.scope(scope).children.clone() {
                self.cancel_task(child);
            }
            self.free_scope(scope);
        }
        let joiners = std::mem::take(&mut self.task_mut(id).joiners);
        self.wake_all(joiners);
        self.retire(id);
        self.free_task(id);
    }

    // ---- the scheduling builtins ----

    /// `Some` when the builtin is a scheduling primitive — the machine runs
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
        if let Some(panic) = self.pending_failure() {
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

    fn join_task(&mut self, handle: &Value, site: Site) -> Trap<Option<Value>> {
        let Value::Task(handle) = handle else {
            unreachable!("join takes a task")
        };
        let running = match &*handle.borrow() {
            TaskResult::Done(value) => return Ok(Some(value.clone())),
            TaskResult::Cancelled => {
                return Err(self.raise_boxed(
                    site.module,
                    site.span,
                    "joined a task that its scope cancelled".to_string(),
                ));
            }
            TaskResult::Running(id) => *id as usize,
        };
        let current = self.current as u32;
        if !self.task(running).joiners.contains(&current) {
            self.task_mut(running).joiners.push(current);
        }
        self.retry();
        self.park(true, site)?;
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
        Ok(Some(Value::Chan(Rc::new(RefCell::new(ChanState {
            capacity: *capacity as usize,
            queue: VecDeque::new(),
            closed: false,
            senders: Vec::new(),
            receivers: Vec::new(),
        })))))
    }

    fn chan_send(&mut self, handle: &Value, value: Value, site: Site) -> Trap<Option<Value>> {
        let chan = chan_of(handle);
        if chan.borrow().closed {
            return Err(self.raise_boxed(
                site.module,
                site.span,
                "sent on a closed channel".to_string(),
            ));
        }
        // Capacity 0 is a rendezvous: the send completes only once a receiver
        // is already waiting for it.
        let room = {
            let state = chan.borrow();
            if state.capacity == 0 {
                state.queue.is_empty() && self.any_live(&state.receivers)
            } else {
                state.queue.len() < state.capacity
            }
        };
        if !room {
            let current = self.current as u32;
            let mut state = chan.borrow_mut();
            if !state.senders.contains(&current) {
                state.senders.push(current);
            }
            drop(state);
            self.retry();
            self.park(true, site)?;
            return Ok(None);
        }
        let waiting = {
            let mut state = chan.borrow_mut();
            state.queue.push_back(value);
            std::mem::take(&mut state.receivers)
        };
        self.wake_all(waiting);
        Ok(Some(Value::unit()))
    }

    fn chan_receive(&mut self, handle: &Value, site: Site) -> Trap<Option<Value>> {
        let chan = chan_of(handle);
        let taken = {
            let mut state = chan.borrow_mut();
            state
                .queue
                .pop_front()
                .map(|value| (value, std::mem::take(&mut state.senders)))
        };
        if let Some((value, waiting)) = taken {
            self.wake_all(waiting);
            return Ok(Some(self.some(value)));
        }
        if chan.borrow().closed {
            return Ok(Some(self.none()));
        }
        let waiting = {
            let current = self.current as u32;
            let mut state = chan.borrow_mut();
            if !state.receivers.contains(&current) {
                state.receivers.push(current);
            }
            // A waiting receiver is exactly what a rendezvous send waits for.
            std::mem::take(&mut state.senders)
        };
        self.wake_all(waiting);
        self.retry();
        self.park(true, site)?;
        Ok(None)
    }

    fn chan_close(&mut self, handle: &Value) -> Trap<Option<Value>> {
        let chan = chan_of(handle);
        let waiting = {
            let mut state = chan.borrow_mut();
            state.closed = true;
            let mut waiting: Vec<u32> = state.senders.drain(..).collect();
            waiting.append(&mut state.receivers);
            waiting
        };
        self.wake_all(waiting);
        Ok(Some(Value::unit()))
    }

    fn some(&self, value: Value) -> Value {
        Value::Enum {
            id: self.checked.world.option,
            variant: 0,
            payload: Rc::new(vec![value]),
        }
    }

    fn none(&self) -> Value {
        Value::Enum {
            id: self.checked.world.option,
            variant: 1,
            payload: Rc::new(Vec::new()),
        }
    }

    fn const_value(&mut self, id: ConstId) -> Trap<Value> {
        if let Some(value) = &self.consts[id.0 as usize] {
            return Ok(value.clone());
        }
        let body = self.program.consts[id.0 as usize];
        let value = self.run_nested(body)?;
        self.consts[id.0 as usize] = Some(value.clone());
        Ok(value)
    }

    fn raise_boxed(&self, module: ModuleId, span: Span, message: String) -> Box<Panic> {
        Box::new(Panic {
            message,
            module,
            span,
            stack: self.stack.clone(),
        })
    }
}

impl<'a> Host for Vm<'a> {
    fn world(&self) -> &world::World {
        &self.checked.world
    }

    fn out(&mut self) -> &mut dyn Write {
        self.out
    }

    fn cli_args(&self) -> &[String] {
        &self.args
    }

    fn next_random(&mut self) -> u64 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A builtin calling back into Wizzy runs a nested loop — the same
    /// re-entrancy the tree-walker has, and the same place a future scheduler
    /// will refuse to switch tasks.
    fn call_value(
        &mut self,
        f: Value,
        args: Vec<Value>,
        module: ModuleId,
        span: Span,
    ) -> Result<Value, Box<Panic>> {
        let depth = self.frames.len();
        let base = self.frames.last().map(|frame| frame.base).unwrap_or(0);
        // A nested call needs somewhere to land; the scratch register is the
        // one past the current frame's window.
        let scratch = self.regs.len() - base;
        self.regs.push(Slot::Uninit);
        self.nested += 1;
        let entered = match self.enter_value(f, args, scratch as Reg, base, Site { module, span }) {
            Ok(entered) => entered,
            Err(panic) => {
                self.nested -= 1;
                self.regs.truncate(base + scratch);
                return Err(panic);
            }
        };
        let result = match entered {
            Some(value) => {
                self.nested -= 1;
                self.regs.truncate(base + scratch);
                return Ok(value);
            }
            None => loop {
                match self.step() {
                    Ok(Some(value)) if self.frames.len() == depth => break value,
                    Ok(_) => {}
                    Err(panic) => {
                        self.nested -= 1;
                        while self.frames.len() > depth {
                            self.pop_frame();
                        }
                        self.regs.truncate(base + scratch);
                        return Err(panic);
                    }
                }
            },
        };
        self.nested -= 1;
        self.regs.truncate(base + scratch);
        Ok(result)
    }

    fn raise(&self, module: ModuleId, span: Span, message: String) -> Box<Panic> {
        self.raise_boxed(module, span, message)
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::ModuleUnit;
    use crate::project;

    /// Runs a program and reports how many scheduler slots it ever needed.
    fn slots(source: &str) -> (usize, usize) {
        let modules = project::with_prelude(vec![project::analyze_source(
            "main",
            "main.wzi",
            source.to_string(),
        )]);
        let checked = project::check_modules(&modules, 0);
        assert!(
            checked.module_tables[0].diagnostics.is_empty(),
            "{:?}",
            checked.module_tables[0].diagnostics
        );
        let units: Vec<ModuleUnit> = modules
            .iter()
            .map(|m| ModuleUnit {
                name: m.name.clone(),
                path: m.path.clone(),
                source: &m.source,
                ast: &m.lowered.module,
            })
            .collect();
        let program = crate::vm::compile(&checked, &units);
        let mut out = Vec::new();
        let main = match checked.world.module(checked.entry).values.get("main") {
            Some(def) if def.sole_fn().is_some() => def.sole_fn().expect("checked"),
            _ => unreachable!("a main"),
        };
        let mut vm = Vm::new(
            &program,
            &checked,
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut out,
        );
        assert!(vm.call_named_fn(main).is_ok(), "the program panicked");
        (vm.tasks.len(), vm.scopes.len())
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
    fn concurrent_threads_get_their_own_slots() {
        let (tasks, _) = slots(
            "fn main() {\n    scope {\n        let a = spawn 1\n        let b = spawn 2\n        let c = spawn 3\n        let _ = a.join() + b.join() + c.join()\n    }\n}\n",
        );
        assert_eq!(tasks, 4);
    }
}
