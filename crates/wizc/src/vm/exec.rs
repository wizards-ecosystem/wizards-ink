//! The machine: one dispatch loop over an explicit frame stack.
//!
//! Guest frames are data, not Rust stack frames — a call pushes a window onto
//! one contiguous register stack and keeps looping. That is what makes a
//! context switch nothing but returning to the loop, which is how green threads
//! will work without any assembly ([docs/design/concurrency.md]).

use std::cell::RefCell;
use std::collections::HashSet;
use std::io::Write;
use std::rc::Rc;

use crate::check::types::{ConstId, FnId, ModuleId};
use crate::check::{Checked, world};
use crate::interp::builtins::Host;
use crate::interp::value::{
    Capture, ClosureValue, MapKey, Value, WzMap, compare_values, format_value, render_display,
    values_equal,
};
use crate::interp::{Panic, StackEntry};
use crate::span::Span;
use crate::vm::code::*;

const MAX_FRAMES: usize = 4000;

type Trap<T> = Result<T, Box<Panic>>;

/// Where an instruction is, for the panic it might raise.
#[derive(Clone, Copy)]
struct Site {
    module: ModuleId,
    span: Span,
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

enum Slot {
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
}

impl<'a> Vm<'a> {
    pub fn new(
        program: &'a Program,
        checked: &'a Checked,
        args: Vec<String>,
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
            rng: crate::interp::eval::seed_rng(),
        }
    }

    pub fn call_named_fn(&mut self, id: FnId) -> Trap<Value> {
        let info = self.checked.world.fn_info(id);
        let (module, span, name) = (info.module, info.span, info.name.clone());
        let body = self.program.fns[id.0 as usize];
        self.stack.push(StackEntry { name, module, span });
        let result = self.run(body, Vec::new(), Vec::new());
        self.stack.pop();
        result
    }

    pub fn call_test(&mut self, index: usize) -> Trap<()> {
        let info = &self.checked.world.tests[index];
        let (module, span) = (info.module, info.span);
        let name = format!("test \"{}\"", info.name);
        let body = self.program.tests[index];
        self.stack.push(StackEntry { name, module, span });
        self.run(body, Vec::new(), Vec::new())?;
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
        if self.frames.len() >= MAX_FRAMES {
            return Err(self.raise_boxed(
                site.module,
                site.span,
                "call depth exceeded".to_string(),
            ));
        }
        let Ret {
            dst,
            caller_base,
            writebacks,
            named,
        } = ret;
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

    fn run(&mut self, body: BodyId, args: Vec<Value>, captures: Vec<Capture>) -> Trap<Value> {
        let depth = self.frames.len();
        let info = self.program.body(body);
        let (module, span) = (info.module, info.span);
        self.push_frame(
            body,
            args,
            captures,
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: false,
            },
            Site { module, span },
        )?;
        loop {
            let step = self.step();
            match step {
                Ok(Some(value)) if self.frames.len() == depth => return Ok(value),
                Ok(_) => {}
                Err(panic) => {
                    // Unwind to where this call started, so a caught-free panic
                    // still leaves the machine consistent.
                    while self.frames.len() > depth {
                        self.pop_frame();
                    }
                    return Err(panic);
                }
            }
        }
    }

    fn pop_frame(&mut self) -> Frame {
        let frame = self.frames.pop().expect("a frame");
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
        self.frames[index].pc += 1;

        match op {
            Op::Int(dst, n) => self.set_reg(base, dst, Value::Int(n)),
            Op::Float(dst, f) => self.set_reg(base, dst, Value::Float(f)),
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
            Op::CellInit(slot) => {
                let value = self.read_reg(base, slot);
                self.regs[base + slot as usize] = Slot::Cell(Rc::new(RefCell::new(value)));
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
                        return Err(self.raise_boxed(module, span, "Int overflow in `-`".into()));
                    }
                }
            }
            Op::AddFloat(dst, a, b) => self.float_op(base, dst, a, b, |x, y| x + y),
            Op::SubFloat(dst, a, b) => self.float_op(base, dst, a, b, |x, y| x - y),
            Op::MulFloat(dst, a, b) => self.float_op(base, dst, a, b, |x, y| x * y),
            Op::DivFloat(dst, a, b) => self.float_op(base, dst, a, b, |x, y| x / y),
            Op::RemFloat(dst, a, b) => self.float_op(base, dst, a, b, |x, y| x % y),
            Op::NegFloat(dst, src) => {
                let Value::Float(f) = self.read_reg(base, src) else {
                    unreachable!()
                };
                self.set_reg(base, dst, Value::Float(crate::interp::eval::canonical(-f)));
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

            Op::Jump(target) => self.frames[index].pc = target as usize,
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
                return Ok(Some(self.finish_frame(value)));
            }

            Op::List(dst, start, count) => {
                let items = self.collect(base, start, count);
                self.set_reg(base, dst, Value::List(Rc::new(items)));
            }
            Op::Tuple(dst, start, count) => {
                let items = self.collect(base, start, count);
                self.set_reg(base, dst, Value::Tuple(Rc::new(items)));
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
            Op::Struct(dst, id, start, count) => {
                let fields = self.collect(base, start, count);
                self.set_reg(
                    base,
                    dst,
                    Value::Struct {
                        id,
                        fields: Rc::new(fields),
                    },
                );
            }
            Op::Enum(dst, id, variant, start, count) => {
                let payload = self.collect(base, start, count);
                self.set_reg(
                    base,
                    dst,
                    Value::Enum {
                        id,
                        variant,
                        payload: Rc::new(payload),
                    },
                );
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
            Op::WritePath(root, path, src) => {
                let new = self.read_reg(base, src);
                let mut target = self.read_root(index, root);
                let projs = self.program.paths[path as usize].clone();
                self.write_projected(&mut target, &projs, new, base, Site { module, span })?;
                self.write_root(root, target);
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

            Op::Call(dst, callee, start, argc, writebacks) => {
                return self.call(
                    index,
                    base,
                    dst,
                    callee,
                    (start, argc),
                    writebacks,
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
            Op::Assert(cond, message) => {
                if !matches!(self.read_reg(base, cond), Value::Bool(true)) {
                    let Value::Str(text) = self.read_reg(base, message) else {
                        unreachable!("assert messages are strings")
                    };
                    return Err(self.raise_boxed(module, span, text.to_string()));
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
    fn finish_frame(&mut self, value: Value) -> Value {
        let frame = self.frames.last().expect("a frame");
        let (base, dst, caller_base, writebacks) =
            (frame.base, frame.dst, frame.caller_base, frame.writebacks);
        let finals: Vec<(Root, u32, Value)> = self.program.writebacks[writebacks as usize]
            .iter()
            .map(|w| (w.root, w.path, self.read_reg(base, w.param)))
            .collect();
        self.pop_frame();
        if caller_base == usize::MAX {
            return value;
        }
        for (root, path, final_value) in finals {
            let mut target = self.read_root(self.frames.len() - 1, root);
            let projs = self.program.paths[path as usize].clone();
            let caller = self.frames.last().expect("caller").base;
            // A writeback cannot fail: the same path was read on the way in.
            let _ = self.write_projected(
                &mut target,
                &projs,
                final_value,
                caller,
                Site {
                    module: ModuleId(0),
                    span: Span::new(0, 0),
                },
            );
            self.write_root(root, target);
        }
        self.set_reg(caller_base, dst, value.clone());
        value
    }

    fn collect(&self, base: usize, start: Reg, count: u32) -> Vec<Value> {
        (0..count).map(|i| self.read_reg(base, start + i)).collect()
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
            let what = if remainder { "%" } else { "/" };
            let _ = what;
            return Err(self.raise_boxed(module, span, "division by zero".to_string()));
        }
        let value = if remainder {
            x.checked_rem(y)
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

    fn float_op(&mut self, base: usize, dst: Reg, a: Reg, b: Reg, op: fn(f64, f64) -> f64) {
        let (Value::Float(x), Value::Float(y)) = (self.read_reg(base, a), self.read_reg(base, b))
        else {
            unreachable!("Float operands survived checking")
        };
        let value = crate::interp::eval::canonical(op(x, y));
        self.set_reg(base, dst, Value::Float(value));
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

    #[allow(clippy::too_many_arguments)]
    fn call(
        &mut self,
        frame: usize,
        base: usize,
        dst: Reg,
        callee: Callee,
        window: (Reg, u32),
        writebacks: u32,
        site: Site,
    ) -> Trap<Option<Value>> {
        let Site { module, span } = site;
        let args = self.collect(base, window.0, window.1);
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
                let host: &mut dyn Host = self;
                let (result, writeback) = host.builtin(kind, args, module, span)?;
                if let Some(new_first) = writeback {
                    let entry = self.program.writebacks[writebacks as usize]
                        .first()
                        .copied()
                        .expect("an inout builtin has a place");
                    let mut target = self.read_root(frame, entry.root);
                    let projs = self.program.paths[entry.path as usize].clone();
                    self.write_projected(&mut target, &projs, new_first, base, site)?;
                    self.write_root(entry.root, target);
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
                let host: &mut dyn Host = self;
                let (result, _) = host.builtin(kind, args, module, span)?;
                Ok(Some(result))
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

    fn const_value(&mut self, id: ConstId) -> Trap<Value> {
        if let Some(value) = &self.consts[id.0 as usize] {
            return Ok(value.clone());
        }
        let body = self.program.consts[id.0 as usize];
        let value = self.run(body, Vec::new(), Vec::new())?;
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
        let entered = self.enter_value(f, args, scratch as Reg, base, Site { module, span })?;
        let result = match entered {
            Some(value) => {
                self.regs.truncate(base + scratch);
                return Ok(value);
            }
            None => loop {
                match self.step() {
                    Ok(Some(value)) if self.frames.len() == depth => break value,
                    Ok(_) => {}
                    Err(panic) => {
                        while self.frames.len() > depth {
                            self.pop_frame();
                        }
                        self.regs.truncate(base + scratch);
                        return Err(panic);
                    }
                }
            },
        };
        self.regs.truncate(base + scratch);
        Ok(result)
    }

    fn raise(&self, module: ModuleId, span: Span, message: String) -> Box<Panic> {
        self.raise_boxed(module, span, message)
    }
}
