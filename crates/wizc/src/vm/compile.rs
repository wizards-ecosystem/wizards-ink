//! Typed AST → bytecode.
//!
//! Locals keep the slot numbers the checker already assigned, so slot *is*
//! register; temporaries stack above them and are released at each statement
//! boundary. Everything the checker decided — which name resolves to what,
//! which call target, which arm of a `?.`, which parameter each argument fills
//! — is read out of `ModuleTables` rather than worked out again.
//!
//! Evaluation order is the tree-walker's, exactly: receiver, then arguments in
//! source order, then defaults in parameter order. Two backends that disagree
//! about order would disagree about output.

use std::collections::HashMap;

use crate::ast::{self, BinOp, ExprId, ExprKind, PatId, StrPart, UnOp};
use crate::check::types::{ConstId, FnId, ModuleId, Ty};
use crate::check::{ArgSource, CallTarget, Checked, IndexKind, ModuleTables, NameRes, PatRes};
use crate::interp::ModuleUnit;
use crate::span::Span;
use crate::vm::code::*;

fn is_scalar_ty(ty: &Ty) -> bool {
    scalar_type(ty).is_some()
}

fn scalar_type(ty: &Ty) -> Option<ScalarType> {
    match ty {
        Ty::Int => Some(ScalarType::Int),
        Ty::Float => Some(ScalarType::Float),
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
    Ok(compile_validated(checked, units))
}

fn compile_validated(checked: &Checked, units: &[ModuleUnit]) -> Program {
    // The checker adds the prelude to what it checks whether or not a caller
    // did, so a caller that then runs the program is one module short of the
    // code it compiled — a silent index off the end, once.
    assert_eq!(
        units.len(),
        checked.module_tables.len(),
        "every module the checker saw needs a unit to run — assemble the program with `project::with_prelude`"
    );
    let mut compiler = Compiler {
        checked,
        units,
        program: Program {
            builtins: checked
                .world
                .builtins
                .iter()
                .map(|builtin| builtin.kind)
                .collect(),
            // Index 0 of the writeback table is the shared empty entry.
            writebacks: vec![Vec::new()],
            cleanups: Vec::new(),
            checked_identity: Some(std::sync::Arc::clone(checked.execution_identity())),
            ..Program::default()
        },
        frames: Vec::new(),
        pending: Vec::new(),
        closures: HashMap::new(),
        defaults: HashMap::new(),
    };

    for index in 0..checked.world.fns.len() {
        let info = &checked.world.fns[index];
        let id = compiler.reserve(info.name.clone(), info.module, info.span);
        compiler.program.fns.push(id);
        compiler.pending.push(Pending::Fn {
            id,
            fn_id: FnId(index as u32),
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
            params: 0,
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
            params: 0,
        });
        let _ = ConstId(index as u32);
    }

    while let Some(job) = compiler.pending.pop() {
        compiler.compile_pending(job);
    }
    // A trapping instruction hands the checker's unwind plan its owners, so
    // those registers are still in use there however dead normal flow makes
    // them look.
    let unwinding: Vec<Vec<Reg>> = compiler
        .program
        .bodies
        .iter()
        .map(|body| {
            let plans = &compiler.checked.tables(body.module).unwind_drops;
            let mut slots: Vec<Reg> = body
                .spans
                .iter()
                .filter_map(|span| plans.get(span))
                .flatten()
                .map(|drop| drop.slot)
                .collect();
            slots.sort_unstable();
            slots.dedup();
            slots
        })
        .collect();
    crate::vm::memory::optimize(&mut compiler.program, &unwinding);
    compiler.program
}

/// Everything one body needs to be compiled. `info_key` is the checker's key
/// for the frame layout — a closure's is its expression, not its block.
struct BodyPlan {
    module: ModuleId,
    body: ExprId,
    info_key: ExprId,
    params: u32,
    result_scalar: Option<ScalarType>,
    span: Span,
    closure: Option<ExprId>,
    patterns: Vec<PatId>,
}

enum Pending {
    Fn {
        id: BodyId,
        fn_id: FnId,
    },
    /// A test, a constant, a default argument: a body with no parameters.
    Body {
        id: BodyId,
        module: ModuleId,
        body: ExprId,
        params: u32,
    },
    Closure {
        id: BodyId,
        module: ModuleId,
        expr: ExprId,
        body: ExprId,
        params: u32,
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
    module: ModuleId,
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
    resources: Vec<bool>,
    resource_masks: HashMap<Vec<bool>, u32>,
    resource_states: Vec<u32>,
    loops: Vec<LoopCtx>,
    scopes: u32,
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
    frames: Vec<FrameBuilder>,
    pending: Vec<Pending>,
    closures: HashMap<(u32, u32), BodyId>,
    defaults: HashMap<(u32, u32), BodyId>,
}

impl<'a> Compiler<'a> {
    // ---- plumbing ----

    fn reserve(&mut self, name: String, module: ModuleId, span: Span) -> BodyId {
        self.program.bodies.push(Body {
            name,
            module,
            span,
            site: None,
            params: 0,
            registers: 0,
            scalar: Vec::new(),
            scalar_types: Vec::new(),
            scalar_results: Vec::new(),
            result_scalar: None,
            resource_masks: Vec::new(),
            resource_states: Vec::new(),
            reuse_capacity: 0,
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

    fn frame(&mut self) -> &mut FrameBuilder {
        self.frames.last_mut().expect("a body is being compiled")
    }

    fn module(&self) -> ModuleId {
        self.frames.last().expect("a body").module
    }

    fn emit(&mut self, op: Op, span: Span) -> usize {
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
            | Op::Some(..)
            | Op::TakeSome(..)
            | Op::None(..)
            | Op::Spawn(..)
            | Op::Call(_, Callee::Struct(_) | Callee::Variant(_, _), _, _, _) => None,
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
            Op::Dup(dst, src) | Op::Move(dst, src) => {
                let scalar = self.is_scalar(src);
                self.note_scalar(dst, scalar);
                self.copy_scalar_type(dst, src);
                self.copy_resource(dst, src);
            }
            Op::Load(dst, Root::Local(src))
            | Op::Borrow(dst, Root::Local(src))
            | Op::TakeLoad(dst, Root::Local(src)) => {
                let scalar = self.is_scalar(src);
                self.note_scalar(dst, scalar);
                self.copy_scalar_type(dst, src);
                self.copy_resource(dst, src);
            }
            Op::Store(Root::Local(dst), src) | Op::TakeStore(Root::Local(dst), src) => {
                let scalar = self.is_scalar(src);
                self.note_scalar(dst, scalar);
                self.copy_scalar_type(dst, src);
            }
            Op::TakePlace(dst, Root::Local(src), _) => {
                self.note_scalar_type(dst, hinted_scalar);
                self.copy_resource(dst, src);
            }
            Op::Project(dst, src, _) | Op::TakeProject(dst, src, _) => {
                self.note_scalar_type(dst, hinted_scalar);
                self.copy_resource(dst, src);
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
            | Op::Some(dst, _)
            | Op::TakeSome(dst, _)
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
        let mut resources = self.frame().resources.clone();
        while resources.last() == Some(&false) {
            resources.pop();
        }
        let state = match self.frame().resource_masks.get(&resources) {
            Some(state) => *state,
            None => {
                let state = self.frame().resource_masks.len() as u32;
                self.frame().resource_masks.insert(resources, state);
                state
            }
        };
        let frame = self.frame();
        frame.code.push(op);
        frame.spans.push(span);
        frame.resource_states.push(state);
        frame.scalar_results.push(scalar_result);
        frame.code.len() - 1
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
        let frame = self.frame();
        let reg = frame.next_temp;
        frame.next_temp += 1;
        frame.max_reg = frame.max_reg.max(frame.next_temp);
        frame.scalar.resize(frame.max_reg as usize, None);
        frame
            .scalar_types
            .resize(frame.max_reg as usize, ScalarState::Unknown);
        frame
            .current_scalar_types
            .resize(frame.max_reg as usize, None);
        frame.resources.resize(frame.max_reg as usize, false);
        reg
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
        frame.resources.resize(frame.max_reg as usize, false);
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

    fn note_resource(&mut self, reg: Reg, resource: bool) {
        let frame = self.frame();
        frame
            .resources
            .resize(frame.max_reg.max(reg + 1) as usize, false);
        frame.resources[reg as usize] = resource;
    }

    fn copy_resource(&mut self, dst: Reg, src: Reg) {
        let resource = self
            .frames
            .last()
            .and_then(|frame| frame.resources.get(src as usize))
            .copied()
            .unwrap_or(false);
        self.note_resource(dst, resource);
    }

    // ---- bodies ----

    fn compile_pending(&mut self, job: Pending) {
        match job {
            Pending::Fn { id, fn_id } => {
                let info = self.checked.world.fn_info(fn_id);
                let (module, body, span) = (info.module, info.body, info.span);
                let params = info.params.len() as u32;
                let result_scalar = scalar_type(&info.ret);
                self.compile_body(
                    id,
                    BodyPlan {
                        module,
                        body,
                        info_key: body,
                        params,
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
                params,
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
                        params,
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
                        params,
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
            params,
            result_scalar,
            span,
            closure,
            patterns,
        } = plan;
        let info = self.tables(module).bodies.get(&info_key);
        let slots = info.map(|b| b.slots).unwrap_or(0);
        let mut cells: Vec<u32> = info
            .map(|b| b.cells.iter().copied().collect())
            .unwrap_or_default();
        cells.sort_unstable();

        self.frames.push(FrameBuilder {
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
            resources: info
                .map(|body| {
                    body.slot_tys
                        .iter()
                        .map(|ty| self.checked.world.holds_resource(ty))
                        .collect()
                })
                .unwrap_or_default(),
            resource_masks: HashMap::new(),
            resource_states: Vec::new(),
            loops: Vec::new(),
            scopes: 0,
        });

        for (index, pattern) in patterns.into_iter().enumerate() {
            self.bind(pattern, index as Reg, span);
        }

        let result = self.temp();
        self.expr(body, result);
        if !matches!(self.ast(module).expr(body).kind, ExprKind::Block(_)) {
            self.abandon(self.ast(module).expr(body).span);
        }
        self.emit(Op::Return(result), span);

        let frame = self.frames.pop().expect("frame");
        let closure_site = closure.map(|expr| self.ast(module).closure_id(expr));
        let target = &mut self.program.bodies[id.0 as usize];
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
        target.resource_masks = vec![Vec::new(); frame.resource_masks.len()];
        for (resources, state) in frame.resource_masks {
            target.resource_masks[state as usize] = resources;
        }
        target.resource_states = frame.resource_states;
        target.reuse_capacity = frame.code.len() as u32;
        target.cells = cells;
        target.code = frame.code;
        target.spans = frame.spans;
        if let Some(site) = closure_site {
            target.site = Some((module, site));
            self.program.closure_bodies.insert((module.0, site), id);
        }
    }

    /// The body for a closure expression, compiled once and shared.
    fn closure_body(&mut self, module: ModuleId, expr: ExprId) -> BodyId {
        let key = (module.0, expr.0);
        if let Some(id) = self.closures.get(&key) {
            return *id;
        }
        let ExprKind::Closure { params, body, .. } = &self.ast(module).expr(expr).kind else {
            unreachable!("closure body of a non-closure")
        };
        let (params, body) = (params.len() as u32, *body);
        let span = self.ast(module).expr(expr).span;
        let id = self.reserve("fn(..)".to_string(), module, span);
        self.closures.insert(key, id);
        self.pending.push(Pending::Closure {
            id,
            module,
            expr,
            body,
            params,
        });
        id
    }

    /// A default argument runs in its callee's module, in its own frame.
    fn default_body(&mut self, module: ModuleId, expr: ExprId) -> BodyId {
        let key = (module.0, expr.0);
        if let Some(id) = self.defaults.get(&key) {
            return *id;
        }
        let span = self.ast(module).expr(expr).span;
        let id = self.reserve("default".to_string(), module, span);
        self.defaults.insert(key, id);
        self.pending.push(Pending::Body {
            id,
            module,
            body: expr,
            params: 0,
        });
        id
    }

    // ---- expressions ----

    fn expr_temp(&mut self, expr: ExprId) -> Reg {
        let dst = self
            .tables(self.module())
            .linear_temps
            .get(&expr)
            .copied()
            .unwrap_or_else(|| self.temp());
        self.expr(expr, dst);
        dst
    }

    fn move_into(&mut self, dst: Reg, src: Reg, span: Span) {
        if dst != src {
            self.emit(Op::Move(dst, src), span);
        }
    }

    fn expr(&mut self, expr: ExprId, dst: Reg) {
        let scalar = self
            .tables(self.module())
            .expr_tys
            .get(&expr)
            .and_then(scalar_type);
        self.set_scalar_hint(dst, scalar);
        self.expr_inner(expr, dst);
        self.clear_scalar_hint(dst);
    }

    fn expr_inner(&mut self, expr: ExprId, dst: Reg) {
        let module = self.module();
        let ty = self.tables(module).expr_tys.get(&expr);
        let resource = ty.is_some_and(|ty| self.checked.world.holds_resource(ty));
        self.note_resource(dst, resource);
        let span = self.ast(module).expr(expr).span;
        let kind = self.ast(module).expr(expr).kind.clone();
        match kind {
            ExprKind::Missing => unreachable!("missing expressions never survive checking"),
            ExprKind::Int(n) => {
                self.emit(Op::Int(dst, n), span);
            }
            ExprKind::Float(f) => {
                self.emit(Op::Float(dst, f), span);
            }
            ExprKind::Bool(b) => {
                self.emit(Op::Bool(dst, b), span);
            }
            ExprKind::Str(parts) => self.string(&parts, dst, span),
            ExprKind::Name(_) => self.resolved_name(expr, dst, span),
            ExprKind::Field { base, optional, .. } => {
                if self.tables(module).name_res.contains_key(&expr) {
                    return self.resolved_name(expr, dst, span);
                }
                let mark = self.mark();
                let base_reg = self.expr_temp(base);
                let index = self.tables(module).field_res[&expr];
                if !optional {
                    self.emit(Op::Project(dst, base_reg, index), span);
                    self.abandon(span);
                    self.release(mark);
                    return;
                }
                // `?.` short-circuits: the whole chain is `None`.
                let option = self.checked.world.option;
                let is_some = self.temp();
                self.emit(Op::IsVariant(is_some, base_reg, option, 0), span);
                let to_none = self.emit(Op::JumpIfFalse(is_some, 0), span);
                self.emit(Op::Project(base_reg, base_reg, 0), span);
                self.emit(Op::Project(dst, base_reg, index), span);
                self.rewrap_optional(expr, dst, span);
                let to_end = self.emit(Op::Jump(0), span);
                let none_at = self.here();
                self.patch(to_none, none_at);
                self.emit(Op::None(dst), span);
                let end = self.here();
                self.patch(to_end, end);
                self.abandon(span);
                self.release(mark);
            }
            ExprKind::MethodCall {
                base,
                args,
                optional,
                ..
            } => {
                let target = self.tables(module).call_res.get(&expr).map(|r| r.target);
                if matches!(target, Some(CallTarget::Value)) {
                    self.call_field_value(expr, base, &args, optional, dst, span);
                } else {
                    self.call(expr, Some(base), &args, optional, dst, span);
                }
            }
            ExprKind::Call { callee, args, .. } => {
                let target = self.tables(module).call_res.get(&expr).map(|r| r.target);
                if let Some(CallTarget::Value) = target {
                    return self.call_value(callee, &args, dst, span);
                }
                // `a.f(b)` parses as a call of a field expression; the checker
                // says which is the receiver.
                let receiver = match &self.ast(module).expr(callee).kind {
                    ExprKind::Field { base, .. }
                        if !self.tables(module).name_res.contains_key(&callee) =>
                    {
                        Some(*base)
                    }
                    _ => None,
                };
                self.call(expr, receiver, &args, false, dst, span);
            }
            ExprKind::Index { .. } => {
                let mark = self.mark();
                let (base, projs) = self.path_of(expr);
                let path = self.program.intern_path(projs);
                self.emit(Op::ReadPath(dst, base, path), span);
                self.release(mark);
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let mark = self.mark();
                let fields = self.temps(3);
                self.expr(start, fields);
                self.expr(end, fields + 1);
                self.emit(Op::Bool(fields + 2, inclusive), span);
                self.emit(
                    Op::Call(dst, Callee::Struct(self.checked.world.range), fields, 3, 0),
                    span,
                );
                self.release(mark);
            }
            ExprKind::Unary { op, operand } => {
                let mark = self.mark();
                let src = self.expr_temp(operand);
                let op = match (op, self.is_float(operand)) {
                    (UnOp::Neg, true) => Op::NegFloat(dst, src),
                    (UnOp::Neg, false) => Op::NegInt(dst, src),
                    (UnOp::Not, _) => Op::Not(dst, src),
                };
                self.emit(op, span);
                self.release(mark);
            }
            ExprKind::Binary { op, lhs, rhs } => self.binary(op, lhs, rhs, dst, span),
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let mark = self.mark();
                let cond_reg = self.expr_temp(cond);
                self.release(mark);
                let jump_else = self.emit(Op::JumpIfFalse(cond_reg, 0), span);
                self.expr(then_branch, dst);
                let jump_end = self.emit(Op::Jump(0), span);
                let else_at = self.here();
                self.patch(jump_else, else_at);
                match else_branch {
                    Some(other) => self.expr(other, dst),
                    None => {
                        self.emit(Op::Unit(dst), span);
                    }
                }
                let end = self.here();
                self.patch(jump_end, end);
            }
            ExprKind::Match { scrutinee, arms } => {
                let mark = self.mark();
                let value = self.expr_temp(scrutinee);
                let mut ends = Vec::new();
                for arm in &arms {
                    let mut fails = Vec::new();
                    self.initialize_wildcards(arm.pat, span);
                    self.pattern(arm.pat, value, &mut fails, span);
                    if let Some(guard) = arm.guard {
                        let guard_mark = self.mark();
                        let guard_reg = self.expr_temp(guard);
                        self.release(guard_mark);
                        fails.push(self.emit(Op::JumpIfFalse(guard_reg, 0), span));
                    }
                    self.expr(arm.body, dst);
                    if !matches!(self.ast(module).expr(arm.body).kind, ExprKind::Block(_)) {
                        self.abandon(self.ast(module).expr(arm.body).span);
                    }
                    ends.push(self.emit(Op::Jump(0), span));
                    let next = self.here();
                    for fail in fails {
                        self.patch(fail, next);
                    }
                }
                // Exhaustiveness is proved, so the fall-through is unreachable;
                // a unit keeps the register defined for the verifier's sake.
                self.emit(Op::Unit(dst), span);
                let end = self.here();
                for jump in ends {
                    self.patch(jump, end);
                }
                self.release(mark);
            }
            ExprKind::Block(block) => {
                for stmt in &block.stmts {
                    self.stmt(stmt);
                }
                match block.tail {
                    Some(tail) => self.expr(tail, dst),
                    None => {
                        self.emit(Op::Unit(dst), span);
                    }
                }
                self.abandon(span);
            }
            ExprKind::Closure { .. } => {
                let body = self.closure_body(module, expr);
                let info = self.tables(module).closures.get(&expr);
                let escaping = info.map(|c| c.escaping).unwrap_or(false);
                let capture_cells = info.map(|c| c.capture_cells.clone()).unwrap_or_default();
                let sources: Vec<CaptureSrc> = info
                    .map(|c| c.captures.clone())
                    .unwrap_or_default()
                    .iter()
                    .enumerate()
                    .map(|(index, source)| {
                        // Exactly the tree-walker's rule: a non-escaping closure
                        // shares the frame's cell, an escaping one takes a copy —
                        // boxed only when it mutates what it captured.
                        let boxed = capture_cells.contains(&(index as u32));
                        match (source, escaping, boxed) {
                            (crate::check::CaptureSource::Local(slot), false, _) => {
                                CaptureSrc::LocalShared(*slot)
                            }
                            (crate::check::CaptureSource::Local(slot), true, true) => {
                                CaptureSrc::LocalBoxed(*slot)
                            }
                            (crate::check::CaptureSource::Local(slot), true, false) => {
                                CaptureSrc::LocalCopy(*slot)
                            }
                            (crate::check::CaptureSource::Capture(outer), false, _) => {
                                CaptureSrc::CaptureShared(*outer)
                            }
                            (crate::check::CaptureSource::Capture(outer), true, true) => {
                                CaptureSrc::CaptureBoxed(*outer)
                            }
                            (crate::check::CaptureSource::Capture(outer), true, false) => {
                                CaptureSrc::CaptureCopy(*outer)
                            }
                        }
                    })
                    .collect();
                let captures = self.program.intern_captures(sources);
                self.emit(Op::Closure(dst, body, captures), span);
            }
            ExprKind::Hole => {
                let expected = self.checked.tables(module).expr_tys.get(&expr).cloned();
                let text =
                    crate::interp::eval::hole_message(&self.checked.world, expected.as_ref());
                let pool = self.program.intern_string(&text);
                let reg = self.temp();
                self.emit(Op::Str(reg, pool), span);
                self.emit(Op::Panic(reg), span);
            }
            ExprKind::Spawn(thunk) => {
                let mark = self.mark();
                let f = self.expr_temp(thunk);
                self.emit(Op::Spawn(dst, f), span);
                self.release(mark);
            }
            ExprKind::Scope { body, .. } => {
                self.emit(Op::ScopeEnter, span);
                self.frame().scopes += 1;
                self.expr(body, dst);
                self.frame().scopes -= 1;
                self.emit(Op::ScopeExit, span);
            }
            ExprKind::Break | ExprKind::Continue => {
                self.abandon(span);
                let depth = self.frame().loops.last().expect("a loop").scopes;
                self.exit_scopes(depth, span);
                let at = self.emit(Op::Jump(0), span);
                let loop_ = self.frame().loops.last_mut().expect("a loop");
                if matches!(kind, ExprKind::Break) {
                    loop_.breaks.push(at);
                } else {
                    loop_.continues.push(at);
                }
            }
            ExprKind::Return(value) => {
                let reg = match value {
                    Some(value) => self.expr_temp(value),
                    Option::None => {
                        let reg = self.temp();
                        self.emit(Op::Unit(reg), span);
                        reg
                    }
                };
                self.commit_active_inout(span);
                self.abandon(span);
                self.exit_scopes(0, span);
                self.emit(Op::Return(reg), span);
            }
            ExprKind::Try(inner) => {
                let mark = self.mark();
                let value = self.expr_temp(inner);
                let result = self.checked.world.result;
                let is_err = self.temp();
                self.emit(Op::IsVariant(is_err, value, result, 1), span);
                let skip = self.emit(Op::JumpIfFalse(is_err, 0), span);
                self.commit_active_inout(span);
                self.abandon(span);
                self.exit_scopes(0, span);
                self.emit(Op::Return(value), span);
                let ok_at = self.here();
                self.patch(skip, ok_at);
                self.emit(Op::Project(dst, value, 0), span);
                self.release(mark);
            }
            ExprKind::List(elems) => {
                let mark = self.mark();
                let values: Vec<Reg> = elems.iter().map(|elem| self.expr_temp(*elem)).collect();
                let start = self.temps(elems.len() as u32);
                for (index, value) in values.into_iter().enumerate() {
                    self.move_into(start + index as u32, value, span);
                }
                self.emit(Op::List(dst, start, elems.len() as u32), span);
                self.release(mark);
            }
            ExprKind::Tuple(elems) => {
                let mark = self.mark();
                let values: Vec<Reg> = elems.iter().map(|elem| self.expr_temp(*elem)).collect();
                let start = self.temps(elems.len() as u32);
                for (index, value) in values.into_iter().enumerate() {
                    self.move_into(start + index as u32, value, span);
                }
                self.emit(Op::Tuple(dst, start, elems.len() as u32), span);
                self.release(mark);
            }
            ExprKind::MapLit(entries) => {
                let mark = self.mark();
                let values: Vec<(Reg, Reg)> = entries
                    .iter()
                    .map(|(key, value)| (self.expr_temp(*key), self.expr_temp(*value)))
                    .collect();
                let start = self.temps(entries.len() as u32 * 2);
                for (index, (key, value)) in values.into_iter().enumerate() {
                    self.move_into(start + index as u32 * 2, key, span);
                    self.move_into(start + index as u32 * 2 + 1, value, span);
                }
                let cleanup_displaced = self.tables(self.module()).linear_exprs.contains_key(&expr);
                self.emit(
                    Op::MapLit(dst, start, entries.len() as u32, cleanup_displaced),
                    span,
                );
                self.release(mark);
            }
        }
    }

    fn resolved_name(&mut self, expr: ExprId, dst: Reg, span: Span) {
        let module = self.module();
        let Some(res) = self.tables(module).name_res.get(&expr).copied() else {
            unreachable!("an unresolved name never survives checking")
        };
        let op = match res {
            NameRes::Local(slot) => Op::Load(dst, Root::Local(slot)),
            NameRes::Capture(index) => Op::Load(dst, Root::Capture(index)),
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
            self.emit(Op::Some(dst, dst), span);
        }
    }

    fn string(&mut self, parts: &[StrPart], dst: Reg, span: Span) {
        if parts.len() == 1
            && let StrPart::Text(text) = &parts[0]
        {
            let index = self.program.intern_string(text);
            self.emit(Op::Str(dst, index), span);
            return;
        }
        if parts.is_empty() {
            let index = self.program.intern_string("");
            self.emit(Op::Str(dst, index), span);
            return;
        }
        let mark = self.mark();
        let start = self.temps(parts.len() as u32);
        for (index, part) in parts.iter().enumerate() {
            let reg = start + index as u32;
            match part {
                StrPart::Text(text) => {
                    let pool = self.program.intern_string(text);
                    self.emit(Op::Str(reg, pool), span);
                }
                StrPart::Hole { expr, format, .. } => {
                    self.expr(*expr, reg);
                    if let Some(spec) = format {
                        let index = self.program.intern_spec(*spec);
                        self.emit(Op::Format(reg, reg, index), span);
                    }
                }
            }
        }
        self.emit(Op::Concat(dst, start, parts.len() as u32), span);
        self.release(mark);
    }

    fn binary(&mut self, op: BinOp, lhs: ExprId, rhs: ExprId, dst: Reg, span: Span) {
        match op {
            BinOp::And | BinOp::Or => {
                self.expr(lhs, dst);
                let jump = match op {
                    BinOp::And => self.emit(Op::JumpIfFalse(dst, 0), span),
                    _ => self.emit(Op::JumpIfTrue(dst, 0), span),
                };
                self.expr(rhs, dst);
                let end = self.here();
                self.patch(jump, end);
            }
            BinOp::OrElse => {
                let option = self.checked.world.option;
                let mark = self.mark();
                let left = self.expr_temp(lhs);
                let is_some = self.temp();
                self.emit(Op::IsVariant(is_some, left, option, 0), span);
                let to_default = self.emit(Op::JumpIfFalse(is_some, 0), span);
                self.emit(Op::Project(dst, left, 0), span);
                let jump_end = self.emit(Op::Jump(0), span);
                let default_at = self.here();
                self.patch(to_default, default_at);
                self.expr(rhs, dst);
                let end = self.here();
                self.patch(jump_end, end);
                self.release(mark);
            }
            _ => {
                let mark = self.mark();
                let a = self.expr_temp(lhs);
                if !self.is_float(lhs)
                    && let ExprKind::Int(value) = self.ast(self.module()).expr(rhs).kind
                {
                    let immediate = match op {
                        BinOp::Add => Some(Op::AddIntImm(dst, a, value)),
                        BinOp::Sub => Some(Op::SubIntImm(dst, a, value)),
                        BinOp::Mul => Some(Op::MulIntImm(dst, a, value)),
                        BinOp::Div => Some(Op::DivIntImm(dst, a, value)),
                        BinOp::Rem => Some(Op::RemIntImm(dst, a, value)),
                        _ => None,
                    };
                    if let Some(immediate) = immediate {
                        self.emit(immediate, span);
                        self.release(mark);
                        return;
                    }
                }
                let b = self.expr_temp(rhs);
                let float = self.is_float(lhs);
                let op = match (op, float) {
                    (BinOp::Add, false) => Op::AddInt(dst, a, b),
                    (BinOp::Sub, false) => Op::SubInt(dst, a, b),
                    (BinOp::Mul, false) => Op::MulInt(dst, a, b),
                    (BinOp::Div, false) => Op::DivInt(dst, a, b),
                    (BinOp::Rem, false) => Op::RemInt(dst, a, b),
                    (BinOp::Add, true) => Op::AddFloat(dst, a, b),
                    (BinOp::Sub, true) => Op::SubFloat(dst, a, b),
                    (BinOp::Mul, true) => Op::MulFloat(dst, a, b),
                    (BinOp::Div, true) => Op::DivFloat(dst, a, b),
                    (BinOp::Rem, true) => Op::RemFloat(dst, a, b),
                    (BinOp::Eq, _) => Op::Eq(dst, a, b),
                    (BinOp::Ne, _) => Op::Ne(dst, a, b),
                    (BinOp::Lt, _) => Op::Lt(dst, a, b),
                    (BinOp::Le, _) => Op::Le(dst, a, b),
                    (BinOp::Gt, _) => Op::Gt(dst, a, b),
                    (BinOp::Ge, _) => Op::Ge(dst, a, b),
                    (BinOp::And | BinOp::Or | BinOp::OrElse, _) => unreachable!("handled above"),
                };
                self.emit(op, span);
                self.release(mark);
            }
        }
    }

    /// Arithmetic opcodes are picked by static type: the checker recorded which
    /// expressions are `Float`, so nothing is re-derived here.
    fn is_float(&self, expr: ExprId) -> bool {
        let module = self.module();
        self.tables(module).float_exprs.contains(&expr)
    }

    // ---- places ----

    /// Splits an lvalue into a base register and a projection chain, emitting
    /// the code that evaluates each index in source order.
    fn path_of(&mut self, expr: ExprId) -> (Reg, Vec<Proj>) {
        let module = self.module();
        let mut steps: Vec<ExprId> = Vec::new();
        let mut cursor = expr;
        loop {
            match &self.ast(module).expr(cursor).kind {
                ExprKind::Field { base, .. }
                    if !self.tables(module).name_res.contains_key(&cursor) =>
                {
                    steps.push(cursor);
                    cursor = *base;
                }
                ExprKind::Index { base, .. } => {
                    steps.push(cursor);
                    cursor = *base;
                }
                _ => break,
            }
        }
        steps.reverse();
        let base = self.expr_temp(cursor);
        let mut projs = Vec::new();
        for step in steps {
            match self.ast(module).expr(step).kind.clone() {
                ExprKind::Field { .. } => {
                    projs.push(Proj::Field(self.tables(module).field_res[&step]));
                }
                ExprKind::Index { index, .. } => {
                    let kind = self.tables(module).index_kind[&step];
                    match kind {
                        IndexKind::ListIndex => projs.push(Proj::Index(self.expr_temp(index))),
                        IndexKind::MapKey => projs.push(Proj::Key(self.expr_temp(index))),
                        IndexKind::ListSlice => {
                            projs.push(Proj::Slice(self.expr_temp(index)));
                        }
                    }
                }
                _ => unreachable!("path step is a field or an index"),
            }
        }
        (base, projs)
    }

    /// The root binding of an assignable place, plus its projections.
    fn place_of(&mut self, expr: ExprId) -> (Root, u32) {
        let module = self.module();
        let mut steps: Vec<ExprId> = Vec::new();
        let mut cursor = expr;
        loop {
            match &self.ast(module).expr(cursor).kind {
                ExprKind::Field { base, .. }
                    if !self.tables(module).name_res.contains_key(&cursor) =>
                {
                    steps.push(cursor);
                    cursor = *base;
                }
                ExprKind::Index { base, .. } => {
                    steps.push(cursor);
                    cursor = *base;
                }
                _ => break,
            }
        }
        steps.reverse();
        let root = match self.tables(module).name_res.get(&cursor).copied() {
            Some(NameRes::Local(slot)) => Root::Local(slot),
            Some(NameRes::Capture(index)) => Root::Capture(index),
            other => unreachable!("an assignable place roots at a binding, got {other:?}"),
        };
        let mut projs = Vec::new();
        for step in steps {
            match self.ast(module).expr(step).kind.clone() {
                ExprKind::Field { .. } => {
                    projs.push(Proj::Field(self.tables(module).field_res[&step]));
                }
                ExprKind::Index { index, .. } => match self.tables(module).index_kind[&step] {
                    IndexKind::ListIndex => projs.push(Proj::Index(self.expr_temp(index))),
                    IndexKind::MapKey => projs.push(Proj::Key(self.expr_temp(index))),
                    IndexKind::ListSlice => {
                        projs.push(Proj::Slice(self.expr_temp(index)));
                    }
                },
                _ => unreachable!("path step is a field or an index"),
            }
        }
        (root, self.program.intern_path(projs))
    }

    /// Literal Range loop bounds stay unnormalized so an inclusive `Int.MAX`
    /// endpoint remains representable.
    fn range(&mut self, expr: ExprId, _span: Span) -> (Reg, Reg, bool) {
        let module = self.module();
        match self.ast(module).expr(expr).kind.clone() {
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let start_reg = self.expr_temp(start);
                let end_reg = self.expr_temp(end);
                (start_reg, end_reg, inclusive)
            }
            _ => unreachable!("a literal Range loop has a Range expression"),
        }
    }

    // ---- calls ----

    fn call_value(&mut self, callee: ExprId, args: &[ast::Arg], dst: Reg, span: Span) {
        let mark = self.mark();
        let callee_reg = self.expr_temp(callee);
        let values: Vec<Reg> = args.iter().map(|arg| self.expr_temp(arg.value)).collect();
        let start = self.temps(args.len() as u32);
        for (index, value) in values.into_iter().enumerate() {
            self.move_into(start + index as u32, value, span);
        }
        self.emit(
            Op::Call(dst, Callee::Value(callee_reg), start, args.len() as u32, 0),
            span,
        );
        self.release(mark);
    }

    fn call_field_value(
        &mut self,
        expr: ExprId,
        base: ExprId,
        args: &[ast::Arg],
        optional: bool,
        dst: Reg,
        span: Span,
    ) {
        let module = self.module();
        let mark = self.mark();
        let callee = self.expr_temp(base);
        let mut none_jump = None;
        if optional {
            let is_some = self.temp();
            self.emit(
                Op::IsVariant(is_some, callee, self.checked.world.option, 0),
                span,
            );
            none_jump = Some(self.emit(Op::JumpIfFalse(is_some, 0), span));
            self.emit(Op::Project(callee, callee, 0), span);
        }
        let field = self.tables(module).field_res[&expr];
        self.emit(Op::Project(callee, callee, field), span);
        let values: Vec<Reg> = args.iter().map(|arg| self.expr_temp(arg.value)).collect();
        let start = self.temps(args.len() as u32);
        for (index, value) in values.into_iter().enumerate() {
            self.move_into(start + index as u32, value, span);
        }
        self.emit(
            Op::Call(dst, Callee::Value(callee), start, args.len() as u32, 0),
            span,
        );
        if optional {
            self.rewrap_optional(expr, dst, span);
            let to_end = self.emit(Op::Jump(0), span);
            let none_at = self.here();
            self.patch(none_jump.expect("optional call has a jump"), none_at);
            self.emit(Op::None(dst), span);
            let end = self.here();
            self.patch(to_end, end);
        }
        self.abandon(span);
        self.release(mark);
    }

    fn call(
        &mut self,
        expr: ExprId,
        receiver: Option<ExprId>,
        args: &[ast::Arg],
        optional: bool,
        dst: Reg,
        span: Span,
    ) {
        let module = self.module();
        let res = self.tables(module).call_res[&expr].clone();
        let mark = self.mark();

        let takes_receiver = res.args.iter().any(|s| matches!(s, ArgSource::Receiver));
        let first_inout = match res.target {
            CallTarget::Fn(id) => self
                .checked
                .world
                .fn_info(id)
                .params
                .first()
                .is_some_and(|p| p.inout),
            CallTarget::Builtin(id) => self.checked.world.builtin(id).first_inout,
            _ => false,
        };
        let direct_fn = match res.target {
            CallTarget::Fn(id) => Some(id),
            _ => None,
        };

        // The window comes first so a place can be moved straight into it:
        // ownership passes to the callee, and the value it mutates is held
        // nowhere else ([docs/design/memory.md]).
        let window = self.temps(res.args.len() as u32);
        let slot_of = |want: &dyn Fn(&ArgSource) -> bool| {
            res.args
                .iter()
                .position(want)
                .map(|param| (window + param as u32, param as u32))
        };
        let mut writebacks = Vec::new();
        let mut filled: Vec<bool> = vec![false; res.args.len()];
        // A place is *checked* where it is written and *taken* only once every
        // argument has been evaluated. The hole a take leaves must not exist
        // while anything else can run: a later argument could read the root,
        // or leave the call expression entirely on a failing `try`.
        let mut takes: Vec<(Reg, Root, u32, Span)> = Vec::new();

        // Receiver first, leftmost in source; `?.` short-circuits here.
        let mut receiver_reg = Option::None;
        let mut none_jump = Option::None;
        if let Some(base) = receiver.filter(|_| takes_receiver) {
            let seat = slot_of(&|s| matches!(s, ArgSource::Receiver));
            if first_inout {
                // A place trap points at the place, not at the call that took it.
                let at = self.ast(module).expr(base).span;
                let (root, path) = self.place_of(base);
                let (slot, param) = seat.expect("an inout receiver is a parameter");
                self.emit(Op::CheckPlace(root, path), at);
                takes.push((slot, root, path, at));
                filled[param as usize] = true;
                writebacks.push(Writeback {
                    param,
                    root,
                    path,
                    span: at,
                });
            } else {
                let reg = self.expr_temp(base);
                if optional {
                    let option = self.checked.world.option;
                    let is_some = self.temp();
                    self.emit(Op::IsVariant(is_some, reg, option, 0), span);
                    none_jump = Some(self.emit(Op::JumpIfFalse(is_some, 0), span));
                    self.emit(Op::Project(reg, reg, 0), span);
                }
                receiver_reg = Some(reg);
            }
        }

        // Given arguments, in source order; `&x` becomes a place.
        let mut given: Vec<Reg> = Vec::with_capacity(args.len());
        for (index, arg) in args.iter().enumerate() {
            if arg.is_ref {
                let at = self.ast(module).expr(arg.value).span;
                let (root, path) = self.place_of(arg.value);
                let index = index as u32;
                let (slot, param) = slot_of(&|s| matches!(s, ArgSource::Given(i) if *i == index))
                    .expect("a `&` argument is a parameter");
                self.emit(Op::CheckPlace(root, path), at);
                takes.push((slot, root, path, at));
                filled[param as usize] = true;
                writebacks.push(Writeback {
                    param,
                    root,
                    path,
                    span: at,
                });
                given.push(slot);
            } else {
                let source = ArgSource::Given(index as u32);
                let param = res
                    .args
                    .iter()
                    .position(|candidate| *candidate == source)
                    .expect("a given argument fills one parameter");
                let borrow = direct_fn
                    .filter(|id| !self.checked.world.fn_info(*id).params[param].inout)
                    .and_then(|_| self.borrowable_local(arg.value));
                if let Some(root) = borrow {
                    let reg = self.temp();
                    self.emit(Op::Borrow(reg, root), self.ast(module).expr(arg.value).span);
                    given.push(reg);
                } else {
                    given.push(self.expr_temp(arg.value));
                }
            }
        }

        for (param, source) in res.args.iter().enumerate() {
            let slot = window + param as u32;
            if filled[param] {
                continue;
            }
            match source {
                ArgSource::Receiver => {
                    self.emit(Op::Dup(slot, receiver_reg.expect("receiver")), span);
                }
                ArgSource::Given(index) => {
                    self.emit(Op::Dup(slot, given[*index as usize]), span);
                }
                ArgSource::Default(default) => {
                    let callee_module = match res.target {
                        CallTarget::Fn(id) => self.checked.world.fn_info(id).module,
                        _ => module,
                    };
                    let body = self.default_body(callee_module, *default);
                    let resource = self
                        .tables(callee_module)
                        .expr_tys
                        .get(default)
                        .is_some_and(|ty| self.checked.world.holds_resource(ty));
                    self.note_resource(slot, resource);
                    self.emit(Op::CallDefault(slot, body), span);
                }
            }
        }

        for (slot, root, path, at) in takes {
            self.emit(Op::TakePlace(slot, root, path), at);
        }

        let callee = match res.target {
            CallTarget::Fn(id) => Callee::Fn(id),
            CallTarget::Builtin(id) => Callee::Builtin(id),
            CallTarget::StructCtor(id) => Callee::Struct(id),
            CallTarget::Variant(enm, index) => Callee::Variant(enm, index),
            CallTarget::Value => unreachable!("value calls are compiled separately"),
        };
        let table = self.program.intern_writebacks(writebacks);
        self.emit(
            Op::Call(dst, callee, window, res.args.len() as u32, table),
            span,
        );

        if optional {
            self.rewrap_optional(expr, dst, span);
            let jump_end = self.emit(Op::Jump(0), span);
            if let Some(jump) = none_jump {
                let none_at = self.here();
                self.patch(jump, none_at);
                self.emit(Op::None(dst), span);
            }
            let end = self.here();
            self.patch(jump_end, end);
        }
        self.release(mark);
    }

    fn borrowable_local(&self, expr: ExprId) -> Option<Root> {
        let module = self.module();
        if self.tables(module).linear_exprs.contains_key(&expr) {
            return None;
        }
        match self.tables(module).name_res.get(&expr).copied() {
            Some(NameRes::Local(slot)) => Some(Root::Local(slot)),
            _ => None,
        }
    }

    // ---- patterns ----

    fn initialize_wildcards(&mut self, pat: PatId, span: Span) {
        let module = self.module();
        match self.ast(module).pat(pat).kind.clone() {
            ast::PatKind::Wildcard(_) => {
                if let Some(PatRes::Binding(slot)) = self.tables(module).pat_res.get(&pat) {
                    let mark = self.mark();
                    let unit = self.temp();
                    self.emit(Op::Unit(unit), span);
                    self.emit(Op::Store(Root::Local(*slot), unit), span);
                    self.release(mark);
                }
            }
            ast::PatKind::Tuple(parts) | ast::PatKind::Or(parts) => {
                for part in parts {
                    self.initialize_wildcards(part, span);
                }
            }
            ast::PatKind::Path {
                args: Some(args), ..
            } => {
                for arg in args.args {
                    self.initialize_wildcards(arg.pat, span);
                }
            }
            _ => {}
        }
    }

    /// Emits the tests for one pattern. Every jump pushed onto `fails` goes to
    /// the next arm.
    fn pattern(&mut self, pat: PatId, value: Reg, fails: &mut Vec<usize>, span: Span) {
        let module = self.module();
        match self.ast(module).pat(pat).kind.clone() {
            ast::PatKind::Missing => {}
            ast::PatKind::Wildcard(_) => {
                if let Some(PatRes::Binding(slot)) = self.tables(module).pat_res.get(&pat) {
                    self.emit(Op::Store(Root::Local(*slot), value), span);
                }
            }
            ast::PatKind::LitInt(n) => {
                let mark = self.mark();
                let expected = self.temp();
                let same = self.temp();
                self.emit(Op::Int(expected, n), span);
                self.emit(Op::Eq(same, value, expected), span);
                fails.push(self.emit(Op::JumpIfFalse(same, 0), span));
                self.release(mark);
            }
            ast::PatKind::LitBool(b) => {
                let mark = self.mark();
                let expected = self.temp();
                let same = self.temp();
                self.emit(Op::Bool(expected, b), span);
                self.emit(Op::Eq(same, value, expected), span);
                fails.push(self.emit(Op::JumpIfFalse(same, 0), span));
                self.release(mark);
            }
            ast::PatKind::LitStr(text) => {
                let mark = self.mark();
                let pool = self.program.intern_string(&text);
                let expected = self.temp();
                let same = self.temp();
                self.emit(Op::Str(expected, pool), span);
                self.emit(Op::Eq(same, value, expected), span);
                fails.push(self.emit(Op::JumpIfFalse(same, 0), span));
                self.release(mark);
            }
            ast::PatKind::Range { lo, hi, inclusive } => {
                let mark = self.mark();
                let bound = self.temp();
                let test = self.temp();
                self.emit(Op::Int(bound, lo), span);
                self.emit(Op::Ge(test, value, bound), span);
                fails.push(self.emit(Op::JumpIfFalse(test, 0), span));
                self.emit(Op::Int(bound, hi), span);
                let op = if inclusive {
                    Op::Le(test, value, bound)
                } else {
                    Op::Lt(test, value, bound)
                };
                self.emit(op, span);
                fails.push(self.emit(Op::JumpIfFalse(test, 0), span));
                self.release(mark);
            }
            ast::PatKind::Tuple(elems) => {
                let mark = self.mark();
                for (index, elem) in elems.iter().enumerate() {
                    let part = self.temp();
                    self.emit(Op::Project(part, value, index as u32), span);
                    self.pattern(*elem, part, fails, span);
                }
                self.release(mark);
            }
            ast::PatKind::Or(alts) => {
                // Each alternative that matches jumps to the shared body.
                let mut hits = Vec::new();
                let mut last_fails = Vec::new();
                for (index, alt) in alts.iter().enumerate() {
                    let mut alt_fails = Vec::new();
                    self.pattern(*alt, value, &mut alt_fails, span);
                    if index + 1 == alts.len() {
                        last_fails = alt_fails;
                    } else {
                        hits.push(self.emit(Op::Jump(0), span));
                        let next = self.here();
                        for fail in alt_fails {
                            self.patch(fail, next);
                        }
                    }
                }
                fails.extend(last_fails);
                let body = self.here();
                for hit in hits {
                    self.patch(hit, body);
                }
            }
            ast::PatKind::Path { args, .. } => {
                match self.tables(module).pat_res.get(&pat).cloned() {
                    Some(PatRes::Binding(slot)) => {
                        self.emit(Op::Store(Root::Local(slot), value), span);
                    }
                    Some(PatRes::Variant { enm, variant }) => {
                        let mark = self.mark();
                        let test = self.temp();
                        self.emit(Op::IsVariant(test, value, enm, variant), span);
                        fails.push(self.emit(Op::JumpIfFalse(test, 0), span));
                        if let Some(pat_args) = args {
                            for (index, arg) in pat_args.args.iter().enumerate() {
                                let part = self.temp();
                                self.emit(Op::Project(part, value, index as u32), span);
                                self.pattern(arg.pat, part, fails, span);
                            }
                        }
                        self.release(mark);
                    }
                    Some(PatRes::Struct { fields, .. }) => {
                        let mark = self.mark();
                        for (index, sub) in fields {
                            let part = self.temp();
                            self.emit(Op::Project(part, value, index), span);
                            self.pattern(sub, part, fails, span);
                        }
                        self.release(mark);
                    }
                    Option::None => {}
                }
            }
        }
    }

    /// A `let` pattern, which the checker proved cannot fail.
    fn bind(&mut self, pat: PatId, value: Reg, span: Span) {
        let module = self.module();
        match self.ast(module).pat(pat).kind.clone() {
            ast::PatKind::Wildcard(_) => {
                if let Some(PatRes::Binding(slot)) = self.tables(module).pat_res.get(&pat) {
                    self.emit(Op::Store(Root::Local(*slot), value), span);
                }
            }
            ast::PatKind::Missing => {}
            ast::PatKind::Tuple(elems) => {
                let mark = self.mark();
                for (index, elem) in elems.iter().enumerate() {
                    let part = self.temp();
                    self.emit(Op::Project(part, value, index as u32), span);
                    self.bind(*elem, part, span);
                }
                self.release(mark);
            }
            ast::PatKind::Path { .. } => match self.tables(module).pat_res.get(&pat).cloned() {
                Some(PatRes::Binding(slot)) => {
                    self.emit(Op::Store(Root::Local(slot), value), span);
                }
                Some(PatRes::Struct { fields, .. }) => {
                    let mark = self.mark();
                    for (index, sub) in fields {
                        let part = self.temp();
                        self.emit(Op::Project(part, value, index), span);
                        self.bind(sub, part, span);
                    }
                    self.release(mark);
                }
                _ => {}
            },
            _ => {
                if let Some(PatRes::Binding(slot)) = self.tables(module).pat_res.get(&pat) {
                    let slot = *slot;
                    self.emit(Op::Store(Root::Local(slot), value), span);
                }
            }
        }
    }

    // ---- statements ----

    fn stmt(&mut self, stmt: &ast::Stmt) {
        let span = stmt.span;
        let mark = self.mark();
        match &stmt.kind {
            ast::StmtKind::Let { target, value, .. } => {
                let reg = self.expr_temp(*value);
                self.bind(*target, reg, span);
                self.abandon(span);
            }
            ast::StmtKind::Assign { target, op, value } => self.assign(*target, *op, *value, span),
            ast::StmtKind::Expr(expr) => {
                self.expr_temp(*expr);
                self.abandon(span);
            }
            ast::StmtKind::Loop(loop_kind) => self.loop_stmt(loop_kind, span),
            ast::StmtKind::Assert { cond, message } => {
                // A comparison with no message of its own keeps its two sides,
                // so a failure can say what they were — the reference
                // interpreter does the same, and the two texts are gated
                // against each other.
                let compared = match &self.ast(self.module()).expr(*cond).kind {
                    ExprKind::Binary { op, lhs, rhs }
                        if message.is_none() && op.is_comparison() =>
                    {
                        Some((*op, *lhs, *rhs))
                    }
                    _ => Option::None,
                };
                let (cond_reg, sides) = match compared {
                    Some((op, lhs, rhs)) => {
                        // The four pieces of the message sit in consecutive
                        // registers because `Concat` reads a window, so the
                        // operands are compiled straight into their places
                        // rather than compared and then copied.
                        let start = self.temps(4);
                        let lead = self.program.intern_string("assertion failed: ");
                        self.emit(Op::Str(start, lead), span);
                        self.expr(lhs, start + 1);
                        let middle = self.program.intern_string(&format!(" {} ", op.spelling()));
                        self.emit(Op::Str(start + 2, middle), span);
                        self.expr(rhs, start + 3);
                        let reg = self.temp();
                        let compare = match op {
                            BinOp::Eq => Op::Eq(reg, start + 1, start + 3),
                            BinOp::Ne => Op::Ne(reg, start + 1, start + 3),
                            BinOp::Lt => Op::Lt(reg, start + 1, start + 3),
                            BinOp::Le => Op::Le(reg, start + 1, start + 3),
                            BinOp::Gt => Op::Gt(reg, start + 1, start + 3),
                            _ => Op::Ge(reg, start + 1, start + 3),
                        };
                        self.emit(compare, span);
                        (reg, Some(start))
                    }
                    Option::None => (self.expr_temp(*cond), Option::None),
                };
                let pass = self.emit(Op::JumpIfTrue(cond_reg, 0), span);
                // The message is only built when the assertion fails, so its
                // effects and its traps belong to the failing path alone.
                let message_reg = match (message, sides) {
                    (Some(message), _) => self.expr_temp(*message),
                    (Option::None, Some(start)) => {
                        let reg = self.temp();
                        self.emit(Op::Concat(reg, start, 4), span);
                        reg
                    }
                    (Option::None, Option::None) => {
                        let pool = self.program.intern_string("assertion failed");
                        let reg = self.temp();
                        self.emit(Op::Str(reg, pool), span);
                        reg
                    }
                };
                self.emit(Op::Panic(message_reg), span);
                let after = self.here();
                self.patch(pass, after);
            }
        }
        self.release(mark);
    }

    fn assign(&mut self, target: ExprId, op: Option<BinOp>, value: ExprId, span: Span) {
        let module = self.module();
        // Tuple assignment evaluates the whole right side first, then writes
        // left to right.
        if let ExprKind::Tuple(targets) = self.ast(module).expr(target).kind.clone() {
            let source = self.expr_temp(value);
            let clear_mark = self.mark();
            let stale = self.temp();
            self.clear_tuple_target_aliases(&targets, stale, span);
            self.release(clear_mark);
            for (sub, source_path) in self.flatten_tuple_targets(&targets) {
                let (root, path) = self.place_of(sub);
                let source_path = self.program.intern_path(source_path);
                let target_span = self.ast(module).expr(sub).span;
                self.emit(Op::TupleWrite(root, path, source, source_path), target_span);
            }
            return;
        }
        let (root, path) = self.place_of(target);
        let direct = self.program.paths[path as usize].is_empty();
        let new = match op {
            Some(op) => {
                let current = self.temp();
                if direct {
                    self.emit(Op::Load(current, root), span);
                } else {
                    let base = self.temp();
                    self.emit(Op::Load(base, root), span);
                    self.emit(Op::ReadPlace(current, base, path), span);
                }
                let rhs = self.expr_temp(value);
                let dst = self.temp();
                let float = self.is_float(value);
                let compound = match (op, float) {
                    (BinOp::Add, false) => Op::AddInt(dst, current, rhs),
                    (BinOp::Sub, false) => Op::SubInt(dst, current, rhs),
                    (BinOp::Mul, false) => Op::MulInt(dst, current, rhs),
                    (BinOp::Div, false) => Op::DivInt(dst, current, rhs),
                    (BinOp::Rem, false) => Op::RemInt(dst, current, rhs),
                    (BinOp::Add, true) => Op::AddFloat(dst, current, rhs),
                    (BinOp::Sub, true) => Op::SubFloat(dst, current, rhs),
                    (BinOp::Mul, true) => Op::MulFloat(dst, current, rhs),
                    (BinOp::Div, true) => Op::DivFloat(dst, current, rhs),
                    (BinOp::Rem, true) => Op::RemFloat(dst, current, rhs),
                    _ => unreachable!("compound assignment is arithmetic"),
                };
                self.emit(compound, span);
                dst
            }
            Option::None => self.expr_temp(value),
        };
        if direct {
            self.emit(Op::Store(root, new), span);
        } else {
            self.emit(Op::WritePath(root, path, new), span);
        }
    }

    fn flatten_tuple_targets(&self, targets: &[ExprId]) -> Vec<(ExprId, Vec<Proj>)> {
        fn collect(
            compiler: &Compiler<'_>,
            targets: &[ExprId],
            path: &mut Vec<Proj>,
            out: &mut Vec<(ExprId, Vec<Proj>)>,
        ) {
            let module = compiler.module();
            for (index, target) in targets.iter().enumerate() {
                path.push(Proj::Field(index as u32));
                match compiler.ast(module).expr(*target).kind.clone() {
                    ExprKind::Tuple(nested) => collect(compiler, &nested, path, out),
                    _ => out.push((*target, path.clone())),
                }
                path.pop();
            }
        }

        let mut out = Vec::new();
        collect(self, targets, &mut Vec::new(), &mut out);
        out
    }

    fn clear_tuple_target_aliases(&mut self, targets: &[ExprId], stale: Reg, span: Span) {
        let module = self.module();
        for target in targets {
            if let ExprKind::Tuple(nested) = self.ast(module).expr(*target).kind.clone() {
                self.clear_tuple_target_aliases(&nested, stale, span);
                continue;
            }
            if !self.tables(module).linear_exprs.contains_key(target) {
                continue;
            }
            let (root, path) = self.place_of(*target);
            self.emit(Op::TakePlace(stale, root, path), span);
            self.emit(Op::Release(stale), span);
        }
    }

    /// Closes the resources a path leaves behind, newest first. The checker
    /// worked out exactly which ones are live here ([crate::check::linear]).
    fn abandon(&mut self, at: Span) {
        let module = self.module();
        let Some(drops) = self.tables(module).drops.get(&at).cloned() else {
            return;
        };
        let cleanup = drops
            .into_iter()
            .map(|drop| CleanupDrop {
                slot: drop.slot,
                moved: drop.moved,
            })
            .collect();
        let cleanup = self.program.intern_cleanup(cleanup);
        let mark = self.mark();
        let arg = self.temp();
        self.emit(Op::Cleanup(arg, cleanup), at);
        self.release(mark);
    }

    /// Closes every scope down to `depth` — what a jump out of a scope block
    /// owes before it leaves.
    fn exit_scopes(&mut self, depth: u32, span: Span) {
        for _ in depth..self.frame().scopes {
            self.emit(Op::ScopeExit, span);
        }
    }

    fn emit_inout_commit(&mut self, commit: InoutCommit, span: Span) {
        let mark = self.mark();
        let value = self.temp();
        let empty = self.program.intern_path(Vec::new());
        self.emit(
            Op::TakePlace(value, Root::Local(commit.binder), empty),
            span,
        );
        self.emit(Op::TakeWritePath(commit.root, commit.path, value), span);
        self.release(mark);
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

    fn inout_for(&mut self, pat: PatId, iterable: ExprId, body: ExprId, span: Span) {
        let module = self.module();
        let mark = self.mark();
        let (root, collection_path) = self.place_of(iterable);
        let index = self.temp();
        let limit = self.temp();
        let collection = self.temp();
        self.emit(Op::Int(index, 0), span);
        if self.program.paths[collection_path as usize].is_empty() {
            self.emit(Op::Load(collection, root), span);
        } else {
            let base = self.temp();
            self.emit(Op::Load(base, root), span);
            self.emit(Op::ReadPlace(collection, base, collection_path), span);
            self.emit(Op::Release(base), span);
        }
        self.emit(Op::IterLen(limit, collection), span);
        self.emit(Op::Release(collection), span);

        let mut element_path = self.program.paths[collection_path as usize].clone();
        element_path.push(Proj::Index(index));
        let element_path = self.program.intern_path(element_path);
        let Some(PatRes::Binding(binder)) = self.tables(module).pat_res.get(&pat) else {
            unreachable!("a mutating iteration binder survived checking without one slot")
        };
        let binder = *binder;
        let commit = InoutCommit {
            root,
            path: element_path,
            binder,
        };

        let top = self.here();
        let exit = self.emit(Op::JumpIfIntGe(index, limit, 0), span);
        let item = self.temp();
        self.emit(Op::TakePlace(item, root, element_path), span);
        self.emit(Op::TakeStore(Root::Local(binder), item), span);

        let scopes = self.frame().scopes;
        self.frame().loops.push(LoopCtx {
            scopes,
            breaks: Vec::new(),
            continues: Vec::new(),
            inout: Some(commit),
        });
        let scratch = self.temp();
        self.expr(body, scratch);
        if !matches!(self.ast(module).expr(body).kind, ExprKind::Block(_)) {
            self.abandon(self.ast(module).expr(body).span);
        }
        let ctx = self.frame().loops.pop().expect("loop");

        let step = self.here();
        self.emit_inout_commit(commit, span);
        self.emit(Op::IncrementInt(index, top), span);

        let break_step = self.here();
        self.emit_inout_commit(commit, span);
        let break_exit = self.emit(Op::Jump(0), span);

        let end = self.here();
        self.patch(exit, end);
        self.patch(break_exit, end);
        for jump in ctx.breaks {
            self.patch(jump, break_step);
        }
        for jump in ctx.continues {
            self.patch(jump, step);
        }
        self.release(mark);
    }

    fn loop_stmt(&mut self, loop_kind: &ast::LoopKind, span: Span) {
        match loop_kind {
            ast::LoopKind::Iter {
                inout,
                pat,
                iterable,
                body,
            } => {
                if *inout {
                    self.inout_for(*pat, *iterable, *body, span);
                    return;
                }
                let module = self.module();
                let literal_range = matches!(
                    self.ast(module).expr(*iterable).kind,
                    ExprKind::Range { .. }
                );
                let is_range = matches!(
                    self.tables(module).expr_tys.get(iterable),
                    Some(Ty::Struct(id, _)) if *id == self.checked.world.range
                );
                // Only the tombstoned containers have positions the cursor has
                // to step past ([ADR-0095], [ADR-0097]).
                let tombstoned = matches!(
                    self.tables(module).expr_tys.get(iterable),
                    Some(Ty::Map(_, _) | Ty::Set(_))
                );
                let index = self.temp();
                let limit = self.temp();
                let item = self.temp();
                let collection = self.tables(module).iter_slots[iterable];
                let linear = self.tables(module).linear_exprs.contains_key(iterable);
                let limit_kind = if is_range {
                    if literal_range {
                        let (start, end, is_inclusive) = self.range(*iterable, span);
                        self.emit(Op::Dup(index, start), span);
                        self.emit(Op::Dup(limit, end), span);
                        if is_inclusive {
                            LoopLimit::Inclusive
                        } else {
                            LoopLimit::Exclusive
                        }
                    } else {
                        let inclusive = self.temp();
                        self.expr(*iterable, collection);
                        self.emit(Op::Project(index, collection, 0), span);
                        self.emit(Op::Project(limit, collection, 1), span);
                        self.emit(Op::Project(inclusive, collection, 2), span);
                        LoopLimit::Dynamic(inclusive)
                    }
                } else {
                    self.expr(*iterable, collection);
                    self.emit(Op::Int(index, 0), span);
                    self.emit(Op::IterLen(limit, collection), span);
                    LoopLimit::Exclusive
                };

                let top = self.here();
                let test = self.temp();
                let mut exits = Vec::new();
                // The cursor moves before the limit is tested, because
                // stepping past a trailing tombstone is what ends the loop.
                if tombstoned {
                    self.emit(Op::IterAdvance(index, collection), span);
                }
                match limit_kind {
                    LoopLimit::Exclusive => {
                        exits.push(self.emit(Op::JumpIfIntGe(index, limit, 0), span));
                    }
                    LoopLimit::Inclusive => {
                        self.emit(Op::Lt(test, index, limit), span);
                        let before_limit = self.emit(Op::JumpIfTrue(test, 0), span);
                        self.emit(Op::Eq(test, index, limit), span);
                        exits.push(self.emit(Op::JumpIfFalse(test, 0), span));
                        let enter = self.here();
                        self.patch(before_limit, enter);
                    }
                    LoopLimit::Dynamic(inclusive) => {
                        self.emit(Op::Lt(test, index, limit), span);
                        let before_limit = self.emit(Op::JumpIfTrue(test, 0), span);
                        self.emit(Op::Eq(test, index, limit), span);
                        exits.push(self.emit(Op::JumpIfFalse(test, 0), span));
                        exits.push(self.emit(Op::JumpIfFalse(inclusive, 0), span));
                        let enter = self.here();
                        self.patch(before_limit, enter);
                    }
                }
                if is_range {
                    self.emit(Op::Dup(item, index), span);
                } else if linear {
                    self.emit(Op::IterTake(item, collection, index), span);
                } else {
                    self.emit(Op::IterElem(item, collection, index), span);
                }
                self.bind(*pat, item, span);

                let scopes = self.frame().scopes;
                self.frame().loops.push(LoopCtx {
                    scopes,
                    breaks: Vec::new(),
                    continues: Vec::new(),
                    inout: None,
                });
                let scratch = self.temp();
                self.expr(*body, scratch);
                if !matches!(self.ast(module).expr(*body).kind, ExprKind::Block(_)) {
                    self.abandon(self.ast(module).expr(*body).span);
                }
                let ctx = self.frame().loops.pop().expect("loop");

                let step = self.here();
                // The step past the last element of an inclusive range ending
                // at `Int.MAX` is the one that would overflow, and it is also
                // the one after which there is nothing left to do.
                let done = match limit_kind {
                    LoopLimit::Exclusive => None,
                    LoopLimit::Inclusive => {
                        let reached = self.temp();
                        self.emit(Op::Eq(reached, index, limit), span);
                        Some(self.emit(Op::JumpIfTrue(reached, 0), span))
                    }
                    LoopLimit::Dynamic(inclusive) => {
                        let exclusive = self.emit(Op::JumpIfFalse(inclusive, 0), span);
                        let reached = self.temp();
                        self.emit(Op::Eq(reached, index, limit), span);
                        let done = self.emit(Op::JumpIfTrue(reached, 0), span);
                        let increment = self.here();
                        self.patch(exclusive, increment);
                        Some(done)
                    }
                };
                match limit_kind {
                    LoopLimit::Exclusive => {
                        self.emit(Op::IncrementInt(index, top), span);
                    }
                    LoopLimit::Inclusive | LoopLimit::Dynamic(_) => {
                        let one = self.temp();
                        self.emit(Op::Int(one, 1), span);
                        self.emit(Op::AddInt(index, index, one), span);
                        self.emit(Op::Jump(top), span);
                    }
                }
                let end = self.here();
                for exit in exits {
                    self.patch(exit, end);
                }
                if let Some(jump) = done {
                    self.patch(jump, end);
                }
                for jump in ctx.breaks {
                    self.patch(jump, end);
                }
                for jump in ctx.continues {
                    self.patch(jump, step);
                }
            }
            ast::LoopKind::While {
                condition: cond,
                body,
            } => {
                let top = self.here();
                let mark = self.mark();
                let test = self.expr_temp(*cond);
                self.release(mark);
                let exit = self.emit(Op::JumpIfFalse(test, 0), span);
                let scopes = self.frame().scopes;
                self.frame().loops.push(LoopCtx {
                    scopes,
                    breaks: Vec::new(),
                    continues: Vec::new(),
                    inout: None,
                });
                let scratch = self.temp();
                self.expr(*body, scratch);
                if !matches!(self.ast(self.module()).expr(*body).kind, ExprKind::Block(_)) {
                    self.abandon(self.ast(self.module()).expr(*body).span);
                }
                let ctx = self.frame().loops.pop().expect("loop");
                self.emit(Op::Jump(top), span);
                let end = self.here();
                self.patch(exit, end);
                for jump in ctx.breaks {
                    self.patch(jump, end);
                }
                for jump in ctx.continues {
                    self.patch(jump, top);
                }
            }
            ast::LoopKind::Infinite { body } => {
                let top = self.here();
                let scopes = self.frame().scopes;
                self.frame().loops.push(LoopCtx {
                    scopes,
                    breaks: Vec::new(),
                    continues: Vec::new(),
                    inout: None,
                });
                let scratch = self.temp();
                self.expr(*body, scratch);
                if !matches!(self.ast(self.module()).expr(*body).kind, ExprKind::Block(_)) {
                    self.abandon(self.ast(self.module()).expr(*body).span);
                }
                let ctx = self.frame().loops.pop().expect("loop");
                self.emit(Op::Jump(top), span);
                let end = self.here();
                for jump in ctx.breaks {
                    self.patch(jump, end);
                }
                for jump in ctx.continues {
                    self.patch(jump, top);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project;

    fn compile_source(source: &str) -> Program {
        let module = project::analyze_source("main", "main.wzi", source.to_string());
        assert!(module.syntax_diagnostics().is_empty());
        let modules = project::with_prelude(vec![module]);
        let checked = project::check_modules(&modules, 0);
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
    fn instruction_scalar_facts_do_not_leak_between_reused_temporaries() {
        let program = compile_source(include_str!(
            "../../tests/fixtures/embedded/programs/vm/native_wrapper_projection_uses_pointwise_scalar_proof-01.wzi"
        ));
        let mut scalar_field = false;
        let mut object_wrapper = false;
        for body in &program.bodies {
            assert_eq!(body.code.len(), body.scalar_results.len());
            for (op, scalar) in body.code.iter().zip(&body.scalar_results) {
                if matches!(op, Op::Project(_, _, 0) | Op::TakeProject(_, _, 0)) {
                    scalar_field |= *scalar == Some(ScalarType::Int);
                    object_wrapper |= scalar.is_none();
                }
            }
        }
        assert!(scalar_field);
        assert!(object_wrapper);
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
}
