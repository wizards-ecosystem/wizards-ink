//! The machine: one dispatch loop over an explicit frame stack.
//! A call pushes a window onto one register stack, so a context switch only returns to the loop.

#![deny(clippy::print_stdout, clippy::print_stderr)]
#![warn(clippy::unwrap_used)]

#[cfg(not(target_family = "wasm"))]
mod binding;
mod calls;
mod channels;
#[cfg(not(target_family = "wasm"))]
mod component;
pub mod coverage;
mod dirty;
mod entry;
mod frames;
mod hosts;
mod iteration;
pub mod matrix;
#[cfg(feature = "type-oracle")]
mod oracle;
mod places;
mod run;
mod scheduler;
mod supervise;
mod tasks;
pub mod testing;
mod unwind;

pub use run::{run_compiled_main, run_compiled_main_within};

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::rc::Rc;

use crate::coverage::{Outcome, Phase};
use wizexec::execution::{
    CallAdmission, CallOwnership, FailureCause, FailureSite, GuestMemory, MemoryCharge,
};
use wizexec::interp::builtins::Host;
use wizexec::interp::heap::{self, FrameContext, TaskContext};
use wizexec::interp::value::{
    BLOCK_ENUM, BLOCK_TUPLE, Block, Capture, Heap, Scalar, TaskKey, Value, WzList, WzMap, WzSet,
    checked_float, compare_values, drain_deferred, float_binary, format_value, render_display,
    values_equal,
};
use wizexec::interp::{ConstantCache, Panic, StackEntry};
use wizexec::runtime::RuntimeDriver;
use wizir::code::{
    BodyId, Callee, CleanupDrop, Op, OwnershipClass, ParamDecl, PlanKind, Program, Reg, Root,
    Writeback,
};
use wizir::code::{Mode as OperandMode, Operand, Place};
use wizir::expr::BinOp;
use wizir::ids::{ConstId, ModuleId};
use wizir::span::Span;

use tasks::{Scope, Task, WaitReason};
use unwind::{Cleanup, CleanupAfter, Unwind};
use wizexec::execution::FUEL;

const DEFERRED_DROP_BUDGET: usize = 256;

type Trap<T> = Result<T, Box<Panic>>;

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

/// How one instruction ended: the next runs in the same frame without a scheduler pass, or the
/// step ends with what a returning frame gave.
enum Step {
    Next,
    Leave(Option<Value>),
}

/// One `Op::Call`'s operands.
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
    cache_const: Option<ConstId>,
}

enum Slot {
    Uninit,
    Int(i64),
    Float(f64),
    Bool(bool),
    Unit,
    Direct(Value),
    Cell(Heap<RefCell<Value>>),
    Borrowed(usize),
    BorrowedWindow(Value),
    BorrowedPlace {
        owner: usize,
        path: Vec<wizexec::interp::value::ValueProjection>,
    },
}

impl Slot {
    fn is_borrowed(&self) -> bool {
        matches!(
            self,
            Self::Borrowed(_) | Self::BorrowedWindow(_) | Self::BorrowedPlace { .. }
        )
    }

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

/// The locals left by one REPL entry; only non-escaping closures share cells, so none outlives it.
#[derive(Default, Debug)]
pub struct MainState {
    memory: Option<GuestMemory>,
    slots: Vec<Option<Value>>,
}

impl MainState {
    pub fn occupied(&self) -> Vec<bool> {
        self.slots.iter().map(Option::is_some).collect()
    }
}

struct Frame {
    /// The instruction whose result the oracle checks when the frame next runs one.
    #[cfg(feature = "type-oracle")]
    written: Option<usize>,
    heap: FrameContext,
    memory: Option<MemoryCharge>,
    cells: heap::Nodes<RefCell<Value>>,
    ownership: CallOwnership,
    body: BodyId,
    observed_anchor: Option<crate::coverage::CodeAnchor>,
    observed_call: Option<crate::coverage::CodeAnchor>,
    cleanup_observation: Option<u64>,
    base: usize,
    pc: usize,
    /// Where the caller wants this frame's value, in the caller's window.
    dst: Reg,
    caller_base: usize,
    captures: Vec<Capture>,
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
    taken: Vec<CleanupDrop>,
    call_site: Site,
}

struct WriteFailure {
    panic: Box<Panic>,
    value: Value,
}

pub struct Vm<'program> {
    /// Drops first: what the fields retire afterwards is freed, since no instruction runs again.
    _running: heap::RunningMachine,
    memory: GuestMemory,
    /// The frames of implicit closes, which enter at the memory limit and so are counted apart.
    close_frames: GuestMemory,
    program: &'program Program,
    linear: Vec<wizir::memory::LinearRegisters>,
    coverage: Option<crate::coverage::Collector>,
    observed_dispatch: Option<crate::coverage::CodeAnchor>,
    separations: Option<heap::SeparationWatch>,
    _separation_pause: heap::SeparationPause,
    /// The instruction a separation recorded now is attributed to.
    separation_origin: Option<(TaskKey, wizexec::runtime::observations::SourceSite)>,
    /// Coverage, separations or a matrix quota need one instruction per step.
    instrumented: bool,
    /// Each function's name on the reported call stack, made once per machine.
    fn_names: Vec<Option<std::sync::Arc<str>>>,
    closure_name: std::sync::Arc<str>,
    /// The argument vector of the last call, kept empty so the next call does not allocate one.
    spare_args: Vec<Slot>,
    /// Counted only when the runtime counters ran as the machine was made.
    dispatched: Option<heap::Instructions>,
    matrix_control: Option<crate::matrix::Control>,
    capability_state: wizexec::interp::builtins::CapabilityState,
    root: Option<Value>,
    driver: crate::coverage::Driver<'program>,
    consts: ConstantCache,
    /// Each program string's rooted literal, resolved by its first load.
    literals: Vec<Option<Value>>,
    stack: Rc<Vec<StackEntry>>,
    frames: Vec<Frame>,
    regs: Vec<Slot>,
    /// Scheduler slots; a retired task's slot is emptied and reused.
    tasks: wizexec::scheduler::TaskSlots<Task>,
    scopes: Vec<Option<Scope>>,
    free_scopes: BTreeSet<usize>,
    next_channel: u64,
    /// Whether any shadow was ever filled; until then every shadow-only cleanup is a no-op.
    shadows_kept: bool,
    /// The host operations parked tasks wait on, by the task that submitted each.
    host_ops: BTreeMap<wizexec::runtime::host::OpId, TaskKey>,
    current: usize,
    ready: wizexec::scheduler::Ready,
    next_observation_wait: u64,
    fuel: u32,
    /// The fuel set aside so that the next unit spent is a checkpoint, for a failure a cleanup kept out of reach.
    checkpoint_due: Option<u32>,
    /// Constant evaluation stays atomic even though its frames are data.
    const_frames: usize,
    /// The logical locals an outermost resumed frame left behind.
    saved_main: Option<MainState>,
    unwind: Option<Unwind>,
    /// The frame count under each live `[R-DIRTY]` entry, innermost last.
    dirty: Vec<usize>,
    #[cfg(not(target_family = "wasm"))]
    components: wizcomp::Components,
    #[cfg(not(target_family = "wasm"))]
    natives: binding::Natives,
    global_exit: Option<wizexec::scheduler::Termination>,
    /// Drops last: every other field drops under this active heap task and defers into its queue.
    teardown: Teardown,
}

impl Vm<'_> {
    /// Checks the register the frame's previous instruction wrote against the type the verifier
    /// gave it, and remembers this one; an instruction that parks and runs again is checked once.
    #[cfg(feature = "type-oracle")]
    fn check_written(&mut self, index: usize, info: &wizir::code::Body, pc: usize) {
        let frame = &mut self.frames[index];
        let base = frame.base;
        let Some(previous) = frame.written.replace(pc).filter(|&previous| previous != pc) else {
            return;
        };
        let Some(ty) = info
            .typing
            .results
            .get(previous)
            .copied()
            .flatten()
            .and_then(|ty| ty.id())
        else {
            return;
        };
        let op = info.code[previous];
        let Some(reg) = wizir::types::written(op, self.program.tables()) else {
            return;
        };
        let verify = |value: &Value| {
            assert!(
                oracle::conforms(&self.program.types, &self.program.world, value, ty),
                "type oracle: `{}` instruction {previous} ({op:?}) wrote {value:?} where its type is {:?}",
                info.name,
                self.program.types.get(ty),
            );
        };
        let slot = base + reg as usize;
        match self.resolved_slot(slot) {
            Slot::Direct(value) => verify(value),
            Slot::Cell(cell) => verify(&cell.borrow()),
            _ => {
                if let Some(value) = self.available_absolute(slot) {
                    verify(&value);
                }
            }
        }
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

    /// `Some(value)` means a frame returned.
    fn step_instruction(&mut self) -> Trap<Option<Value>> {
        if !self.instrumented {
            return self.step_instruction_inner();
        }
        if self.separations.is_none() {
            return if self.coverage.is_some() {
                self.step_covered()
            } else {
                self.step_instruction_inner()
            };
        }
        let span = heap::SeparationSpan::begin();
        let frame = self.frames.last().expect("a frame");
        let (body, pc) = (frame.body, frame.pc);
        let info = self.program.body(body);
        self.separation_origin = Some((
            self.current_key(),
            wizexec::runtime::observations::SourceSite {
                module: info.module.0,
                span: info.span_at(pc),
                body: Some(body.0),
                pc: Some(pc as u32),
            },
        ));
        let result = if self.coverage.is_some() {
            self.step_covered()
        } else {
            self.step_instruction_inner()
        };
        self.observe_separations();
        drop(span);
        self.separation_origin = None;
        result
    }

    fn fn_name(&mut self, id: wizir::ids::FnId) -> std::sync::Arc<str> {
        let program = self.program;
        std::sync::Arc::clone(
            self.fn_names[id.0 as usize]
                .get_or_insert_with(|| program.world.fn_info(id).name.as_str().into()),
        )
    }

    /// Runs the top frame's instructions until one leaves it, parks, traps or needs the scheduler;
    /// instrumented machines take one instruction per step.
    fn step_instruction_inner(&mut self) -> Trap<Option<Value>> {
        let index = self.frames.len() - 1;
        let (body, base) = (self.frames[index].body, self.frames[index].base);
        let program = self.program;
        let info = program.body(body);
        loop {
            match self.execute(index, body, base, info)? {
                Step::Leave(value) => return Ok(value),
                Step::Next if self.instrumented => return Ok(None),
                Step::Next => {}
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the instruction dispatch, one arm per bytecode instruction, kept whole as the hot path"
    )]
    fn execute(
        &mut self,
        index: usize,
        body: BodyId,
        base: usize,
        info: &wizir::code::Body,
    ) -> Trap<Step> {
        let program = self.program;
        let frame = &mut self.frames[index];
        let pc = frame.pc;
        let span = info.span_at(pc);
        let module = info.module;
        let (delivering, continuing_cleanup) = match &frame.cleanup {
            None => (false, false),
            Some(cleanup) => match &cleanup.after {
                CleanupAfter::Instruction => (false, cleanup.pc == pc),
                CleanupAfter::Delivery { .. } | CleanupAfter::Retirement { .. } => (true, false),
            },
        };
        if !delivering && !continuing_cleanup {
            frame.plan = info.unwind[pc];
            frame.taken.clear();
        }
        if self.instrumented {
            if self.coverage.is_some() {
                frame.observed_anchor = Some(crate::coverage::CodeAnchor {
                    body: body.0,
                    pc: Some(pc as u32),
                });
            }
            let matrix_refused = self
                .matrix_control
                .as_mut()
                .is_some_and(|control| !control.spend())
                && {
                    let shielded = self.cleanup_shielded();
                    self.matrix_control
                        .as_mut()
                        .is_some_and(|control| !control.admit_beyond(shielded))
                };
            if matrix_refused {
                return Err(self.raise_boxed(
                    module,
                    span,
                    "matrix execution step limit reached".to_string(),
                ));
            }
        }
        // A back-edge ends its own slice, so only this frame's entry left no fuel.
        if self.fuel == 0 {
            let entry = Site {
                module,
                span: info.span,
            };
            if self.end_slice(entry)? {
                return Ok(Step::Leave(None));
            }
        }
        if delivering {
            return self.drive_frame_cleanup(index).map(Step::Leave);
        }
        if !continuing_cleanup
            && heap::retirements_pending()
            && let Some(result) = self.begin_retirement(index, Site { module, span })
        {
            return result.map(Step::Leave);
        }
        #[cfg(feature = "type-oracle")]
        self.check_written(index, info, pc);
        let frame = &mut self.frames[index];
        frame.entry_params = None;
        frame.pc += 1;
        if let Some(collector) = &mut self.coverage {
            collector.instruction(body, pc);
            let anchor = Some(crate::coverage::CodeAnchor {
                body: body.0,
                pc: Some(pc as u32),
            });
            self.observed_dispatch = anchor;
            self.driver.anchor = anchor;
        }
        if let Some(dispatched) = &mut self.dispatched {
            count_dispatch(dispatched, info.code[pc]);
        }

        match info.code[pc] {
            Op::Int(dst, value) => self.set_int(base, dst, value),
            Op::Float(dst, value) => self.set_float(
                base,
                dst,
                checked_float(value).expect("lowering admits only finite Float literals"),
            ),
            Op::Number(dst, index) => {
                self.set_reg(base, dst, self.program.numbers[index as usize].into());
            }
            Op::Bool(dst, value) => self.set_bool(base, dst, value),
            Op::Str(dst, index) => {
                let text = wizexec::interp::value::load_literal(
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
                if !info.shadows.is_empty() {
                    self.keep_shadow(index, base, reg);
                }
                let persistent = self.frames[index]
                    .persistent_slots
                    .is_some_and(|count| (reg as usize) < count);
                if !persistent && !matches!(self.regs[base + reg as usize], Slot::Cell(_)) {
                    self.regs[base + reg as usize] = Slot::Uninit;
                }
            }
            Op::FnRef(dst, id) => {
                let info = self.program.world.fn_info(id);
                self.set_reg(
                    base,
                    dst,
                    Value::Fn(wizexec::interp::value::FnValue {
                        module: info.module,
                        site: info.site,
                        instance: info.instance,
                    }),
                );
            }
            Op::BuiltinRef(dst, id) => self.set_reg(base, dst, Value::Builtin(id)),
            Op::StructCtorRef(dst, id) => self.set_reg(base, dst, Value::StructCtor(id)),
            Op::VariantRef(dst, enumeration, variant) => {
                let empty = self.program.enum_variant_arity(enumeration, variant) == Some(0);
                let value = if empty {
                    Value::new_enum(enumeration, variant, [])
                } else {
                    Value::VariantCtor(enumeration, variant)
                };
                self.set_reg(base, dst, value);
            }
            Op::ConstRef(dst, id) => match self.consts.load(id) {
                Some(Ok(value)) => self.set_reg(base, dst, value),
                Some(Err(mut panic)) => {
                    panic.stack.clone_from(self.stack.as_ref());
                    panic.unwind_module = module;
                    panic.unwind_span = span;
                    return Err(panic);
                }
                None => {
                    self.enter_const(id, dst, base, Site { module, span })?;
                    return Ok(Step::Leave(None));
                }
            },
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
                        let steps = self.place_steps(&program.paths[path as usize], base, site)?;
                        let mut target = self.take_root(index, root);
                        let result = target
                            .take_load(&steps, &self.memory, self.current_key())
                            .map_err(|error| self.place_failure(error, site));
                        self.write_root(root, target);
                        result?
                    }
                    OperandMode::Borrow => {
                        let Root::Local(src) = root else {
                            unreachable!("field borrows root in local slots")
                        };
                        self.borrow_place(base, dst, src, path, site)?;
                        return Ok(Step::Next);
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
                self.borrow_reg(base, dst, slot);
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
                            && !self.program.body(self.frames[index].body).result_ownership
                                [self.frames[index].pc - 1]
                                .is_linear()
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
                if !info.shadows.is_empty() {
                    self.forget_shadow(index, base, root);
                }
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
                if !info.shadows.is_empty() {
                    self.forget_shadow(index, base, root);
                }
                self.write_root_slot(root, slot);
            }

            Op::AddInt(dst, left, right) => self.int_op(
                base,
                dst,
                (left, right),
                Site { module, span },
                "+",
                i64::checked_add,
            )?,
            Op::SubInt(dst, left, right) => self.int_op(
                base,
                dst,
                (left, right),
                Site { module, span },
                "-",
                i64::checked_sub,
            )?,
            Op::MulInt(dst, left, right) => self.int_op(
                base,
                dst,
                (left, right),
                Site { module, span },
                "*",
                i64::checked_mul,
            )?,
            Op::DivInt(dst, left, right) => {
                self.int_div(base, dst, (left, right), Site { module, span }, false)?;
            }
            Op::RemInt(dst, left, right) => {
                self.int_div(base, dst, (left, right), Site { module, span }, true)?;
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
                self.int_div_imm(base, dst, src, value, Site { module, span }, false)?;
            }
            Op::RemIntImm(dst, src, value) => {
                self.int_div_imm(base, dst, src, value, Site { module, span }, true)?;
            }
            Op::NegInt(dst, src) => {
                let value = self.read_int(base, src);
                match value.checked_neg() {
                    Some(negated) => self.set_int(base, dst, negated),
                    None => {
                        return Err(self.raise_boxed(
                            module,
                            span,
                            "Int overflow in negation".into(),
                        ));
                    }
                }
            }
            Op::AddFloat(dst, left, right) => {
                self.float_op(base, dst, left, right, BinOp::Add, Site { module, span })?;
            }
            Op::SubFloat(dst, left, right) => {
                self.float_op(base, dst, left, right, BinOp::Sub, Site { module, span })?;
            }
            Op::MulFloat(dst, left, right) => {
                self.float_op(base, dst, left, right, BinOp::Mul, Site { module, span })?;
            }
            Op::DivFloat(dst, left, right) => {
                self.float_op(base, dst, left, right, BinOp::Div, Site { module, span })?;
            }
            Op::RemFloat(dst, left, right) => {
                self.float_op(base, dst, left, right, BinOp::Rem, Site { module, span })?;
            }
            Op::NegFloat(dst, src) => {
                let value = self.read_float(base, src);
                self.set_float(
                    base,
                    dst,
                    checked_float(-value).expect("negation stays finite"),
                );
            }
            Op::Numeric(dst, left, right, numeric) => {
                let value = wizexec::interp::value::numeric_binary(
                    numeric.op,
                    &self.read_reg(base, left),
                    &self.read_reg(base, right),
                )
                .map_err(|message| self.raise_boxed(module, span, message))?;
                self.set_reg(base, dst, value);
            }
            Op::NumericUnary(dst, src, numeric) => {
                let value =
                    wizexec::interp::value::numeric_unary(numeric.op, &self.read_reg(base, src))
                        .map_err(|message| self.raise_boxed(module, span, message))?;
                self.set_reg(base, dst, value);
            }
            Op::Not(dst, src) => {
                let value = self.read_bool(base, src);
                self.set_bool(base, dst, !value);
            }
            Op::Eq(dst, left, right) => {
                let same = self
                    .scalar_equal(base, left, right)
                    .or_else(|| self.native_variant_difference(base, left, right))
                    .unwrap_or_else(|| {
                        values_equal(&self.read_reg(base, left), &self.read_reg(base, right))
                    });
                self.set_bool(base, dst, same);
            }
            Op::Ne(dst, left, right) => {
                let same = self
                    .scalar_equal(base, left, right)
                    .or_else(|| self.native_variant_difference(base, left, right))
                    .unwrap_or_else(|| {
                        values_equal(&self.read_reg(base, left), &self.read_reg(base, right))
                    });
                self.set_bool(base, dst, !same);
            }
            Op::Lt(dst, left, right) => {
                self.compare(base, dst, left, right, std::cmp::Ordering::is_lt);
            }
            Op::Le(dst, left, right) => {
                self.compare(base, dst, left, right, std::cmp::Ordering::is_le);
            }
            Op::Gt(dst, left, right) => {
                self.compare(base, dst, left, right, std::cmp::Ordering::is_gt);
            }
            Op::Ge(dst, left, right) => {
                self.compare(base, dst, left, right, std::cmp::Ordering::is_ge);
            }

            Op::Jump(target) => self.frames[index].pc = target as usize,
            Op::BackEdge(target) => {
                self.fuel = self.fuel.saturating_sub(1);
                self.frames[index].pc = target as usize;
                if self.fuel == 0 && self.end_slice(Site { module, span })? {
                    return Ok(Step::Leave(None));
                }
            }
            Op::JumpIfFalse(condition, target) => {
                let taken = !self.read_bool(base, condition);
                if let Some(collector) = &mut self.coverage {
                    collector.branch(body, pc, taken);
                }
                if taken {
                    self.frames[index].pc = target as usize;
                }
            }
            Op::JumpIfTrue(condition, target) => {
                let taken = self.read_bool(base, condition);
                if let Some(collector) = &mut self.coverage {
                    collector.branch(body, pc, taken);
                }
                if taken {
                    self.frames[index].pc = target as usize;
                }
            }
            Op::JumpIfIntGe(value, limit, target) => {
                let site = Site { module, span };
                let taken = self.read_checked_int(base, value, site)?
                    >= self.read_checked_int(base, limit, site)?;
                if let Some(collector) = &mut self.coverage {
                    collector.branch(body, pc, taken);
                }
                if taken {
                    self.frames[index].pc = target as usize;
                }
            }
            Op::IncrementInt(reg, target) => {
                let site = Site { module, span };
                let Some(value) = self.read_checked_int(base, reg, site)?.checked_add(1) else {
                    return Err(self.raise_boxed(module, span, "Int overflow in `+`".to_string()));
                };
                self.set_int(base, reg, value);
                self.fuel = self.fuel.saturating_sub(1);
                self.frames[index].pc = target as usize;
                if self.fuel == 0 && self.end_slice(Site { module, span })? {
                    return Ok(Step::Leave(None));
                }
            }
            Op::Return(src) => {
                let frame = &self.frames[index];
                if frame.caller_base == usize::MAX
                    && frame.persistent_slots.is_none()
                    && self.current != 0
                    && self.task(self.current).cancelling
                    && !self.cancellation_held()
                {
                    let (anchor, site) = (frame.observed_anchor, Site { module, span });
                    self.cancellation_checkpoint(site, anchor);
                    // A cancelled child delivers no result, so its frame closes it.
                    return Err(self.cancellation(site));
                }
                let writeback = self
                    .program
                    .body(body)
                    .params
                    .get(src as usize)
                    .is_some_and(|param| param.mode == wizir::code::ParamMode::Inout);
                let mut value = if writeback {
                    self.clone_absolute_slot(base + src as usize)
                } else {
                    self.move_reg(base, src)
                };
                let frame = &self.frames[index];
                if frame.caller_base == usize::MAX && frame.persistent_slots.is_none() {
                    value = match self.retire_last_frame(
                        index,
                        base,
                        src,
                        pc,
                        value,
                        Site { module, span },
                    ) {
                        Ok(value) => value,
                        Err(result) => return result.map(Step::Leave),
                    };
                }
                return Ok(Step::Leave(Some(self.finish_frame_slot(value)?)));
            }
            Op::Cleanup(scratch, cleanup) => {
                let shadows_only = info.shadow_cleanups.contains(&cleanup);
                if shadows_only && !self.shadows_kept {
                    return Ok(Step::Next);
                }
                let starts = self.frames[index].cleanup.as_ref().is_none_or(|state| {
                    state.pc != pc || !matches!(&state.after, CleanupAfter::Instruction)
                });
                if starts && shadows_only && self.only_empty_shadows(base, cleanup) {
                    for drop in &self.program.cleanups[cleanup as usize].entries {
                        self.regs[base + drop.slot as usize] = Slot::Uninit;
                    }
                } else {
                    if starts {
                        self.begin_frame_cleanup(
                            index,
                            base,
                            scratch,
                            pc,
                            cleanup,
                            Site { module, span },
                        );
                    }
                    return self.drive_frame_cleanup(index).map(Step::Leave);
                }
            }

            Op::List(dst, start, count) => {
                let kind = |offset: Reg| {
                    let at = base + (start + offset) as usize;
                    match self.resolved_slot(at) {
                        Slot::Int(_) => Some(Scalar::Int),
                        Slot::Float(_) => Some(Scalar::Float),
                        Slot::Bool(_) => Some(Scalar::Bool),
                        Slot::Direct(value) => Scalar::of(value),
                        Slot::Cell(cell) => Scalar::of(&cell.borrow()),
                        other => Scalar::of(&self.slot_value(other)),
                    }
                };
                let flat = if count == 0 {
                    None
                } else {
                    kind(0).filter(|&first| (1..count).all(|offset| kind(offset) == Some(first)))
                };
                let memory = self.memory.clone();
                let task = self.current_key();
                let items = (0..count).map(|offset| self.take_reg(base, start + offset));
                let list = WzList::try_from_values(items, flat, |bytes| {
                    memory.reserve(task, bytes).map(Some)
                })
                .map_err(|limit| self.allocation_failure(limit, Site { module, span }))?;
                self.set_reg(base, dst, Value::List(list));
            }
            Op::Tuple(dst, start, count) => {
                let items = self.collect_block(
                    base,
                    start,
                    count,
                    (BLOCK_TUPLE, 0, 0),
                    Site { module, span },
                )?;
                self.set_reg(base, dst, Value::Tuple(items));
            }
            Op::Dictionary(dst, conformance, start, count) => {
                let memory = self.memory.clone();
                let task = self.current_key();
                let witnesses = (0..count).map(|offset| self.take_reg(base, start + offset));
                let dictionary = Block::dictionary(&memory, task, conformance, witnesses)
                    .map_err(|limit| self.allocation_failure(limit, Site { module, span }))?;
                self.set_reg(base, dst, Value::Tuple(dictionary));
            }
            Op::Set(dst) => {
                let node = Heap::reserve(&self.memory, self.current_key(), 0)
                    .map_err(|limit| self.allocation_failure(limit, Site { module, span }))?;
                self.set_reg(base, dst, Value::Set(node.fill(WzSet::default())));
            }
            Op::Deque(dst) => {
                let node = Heap::reserve(&self.memory, self.current_key(), 0)
                    .map_err(|limit| self.allocation_failure(limit, Site { module, span }))?;
                self.set_reg(base, dst, Value::Deque(node.fill(VecDeque::new())));
            }
            Op::MapLit(dst, start, pairs, cleanup_displaced) => {
                return self
                    .map_literal(
                        DeliveryTarget {
                            frame: index,
                            base,
                            dst,
                            site: Site { module, span },
                        },
                        start,
                        pairs,
                        cleanup_displaced,
                    )
                    .map(Step::Leave);
            }
            Op::Closure(dst, body, captures) => {
                let value =
                    self.materialize_closure(index, body, captures, Site { module, span })?;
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
                    let selected = self.take_projected(
                        &mut value,
                        &program.paths[path as usize],
                        base,
                        Site { module, span },
                    );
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
                let site = Site { module, span };
                let value = self.swap_tuple_reg(base, source, source_path, Value::unit(), site)?;
                if path == 0 && !info.shadows.is_empty() {
                    self.forget_shadow(index, base, root);
                }
                if let Err(failure) =
                    self.write_place(index, root, path, value, base, Site { module, span })
                {
                    let displaced = self
                        .swap_tuple_reg(base, source, source_path, failure.value, site)
                        .expect("a failed write preserves the checked source path");
                    debug_assert!(matches!(displaced, Value::Unit));
                    return Err(failure.panic);
                }
            }

            Op::Spawn(dst, src) => {
                let thunk = self.read_reg(base, src);
                let task = self.start_task(thunk, Site { module, span })?;
                self.regs[base + src as usize] = Slot::Uninit;
                self.set_reg(base, dst, task);
                return Ok(Step::Leave(None));
            }
            Op::Supervise(dst, closure, policy) => {
                self.supervise(base, dst, closure, policy, Site { module, span })?;
                return Ok(Step::Leave(None));
            }
            Op::ScopeEnter => {
                self.open_scope(Site { module, span });
                return Ok(Step::Leave(None));
            }
            Op::ScopeExit => {
                self.close_scope(Site { module, span })?;
                return Ok(Step::Leave(None));
            }

            Op::Call(dst, callee, start, argc, writebacks) => {
                if self.checkpoint_due.is_some()
                    && !matches!(
                        callee,
                        Callee::Builtin(_) | Callee::Struct(_) | Callee::Variant(..)
                    )
                {
                    self.fuel += self.checkpoint_due.take().unwrap_or(0);
                    let site = Site { module, span };
                    if let Some(scope) = self.checkpoint(site)? {
                        self.retry();
                        self.park_as(Some(WaitReason::ScopeFailure(scope)), true, site)?;
                        return Ok(Step::Leave(None));
                    }
                }
                // A call parked on a host operation has already taken its places into the window.
                let parked = self.task(self.current).pending_op.is_some();
                for writeback in &self.program.writebacks[writebacks as usize] {
                    let Place { root, path } = writeback.source.place;
                    if path != 0 && !parked {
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
                    if parked {
                        continue;
                    }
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
                        let taken = self.take_projected(
                            &mut target,
                            &program.paths[path as usize],
                            base,
                            Site { module, span },
                        );
                        self.write_root(root, target);
                        taken
                    };
                    self.set_reg(base, start + param, taken?);
                    if pending {
                        self.frames[index].taken.push(CleanupDrop::intact(
                            start + param,
                            writeback.ownership == OwnershipClass::Resource,
                        ));
                    }
                }
                self.resume_plan(index);
                return self
                    .call(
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
                        CallAdmission::Guest,
                    )
                    .map(Step::Leave);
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
                return Ok(Step::Leave(None));
            }

            Op::Concat(dst, start, count) => {
                enum Part {
                    Text(wizexec::interp::value::WzString),
                    Rendered(String),
                }
                let mut parts = Vec::with_capacity(count as usize);
                for offset in 0..count {
                    let value = self.read_reg(base, start + offset);
                    let text = match value {
                        Value::Str(part) => Part::Text(part),
                        other => Part::Rendered(render_display(&other, &self.program.world)),
                    };
                    parts.push(text);
                }
                let parts = parts.iter().map(|part| match part {
                    Part::Text(text) => text.as_str(),
                    Part::Rendered(rendered) => rendered.as_str(),
                });
                let value = Value::try_join(parts, "", |bytes| self.reserve(module, span, bytes))?;
                self.set_reg(base, dst, value);
            }
            Op::Format(dst, src, spec) => {
                let value = self.read_reg(base, src);
                let spec = self.program.specs[spec as usize];
                let text = format_value(&value, &spec, &self.program.world);
                let value = Value::try_text(text, |bytes| self.reserve(module, span, bytes))?;
                self.set_reg(base, dst, value);
            }

            Op::IsVariant(dst, src, enumeration, variant) => {
                let hit = self.read_reg(base, src).variant_of() == Some((enumeration, variant));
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
                    mode: mode @ (OperandMode::Copy | OperandMode::Move),
                },
            ) => {
                let memory = self.memory.clone();
                let task = self.current_key();
                let option = self.program.world.option;
                let inner = std::iter::once_with(|| {
                    if mode == OperandMode::Move {
                        self.take_reg(base, src)
                    } else {
                        self.read_reg(base, src)
                    }
                });
                let payload = Block::try_new(&memory, task, BLOCK_ENUM, option.0, 0, inner)
                    .map_err(|limit| self.allocation_failure(limit, Site { module, span }))?;
                self.set_reg(base, dst, Value::Enum(payload));
            }
            Op::None(dst) => {
                let value = Value::new_enum(self.program.world.option, 1, []);
                self.set_reg(base, dst, value);
            }
            Op::IterLen(dst, src) => {
                let len = self.iteration_length(base, src, Site { module, span })?;
                self.set_int(base, dst, len);
            }
            Op::IterAdvance(dst, src) => {
                let next = self.advance_iteration(base, src, dst, Site { module, span })?;
                self.set_int(base, dst, next);
            }
            Op::IterElem(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: mode @ (OperandMode::Copy | OperandMode::Move),
                },
                cursor,
            ) => {
                let value =
                    self.read_iteration_element(base, src, cursor, mode, Site { module, span })?;
                self.set_reg(base, dst, value);
            }
            Op::Panic(message) => {
                let text = match self.read_reg(base, message) {
                    Value::Str(text) => text.to_string(),
                    _ => wizexec::execution::INVALID_PANIC_MESSAGE.into(),
                };
                return Err(self.raise_boxed(module, span, text));
            }
            Op::Assign(..)
            | Op::Load(..)
            | Op::Store(..)
            | Op::WritePath(..)
            | Op::Decompose(..)
            | Op::ReadPath(..)
            | Op::Some(..)
            | Op::IterElem(..) => unreachable!("verified operand domain"),
            Op::Unreachable => {
                return Err(self.raise_boxed(
                    module,
                    span,
                    wizexec::execution::INVALID_CONTROL_FLOW.into(),
                ));
            }
        }
        Ok(Step::Next)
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
                    Phase::Boundary,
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
                    wizir::code::FailureSiteKind::Assertion,
                    Phase::Signal,
                    Outcome::Failed,
                );
                self.coverage.as_mut().expect("collector").observe_panic(
                    anchor,
                    Phase::Signal,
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

    /// The report of each copy-on-write separation the span recorded, at the instruction.
    fn observe_separations(&mut self) {
        if self.separations.is_none() {
            return;
        }
        let (task, site) = match self.separation_origin {
            Some((task, site)) => (Some(task), Some(site)),
            None => (
                self.tasks
                    .get(self.current)
                    .and_then(Option::as_ref)
                    .map(|task| task.key),
                None,
            ),
        };
        let task = task.map(|task| wizexec::runtime::observations::Task {
            slot: task.slot,
            generation: task.generation,
        });
        let watch = self.separations.as_mut().expect("a separation watch");
        let (separated, refused) = watch.take();
        for &elements in separated {
            self.driver
                .observe(wizexec::runtime::observations::Observation {
                    task,
                    site,
                    kind: wizexec::runtime::observations::Kind::CopyOnWrite { elements },
                });
        }
        if refused {
            self.driver
                .observe(wizexec::runtime::observations::Observation {
                    task,
                    site,
                    kind: wizexec::runtime::observations::Kind::Refused {
                        reason: wizexec::runtime::observations::Refusal::Allocation,
                    },
                });
        }
    }

    /// The checkpoint a cleanup made due, or the scheduler's turn once the slice is spent; a scope that lost a child
    /// delivers that failure to its owner at both. `false` means the task goes on.
    fn end_slice(&mut self, site: Site) -> Trap<bool> {
        let free = self.const_frames == 0 && self.dirty.is_empty();
        self.fuel = self.checkpoint_due.take().unwrap_or(0);
        if self.fuel > 0 {
            if !free {
                self.make_checkpoint_due();
                return Ok(false);
            }
            let Some(scope) = self.checkpoint(site)? else {
                return Ok(false);
            };
            self.park_as(Some(WaitReason::ScopeFailure(scope)), true, site)?;
            return Ok(true);
        }
        self.fuel = FUEL;
        if free {
            let held = self.checkpoint(site)?;
            self.park_as(held.map(WaitReason::ScopeFailure), true, site)?;
        }
        Ok(free)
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
        let (left, right) = operands;
        let Site { module, span } = site;
        let (left, right) = (self.read_int(base, left), self.read_int(base, right));
        match op(left, right) {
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
        let (left, right) = operands;
        let Site { module, span } = site;
        let (left, right) = (self.read_int(base, left), self.read_int(base, right));
        if right == 0 {
            let what = if remainder { "modulo" } else { "division" };
            return Err(self.raise_boxed(module, span, format!("{what} by zero")));
        }
        // `MIN % -1` is 0, which fits
        // ([ADR-0013]).
        let value = if remainder {
            Some(left.wrapping_rem(right))
        } else {
            left.checked_div(right)
        };
        let Some(value) = value else {
            let what = if remainder { "%" } else { "/" };
            return Err(self.raise_boxed(module, span, format!("Int overflow in `{what}`")));
        };
        self.set_int(base, dst, value);
        Ok(())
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
        let Some(result) = result else {
            let what = if remainder { "%" } else { "/" };
            return Err(self.raise_boxed(
                site.module,
                site.span,
                format!("Int overflow in `{what}`"),
            ));
        };
        self.set_int(base, dst, result);
        Ok(())
    }

    fn float_op(
        &mut self,
        base: usize,
        dst: Reg,
        left: Reg,
        right: Reg,
        op: BinOp,
        site: Site,
    ) -> Trap<()> {
        let (left, right) = (self.read_float(base, left), self.read_float(base, right));
        let value = float_binary(op, left, right)
            .map_err(|message| self.raise_boxed(site.module, site.span, message.into()))?;
        self.set_float(base, dst, value);
        Ok(())
    }

    fn compare(
        &mut self,
        base: usize,
        dst: Reg,
        left: Reg,
        right: Reg,
        test: fn(std::cmp::Ordering) -> bool,
    ) {
        let ordering = self.scalar_ordering(base, left, right).unwrap_or_else(|| {
            compare_values(
                self.world().desc,
                &self.read_reg(base, left),
                &self.read_reg(base, right),
            )
        });
        self.set_bool(base, dst, test(ordering));
    }

    fn map_literal(
        &mut self,
        target: DeliveryTarget,
        start: Reg,
        pairs: u32,
        cleanup_displaced: bool,
    ) -> Trap<Option<Value>> {
        let base = target.base;
        let memory = self.memory.clone();
        let task = self.current_key();
        let keys = (0..pairs)
            .map(|pair| self.projection_key(base, start + pair * 2, target.site))
            .collect::<Trap<Vec<_>>>()?;
        let pairs = (0..pairs).zip(keys).map(|(pair, key)| {
            let reg = start + pair * 2;
            drop(self.take_reg(base, reg));
            (key, self.take_reg(base, reg + 1))
        });
        let (map, displaced) = WzMap::try_from_pairs(pairs, cleanup_displaced, |bytes| {
            memory.reserve(task, bytes).map(Some)
        })
        .map_err(|limit| self.allocation_failure(limit, target.site))?;
        self.resume_plan(target.frame);
        self.finish_delivery(
            target,
            displaced,
            Some(Value::Map(map)),
            None,
            CallOwnership::Synthetic,
        )
    }
}

impl fmt::Debug for Vm<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Vm").finish_non_exhaustive()
    }
}

impl Drop for Vm<'_> {
    fn drop(&mut self) {
        heap::record_guest_peak(&self.memory);
        if let Some(dispatched) = &self.dispatched {
            heap::record_instructions(dispatched);
        }
        self.observe_separations();
        heap::deactivate_frame();
        // The fields drop after this body and defer into the teardown task, which drops last.
        self.teardown.0.activate();
    }
}

impl Host for Vm<'_> {
    fn reserve(&self, module: ModuleId, span: Span, bytes: usize) -> Trap<Option<MemoryCharge>> {
        self.memory
            .reserve(self.current_key(), bytes)
            .map(Some)
            .map_err(|limit| self.allocation_failure(limit, Site { module, span }))
    }

    fn world(&self) -> &wizir::run_world::RunWorld {
        &self.program.world
    }

    fn driver(&mut self) -> &mut dyn wizexec::runtime::RuntimeDriver {
        let key = self.current_key();
        self.driver
            .observation_task(Some(wizexec::runtime::observations::Task {
                slot: key.slot,
                generation: key.generation,
            }));
        &mut self.driver
    }

    fn raise(&self, module: ModuleId, span: Span, message: String) -> Box<Panic> {
        self.raise_boxed(module, span, message)
    }

    fn capability_state(&mut self) -> &mut wizexec::interp::builtins::CapabilityState {
        &mut self.capability_state
    }

    fn root(&self) -> Option<Value> {
        self.root.clone()
    }
}

/// The heap task teardown runs under, taking synthetic turns until orphans drain ([ADR-0140]).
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

fn count_dispatch(dispatched: &mut heap::Instructions, op: Op) {
    dispatched.total += 1;
    let class = match op {
        Op::Int(..)
        | Op::Float(..)
        | Op::Number(..)
        | Op::Bool(..)
        | Op::Str(..)
        | Op::Unit(..)
        | Op::FnRef(..)
        | Op::BuiltinRef(..)
        | Op::StructCtorRef(..)
        | Op::VariantRef(..)
        | Op::ConstRef(..) => &mut dispatched.constants,
        Op::Assign(..) | Op::Load(..) | Op::Store(..) => &mut dispatched.moves,
        Op::ReadPath(..)
        | Op::WritePath(..)
        | Op::TupleWrite(..)
        | Op::CheckPlace(..)
        | Op::Decompose(..) => &mut dispatched.paths,
        Op::Release(..) => &mut dispatched.releases,
        Op::AddInt(..)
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
        | Op::Not(..) => &mut dispatched.arithmetic,
        Op::Eq(..) | Op::Ne(..) | Op::Lt(..) | Op::Le(..) | Op::Gt(..) | Op::Ge(..) => {
            &mut dispatched.compares
        }
        Op::Jump(..)
        | Op::BackEdge(..)
        | Op::JumpIfFalse(..)
        | Op::JumpIfTrue(..)
        | Op::JumpIfIntGe(..)
        | Op::IncrementInt(..) => &mut dispatched.branches,
        Op::Call(_, Callee::Builtin(_), ..) => &mut dispatched.builtin_calls,
        Op::Call(..) | Op::CallDefault(..) => &mut dispatched.calls,
        Op::Return(..) => &mut dispatched.returns,
        Op::Cleanup(..) => &mut dispatched.cleanups,
        Op::List(..)
        | Op::Tuple(..)
        | Op::Dictionary(..)
        | Op::Set(..)
        | Op::Deque(..)
        | Op::MapLit(..)
        | Op::Closure(..)
        | Op::Some(..)
        | Op::None(..)
        | Op::Concat(..)
        | Op::Format(..) => &mut dispatched.builds,
        Op::IsVariant(..) => &mut dispatched.variants,
        Op::IterLen(..) | Op::IterAdvance(..) | Op::IterElem(..) => &mut dispatched.iteration,
        Op::Spawn(..) | Op::Supervise(..) | Op::ScopeEnter | Op::ScopeExit => &mut dispatched.tasks,
        Op::Panic(..) | Op::Unreachable => &mut dispatched.other,
    };
    *class += 1;
}

fn parameter_drops(args: &[Slot], params: &[ParamDecl]) -> Vec<CleanupDrop> {
    args.iter()
        .zip(params)
        .enumerate()
        .rev()
        .filter(|(_, (slot, _))| !slot.is_borrowed())
        .map(|(slot, (_, param))| {
            CleanupDrop::intact(slot as u32, param.ownership == OwnershipClass::Resource)
        })
        .collect()
}
