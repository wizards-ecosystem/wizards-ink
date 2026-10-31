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

mod bodies;
mod call_plans;
mod calls;
mod emit;
mod expressions;
mod loops;
mod patterns;
mod places;
mod statements;
mod values;
mod walk;

use std::collections::HashMap;

use crate::ast::{self, ExprId, ExprKind, PatId};
use crate::check::traits::TraitSet;
use crate::check::types::{FnId, ModuleId, Ty};
use crate::check::{Checked, ModuleTables, NameRes};
use crate::interp::ModuleUnit;
use crate::numeric::{IntKind, NumKind, NumOp};
use crate::span::Span;
use crate::vm::code::{
    BodyId, BuiltinDeclaration, CaptureDecl, CleanupDrop, CleanupPlan, FailureMetadata,
    Mode as OperandMode, Op, Operand, OwnershipClass, ParamMode, Place, Program, Proj, Reg, Root,
    ScalarType,
};

struct LoopContext {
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
    acquisitions: Vec<crate::vm::memory::Acquisition>,
    result_contexts: HashMap<Reg, u32>,
    pattern_alternatives: HashMap<PatId, Reg>,
    loops: Vec<LoopContext>,
    /// Open scopes, innermost last, each with the slots live when it opened.
    scopes: Vec<Vec<u32>>,
}

#[derive(Clone, Copy)]
enum ScalarState {
    Unknown,
    Exact(ScalarType),
    Mixed,
}

struct Compiler<'checked> {
    checked: &'checked Checked,
    units: &'checked [ModuleUnit<'checked>],
    program: Program,
    /// Every interned plan, so an emit finds its plan without a scan.
    plans: HashMap<CleanupPlan, u32>,
    paths: HashMap<Vec<Proj>, u32>,
    frames: Vec<FrameBuilder>,
    work: Vec<walk::Step<'checked>>,
    pending: Vec<bodies::Pending>,
    closures: HashMap<(u32, u32, bool), BodyId>,
    defaults: HashMap<(u32, u32, bool), BodyId>,
    lexical_fns: HashMap<(ModuleId, ExprId), FnId>,
}

impl<'checked> Compiler<'checked> {
    fn module(&self) -> ModuleId {
        self.current_frame().module
    }

    fn current_frame(&self) -> &FrameBuilder {
        self.frames.last().expect("a body is being compiled")
    }

    fn ast(&self, module: ModuleId) -> &'checked ast::Module {
        self.units[module.0 as usize - crate::check::world::STD_MODULES].ast
    }

    fn expr_span(&self, expr: ExprId) -> Span {
        self.ast(self.module()).expr(expr).span
    }

    fn tables(&self, module: ModuleId) -> &'checked ModuleTables {
        self.checked.tables(module)
    }

    /// The ownership plan of the body being compiled.
    fn ownership(&self) -> crate::check::Ownership<'checked> {
        let frame = self.current_frame();
        self.checked.ownership(frame.module, frame.copy_variant)
    }

    fn frame(&mut self) -> &mut FrameBuilder {
        self.frames.last_mut().expect("a body is being compiled")
    }

    /// Where a capture lives in the current body: a spawned body's linear
    /// captures live in the slots they moved into.
    fn capture_root(&self, index: u32) -> Root {
        let frame = self.current_frame();
        match frame
            .entry_captures
            .iter()
            .find(|(capture, _)| *capture == index)
        {
            Some((_, slot)) => Root::Local(*slot),
            None => Root::Capture(index),
        }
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

    fn copy_bounds(&self, copy_variant: Option<FnId>) -> Option<&'checked [TraitSet]> {
        copy_variant.and_then(|function| self.checked.copy_bounds(function))
    }

    fn move_all_into(&mut self, start: Reg, values: Vec<Reg>, span: Span) {
        for (index, value) in values.into_iter().enumerate() {
            self.move_into(start + index as u32, value, span);
        }
    }

    fn move_into(&mut self, dst: Reg, src: Reg, span: Span) {
        if dst != src {
            self.emit(
                Op::Assign(dst, Operand::new(Root::Local(src), OperandMode::Move)),
                span,
            );
        }
    }

    fn source_mode(&self, expr: ExprId) -> OperandMode {
        moved_or_copied(self.ownership().linear_expr(expr))
    }

    fn resolved_name(&mut self, expr: ExprId, dst: Reg, span: Span) {
        let module = self.module();
        let Some(res) = self.tables(module).name_res.get(&expr).copied() else {
            unreachable!("an unresolved name never survives checking")
        };
        let mode = self.source_mode(expr);
        let op = match res {
            NameRes::Local(slot) => Op::Load(dst, Operand::new(Root::Local(slot), mode)),
            NameRes::Capture(index) => Op::Load(dst, Operand::new(self.capture_root(index), mode)),
            NameRes::Const(id) => Op::ConstRef(dst, id),
            NameRes::Fn(id) => Op::FnRef(dst, id),
            NameRes::Builtin(id) => Op::BuiltinRef(dst, id),
            NameRes::Variant(enm, index) => Op::VariantRef(dst, enm, index),
            NameRes::StructCtor(id) => Op::StructCtorRef(dst, id),
        };
        self.emit(op, span);
    }

    fn jump_unless_some(&mut self, value: Reg, span: Span) -> usize {
        let option = self.checked.world.option;
        let is_some = self.temp();
        self.emit(Op::IsVariant(is_some, value, option, 0), span);
        self.emit(Op::JumpIfFalse(is_some, 0), span)
    }

    fn borrow_payload(&mut self, value: Reg, span: Span) -> Reg {
        let payload = self.temp();
        self.copy_ownership(payload, value);
        self.emit_field(payload, value, OperandMode::Borrow, 0, span);
        payload
    }

    fn join_optional(&mut self, expr: ExprId, dst: Reg, none_jump: usize, span: Span) {
        self.rewrap_optional(expr, dst, span);
        let to_end = self.emit(Op::Jump(0), span);
        let none_at = self.here();
        self.patch(none_jump, none_at);
        self.emit(Op::None(dst), span);
        let end = self.here();
        self.patch(to_end, end);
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
                Op::Some(dst, Operand::new(Root::Local(dst), OperandMode::Move)),
                span,
            );
        }
    }

    fn dispose_residue(&mut self, slot: Reg, moved: Vec<Vec<u32>>, span: Span) {
        let plan = self.intern_plan(CleanupPlan::scope(vec![CleanupDrop { slot, moved }]));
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

    fn expr_ty(&self, expr: ExprId) -> Option<&'checked Ty> {
        let module = self.module();
        self.tables(module).expr_tys.get(&expr)
    }

    fn pat_ty(&self, pat: PatId) -> Option<&'checked Ty> {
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

    /// Closes the resources a path leaves behind, newest first. The checker
    /// worked out exactly which ones are live here ([crate::check::linear]).
    fn abandon_unless_block(&mut self, expr: ExprId) {
        if !matches!(self.ast(self.module()).expr(expr).kind, ExprKind::Block(_)) {
            self.abandon(self.expr_span(expr));
        }
    }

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
        let cleanup = self.intern_plan(CleanupPlan::scope(entries));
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
        let cleanup = self.intern_plan(CleanupPlan::scope(entries));
        let mark = self.mark();
        let arg = self.temp();
        if !discard && ownership.linear_expr(expr) {
            let continuation = self.scope_plan(at);
            let mut remaining = self.program.cleanups[continuation as usize].entries.clone();
            if !remaining.iter().any(|drop| drop.slot == value) {
                remaining.insert(0, CleanupDrop::intact(value));
            }
            let resume = self.intern_plan(CleanupPlan::scope(remaining.clone()));
            let mut active = self.program.cleanups[cleanup as usize].entries.clone();
            if !active.iter().any(|drop| drop.slot == value) {
                active.insert(0, CleanupDrop::intact(value));
            }
            for drop in remaining {
                if !active.iter().any(|owned| owned.slot == drop.slot) {
                    active.push(drop);
                }
            }
            let pending = self.intern_plan(CleanupPlan::pending_call(active, resume));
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
                Operand::new(Root::Local(commit.binder), OperandMode::Move),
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

/// Compiles a whole checked program.
pub fn compile(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
) -> Result<Program, crate::interp::ExecutionError> {
    crate::interp::validate_execution(checked, units)?;
    compile_validated(checked, units)
}

fn is_scalar_ty(ty: &Ty) -> bool {
    scalar_type(ty).is_some()
}

fn moved_or_copied(moved: bool) -> OperandMode {
    if moved {
        OperandMode::Move
    } else {
        OperandMode::Copy
    }
}

fn compile_validated(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
) -> Result<Program, crate::interp::ExecutionError> {
    let mut program = lower(checked, units)?;
    validate_enum_variant_arities(checked, &program)?;
    crate::vm::verify::verify(&program)?;
    crate::vm::memory::optimize(&mut program);
    validate_enum_variant_arities(checked, &program)?;
    crate::vm::verify::verify(&program)?;
    Ok(program)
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

fn lower(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
) -> Result<Program, crate::interp::ExecutionError> {
    // The checker adds the prelude to what it checks whether or not a caller
    // did, so a caller that then runs the program is one module short of the
    // code it compiled: a silent index off the end, once.
    assert_eq!(
        units.len(),
        checked.module_tables.len(),
        "every module the checker saw needs a unit to run: assemble the program with `project::with_prelude`"
    );
    let mut compiler = new_compiler(checked, units)?;
    compiler.reserve_checked_bodies();
    compiler.compile_pending_bodies();
    // Copy function bodies come after every body the first pass reserved; a Copy
    // default body was reserved there when a Copy call first filled it.
    compiler.reserve_copy_bodies();
    compiler.compile_pending_bodies();
    compiler.program.finish_places();
    crate::vm::memory::annotate_vacancies(&mut compiler.program, &mut compiler.plans);
    compiler.program.complete_failure_metadata();
    Ok(compiler.program)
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

fn new_compiler<'checked>(
    checked: &'checked Checked,
    units: &'checked [ModuleUnit<'checked>],
) -> Result<Compiler<'checked>, crate::interp::ExecutionError> {
    Ok(Compiler {
        checked,
        units,
        program: Program {
            paths: vec![Vec::new()],
            enum_variant_arities: enum_variant_arities(checked)?,
            builtins: checked
                .world
                .builtins
                .iter()
                .map(|builtin| BuiltinDeclaration {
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
    })
}

fn enum_variant_arities(checked: &Checked) -> Result<Vec<Vec<u32>>, crate::interp::ExecutionError> {
    checked
        .world
        .enums
        .iter()
        .map(|info| {
            info.variants
                .iter()
                .map(|(_, payload)| {
                    u32::try_from(payload.len()).map_err(|_| {
                        crate::interp::ExecutionError::InvalidBytecode {
                            body: None,
                            pc: None,
                            invariant: "enum payload arities fit the bytecode representation",
                        }
                    })
                })
                .collect()
        })
        .collect::<Result<_, _>>()
}

fn param_mode(inout: bool, read: bool) -> ParamMode {
    if inout {
        ParamMode::Inout
    } else if read {
        ParamMode::Read
    } else {
        ParamMode::ByValue
    }
}

#[cfg(test)]
mod tests;
