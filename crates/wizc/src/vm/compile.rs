//! Typed AST → bytecode.
//!
//! Locals keep the slot numbers the checker already assigned, so slot *is*
//! register; temporaries stack above them and are released at each statement
//! boundary. Everything the checker decided (which name resolves to what,
//! which call target, which arm of a `?.`, which parameter each argument fills)
//! is read out of `ModuleTables` rather than worked out again.
//!
//! Evaluation order is the tree-walker's, exactly: receiver, then arguments in
//! source order, then defaults in parameter order. Two backends that disagree
//! about order would disagree about output.

mod call_plans;
mod calls;
mod expr;
mod loops;
mod patterns;
mod places;
mod statements;
mod values;
mod walk;

use crate::vm::code::{Mode as OperandMode, Operand, Place};

use std::collections::HashMap;

use crate::ast::{self, BinOp, ExprId, ExprKind, PatId, StrPart, UnOp};
use crate::check::traits::TraitSet;
use crate::check::types::{ConformanceId, ConstId, FnId, ModuleId, Ty};
use crate::check::world::Evidence;
use crate::check::{ArgSource, CallTarget, Checked, IndexKind, ModuleTables, NameRes, PatRes};
use crate::interp::ModuleUnit;
use crate::numeric::{Exact, FixedInt, FloatKind, IntKind, NumKind, NumOp, RawFloat};
use crate::span::Span;
use crate::vm::code::*;

fn is_scalar_ty(ty: &Ty) -> bool {
    scalar_type(ty).is_some()
}

fn scalar_type(ty: &Ty) -> Option<ScalarType> {
    match ty {
        Ty::Int => Some(ScalarType::Int),
        Ty::Float => Some(ScalarType::Float),
        Ty::Fixed(kind) => ScalarType::of(NumKind::Int(*kind)),
        Ty::Raw(kind) => Some(ScalarType::Raw(*kind)),
        Ty::Bool => Some(ScalarType::Bool),
        ty if ty.is_unit() => Some(ScalarType::Unit),
        _ => None,
    }
}

/// Compiles a whole checked program.
pub fn compile(
    checked: &Checked,
    units: &[ModuleUnit],
) -> Result<Program, crate::interp::ExecutionError> {
    crate::interp::validate_execution(checked, units)?;
    compile_validated(checked, units)
}

fn compile_validated(
    checked: &Checked,
    units: &[ModuleUnit],
) -> Result<Program, crate::interp::ExecutionError> {
    let mut program = lower(checked, units)?;
    validate_enum_variant_arities(checked, &program)?;
    crate::vm::verify::verify(&program)?;
    crate::vm::memory::optimize(&mut program);
    validate_enum_variant_arities(checked, &program)?;
    crate::vm::verify::verify(&program)?;
    Ok(program)
}

fn validate_enum_variant_arities(
    checked: &Checked,
    program: &Program,
) -> Result<(), crate::interp::ExecutionError> {
    let valid = program.enum_variant_arities.len() == checked.world.enums.len()
        && program
            .enum_variant_arities
            .iter()
            .zip(&checked.world.enums)
            .all(|(arities, info)| {
                arities.len() == info.variants.len()
                    && arities
                        .iter()
                        .zip(&info.variants)
                        .all(|(&arity, (_, payload))| arity as usize == payload.len())
            });
    if valid {
        Ok(())
    } else {
        Err(crate::interp::ExecutionError::InvalidBytecode {
            body: None,
            pc: None,
            invariant: "enum variant arities match every checked declaration",
        })
    }
}

fn lower(
    checked: &Checked,
    units: &[ModuleUnit],
) -> Result<Program, crate::interp::ExecutionError> {
    // The checker adds the prelude to what it checks whether or not a caller
    // did, so a caller that then runs the program is one module short of the
    // code it compiled: a silent index off the end, once.
    assert_eq!(
        units.len(),
        checked.module_tables.len(),
        "every module the checker saw needs a unit to run: assemble the program with `project::with_prelude`"
    );
    let mut compiler = Compiler {
        checked,
        units,
        program: Program {
            paths: vec![Vec::new()],
            enum_variant_arities: checked
                .world
                .enums
                .iter()
                .map(|info| {
                    info.variants
                        .iter()
                        .map(|(_, payload)| {
                            u32::try_from(payload.len()).map_err(|_| {
                    crate::interp::ExecutionError::InvalidBytecode {
                        body: None, pc: None,
                        invariant: "enum payload arities fit the bytecode representation",
                    }
                })
                        })
                        .collect()
                })
                .collect::<Result<_, _>>()?,
            builtins: checked
                .world
                .builtins
                .iter()
                .map(|builtin| BuiltinDecl {
                    kind: builtin.kind,
                    first_inout: builtin.first_inout,
                    first_read: builtin.first_read,
                })
                .collect(),
            checked_identity: Some(std::sync::Arc::clone(checked.execution_identity())),
            ..Program::default()
        },
        plans: HashMap::from([(CleanupPlan::EMPTY_SCOPE, 0)]),
        paths: HashMap::from([(Vec::new(), 0)]),
        frames: Vec::new(),
        work: Vec::new(),
        pending: Vec::new(),
        closures: HashMap::new(),
        defaults: HashMap::new(),
        lexical_fns: HashMap::new(),
    };

    for index in 0..checked.world.fns.len() {
        let info = &checked.world.fns[index];
        compiler
            .lexical_fns
            .insert((info.module, info.body), FnId(index as u32));
        let id = compiler.reserve(info.name.clone(), info.module, info.span);
        compiler.program.fns.push(id);
        compiler.pending.push(Pending::Fn {
            id,
            fn_id: FnId(index as u32),
            copy: false,
        });
    }
    for index in 0..checked.world.tests.len() {
        let info = &checked.world.tests[index];
        let id = compiler.reserve(format!("test \"{}\"", info.name), info.module, info.span);
        compiler.program.tests.push(id);
        compiler.pending.push(Pending::Body {
            id,
            module: info.module,
            body: info.body,
            bounds_key: info.body,
            params: 0,
            lexical_fn: None,
            copy_variant: None,
        });
    }
    for index in 0..checked.world.consts.len() {
        let info = &checked.world.consts[index];
        let id = compiler.reserve(info.name.clone(), info.module, info.span);
        compiler.program.consts.push(id);
        compiler.pending.push(Pending::Body {
            id,
            module: info.module,
            body: info.value,
            bounds_key: info.value,
            params: 0,
            lexical_fn: None,
            copy_variant: None,
        });
        let _ = ConstId(index as u32);
    }
    while let Some(job) = compiler.pending.pop() {
        compiler.compile_pending(job);
    }
    // Copy function bodies come after every body the first pass reserved; a Copy
    // default body was reserved there when a Copy call first filled it.
    for index in 0..checked.world.fns.len() {
        let fn_id = FnId(index as u32);
        let copy = checked.copy_bounds(fn_id).map(|_| {
            let info = &checked.world.fns[index];
            let id = compiler.reserve(info.name.clone(), info.module, info.span);
            compiler
                .program
                .copy_of
                .insert(id, compiler.program.fns[index]);
            compiler.pending.push(Pending::Fn {
                id,
                fn_id,
                copy: true,
            });
            id
        });
        compiler.program.copy_fns.push(copy);
    }
    while let Some(job) = compiler.pending.pop() {
        compiler.compile_pending(job);
    }
    compiler.program.finish_places();
    crate::vm::memory::annotate_vacancies(&mut compiler.program, &mut compiler.plans);
    compiler.program.complete_failure_metadata();
    Ok(compiler.program)
}

/// Everything one body needs to be compiled. `info_key` is the checker's key
/// for the frame layout: a closure's is its expression, not its block.
struct BodyPlan {
    module: ModuleId,
    body: ExprId,
    info_key: ExprId,
    bounds_key: ExprId,
    params: Vec<ParamDecl>,
    dictionaries: Option<u32>,
    lexical_fn: Option<FnId>,
    /// The function whose Copy plan this body runs.
    copy_variant: Option<FnId>,
    result_scalar: Option<ScalarType>,
    span: Span,
    closure: Option<ExprId>,
    patterns: Vec<PatId>,
}

enum Pending {
    Fn {
        id: BodyId,
        fn_id: FnId,
        copy: bool,
    },
    /// A test, a constant, a default argument: a body with no parameters.
    Body {
        id: BodyId,
        module: ModuleId,
        body: ExprId,
        bounds_key: ExprId,
        params: u32,
        lexical_fn: Option<FnId>,
        copy_variant: Option<FnId>,
    },
    Closure {
        id: BodyId,
        module: ModuleId,
        expr: ExprId,
        body: ExprId,
        params: u32,
        lexical_fn: Option<FnId>,
        copy_variant: Option<FnId>,
    },
}

struct LoopCtx {
    /// Open scopes when the loop started: `break` has to close whatever the
    /// body opened on its way out.
    scopes: u32,
    /// `break` jumps, patched when the loop ends.
    breaks: Vec<usize>,
    continues: Vec<usize>,
    inout: Option<InoutCommit>,
}

#[derive(Clone, Copy)]
struct InoutCommit {
    root: Root,
    path: u32,
    binder: u32,
}

#[derive(Clone, Copy)]
enum LoopLimit {
    Exclusive,
    Inclusive,
    Dynamic(Reg),
}

/// The code being built for one body.
struct FrameBuilder {
    failure_metadata: FailureMetadata,
    module: ModuleId,
    param_bounds: Vec<TraitSet>,
    captures: Vec<CaptureDecl>,
    /// Linear captures of a spawned body and the slots they move into first.
    entry_captures: Vec<(u32, u32)>,
    slot_ownership: Vec<OwnershipClass>,
    /// A function's first dictionary register, after its parameters. A
    /// closure has none: it carries its function's dictionaries as its first
    /// captures.
    dictionaries: Option<u32>,
    lexical_fn: Option<FnId>,
    copy_variant: Option<FnId>,
    copy_calls: Vec<u32>,
    code: Vec<Op>,
    spans: Vec<Span>,
    /// Registers `0..slots` are the checker's local slots.
    next_temp: u32,
    max_reg: u32,
    scalar: Vec<Option<bool>>,
    scalar_types: Vec<ScalarState>,
    current_scalar_types: Vec<Option<ScalarType>>,
    scalar_hints: Vec<Option<Option<ScalarType>>>,
    scalar_results: Vec<Option<ScalarType>>,
    result_ownership: Vec<OwnershipClass>,
    /// The class each register's writes declare; a temporary declares none
    /// until its producer notes one.
    ownership: Vec<Option<OwnershipClass>>,

    unwind: Vec<u32>,
    /// The scope plan already interned for each span of this body.
    span_plans: HashMap<Span, u32>,
    acquisitions: Vec<super::memory::Acquisition>,
    result_contexts: HashMap<Reg, u32>,
    pattern_alternatives: HashMap<PatId, Reg>,
    loops: Vec<LoopCtx>,
    /// Open scopes, innermost last, each with the slots live when it opened.
    scopes: Vec<Vec<u32>>,
}

#[derive(Clone, Copy)]
enum ScalarState {
    Unknown,
    Exact(ScalarType),
    Mixed,
}

struct Compiler<'a> {
    checked: &'a Checked,
    units: &'a [ModuleUnit<'a>],
    program: Program,
    /// Every interned plan, so an emit finds its plan without a scan.
    plans: HashMap<CleanupPlan, u32>,
    paths: HashMap<Vec<Proj>, u32>,
    frames: Vec<FrameBuilder>,
    work: Vec<walk::Step<'a>>,
    pending: Vec<Pending>,
    closures: HashMap<(u32, u32, bool), BodyId>,
    defaults: HashMap<(u32, u32, bool), BodyId>,
    lexical_fns: HashMap<(ModuleId, ExprId), FnId>,
}

impl<'a> Compiler<'a> {
    // ---- plumbing ----

    fn reserve(&mut self, name: String, module: ModuleId, span: Span) -> BodyId {
        self.program.bodies.push(Body {
            failure_metadata: None,
            name,
            module,
            span,
            site: None,
            params: Vec::new(),
            captures: Vec::new(),
            registers: 0,
            scalar: Vec::new(),
            scalar_types: Vec::new(),
            scalar_results: Vec::new(),
            result_ownership: Vec::new(),
            result_scalar: None,

            unwind: Vec::new(),
            reuse_capacity: 0,
            copy_calls: Vec::new(),
            retires_argument: false,
            cells: Vec::new(),
            code: Vec::new(),
            spans: Vec::new(),
        });
        BodyId(self.program.bodies.len() as u32 - 1)
    }

    fn ast(&self, module: ModuleId) -> &'a ast::Module {
        self.units[module.0 as usize - crate::check::world::STD_MODULES].ast
    }

    fn tables(&self, module: ModuleId) -> &'a ModuleTables {
        self.checked.tables(module)
    }

    /// The ownership plan of the body being compiled.
    fn ownership(&self) -> crate::check::Ownership<'a> {
        let frame = self.frames.last().expect("a body is being compiled");
        self.checked.ownership(frame.module, frame.copy_variant)
    }

    fn frame(&mut self) -> &mut FrameBuilder {
        self.frames.last_mut().expect("a body is being compiled")
    }

    /// Where a capture lives in the current body: a spawned body's linear
    /// captures live in the slots they moved into.
    fn capture_root(&self, index: u32) -> Root {
        let frame = self.frames.last().expect("frame");
        match frame
            .entry_captures
            .iter()
            .find(|(capture, _)| *capture == index)
        {
            Some((_, slot)) => Root::Local(*slot),
            None => Root::Capture(index),
        }
    }

    fn module(&self) -> ModuleId {
        self.frames.last().expect("a body").module
    }

    fn ownership_class(&self, module: ModuleId, ty: &Ty, bounds: &[TraitSet]) -> OwnershipClass {
        if is_scalar_ty(ty) {
            OwnershipClass::None
        } else if self.checked.world.is_linear(module, ty, bounds) {
            OwnershipClass::Linear
        } else {
            OwnershipClass::Counted
        }
    }

    fn emit(&mut self, op: Op, span: Span) -> usize {
        let resume = self.scope_plan(span);
        let plan = if let Op::Cleanup(_, cleanup) = op {
            let mut entries = self.program.cleanups[cleanup as usize].entries.clone();
            for entry in &self.program.cleanups[resume as usize].entries {
                if !entries.iter().any(|owned| owned.slot == entry.slot) {
                    entries.push(entry.clone());
                }
            }
            self.intern_plan(CleanupPlan {
                retiring: None,
                vacancies: Vec::new(),
                entries,
                kind: PlanKind::PendingCall { resume },
            })
        } else {
            resume
        };
        self.emit_planned(op, span, plan)
    }

    fn emit_planned(&mut self, op: Op, span: Span, plan: u32) -> usize {
        let assigned = op.assigned_reg();
        let hinted_scalar = assigned
            .and_then(|reg| self.take_scalar_hint(reg))
            .flatten();
        let scalar_result = match op {
            Op::Int(..)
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
            | Op::IterLen(..)
            | Op::IterAdvance(..)
            | Op::IncrementInt(..) => Some(ScalarType::Int),
            Op::Number(_, index) => ScalarType::of(self.program.numbers[index as usize].kind()),
            Op::Numeric(.., numeric) | Op::NumericUnary(.., numeric) => {
                ScalarType::of(numeric.kind)
            }
            Op::Float(..)
            | Op::AddFloat(..)
            | Op::SubFloat(..)
            | Op::MulFloat(..)
            | Op::DivFloat(..)
            | Op::RemFloat(..)
            | Op::NegFloat(..) => Some(ScalarType::Float),
            Op::Bool(..)
            | Op::Not(..)
            | Op::Eq(..)
            | Op::Ne(..)
            | Op::Lt(..)
            | Op::Le(..)
            | Op::Gt(..)
            | Op::Ge(..)
            | Op::IsVariant(..) => Some(ScalarType::Bool),
            Op::Unit(..) => Some(ScalarType::Unit),
            Op::Str(..)
            | Op::FnRef(..)
            | Op::BuiltinRef(..)
            | Op::StructCtorRef(..)
            | Op::VariantRef(..)
            | Op::List(..)
            | Op::Tuple(..)
            | Op::Set(..)
            | Op::Deque(..)
            | Op::MapLit(..)
            | Op::Closure(..)
            | Op::Concat(..)
            | Op::Format(..)
            | Op::Some(
                _,
                Operand {
                    mode: OperandMode::Copy | OperandMode::Move,
                    ..
                },
            )
            | Op::None(..)
            | Op::Spawn(..)
            | Op::Call(_, Callee::Struct(_) | Callee::Variant(_, _), _, _, _) => None,
            Op::Assign(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    ..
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
                    ..
                },
            ) => self
                .frames
                .last()
                .and_then(|frame| frame.current_scalar_types.get(src as usize))
                .copied()
                .flatten(),
            _ => hinted_scalar,
        };
        match op {
            Op::Int(dst, _)
            | Op::AddInt(dst, _, _)
            | Op::SubInt(dst, _, _)
            | Op::MulInt(dst, _, _)
            | Op::DivInt(dst, _, _)
            | Op::RemInt(dst, _, _)
            | Op::AddIntImm(dst, _, _)
            | Op::SubIntImm(dst, _, _)
            | Op::MulIntImm(dst, _, _)
            | Op::DivIntImm(dst, _, _)
            | Op::RemIntImm(dst, _, _)
            | Op::NegInt(dst, _) => self.note_scalar_type(dst, Some(ScalarType::Int)),
            Op::Number(dst, index) => {
                let scalar = ScalarType::of(self.program.numbers[index as usize].kind());
                self.note_scalar_type(dst, scalar)
            }
            Op::Numeric(dst, _, _, numeric) | Op::NumericUnary(dst, _, numeric) => {
                self.note_scalar_type(dst, ScalarType::of(numeric.kind))
            }
            Op::Float(dst, _)
            | Op::AddFloat(dst, _, _)
            | Op::SubFloat(dst, _, _)
            | Op::MulFloat(dst, _, _)
            | Op::DivFloat(dst, _, _)
            | Op::RemFloat(dst, _, _)
            | Op::NegFloat(dst, _) => self.note_scalar_type(dst, Some(ScalarType::Float)),
            Op::Bool(dst, _)
            | Op::Not(dst, _)
            | Op::Eq(dst, _, _)
            | Op::Ne(dst, _, _)
            | Op::Lt(dst, _, _)
            | Op::Le(dst, _, _)
            | Op::Gt(dst, _, _)
            | Op::Ge(dst, _, _)
            | Op::IsVariant(dst, _, _, _) => self.note_scalar_type(dst, Some(ScalarType::Bool)),
            Op::Unit(dst) => self.note_scalar_type(dst, Some(ScalarType::Unit)),
            Op::IterLen(dst, _) | Op::IterAdvance(dst, _) => {
                self.note_scalar_type(dst, Some(ScalarType::Int))
            }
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
            ) => {
                let scalar = self.is_scalar(src);
                self.note_scalar(dst, scalar);
                self.copy_scalar_type(dst, src);
                self.copy_ownership(dst, src);
            }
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
            ) => {
                let scalar = self.is_scalar(src);
                self.note_scalar(dst, scalar);
                self.copy_scalar_type(dst, src);
                self.copy_ownership(dst, src);
            }
            Op::Load(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Capture(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
                },
            ) => {
                let ownership = self.frame().captures[src as usize].ownership;
                self.note_scalar_type(dst, hinted_scalar);
                self.note_ownership(dst, ownership);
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
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => {
                let scalar = self.is_scalar(src);
                self.note_scalar(dst, scalar);
                self.copy_scalar_type(dst, src);
            }
            Op::IncrementInt(reg, _) => {
                self.note_scalar_type(reg, Some(ScalarType::Int));
            }
            Op::Str(dst, _)
            | Op::FnRef(dst, _)
            | Op::BuiltinRef(dst, _)
            | Op::StructCtorRef(dst, _)
            | Op::VariantRef(dst, _, _)
            | Op::List(dst, _, _)
            | Op::Tuple(dst, _, _)
            | Op::Set(dst)
            | Op::Deque(dst)
            | Op::MapLit(dst, _, _, _)
            | Op::Closure(dst, _, _)
            | Op::Concat(dst, _, _)
            | Op::Format(dst, _, _)
            | Op::Some(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(_),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            )
            | Op::None(dst)
            | Op::Spawn(dst, _)
            | Op::Call(dst, Callee::Struct(_) | Callee::Variant(_, _), _, _, _) => {
                self.note_scalar_type(dst, None);
            }
            other => {
                if let Some(dst) = other.assigned_reg() {
                    self.note_scalar_type(dst, hinted_scalar);
                }
            }
        }
        let ownership =
            if scalar_result.is_some() || assigned.is_none() || matches!(op, Op::Store(..)) {
                OwnershipClass::None
            } else {
                let known = assigned
                    .and_then(|reg| self.frame().ownership.get(reg as usize).copied().flatten());
                match (op, known) {
                    (
                        Op::Assign(
                            _,
                            Operand {
                                place: Place { path: 0, .. },
                                ..
                            },
                        )
                        | Op::Load(
                            _,
                            Operand {
                                place: Place { path: 0, .. },
                                ..
                            },
                        ),
                        Some(class),
                    ) => class,
                    (Op::Closure(_, target, _), _)
                        if self.program.bodies[target.0 as usize]
                            .captures
                            .iter()
                            .any(|capture| capture.ownership == OwnershipClass::Linear) =>
                    {
                        OwnershipClass::Linear
                    }
                    (
                        Op::Str(..)
                        | Op::FnRef(..)
                        | Op::BuiltinRef(..)
                        | Op::StructCtorRef(..)
                        | Op::Closure(..)
                        | Op::Concat(..)
                        | Op::Format(..)
                        | Op::Number(..)
                        | Op::Numeric(..)
                        | Op::NumericUnary(..),
                        _,
                    ) => OwnershipClass::Counted,
                    (_, Some(OwnershipClass::Linear)) => OwnershipClass::Linear,
                    (_, Some(_)) => OwnershipClass::Counted,
                    (op, None) => {
                        panic!("{op:?} writes a register with no declared class at {span:?}")
                    }
                }
            };
        if let Some(dst) = assigned {
            if let Op::Store(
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
                    ..
                },
            ) = op
            {
                self.copy_ownership(dst, src);
            } else {
                self.note_ownership(dst, ownership);
            }
        }
        let frame = self.frame();
        frame.code.push(op);
        frame.failure_metadata.instructions.push(Vec::new());
        frame.spans.push(span);
        frame.unwind.push(plan);
        frame.scalar_results.push(scalar_result);
        frame.result_ownership.push(ownership);
        if ownership == OwnershipClass::Linear
            && let Some(reg) = assigned
            && frame.result_contexts.contains_key(&reg)
        {
            frame.acquisitions.push(super::memory::Acquisition {
                pc: frame.code.len() - 1,
                reg,
                binding: false,
            });
        }
        frame.code.len() - 1
    }

    fn failure_site(&mut self, kind: FailureSiteKind, span: Span) -> FailureSiteId {
        let module = self.module();
        self.frame().failure_metadata.source(kind, module, span)
    }

    fn failure_probe(&mut self, pc: usize, site: FailureSiteId, phase: FailureProbePhase) {
        self.frame().failure_metadata.instructions[pc].push(FailureProbe { site, phase });
    }

    fn here(&mut self) -> u32 {
        self.frame().code.len() as u32
    }

    fn patch(&mut self, at: usize, target: u32) {
        let frame = self.frame();
        match &mut frame.code[at] {
            Op::Jump(t)
            | Op::JumpIfFalse(_, t)
            | Op::JumpIfTrue(_, t)
            | Op::JumpIfIntGe(_, _, t)
            | Op::IncrementInt(_, t) => *t = target,
            other => unreachable!("not a jump: {other:?}"),
        }
    }

    fn mark(&mut self) -> u32 {
        self.frame().next_temp
    }

    fn release(&mut self, mark: u32) {
        self.frame().next_temp = mark;
    }

    fn temp(&mut self) -> Reg {
        self.temps(1)
    }

    /// A run of `count` consecutive registers, for a call's argument window.
    fn temps(&mut self, count: u32) -> Reg {
        let frame = self.frame();
        let start = frame.next_temp;
        frame.next_temp += count;
        frame.max_reg = frame.max_reg.max(frame.next_temp);
        frame.scalar.resize(frame.max_reg as usize, None);
        frame
            .scalar_types
            .resize(frame.max_reg as usize, ScalarState::Unknown);
        frame
            .current_scalar_types
            .resize(frame.max_reg as usize, None);
        frame.ownership.resize(frame.max_reg as usize, None);
        frame.ownership[start as usize..frame.next_temp as usize].fill(None);
        start
    }

    fn note_scalar(&mut self, reg: Reg, scalar: bool) {
        let frame = self.frame();
        frame
            .scalar
            .resize(frame.max_reg.max(reg + 1) as usize, None);
        let known = &mut frame.scalar[reg as usize];
        *known = Some(known.unwrap_or(true) && scalar);
    }

    fn is_scalar(&self, reg: Reg) -> bool {
        self.frames
            .last()
            .and_then(|frame| frame.scalar.get(reg as usize))
            .copied()
            .flatten()
            .unwrap_or(false)
    }

    fn note_scalar_type(&mut self, reg: Reg, ty: Option<ScalarType>) {
        self.note_scalar(reg, ty.is_some());
        let frame = self.frame();
        frame
            .scalar_types
            .resize(frame.max_reg.max(reg + 1) as usize, ScalarState::Unknown);
        let state = &mut frame.scalar_types[reg as usize];
        *state = match (*state, ty) {
            (ScalarState::Unknown, Some(ty)) => ScalarState::Exact(ty),
            (ScalarState::Exact(existing), Some(ty)) if existing == ty => *state,
            (ScalarState::Mixed, _) | (_, None) | (ScalarState::Exact(_), Some(_)) => {
                ScalarState::Mixed
            }
        };
        frame
            .current_scalar_types
            .resize(frame.max_reg.max(reg + 1) as usize, None);
        frame.current_scalar_types[reg as usize] = ty;
    }

    fn copy_scalar_type(&mut self, dst: Reg, src: Reg) {
        let ty = self
            .frames
            .last()
            .and_then(|frame| frame.current_scalar_types.get(src as usize))
            .copied()
            .flatten();
        self.note_scalar_type(dst, ty);
    }

    fn set_scalar_hint(&mut self, reg: Reg, ty: Option<ScalarType>) {
        let frame = self.frame();
        frame
            .scalar_hints
            .resize(frame.max_reg.max(reg + 1) as usize, None);
        frame.scalar_hints[reg as usize] = Some(ty);
    }

    fn take_scalar_hint(&mut self, reg: Reg) -> Option<Option<ScalarType>> {
        self.frame()
            .scalar_hints
            .get_mut(reg as usize)
            .and_then(Option::take)
    }

    fn clear_scalar_hint(&mut self, reg: Reg) {
        if let Some(hint) = self.frame().scalar_hints.get_mut(reg as usize) {
            *hint = None;
        }
    }

    fn note_ownership(&mut self, reg: Reg, ownership: OwnershipClass) {
        let frame = self.frame();
        frame
            .ownership
            .resize(frame.max_reg.max(reg + 1) as usize, None);
        frame.ownership[reg as usize] = Some(ownership);
    }

    fn copy_ownership(&mut self, dst: Reg, src: Reg) {
        let ownership = self
            .frames
            .last()
            .and_then(|frame| frame.ownership.get(src as usize))
            .copied()
            .flatten()
            .unwrap_or_else(|| panic!("register {src} is copied before it declares a class"));
        self.note_ownership(dst, ownership);
    }

    // ---- bodies ----

    fn compile_pending(&mut self, job: Pending) {
        match job {
            Pending::Fn { id, fn_id, copy } => {
                let info = self.checked.world.fn_info(fn_id);
                let (module, body, span) = (info.module, info.body, info.span);
                let params = info.params.len() as u32;
                let result_scalar = scalar_type(&info.ret);
                let copy_variant = copy.then_some(fn_id);
                let bounds = match copy_variant {
                    Some(function) => self
                        .checked
                        .copy_bounds(function)
                        .expect("a Copy body has its bounds"),
                    None => &info.bounds,
                };
                self.compile_body(
                    id,
                    BodyPlan {
                        module,
                        body,
                        info_key: body,
                        bounds_key: body,
                        params: info
                            .params
                            .iter()
                            .map(|param| ParamDecl {
                                mode: if param.inout {
                                    ParamMode::Inout
                                } else if param.read {
                                    ParamMode::Read
                                } else {
                                    ParamMode::ByValue
                                },
                                ownership: self.ownership_class(module, &param.ty, bounds),
                            })
                            .chain(info.witnesses.iter().map(|_| ParamDecl {
                                mode: ParamMode::ByValue,
                                ownership: OwnershipClass::Counted,
                            }))
                            .collect(),
                        dictionaries: Some(params),
                        lexical_fn: Some(fn_id),
                        copy_variant,
                        result_scalar,
                        span,
                        closure: None,
                        patterns: info.params.iter().map(|param| param.pattern).collect(),
                    },
                );
            }
            Pending::Body {
                id,
                module,
                body,
                bounds_key,
                params,
                lexical_fn,
                copy_variant,
            } => {
                let span = self.ast(module).expr(body).span;
                let result_scalar = self
                    .tables(module)
                    .expr_tys
                    .get(&body)
                    .and_then(scalar_type);
                self.compile_body(
                    id,
                    BodyPlan {
                        module,
                        body,
                        info_key: body,
                        bounds_key,
                        params: self
                            .tables(module)
                            .bodies
                            .get(&body)
                            .into_iter()
                            .flat_map(|info| {
                                info.slot_tys
                                    .iter()
                                    .take(params as usize)
                                    .map(|ty| ParamDecl {
                                        mode: ParamMode::ByValue,
                                        ownership: self.ownership_class(
                                            module,
                                            ty,
                                            self.copy_bounds(copy_variant)
                                                .unwrap_or(&info.param_bounds),
                                        ),
                                    })
                            })
                            .collect(),
                        dictionaries: None,
                        lexical_fn,
                        copy_variant,
                        result_scalar,
                        span,
                        closure: None,
                        patterns: Vec::new(),
                    },
                );
            }
            Pending::Closure {
                id,
                module,
                expr,
                body,
                params,
                lexical_fn,
                copy_variant,
            } => {
                let span = self.ast(module).expr(expr).span;
                let result_scalar = self
                    .tables(module)
                    .expr_tys
                    .get(&body)
                    .and_then(scalar_type);
                self.compile_body(
                    id,
                    BodyPlan {
                        module,
                        body,
                        info_key: expr,
                        bounds_key: expr,
                        params: self.tables(module).bodies[&expr]
                            .slot_tys
                            .iter()
                            .take(params as usize)
                            .map(|ty| ParamDecl {
                                mode: ParamMode::ByValue,
                                ownership: self.ownership_class(
                                    module,
                                    ty,
                                    self.copy_bounds(copy_variant)
                                        .unwrap_or(&self.tables(module).bodies[&expr].param_bounds),
                                ),
                            })
                            .collect(),
                        dictionaries: None,
                        lexical_fn,
                        copy_variant,
                        result_scalar,
                        span,
                        closure: Some(expr),
                        patterns: match &self.ast(module).expr(expr).kind {
                            ast::ExprKind::Closure { params, .. } => {
                                params.iter().map(|param| param.pattern).collect()
                            }
                            _ => Vec::new(),
                        },
                    },
                );
            }
        }
    }

    fn compile_body(&mut self, id: BodyId, plan: BodyPlan) {
        let BodyPlan {
            module,
            body,
            info_key,
            bounds_key,
            params,
            dictionaries,
            lexical_fn,
            copy_variant,
            result_scalar,
            span,
            closure,
            patterns,
        } = plan;
        let info = self.tables(module).bodies.get(&info_key);
        let param_bounds =
            match copy_variant.and_then(|function| self.checked.copy_bounds(function)) {
                Some(bounds) => bounds.to_vec(),
                None => self.tables(module).bodies[&bounds_key].param_bounds.clone(),
            };
        let slots = info.map(|b| b.slots).unwrap_or(0);
        let mut cells: Vec<u32> = info
            .map(|b| b.cells.iter().copied().collect())
            .unwrap_or_default();
        cells.sort_unstable();

        let slot_ownership = info
            .map(|info| {
                info.slot_tys
                    .iter()
                    .map(|ty| self.ownership_class(module, ty, &param_bounds))
                    .collect()
            })
            .unwrap_or_default();
        self.frames.push(FrameBuilder {
            failure_metadata: FailureMetadata::default(),
            captures: self.program.bodies[id.0 as usize].captures.clone(),
            entry_captures: info
                .map(|info| info.entry_captures.clone())
                .unwrap_or_default(),
            slot_ownership,
            module,
            code: Vec::new(),
            spans: Vec::new(),
            next_temp: slots,
            max_reg: slots,
            scalar: info
                .map(|body| body.slot_tys.iter().map(is_scalar_ty).map(Some).collect())
                .unwrap_or_default(),
            scalar_types: info
                .map(|body| {
                    body.slot_tys
                        .iter()
                        .map(|ty| match scalar_type(ty) {
                            Some(ty) => ScalarState::Exact(ty),
                            None => ScalarState::Mixed,
                        })
                        .collect()
                })
                .unwrap_or_default(),
            current_scalar_types: info
                .map(|body| body.slot_tys.iter().map(scalar_type).collect())
                .unwrap_or_default(),
            scalar_hints: Vec::new(),
            scalar_results: Vec::new(),
            result_ownership: Vec::new(),
            ownership: info
                .map(|body| {
                    body.slot_tys
                        .iter()
                        .map(|ty| Some(self.ownership_class(module, ty, &param_bounds)))
                        .collect()
                })
                .unwrap_or_default(),

            unwind: Vec::new(),
            span_plans: HashMap::new(),
            acquisitions: Vec::new(),
            result_contexts: HashMap::new(),
            pattern_alternatives: HashMap::new(),
            loops: Vec::new(),
            scopes: Vec::new(),
            param_bounds,
            dictionaries,
            lexical_fn,
            copy_variant,
            copy_calls: Vec::new(),
        });

        for (index, pattern) in patterns.into_iter().enumerate() {
            // A `read` parameter is one plain name already in its register.
            if params
                .get(index)
                .is_some_and(|param| param.mode == ParamMode::Read)
            {
                continue;
            }
            self.bind(pattern, index as Reg, span);
        }
        let mut moved_in = Vec::new();
        for (capture, slot) in self.frame().entry_captures.clone() {
            let plan = self.intern_plan(CleanupPlan {
                retiring: None,
                vacancies: Vec::new(),
                entries: moved_in.iter().rev().cloned().collect(),
                kind: PlanKind::Scope,
            });
            self.emit_planned(
                Op::Load(
                    slot,
                    Operand {
                        place: Place {
                            root: Root::Capture(capture),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                span,
                plan,
            );
            moved_in.push(CleanupDrop {
                slot,
                moved: Vec::new(),
            });
        }

        let result = self.temp();
        self.walk_expr(body, result);
        if !matches!(self.ast(module).expr(body).kind, ExprKind::Block(_)) {
            self.abandon(self.ast(module).expr(body).span);
        }
        self.emit(Op::Return(result), span);

        let frame = self.frames.pop().expect("frame");
        let closure_site = closure.map(|expr| self.ast(module).closure_id(expr));
        let target = &mut self.program.bodies[id.0 as usize];
        target.failure_metadata = Some(frame.failure_metadata);
        target.params = params;
        target.registers = frame.max_reg.max(slots);
        target.scalar = frame
            .scalar
            .into_iter()
            .map(|scalar| scalar.unwrap_or(false))
            .collect();
        target.scalar.resize(target.registers as usize, false);
        target.scalar_types = frame
            .scalar_types
            .into_iter()
            .map(|state| match state {
                ScalarState::Exact(ty) => Some(ty),
                ScalarState::Unknown | ScalarState::Mixed => None,
            })
            .collect();
        target.scalar_types.resize(target.registers as usize, None);
        target.scalar_results = frame.scalar_results;
        target.result_scalar = result_scalar;
        target.result_ownership = frame.result_ownership;
        target.unwind = frame.unwind;
        target.reuse_capacity = frame.code.len() as u32;
        target.cells = cells;
        target.code = frame.code;
        target.spans = frame.spans;
        target.copy_calls = frame.copy_calls;
        target.retires_argument = closure.is_none()
            && lexical_fn.is_some_and(|function| {
                self.checked.world.fn_info(function).body == body
                    && self.checked.world.is_own_close(function)
            });
        if let Some(site) = closure_site {
            target.site = Some((module, site));
            if copy_variant.is_some() {
                self.program
                    .copy_closure_bodies
                    .insert((module.0, site), id);
            } else {
                self.program.closure_bodies.insert((module.0, site), id);
            }
        }
        super::memory::annotate_disposition(
            &mut self.program,
            id,
            &frame.acquisitions,
            &mut self.plans,
        );
    }

    /// The body for a closure expression, compiled once and shared: under the
    /// Copy plan of the function named, when one is.
    fn closure_body(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        copy_variant: Option<FnId>,
    ) -> BodyId {
        let key = (module.0, expr.0, copy_variant.is_some());
        if let Some(id) = self.closures.get(&key) {
            return *id;
        }
        let general = copy_variant.map(|_| self.closure_body(module, expr, None));
        let ExprKind::Closure { params, body, .. } = &self.ast(module).expr(expr).kind else {
            unreachable!("closure body of a non-closure")
        };
        let (params, body) = (params.len() as u32, *body);
        let span = self.ast(module).expr(expr).span;
        let id = self.reserve("fn(..)".to_string(), module, span);
        self.closures.insert(key, id);
        if let Some(general) = general {
            self.program.copy_of.insert(id, general);
        }
        let lexical_fn = self.frame().lexical_fn;
        self.pending.push(Pending::Closure {
            id,
            module,
            expr,
            body,
            params,
            lexical_fn,
            copy_variant,
        });
        id
    }

    /// A default argument runs in its callee's module, in its own frame, under
    /// the callee's Copy plan when the call enters it.
    fn default_body(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        bounds_key: ExprId,
        copy_variant: Option<FnId>,
    ) -> BodyId {
        let key = (module.0, expr.0, copy_variant.is_some());
        if let Some(id) = self.defaults.get(&key) {
            return *id;
        }
        let general = copy_variant.map(|_| self.default_body(module, expr, bounds_key, None));
        let span = self.ast(module).expr(expr).span;
        let id = self.reserve("default".to_string(), module, span);
        self.defaults.insert(key, id);
        if let Some(general) = general {
            self.program.copy_of.insert(id, general);
        }
        let lexical_fn = self.lexical_fns.get(&(module, bounds_key)).copied();
        if let Some(function) = lexical_fn {
            self.program.default_fns.insert(id, function);
        }
        self.pending.push(Pending::Body {
            id,
            module,
            body: expr,
            bounds_key,
            params: 0,
            lexical_fn,
            copy_variant,
        });
        id
    }

    fn copy_bounds(&self, copy_variant: Option<FnId>) -> Option<&'a [TraitSet]> {
        copy_variant.and_then(|function| self.checked.copy_bounds(function))
    }

    // ---- expressions ----

    fn move_into(&mut self, dst: Reg, src: Reg, span: Span) {
        if dst != src {
            self.emit(
                Op::Assign(
                    dst,
                    Operand {
                        place: Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                span,
            );
        }
    }

    fn source_mode(&self, expr: ExprId) -> OperandMode {
        if self.ownership().linear_expr(expr) {
            OperandMode::Move
        } else {
            OperandMode::Copy
        }
    }

    fn resolved_name(&mut self, expr: ExprId, dst: Reg, span: Span) {
        let module = self.module();
        let Some(res) = self.tables(module).name_res.get(&expr).copied() else {
            unreachable!("an unresolved name never survives checking")
        };
        let mode = self.source_mode(expr);
        let op = match res {
            NameRes::Local(slot) => Op::Load(
                dst,
                Operand {
                    place: Place {
                        root: Root::Local(slot),
                        path: 0,
                    },
                    mode,
                },
            ),
            NameRes::Capture(index) => Op::Load(
                dst,
                Operand {
                    place: Place {
                        root: self.capture_root(index),
                        path: 0,
                    },
                    mode,
                },
            ),
            NameRes::Const(id) => Op::ConstRef(dst, id),
            NameRes::Fn(id) => Op::FnRef(dst, id),
            NameRes::Builtin(id) => Op::BuiltinRef(dst, id),
            NameRes::Variant(enm, index) => Op::VariantRef(dst, enm, index),
            NameRes::StructCtor(id) => Op::StructCtorRef(dst, id),
        };
        self.emit(op, span);
    }

    fn rewrap_optional(&mut self, expr: ExprId, dst: Reg, span: Span) {
        let module = self.module();
        let flatten = self
            .tables(module)
            .opt_flatten
            .get(&expr)
            .copied()
            .unwrap_or(false);
        if !flatten {
            self.emit(
                Op::Some(
                    dst,
                    Operand {
                        place: Place {
                            root: Root::Local(dst),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                span,
            );
        }
    }

    fn dispose_residue(&mut self, slot: Reg, moved: Vec<Vec<u32>>, span: Span) {
        let plan = self.intern_plan(CleanupPlan {
            retiring: None,
            vacancies: Vec::new(),
            entries: vec![CleanupDrop { slot, moved }],
            kind: PlanKind::Scope,
        });
        let mark = self.mark();
        let result = self.temp();
        self.emit(Op::Cleanup(result, plan), span);
        self.release(mark);
    }

    /// Arithmetic opcodes are picked by static type: the checker recorded which
    /// expressions are `Float`, so nothing is re-derived here.
    fn is_float(&self, expr: ExprId) -> bool {
        let module = self.module();
        self.tables(module).float_exprs.contains(&expr)
    }

    fn expr_ty(&self, expr: ExprId) -> Option<&'a Ty> {
        let module = self.module();
        self.tables(module).expr_tys.get(&expr)
    }

    fn pat_ty(&self, pat: PatId) -> Option<&'a Ty> {
        let module = self.module();
        self.tables(module).pat_tys.get(&pat)
    }

    /// The domain a numeric operator on this operand computes in, when it is
    /// not the dedicated `Int` and `Float` arithmetic.
    fn numeric_kind(&self, operand: ExprId, op: NumOp) -> Option<NumKind> {
        match self.expr_ty(operand)? {
            Ty::Fixed(kind) => Some(NumKind::Int(*kind)),
            Ty::Raw(kind) => Some(NumKind::Raw(*kind)),
            Ty::Int
                if !matches!(
                    op,
                    NumOp::Add | NumOp::Sub | NumOp::Mul | NumOp::Div | NumOp::Rem | NumOp::Neg
                ) =>
            {
                Some(NumKind::Int(IntKind::I64))
            }
            _ => None,
        }
    }

    /// An integer constant in the domain the checker gave it.
    fn emit_int(&mut self, dst: Reg, value: Exact, ty: Option<&Ty>, span: Span) {
        let kind = ty.and_then(Ty::int_kind).unwrap_or(IntKind::I64);
        let value =
            FixedInt::from_exact(kind, value).expect("the checker admits only literals that fit");
        if kind == IntKind::I64 {
            self.emit(Op::Int(dst, value.as_i64()), span);
        } else {
            let index = self.program.intern_number(Number::Fixed(value));
            self.emit(Op::Number(dst, index), span);
        }
    }

    fn emit_float(&mut self, dst: Reg, value: ast::FloatLit, ty: Option<&Ty>, span: Span) {
        let raw = match ty {
            Some(Ty::Raw(FloatKind::F32)) => RawFloat::from_f32(
                value
                    .single
                    .expect("the checker admits only binary32 literals that fit"),
            ),
            Some(Ty::Raw(FloatKind::F64)) => RawFloat::from_f64(value.double),
            _ => {
                self.emit(Op::Float(dst, value.double), span);
                return;
            }
        };
        let index = self.program.intern_number(Number::Raw(raw));
        self.emit(Op::Number(dst, index), span);
    }

    /// Closes the resources a path leaves behind, newest first. The checker
    /// worked out exactly which ones are live here ([crate::check::linear]).
    fn abandon(&mut self, at: Span) {
        let open = self.frame().scopes.len() as u32;
        self.leave_scopes(at, open);
    }

    /// Abandons what an exit at `at` leaves while leaving the scopes above
    /// `depth`: each closes after what was acquired inside it and before
    /// what it found live.
    fn leave_scopes(&mut self, at: Span, depth: u32) {
        let open = self.frame().scopes.len();
        let Some(drops) = self.ownership().drops(at) else {
            for _ in depth as usize..open {
                self.emit(Op::ScopeExit, at);
            }
            return;
        };
        // A body with a Copy counterpart keeps the same instructions in both for the coverage fold.
        let counterpart = self
            .frame()
            .lexical_fn
            .is_some_and(|function| self.checked.copy_bounds(function).is_some());
        let mut entries: Vec<CleanupDrop> = drops
            .iter()
            .map(|drop| CleanupDrop {
                slot: drop.slot,
                moved: drop.moved.clone(),
            })
            .collect();
        for scope in (depth as usize..open).rev() {
            let found = self.frame().scopes[scope].clone();
            let (inner, outer): (Vec<_>, Vec<_>) = entries
                .into_iter()
                .partition(|drop| !found.contains(&drop.slot));
            if !inner.is_empty() || counterpart {
                self.emit_cleanup(inner, at);
            }
            self.emit(Op::ScopeExit, at);
            entries = outer;
        }
        self.emit_cleanup(entries, at);
    }

    fn emit_cleanup(&mut self, entries: Vec<CleanupDrop>, at: Span) {
        let cleanup = self.intern_plan(CleanupPlan {
            retiring: None,
            vacancies: Vec::new(),
            entries,
            kind: PlanKind::Scope,
        });
        let mark = self.mark();
        let arg = self.temp();
        self.emit(Op::Cleanup(arg, cleanup), at);
        self.release(mark);
    }

    fn complete_expr(&mut self, expr: ExprId, value: Reg, at: Span, discard: bool) {
        self.complete_expr_with_owners(expr, value, at, discard, Vec::new());
    }

    fn complete_expr_with_owners(
        &mut self,
        expr: ExprId,
        value: Reg,
        at: Span,
        discard: bool,
        mut entries: Vec<CleanupDrop>,
    ) {
        let ownership = self.ownership();
        let result = ownership.linear_temp(expr);
        entries.extend(
            ownership
                .drops(at)
                .into_iter()
                .flatten()
                .filter(|drop| (Some(drop.slot) == result) == discard)
                .map(|drop| CleanupDrop {
                    slot: drop.slot,
                    moved: drop.moved.clone(),
                }),
        );
        if entries.is_empty() {
            return;
        }
        let cleanup = self.intern_plan(CleanupPlan {
            retiring: None,
            vacancies: Vec::new(),
            entries,
            kind: PlanKind::Scope,
        });
        let mark = self.mark();
        let arg = self.temp();
        if !discard && ownership.linear_expr(expr) {
            let continuation = self.scope_plan(at);
            let mut remaining = self.program.cleanups[continuation as usize].entries.clone();
            if !remaining.iter().any(|drop| drop.slot == value) {
                remaining.insert(
                    0,
                    CleanupDrop {
                        slot: value,
                        moved: Vec::new(),
                    },
                );
            }
            let resume = self.intern_plan(CleanupPlan {
                retiring: None,
                vacancies: Vec::new(),
                entries: remaining.clone(),
                kind: PlanKind::Scope,
            });
            let mut active = self.program.cleanups[cleanup as usize].entries.clone();
            if !active.iter().any(|drop| drop.slot == value) {
                active.insert(
                    0,
                    CleanupDrop {
                        slot: value,
                        moved: Vec::new(),
                    },
                );
            }
            for drop in remaining {
                if !active.iter().any(|owned| owned.slot == drop.slot) {
                    active.push(drop);
                }
            }
            let pending = self.intern_plan(CleanupPlan {
                retiring: None,
                vacancies: Vec::new(),
                entries: active,
                kind: PlanKind::PendingCall { resume },
            });
            self.emit_planned(Op::Cleanup(arg, cleanup), at, pending);
        } else {
            self.emit(Op::Cleanup(arg, cleanup), at);
        }
        self.release(mark);
    }

    fn emit_inout_commit(&mut self, commit: InoutCommit, span: Span) {
        self.emit(
            Op::WritePath(
                Place {
                    root: commit.root,
                    path: commit.path,
                },
                Operand {
                    place: Place {
                        root: Root::Local(commit.binder),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            span,
        );
    }

    fn commit_active_inout(&mut self, span: Span) {
        let commits: Vec<InoutCommit> = self
            .frame()
            .loops
            .iter()
            .rev()
            .filter_map(|loop_| loop_.inout)
            .collect();
        for commit in commits {
            self.emit_inout_commit(commit, span);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn enum_arities_match_all_checked_declarations_before_and_after_optimization() {
        let source = include_str!(
            "../../tests/fixtures/embedded/programs/check/bare_variants_are_local_values_and_constructors-01.wzi"
        );
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors());
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let mut program = super::lower(&checked, &units).unwrap();
        let expected: Vec<Vec<u32>> = checked
            .world
            .enums
            .iter()
            .map(|info| {
                info.variants
                    .iter()
                    .map(|(_, payload)| u32::try_from(payload.len()).unwrap())
                    .collect()
            })
            .collect();
        assert_eq!(program.enum_variant_arities, expected);
        for (name, arities) in [
            ("Option", vec![1, 0]),
            ("Desc", vec![1]),
            ("Color", vec![0, 1]),
        ] {
            let id = checked
                .world
                .enums
                .iter()
                .position(|info| info.name == name)
                .unwrap();
            assert_eq!(program.enum_variant_arities[id], arities);
        }
        assert_eq!(
            super::validate_enum_variant_arities(&checked, &program),
            Ok(())
        );
        crate::vm::memory::optimize(&mut program);
        assert_eq!(program.enum_variant_arities, expected);
        assert_eq!(
            super::validate_enum_variant_arities(&checked, &program),
            Ok(())
        );
        let index = checked
            .world
            .enums
            .iter()
            .position(|info| info.name == "Option")
            .unwrap();
        program.enum_variant_arities[index][0] = 0;
        assert!(super::validate_enum_variant_arities(&checked, &program).is_err());
        program.enum_variant_arities = expected;
        program.enum_variant_arities.pop();
        assert!(super::validate_enum_variant_arities(&checked, &program).is_err());
    }

    #[test]
    fn finite_scalar_fixture_validates_before_and_after_optimization() {
        let source = include_str!("../../tests/fixtures/g023/native-translation.wzi");
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors());
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let mut program = super::lower(&checked, &units).unwrap();
        assert_eq!(crate::vm::verify::verify(&program), Ok(()));
        for body in program
            .bodies
            .iter()
            .filter(|body| body.name == "unit_value")
        {
            assert!(matches!(body.code.as_slice(), [Op::Unit(0), Op::Return(0)]));
            assert_eq!(body.scalar_results[0], Some(ScalarType::Unit));
        }
        crate::vm::memory::optimize(&mut program);
        assert_eq!(crate::vm::verify::verify(&program), Ok(()));
    }
    use super::*;
    use crate::project;

    #[test]
    fn optional_resource_moves_validate_before_and_after_strengthening() {
        let source = r#"
resource Token { n: Int }
fn close(t: Token) uses io { match t { Token(n: n) => print("closed {n}") } }
fn main() uses io {
 let first = Some(Token(n: 1)) ?? Token(n: 9)
 let absent: Option<Token> = None
 let second = absent ?? Token(n: 2)
 let present = Some(Token(n: 3))
 let _ = present?.close()
 let missing: Option<Token> = None
 let _ = missing?.close()
}
"#;
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors());
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let mut program = lower(&checked, &units).unwrap();
        for optimized in [false, true] {
            if optimized {
                crate::vm::memory::optimize(&mut program);
            }
            let result = crate::vm::verify::verify(&program);
            let main = program
                .bodies
                .iter()
                .find(|body| body.name == "main")
                .unwrap();
            assert!(
                result.is_ok(),
                "optimized={optimized}: {result:?}\n{:#?}\n{:#?}",
                main.code,
                program.cleanups
            );
        }
    }

    #[test]
    fn retained_corpus_moves_validate_at_both_ownership_boundaries() {
        let cases = [
            (
                "crates/wizc/tests/fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-01.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-01.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-02.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-02.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/guest_depth_calls/default-explicit-success-01.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/guest_depth_calls/default-explicit-success-01.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/guest_depth_calls/default-panic-01.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/guest_depth_calls/default-panic-01.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/guest_depth_calls/default-partial-01.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/guest_depth_calls/default-partial-01.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/guest_depth_calls/metadata-defaults-01.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/guest_depth_calls/metadata-defaults-01.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/interfaces/a_concrete_handler_is_kept_where_its_requirement_does_not_lend_it-01.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/interfaces/a_concrete_handler_is_kept_where_its_requirement_does_not_lend_it-01.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/interfaces/a_conditional_generic_conformance_needs_its_bound-01.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/interfaces/a_conditional_generic_conformance_needs_its_bound-01.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/interfaces/a_mock_conforms_beside_the_real_implementation-01.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/interfaces/a_mock_conforms_beside_the_real_implementation-01.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/interfaces/a_serializer_and_decoder_conform_explicitly-01.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/interfaces/a_serializer_and_decoder_conform_explicitly-01.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/interfaces/an_error_converts_through_the_prelude_interface-01.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/interfaces/an_error_converts_through_the_prelude_interface-01.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/interfaces/an_interface_bound_dispatches_on_every_backend-01.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/interfaces/an_interface_bound_dispatches_on_every_backend-01.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/interfaces/an_iterator_is_a_conformance_not_a_privilege-01.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/interfaces/an_iterator_is_a_conformance_not_a_privilege-01.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/termination/exit_during_a_later_operand_cleans_an_owned_temporary-01.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/termination/exit_during_a_later_operand_cleans_an_owned_temporary-01.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/traits/a_generic_needs_a_show_bound_to_interpolate-02.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/traits/a_generic_needs_a_show_bound_to_interpolate-02.wzi"
                ),
            ),
            (
                "crates/wizc/tests/fixtures/embedded/programs/vm/a_place_is_taken_only_when_nothing_else_can_run-03.wzi",
                include_str!(
                    "../../tests/fixtures/embedded/programs/vm/a_place_is_taken_only_when_nothing_else_can_run-03.wzi"
                ),
            ),
            (
                "examples/v0.2/traits.wzi",
                include_str!("../../../../examples/v0.2/traits.wzi"),
            ),
            (
                "ledger::a_failed_assertion_closes_what_it_leaves-0",
                concat!(
                    include_str!("../../tests/fixtures/embedded/programs/resources/module-01.wzi"),
                    include_str!(
                        "../../tests/fixtures/embedded/programs/resources/a_failed_assertion_closes_what_it_leaves-01.wzi"
                    ),
                ),
            ),
            (
                "ledger::temporary_cleanup_uses_the_normal_suppression_and_ordering_rules-0",
                concat!(
                    include_str!("../../tests/fixtures/embedded/programs/resources/module-01.wzi"),
                    include_str!(
                        "../../tests/fixtures/embedded/programs/resources/owned_expression_temporaries_are_cleaned-03.wzi"
                    ),
                ),
            ),
            (
                "ledger::tuple_assignment_preserves_linear_ownership-1",
                concat!(
                    include_str!("../../tests/fixtures/embedded/programs/resources/module-01.wzi"),
                    include_str!(
                        "../../tests/fixtures/embedded/programs/resources/nested_tuple_assignment_restores_moved_linear_targets-01.wzi"
                    ),
                ),
            ),
            (
                "examples/v0.3/interfaces.wzi",
                include_str!("../../../../examples/v0.3/interfaces.wzi"),
            ),
        ];
        let mut failures = Vec::new();
        for (name, source) in cases {
            let module = project::analyze_source("main", "main.wzi", source.to_owned()).unwrap();
            assert!(module.syntax_diagnostics().is_empty(), "{name}");
            let modules = project::with_prelude(vec![module]).unwrap();
            let checked = project::check_modules(&modules, 0).unwrap();
            assert!(!checked.has_errors(), "{name}");
            let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
            let mut program = lower(&checked, &units).unwrap();
            for optimized in [false, true] {
                if optimized {
                    crate::vm::memory::optimize(&mut program);
                }
                if let Err(error) = crate::vm::verify::verify(&program) {
                    let mut details = vec![format!(
                        "fixture={name} optimized={optimized} error={error:?}"
                    )];
                    if let crate::interp::ExecutionError::InvalidBytecode {
                        body: Some(body),
                        pc: Some(_),
                        ..
                    } = &error
                    {
                        let body = &program.bodies[*body as usize];
                        details.push(format!(
                            "body={} params={:?} captures={:?}",
                            body.name, body.params, body.captures
                        ));
                        for index in 0..body.code.len() {
                            details.push(format!(
                                "pc={index} op={:?} class={:?} plan={:?}",
                                body.code[index],
                                body.result_ownership[index],
                                program.cleanups[body.unwind[index] as usize]
                            ));
                        }
                    }
                    failures.push(details.join("\n"));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    }

    fn compile_source(source: &str) -> Program {
        let module = project::analyze_source("main", "main.wzi", source.to_string()).unwrap();
        assert!(module.syntax_diagnostics().is_empty());
        let modules = project::with_prelude(vec![module]).unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            checked
                .module_tables()
                .iter()
                .all(|tables| tables.diagnostics.is_empty())
        );
        let units = modules
            .iter()
            .map(|module| module.unit())
            .collect::<Vec<_>>();
        compile(&checked, &units).expect("valid program")
    }

    #[test]
    fn dictionary_calls_keep_the_formal_lexical_contract_and_hidden_witnesses() {
        let program = compile_source(include_str!(
            "../../tests/fixtures/embedded/programs/interfaces/an_interface_bound_dispatches_on_every_backend-01.wzi"
        ));
        let body = program
            .bodies
            .iter()
            .find(|body| body.name == "quadruple")
            .expect("generic body");
        let declarations: Vec<_> = body
            .code
            .iter()
            .filter_map(|op| match op {
                Op::Call(_, Callee::Dictionary(index), ..) => {
                    Some(&program.dictionary_calls[*index as usize])
                }
                _ => None,
            })
            .collect();
        assert!(!declarations.is_empty());
        assert!(
            declarations
                .iter()
                .all(|declaration| declaration.params[0].ownership == OwnershipClass::Linear)
        );
        assert!(declarations.iter().any(|declaration| {
            program
                .body(program.fns[declaration.function.0 as usize])
                .params[0]
                .ownership
                == OwnershipClass::None
        }));
        assert!(
            program
                .dictionary_calls
                .iter()
                .any(|declaration| declaration.params.len() == 2
                    && declaration.params[1]
                        == ParamDecl {
                            mode: ParamMode::ByValue,
                            ownership: OwnershipClass::Counted
                        })
        );
        for declaration in &program.dictionary_calls {
            let concrete = &program
                .body(program.fns[declaration.function.0 as usize])
                .params;
            assert_eq!(declaration.params.len(), concrete.len());
            assert!(
                declaration
                    .params
                    .iter()
                    .zip(concrete)
                    .all(|(erased, concrete)| erased.mode == concrete.mode)
            );
        }
        let nested = compile_source(include_str!(
            "../../tests/fixtures/embedded/programs/interfaces/a_serializer_and_decoder_conform_explicitly-01.wzi"
        ));
        assert!(
            nested
                .bodies
                .iter()
                .filter(|body| body.site.is_some())
                .any(|body| body
                    .code
                    .iter()
                    .any(|op| matches!(op, Op::Call(_, Callee::Dictionary(_), ..))))
        );
    }

    #[test]
    fn stable_repeated_arguments_still_borrow_after_value_lowering() {
        let program = compile_source(include_str!(
            "../../tests/fixtures/embedded/programs/concurrency/one_local_passed_twice_keeps_its_borrowed_argument_alive-01.wzi"
        ));
        let main = program
            .bodies
            .iter()
            .find(|body| body.name == "main")
            .unwrap();
        assert_eq!(
            main.code
                .iter()
                .filter(|op| matches!(
                    op,
                    Op::Load(
                        _,
                        Operand {
                            mode: OperandMode::Borrow,
                            ..
                        }
                    )
                ))
                .count(),
            2,
        );
    }

    #[test]
    fn deep_block_continuations_preserve_body_metadata_on_an_ordinary_stack() {
        std::thread::spawn(|| {
            let module = project::analyze_source(
                "main",
                "main.wzi",
                "fn value() -> Int { 0 }\nfn main() {}\n".to_string(),
            )
            .unwrap();
            let modules = project::with_prelude(vec![module]).unwrap();
            let mut checked = project::check_modules(&modules, 0).unwrap();
            assert!(
                !checked.has_errors(),
                "{:?}",
                checked
                    .module_tables
                    .iter()
                    .map(|tables| &tables.diagnostics)
                    .collect::<Vec<_>>()
            );
            let function = checked
                .world
                .fns
                .iter()
                .find(|info| info.name == "value")
                .unwrap();
            let module = function.module;
            let body = function.body;
            let index = module.0 as usize - crate::check::world::STD_MODULES;
            let baseline = {
                let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
                let program = compile_validated(&checked, &units).unwrap();
                format!(
                    "{:?}",
                    program
                        .bodies
                        .iter()
                        .find(|body| body.name == "value")
                        .unwrap()
                )
            };
            let mut ast = modules[index].ast().clone();
            let ExprKind::Block(block) = &ast.expr(body).kind else {
                panic!("function block")
            };
            let mut tail = block.tail.unwrap();
            let span = ast.expr(tail).span;
            for _ in 0..20_000 {
                let next = ExprId(ast.exprs.len() as u32);
                ast.exprs.push(ast::Expr {
                    kind: ExprKind::Block(ast::Block {
                        stmts: Vec::new(),
                        tail: Some(tail),
                    }),
                    span,
                });
                checked.module_tables[index].expr_tys.insert(next, Ty::Int);
                tail = next;
            }
            let ExprKind::Block(block) = &mut ast.exprs[body.0 as usize].kind else {
                unreachable!()
            };
            block.tail = Some(tail);
            let mut units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
            units[index] = ModuleUnit::unbound(
                modules[index].name.clone(),
                modules[index].path.clone(),
                &modules[index].source,
                &ast,
            );
            let program = compile_validated(&checked, &units).unwrap();
            let compiled = program
                .bodies
                .iter()
                .find(|body| body.name == "value")
                .unwrap();
            assert_eq!(format!("{compiled:?}"), baseline);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn call_and_index_continuations_keep_evaluation_order_on_an_ordinary_stack() {
        std::thread::spawn(|| {
            const DEPTH: usize = 1_000;
            let module = project::analyze_source(
                "main", "main.wzi",
                "fn id(value: Int) -> Int { value }\nfn value(values: List<Int>) -> Int { id(values[0]) }\nfn main() {}\n".to_string(),
            ).unwrap();
            let modules = project::with_prelude(vec![module]).unwrap();
            let mut checked = project::check_modules(&modules, 0).unwrap();
            assert!(!checked.has_errors(), "{:?}", checked.module_tables.iter().map(|tables| &tables.diagnostics).collect::<Vec<_>>());
            let function = checked.world.fns.iter().find(|info| info.name == "value").unwrap();
            let module = function.module;
            let body = function.body;
            let index = module.0 as usize - crate::check::world::STD_MODULES;
            let mut ast = modules[index].ast().clone();
            let ExprKind::Block(block) = &ast.expr(body).kind else { panic!("function block") };
            let outer = block.tail.unwrap();
            let ExprKind::Call { callee, args, .. } = ast.expr(outer).kind.clone() else { panic!("identity call") };
            let original_index = args[0].value;
            let ExprKind::Index { base, index: mut inner } = ast.expr(original_index).kind else { panic!("index expression") };
            let span = ast.expr(original_index).span;
            let call_res = checked.module_tables[index].call_res[&outer].clone();
            for _ in 0..DEPTH {
                let access = ExprId(ast.exprs.len() as u32);
                ast.exprs.push(ast::Expr { kind: ExprKind::Index { base, index: inner }, span });
                checked.module_tables[index].expr_tys.insert(access, Ty::Int);
                checked.module_tables[index].index_kind.insert(access, IndexKind::ListIndex);
                let call = ExprId(ast.exprs.len() as u32);
                ast.exprs.push(ast::Expr { kind: ExprKind::Call { callee, type_args: Vec::new(), args: vec![ast::Arg { label: None, value: access, is_ref: false, is_base: false }] }, span });
                checked.module_tables[index].expr_tys.insert(call, Ty::Int);
                checked.module_tables[index].call_res.insert(call, call_res.clone());
                inner = call;
            }
            let ExprKind::Block(block) = &mut ast.exprs[body.0 as usize].kind else { unreachable!() };
            block.tail = Some(inner);
            let mut units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
            units[index] = ModuleUnit::unbound(
                modules[index].name.clone(),
                modules[index].path.clone(),
                &modules[index].source,
                &ast,
            );
            let program = compile_validated(&checked, &units).unwrap();
            let body = program.bodies.iter().find(|body| body.name == "value").unwrap();
            let order: Vec<_> = body.code.iter().filter_map(|op| match op {
                Op::ReadPath(_, Operand { mode: OperandMode::Copy | OperandMode::Move, .. }) => Some("index"),
                Op::Call(..) => Some("call"),
                _ => None,
            }).collect();
            assert_eq!(order.len(), DEPTH * 2);
            assert!(order.chunks_exact(2).all(|pair| pair == ["index", "call"]));
        }).join().unwrap();
    }

    #[test]
    fn instruction_scalar_facts_do_not_leak_between_reused_temporaries() {
        let program = compile_source(include_str!(
            "../../tests/fixtures/embedded/programs/vm/native_wrapper_projection_uses_pointwise_scalar_proof-01.wzi"
        ));
        let mut scalar_field = false;
        let mut object_wrapper = false;
        for body in &program.bodies {
            assert_eq!(body.code.len(), body.scalar_results.len());
            for (op, scalar) in body.code.iter().zip(&body.scalar_results) {
                if matches!(
                    op,
                    Op::Load(
                        _,
                        Operand {
                            place: Place {
                                root: Root::Local(_),
                                path
                            },
                            mode: OperandMode::Copy | OperandMode::Move
                        }
                    ) if program.paths[*path as usize] == [Proj::Field(0)]
                ) {
                    scalar_field |= *scalar == Some(ScalarType::Int);
                    object_wrapper |= scalar.is_none();
                }
            }
        }
        assert!(scalar_field);
        assert!(object_wrapper);
    }

    #[test]
    fn pattern_projections_of_scalar_payloads_record_their_scalar_results() {
        fn projected(program: &Program, name: &str) -> Vec<Option<ScalarType>> {
            let body = program
                .bodies
                .iter()
                .find(|body| body.name == name)
                .expect("named body");
            body.code
                .iter()
                .zip(&body.scalar_results)
                .filter(|(op, _)| {
                    matches!(
                        op,
                        Op::Load(
                            _,
                            Operand {
                                place: Place { path, .. },
                                mode: OperandMode::Copy | OperandMode::Move,
                            }
                        ) if *path != 0
                    )
                })
                .map(|(_, scalar)| *scalar)
                .collect()
        }

        let enums = compile_source(include_str!(
            "../../tests/fixtures/embedded/programs/native_agreement/a_pattern_payload_keeps_its_scalar_kind-01.wzi"
        ));
        assert_eq!(projected(&enums, "first"), [Some(ScalarType::Int)]);
        let describe = projected(&enums, "describe");
        assert_eq!(
            describe
                .iter()
                .filter(|scalar| **scalar == Some(ScalarType::Int))
                .count(),
            3
        );
        assert_eq!(describe.iter().filter(|scalar| scalar.is_none()).count(), 2);

        let structs = compile_source(include_str!(
            "../../tests/fixtures/embedded/programs/native_agreement/a_pattern_payload_keeps_its_scalar_kind-02.wzi"
        ));
        assert_eq!(
            projected(&structs, "measure"),
            [None, Some(ScalarType::Float), Some(ScalarType::Bool)]
        );
    }

    #[test]
    fn body_results_retain_declared_scalar_representations() {
        let program = compile_source(
            r#"
struct Parcel { value: Int }
fn int_value() -> Int { 1 }
fn float_value() -> Float { 1.0 }
fn bool_value() -> Bool { true }
fn unit_value() {}
fn parcel() -> Parcel { Parcel(value: 1) }
fn main() {}
"#,
        );
        let result = |name: &str| {
            program
                .bodies
                .iter()
                .find(|body| body.name == name)
                .expect("body")
                .result_scalar
        };
        assert_eq!(result("int_value"), Some(ScalarType::Int));
        assert_eq!(result("float_value"), Some(ScalarType::Float));
        assert_eq!(result("bool_value"), Some(ScalarType::Bool));
        assert_eq!(result("unit_value"), Some(ScalarType::Unit));
        assert_eq!(result("parcel"), None);
    }

    #[test]
    fn map_literals_plan_collision_cleanup_only_for_linear_values() {
        let cleanup_flag = |source: &str| {
            let program = compile_source(source);
            program
                .bodies
                .iter()
                .flat_map(|body| &body.code)
                .find_map(|op| match op {
                    Op::MapLit(_, _, _, cleanup_displaced) => Some(*cleanup_displaced),
                    _ => None,
                })
                .expect("map literal")
        };

        assert!(!cleanup_flag(
            r#"
fn main() {
    let values = [1: [1, 2], 1: [3, 4]]
    let _ = values
}
"#,
        ));
        assert!(cleanup_flag(
            r#"
resource Token { id: Int }
fn close(Token(id: _): Token) {}
fn main() {
    let values = [1: Token(id: 1), 1: Token(id: 2)]
    let _ = values
}
"#,
        ));
    }
    #[test]
    fn captured_dictionary_and_empty_generic_variant_keep_canonical_classes() {
        let source = include_str!(
            "../../tests/fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-01.wzi"
        );
        let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
        let modules = project::with_prelude(vec![module]).unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors());
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let mut program = lower(&checked, &units).unwrap();
        for optimized in [false, true] {
            if optimized {
                crate::vm::memory::optimize(&mut program);
            }
            let mut captured = 0;
            let mut empty_generic = 0;
            for body in &program.bodies {
                for (pc, op) in body.code.iter().enumerate() {
                    if let Op::Load(
                        _,
                        Operand {
                            place:
                                Place {
                                    root: Root::Capture(index),
                                    path: 0,
                                },
                            ..
                        },
                    ) = op
                    {
                        assert_eq!(
                            body.result_ownership[pc],
                            body.captures[*index as usize].ownership
                        );
                        captured += 1;
                    }
                    if let Op::VariantRef(dst, enm, variant) = op
                        && checked.world.enum_info(*enm).variants[*variant as usize]
                            .1
                            .is_empty()
                        && body.name == "map"
                        && body
                            .params
                            .first()
                            .is_some_and(|param| param.ownership == OwnershipClass::Linear)
                    {
                        assert_eq!(body.result_ownership[pc], OwnershipClass::Linear);
                        assert!(body.code.iter().enumerate().any(|(some_pc, other)| matches!(other, Op::Call(result, Callee::Variant(same, _), ..) if result == dst && same == enm) && body.result_ownership[some_pc] == OwnershipClass::Linear));
                        empty_generic += 1;
                    }
                }
            }
            assert!(captured > 0, "optimized={optimized}");
            assert!(empty_generic > 0, "optimized={optimized}");
        }
    }

    #[test]
    fn nominal_resource_dictionary_inout_uses_canonical_erased_requirements() {
        let source = include_str!(
            "../../tests/fixtures/embedded/programs/guest_depth_vm/dictionary-resource-inout-01.wzi"
        );
        let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
        let modules = project::with_prelude(vec![module]).unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors());
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let mut program = lower(&checked, &units).unwrap();
        for optimized in [false, true] {
            if optimized {
                crate::vm::memory::optimize(&mut program);
            }
            assert_eq!(crate::vm::verify::verify(&program), Ok(()));
            let invoke = program
                .bodies
                .iter()
                .find(|body| body.name == "invoke")
                .unwrap();
            let mut concrete = Vec::new();
            for op in &invoke.code {
                if let Op::Call(_, Callee::Dictionary(index), _, _, table) = *op {
                    let declaration = &program.dictionary_calls[index as usize];
                    assert_eq!(declaration.params[0].mode, ParamMode::Inout);
                    assert_eq!(declaration.params[0].ownership, OwnershipClass::Linear);
                    let target = program.body(program.fns[declaration.function.0 as usize]);
                    concrete.push(target.params[0].ownership);
                    let writebacks = &program.writebacks[table as usize];
                    assert_eq!(writebacks.len(), 1);
                    assert_eq!(writebacks[0].param, 0);
                    assert_eq!(writebacks[0].ownership, OwnershipClass::Linear);
                    assert_eq!(writebacks[0].source.mode, OperandMode::Move);
                }
            }
            assert!(concrete.contains(&OwnershipClass::None));
            assert!(concrete.contains(&OwnershipClass::Counted));
            assert!(concrete.contains(&OwnershipClass::Linear));
        }
    }
    #[test]
    fn spawned_scalar_capture_keeps_its_native_preload_type() {
        let source = include_str!(
            "../../tests/fixtures/embedded/programs/concurrency/a_resource_limit_in_a_childs_first_chunk_matches_the_vm-01.wzi"
        );
        let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
        let modules = project::with_prelude(vec![module]).unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors());
        let main_module = checked.world.fns[checked.main_fn().unwrap().0 as usize].module;
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let mut program = lower(&checked, &units).unwrap();
        for optimized in [false, true] {
            if optimized {
                crate::vm::memory::optimize(&mut program);
            }
            assert_eq!(crate::vm::verify::verify(&program), Ok(()));
            let mut preloads = 0;
            for body in &program.bodies {
                if body.module != main_module || body.site.is_none() {
                    continue;
                }
                for (pc, op) in body.code.iter().enumerate() {
                    if let Op::Load(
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
                    {
                        assert_eq!(
                            body.captures[index as usize].ownership,
                            OwnershipClass::None
                        );
                        assert_eq!(body.result_ownership[pc], OwnershipClass::None);
                        assert_eq!(body.scalar_results[pc], Some(ScalarType::Int));
                        assert_eq!(body.scalar_types[dst as usize], Some(ScalarType::Int));
                        assert!(body.scalar[dst as usize]);
                        preloads += 1;
                    }
                }
            }
            assert!(preloads > 0, "optimized={optimized}");
        }
    }

    #[test]
    fn scalar_inout_calls_retain_typed_arguments_before_and_after_optimization() {
        let source = include_str!("../../../../examples/v0.1/inout.wzi");
        let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
        let modules = project::with_prelude(vec![module]).unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors());
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let mut program = lower(&checked, &units).unwrap();
        for optimized in [false, true] {
            if optimized {
                crate::vm::memory::optimize(&mut program);
            }
            assert_eq!(
                crate::vm::verify::verify(&program),
                Ok(()),
                "optimized={optimized}: {:?}",
                (
                    &program.bodies[2].code,
                    &program.bodies[2].scalar_results,
                    &program.bodies[2].scalar_types,
                    &program.writebacks
                )
            );
        }
    }

    #[test]
    fn dictionary_and_compound_assignment_loads_declare_counted() {
        let source = include_str!(
            "../../tests/fixtures/embedded/programs/vm/register_classes_are_declared_at_each_write-01.wzi"
        );
        let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
        let modules = project::with_prelude(vec![module]).unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors());
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = lower(&checked, &units).unwrap();
        assert_eq!(crate::vm::verify::verify(&program), Ok(()));
        let load = |op: &Op| match *op {
            Op::Load(dst, Operand { place, .. }) => Some((dst, place)),
            _ => None,
        };
        let mut dictionary_reads = 0;
        for body in program.bodies.iter().filter(|body| body.name == "show") {
            for (pc, op) in body.code.iter().enumerate() {
                let Some((dictionary, Place { path: 0, .. })) = load(op) else {
                    continue;
                };
                let Some((_, Place { root, path })) = body.code.get(pc + 1).and_then(load) else {
                    continue;
                };
                if root != Root::Local(dictionary)
                    || program.paths[path as usize] != [Proj::Field(0)]
                {
                    continue;
                }
                assert_eq!(body.result_ownership[pc], OwnershipClass::Counted);
                for (field_pc, field) in body.code.iter().enumerate().skip(pc + 1) {
                    if let Some((_, Place { root, path })) = load(field)
                        && root == Root::Local(dictionary)
                        && path != 0
                    {
                        assert_eq!(body.result_ownership[field_pc], OwnershipClass::Counted);
                        dictionary_reads += 1;
                    }
                }
            }
        }
        assert!(dictionary_reads >= 2, "an index and a nested dictionary");
        let main = program
            .bodies
            .iter()
            .find(|body| body.name == "main")
            .unwrap();
        let mut currents = 0;
        for (pc, op) in main.code.iter().enumerate() {
            if let Op::AddInt(_, current, _)
            | Op::MulInt(_, current, _)
            | Op::AddIntImm(_, current, _)
            | Op::MulIntImm(_, current, _) = *op
            {
                let (load_pc, _) = main.code[..pc]
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, earlier)| load(earlier).is_some_and(|(dst, _)| dst == current))
                    .expect("the current value is loaded");
                let (_, place) = load(&main.code[load_pc]).unwrap();
                assert!(!program.paths[place.path as usize].is_empty());
                assert_eq!(main.result_ownership[load_pc], OwnershipClass::Counted);
                currents += 1;
            }
        }
        assert_eq!(currents, 2);
    }
}
