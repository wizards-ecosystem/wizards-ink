//! Typed AST to bytecode: a checker slot is a register, and temporaries stack above the slots.
//! Evaluation order: receiver, arguments in source order, defaults in parameter order.

mod bodies;
mod call_plans;
mod calls;
mod emit;
mod expressions;
mod instances;
mod loops;
mod patterns;
mod places;
mod statements;
mod values;
mod walk;

use std::collections::HashMap;

use crate::ast::{self, ExprKind};
use crate::check::traits::TraitSet;
use crate::check::types::Ty;
use crate::check::world::CleanupHold;
use crate::check::{Checked, ModuleTables, NameRes};
use crate::interp::ModuleUnit;
use crate::mono::Unit;
use wizexec::interp::ExecutionError;
use wizir::code::{
    BodyId, BuiltinDeclaration, CaptureDecl, CleanupDrop, CleanupPlan, ConformanceDecl,
    FailureMetadata, Mode as OperandMode, Op, Operand, OwnershipClass, ParamMode, Place, Program,
    Proj, Reg, Root, ScalarType, Shape, Type, TypeId, Types,
};
use wizir::ids::Close;
use wizir::ids::{BuiltinId, ConstId, FnId, ModuleId};
use wizir::ids::{ExprId, PatId, Site};
use wizir::numeric::{IntKind, NumKind, NumOp};
use wizir::span::Span;

struct LoopContext {
    /// Open scopes when the loop started, which `break` closes down to.
    scopes: u32,
    /// The first temporary register of the loop's body, whose held temporaries `break` releases.
    temps: Reg,
    breaks: Vec<usize>,
    continues: Vec<usize>,
}

/// An evaluated temporary that may reach a channel, from the end of its expression until the
/// temporary stack frees it: an exit in between releases it in lexical order ([ADR-0209]).
#[derive(Clone, Copy)]
struct HeldTemp {
    reg: Reg,
    /// Where its expression ended: an owner acquired at or after it is newer.
    stamp: usize,
    /// Open scopes when its expression ended.
    scopes: u32,
    /// Whether its type holds a channel, not only a type parameter tested at run time.
    lexical: bool,
}

#[derive(Clone, Copy)]
enum LoopLimit {
    Exclusive,
    Inclusive,
    Dynamic(Reg),
    Descending,
}

/// The code being built for one body.
struct FrameBuilder {
    failure_metadata: FailureMetadata,
    module: ModuleId,
    /// The checker's key for this body's cleanup plans: a closure's expression, or the body itself.
    body: ExprId,
    param_bounds: Vec<TraitSet>,
    captures: Vec<CaptureDecl>,
    /// Linear captures of a spawned body and the slots they move into first.
    entry_captures: Vec<(u32, u32)>,
    slot_ownership: Vec<OwnershipClass>,
    slot_types: Vec<TypeId>,
    /// What the body returns.
    result_type: TypeId,
    /// A function's first dictionary register; a closure carries its dictionaries as first captures.
    dictionaries: Option<u32>,
    lexical_fn: Option<FnId>,
    code: Vec<Op>,
    spans: Vec<Span>,
    /// Registers `0..slots` are the checker's local slots.
    next_temp: u32,
    max_reg: u32,
    current_scalar_types: Vec<Option<ScalarType>>,
    #[expect(
        clippy::option_option,
        reason = "outer: whether a hint is set; inner: the scalar it names, or none"
    )]
    scalar_hints: Vec<Option<Option<ScalarType>>>,
    /// The boxed type a declared register's next write narrows to.
    boxed_hints: Vec<Option<TypeId>>,
    annotations: Vec<Option<TypeId>>,
    result_ownership: Vec<OwnershipClass>,
    /// The class each register's writes declare; a temporary has none until its producer notes one.
    ownership: Vec<Option<OwnershipClass>>,

    unwind: Vec<u32>,
    site_plans: HashMap<Site, u32>,
    acquisitions: Vec<wizir::memory::Acquisition>,
    /// Per register, its latest acquisition, a binding's taking precedence over a later write.
    acquired: HashMap<Reg, wizir::memory::Acquisition>,
    /// Per register, the instruction that first writes it.
    first_writes: HashMap<Reg, usize>,
    result_contexts: HashMap<Reg, u32>,
    /// Temporaries being evaluated whose value may reach a channel, so an unwind releases them
    /// in its sequence ([ADR-0209]).
    held_results: HashMap<Reg, u32>,
    /// Where each such temporary is written: an owner from that instruction on.
    held_temps: Vec<(usize, Reg)>,
    /// Held temporaries evaluated and not yet freed by their consumer, oldest first.
    evaluated: Vec<HeldTemp>,
    /// `inout` places inside a resource, whose `close` sees them as they were if the call fails.
    closed_places: Vec<Place>,
    /// `inout` places whose value may reach a channel, so a held owner releases them in order.
    channel_places: Vec<Place>,
    pattern_alternatives: HashMap<PatId, Reg>,
    /// Cell slots' loan registers while their match guard is evaluated.
    guard_cells: Vec<(Reg, Reg)>,
    loops: Vec<LoopContext>,
    /// Open scopes, innermost last, each with the slots live when it opened.
    scopes: Vec<Vec<u32>>,
    /// Per slot, the register that keeps a copy to the block's end when the slot's value
    /// reaches a channel at its last use ([ADR-0209]).
    shadows: Vec<Option<Reg>>,
    holds_channels: bool,
}

impl FrameBuilder {
    fn acquire(&mut self, event: wizir::memory::Acquisition) {
        self.acquisitions.push(event);
        let latest = self.acquired.entry(event.reg).or_insert(event);
        if event.binding || !latest.binding {
            *latest = event;
        }
    }

    /// The first register past the checker's slots and their shadows.
    fn temps_start(&self) -> Reg {
        (self.shadows.len() + self.shadows.iter().flatten().count()) as Reg
    }
}

/// Where an instruction comes from: its position, and the node whose unwind plan it takes, if any.
#[derive(Clone, Copy)]
struct At {
    span: Span,
    site: Option<Site>,
}

impl At {
    /// A position that takes no unwind plan: a body's entry and exit, or an update's labelled field.
    fn position(span: Span) -> Self {
        Self { span, site: None }
    }
}

struct Compiler<'checked> {
    checked: &'checked Checked,
    units: &'checked [ModuleUnit<'checked>],
    program: Program,
    movable_inouts: Vec<Vec<Reg>>,
    plans: HashMap<CleanupPlan, u32>,
    paths: HashMap<Vec<Proj>, u32>,
    frames: Vec<FrameBuilder>,
    work: Vec<walk::Step<'checked>>,
    pending: Vec<bodies::Pending>,
    closures: HashMap<(u32, u32, Option<Unit>), BodyId>,
    defaults: HashMap<(u32, u32, Option<Unit>), BodyId>,
    /// How many closure bodies each closure site has so far.
    closure_instances: HashMap<(u32, wizir::ids::ClosureId), u32>,
    lexical_fns: HashMap<(ModuleId, ExprId), FnId>,
    /// Each checked function and constant something reached, to its id in the program.
    functions: HashMap<FnId, FnId>,
    constants: HashMap<ConstId, ConstId>,
    /// Each world builtin the program uses, to its entry in `program.world.builtins`.
    builtins: HashMap<BuiltinId, BuiltinId>,
    /// The discovered instances a monomorphized program lowers.
    mono: Option<instances::Mono>,
    /// What the body being lowered belongs to.
    instancing: instances::Instancing,
}

impl<'checked> Compiler<'checked> {
    fn builtin(&mut self, id: BuiltinId) -> BuiltinId {
        let next = BuiltinId(self.program.world.builtins.len() as u32);
        *self.builtins.entry(id).or_insert_with(|| {
            self.program.world.builtins.push(BuiltinDeclaration {
                id,
                row: self.checked.world.builtin(id).written,
            });
            next
        })
    }

    /// Points each built-in resource's `close` at the program's table.
    fn bind_builtins(&mut self) {
        let mut structs = std::mem::take(&mut self.program.world.structs);
        for info in &mut structs {
            if let Some(Close::Builtin(id)) = &mut info.close {
                *id = self.builtin(*id);
            }
        }
        self.program.world.structs = structs;
    }

    fn module(&self) -> ModuleId {
        self.frame().module
    }

    fn frame(&self) -> &FrameBuilder {
        self.frames.last().expect("a body is being compiled")
    }

    fn ast(&self, module: ModuleId) -> &'checked ast::Module {
        self.units[module.0 as usize - wizir::language::std_modules()].ast
    }

    fn at(&self, site: Site) -> At {
        At {
            span: self.ast(self.module()).site_span(site),
            site: Some(site),
        }
    }

    fn at_expr(&self, expr: ExprId) -> At {
        self.at(Site::Expr(expr))
    }

    fn tables(&self, module: ModuleId) -> &'checked ModuleTables {
        self.checked.tables(module)
    }

    fn frame_tables(&self) -> &'checked ModuleTables {
        self.tables(self.frame().module)
    }

    fn frame_mut(&mut self) -> &mut FrameBuilder {
        self.frames.last_mut().expect("a body is being compiled")
    }

    fn guard_view(&self, slot: Reg) -> Option<Reg> {
        self.frame()
            .guard_cells
            .iter()
            .find_map(|&(local, view)| (local == slot).then_some(view))
    }

    /// A spawned body's linear captures live in the slots they moved into; an instance's closure
    /// has no dictionaries, which the checker counts as its first captures.
    fn capture_root(&self, index: u32) -> Root {
        let frame = self.frame();
        match frame
            .entry_captures
            .iter()
            .find(|(capture, _)| *capture == index)
        {
            Some((_, slot)) => Root::Local(*slot),
            None => Root::Capture(index - self.dictionary_captures()),
        }
    }

    /// The class of a type of the body being lowered, read at its instance's arguments. A `resource T`
    /// moves at every instance, so its release is a move's where a program can observe one ([ADR-0209]).
    fn ownership_class(&self, module: ModuleId, ty: &Ty, bounds: &[TraitSet]) -> OwnershipClass {
        let closed = self.close(ty);
        let class = self.ownership_of_closed(module, &closed, bounds);
        if class == OwnershipClass::Counted
            && self.checked.world.cleanup_hold(&closed) != CleanupHold::None
            && self.checked.world.is_linear(module, ty, bounds)
        {
            OwnershipClass::Linear
        } else {
            class
        }
    }

    /// How long a binding of a type of the body holds its value past its last use ([ADR-0209]). A value
    /// that moves is held by nothing.
    fn copy_hold(&self, module: ModuleId, ty: &Ty, bounds: &[TraitSet]) -> CleanupHold {
        if self.ownership_class(module, ty, bounds) == OwnershipClass::Counted {
            self.checked.world.cleanup_hold(&self.close(ty))
        } else {
            CleanupHold::None
        }
    }

    /// The class of a type already read where it belongs.
    fn ownership_of_closed(
        &self,
        module: ModuleId,
        ty: &Ty,
        bounds: &[TraitSet],
    ) -> OwnershipClass {
        if is_scalar_ty(ty) {
            OwnershipClass::None
        } else if !self.checked.world.is_linear(module, ty, bounds) {
            OwnershipClass::Counted
        } else if self.checked.world.holds_resource_with_bounds(ty, bounds) {
            OwnershipClass::Resource
        } else {
            OwnershipClass::Linear
        }
    }

    fn move_all_into(&mut self, start: Reg, values: Vec<Reg>, at: At) {
        for (index, value) in values.into_iter().enumerate() {
            self.move_into(start + index as u32, value, at);
        }
    }

    fn move_into(&mut self, dst: Reg, src: Reg, at: At) {
        if dst != src {
            self.emit(
                Op::Assign(dst, Operand::new(Root::Local(src), OperandMode::Move)),
                at,
            );
        }
    }

    /// Whether an expression's value is an owner: linear to the checker, and in an instance linear
    /// at the instance's type too.
    fn owns_result(&self, expr: ExprId) -> bool {
        self.frame_tables().linear_expr(expr)
            && (self
                .instancing
                .theta
                .as_deref()
                .is_none_or(<[Ty]>::is_empty)
                || self.expr_ty(expr).is_none_or(|ty| {
                    self.ownership_class(self.module(), ty, &self.frame().param_bounds)
                        .is_linear()
                }))
    }

    fn source_mode(&self, expr: ExprId) -> OperandMode {
        moved_or_copied(self.frame_tables().linear_expr(expr))
    }

    fn resolved_name(&mut self, expr: ExprId, dst: Reg, at: At) {
        let module = self.module();
        let Some(resolution) = self.tables(module).name_resolutions.get(&expr).copied() else {
            unreachable!("an unresolved name never survives checking")
        };
        let mode = self.source_mode(expr);
        let op = match resolution {
            NameRes::Local(slot) => Op::Load(
                dst,
                Operand::new(Root::Local(self.guard_view(slot).unwrap_or(slot)), mode),
            ),
            NameRes::Capture(index) => Op::Load(dst, Operand::new(self.capture_root(index), mode)),
            NameRes::Const(id) => Op::ConstRef(dst, self.constant(id)),
            NameRes::Fn(id) => Op::FnRef(dst, self.callee_at(expr, id)),
            NameRes::Builtin(id) => Op::BuiltinRef(dst, self.builtin(id)),
            NameRes::Variant(enumeration, index) => Op::VariantRef(dst, enumeration, index),
            NameRes::StructCtor(id) => Op::StructCtorRef(dst, id),
        };
        self.emit(op, at);
    }

    fn jump_unless_some(&mut self, value: Reg, at: At) -> usize {
        let option = self.checked.world.option;
        let is_some = self.temp();
        self.emit(Op::IsVariant(is_some, value, option, 0), at);
        self.emit(Op::JumpIfFalse(is_some, 0), at)
    }

    fn optional_receiver_ty(&self, receiver: ExprId) -> &'checked Ty {
        let Some(Ty::Enum(_, types)) = self.expr_ty(receiver) else {
            unreachable!("checked optional receiver")
        };
        &types[0]
    }

    fn borrow_payload(&mut self, receiver: ExprId, value: Reg, at: At) -> Reg {
        let payload = self.temp();
        self.copy_ownership(payload, value);
        let pc = self.emit_field(payload, value, OperandMode::Borrow, Proj::Payload(0, 0), at);
        self.note_field(pc, self.optional_receiver_ty(receiver));
        payload
    }

    fn join_optional(&mut self, expr: ExprId, dst: Reg, none_jump: usize, at: At) {
        self.rewrap_optional(expr, dst, dst, at);
        let to_end = self.emit(Op::Jump(0), at);
        let none_at = self.here();
        self.patch(none_jump, none_at);
        self.emit(Op::None(dst), at);
        let end = self.here();
        self.patch(to_end, end);
    }

    /// Whether an optional access's result is its payload as it stands, already optional.
    fn flattens(&self, expr: ExprId) -> bool {
        self.tables(self.module())
            .opt_flatten
            .get(&expr)
            .copied()
            .unwrap_or(false)
    }

    fn rewrap_optional(&mut self, expr: ExprId, dst: Reg, payload: Reg, at: At) {
        if !self.flattens(expr) {
            self.emit(
                Op::Some(dst, Operand::new(Root::Local(payload), OperandMode::Move)),
                at,
            );
        }
    }

    /// Whether what is left of a value the checker moved out of is an owner to clean: in an
    /// instance, only when the register's class there is linear.
    fn owns_residue(&self, reg: Reg) -> bool {
        self.instancing
            .theta
            .as_deref()
            .is_none_or(<[Ty]>::is_empty)
            || self
                .frame()
                .ownership
                .get(reg as usize)
                .copied()
                .flatten()
                .is_some_and(OwnershipClass::is_linear)
    }

    fn dispose_residue(&mut self, slot: Reg, moved: Vec<Vec<u32>>, at: At) {
        if !self.owns_residue(slot) {
            return;
        }
        self.emit_cleanup(
            vec![CleanupDrop {
                moved,
                ..self.owner(slot)
            }],
            at,
        );
    }

    fn is_float(&self, expr: ExprId) -> bool {
        let module = self.module();
        self.tables(module).float_exprs.contains(&expr)
    }

    fn expr_ty(&self, expr: ExprId) -> Option<&'checked Ty> {
        let module = self.module();
        self.tables(module).expr_tys.get(&expr)
    }

    fn expr_type(&mut self, module: ModuleId, expr: ExprId) -> TypeId {
        let ty = self
            .tables(module)
            .expr_tys
            .get(&expr)
            .expect("the checker types every body");
        self.type_of(ty)
    }

    fn pat_ty(&self, pat: PatId) -> Option<&'checked Ty> {
        let module = self.module();
        self.tables(module).pat_tys.get(&pat)
    }

    /// The domain a numeric operator computes in, when it is not the dedicated `Int` or `Float` form.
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

    fn abandon_unless_block(&mut self, expr: ExprId) {
        if !matches!(self.ast(self.module()).expr(expr).kind, ExprKind::Block(_)) {
            self.abandon(Site::Expr(expr));
        }
    }

    /// Closes the resources a path leaves behind, newest first ([`crate::check::linear`]).
    fn abandon(&mut self, site: Site) {
        let open = self.frame_mut().scopes.len() as u32;
        self.leave_scopes(site, open, Vec::new());
    }

    /// The held temporaries an exit leaves behind, those from register `first` on, newest first.
    fn left_temps(&self, first: Reg) -> Vec<HeldTemp> {
        self.frame()
            .evaluated
            .iter()
            .rev()
            .filter(|temp| temp.reg >= first)
            .copied()
            .collect()
    }

    /// Each scope above `depth` closes after what it acquired and before what it found live; the
    /// `left` temporaries close with the scope that evaluated them, among its owners by age.
    fn leave_scopes(&mut self, site: Site, depth: u32, mut left: Vec<HeldTemp>) {
        let at = self.at(site);
        let open = self.frame_mut().scopes.len();
        let drops = self.frame_tables().drops(self.frame().body, site);
        if drops.is_none() && left.is_empty() {
            for _ in depth as usize..open {
                self.emit(Op::ScopeExit, at);
            }
            return;
        }
        let planned = drops.is_some();
        let mut entries: Vec<CleanupDrop> = drops
            .into_iter()
            .flatten()
            .filter_map(|drop| self.owner_drop(drop))
            .collect();
        for scope in (depth as usize..open).rev() {
            let found = self.frame_mut().scopes[scope].clone();
            let (inner, outer): (Vec<_>, Vec<_>) = entries
                .into_iter()
                .partition(|drop| !found.contains(&drop.slot));
            let (held, rest): (Vec<_>, Vec<_>) = left
                .into_iter()
                .partition(|temp| temp.scopes as usize > scope);
            let inner = self.with_temps(inner, held);
            if !inner.is_empty() {
                self.emit_cleanup(inner, at);
            }
            self.emit(Op::ScopeExit, at);
            entries = outer;
            left = rest;
        }
        let entries = self.with_temps(entries, left);
        if planned || !entries.is_empty() {
            self.emit_cleanup(entries, at);
        }
    }

    /// The owners `drops`, newest first, with each held temporary placed before the owners
    /// acquired before its expression ended.
    fn with_temps(&mut self, drops: Vec<CleanupDrop>, temps: Vec<HeldTemp>) -> Vec<CleanupDrop> {
        if temps.is_empty() {
            return drops;
        }
        let frame = self.frame_mut();
        frame.holds_channels |= temps.iter().any(|temp| temp.lexical);
        let temps = temps
            .into_iter()
            .map(|temp| (CleanupDrop::intact(temp.reg, false), temp.stamp))
            .collect();
        self.by_age(drops, temps)
    }

    /// The owners `drops`, newest first, with each of `newer`, newest first with where it was
    /// acquired, placed before the first owner acquired before it.
    fn by_age(
        &self,
        drops: Vec<CleanupDrop>,
        newer: Vec<(CleanupDrop, usize)>,
    ) -> Vec<CleanupDrop> {
        let mut newer = newer.into_iter().peekable();
        let mut entries = Vec::with_capacity(drops.len() + newer.len());
        for drop in drops {
            let acquired = self.acquired(drop.slot);
            while let Some((placed, _)) =
                newer.next_if(|(_, stamp)| acquired.is_none_or(|pc| pc < *stamp))
            {
                entries.push(placed);
            }
            entries.push(drop);
        }
        entries.extend(newer.map(|(placed, _)| placed));
        entries
    }

    /// Where the owner in `reg` was acquired, as the frame's plans order it: a binding where it was
    /// bound, a copy held to its block's end where its register was first written, a temporary
    /// where it was last written; none for one held since the body began.
    fn acquired(&self, reg: Reg) -> Option<usize> {
        let frame = self.frame();
        let slots = frame.shadows.len();
        let shadowed = (reg as usize >= slots && reg < frame.temps_start())
            .then(|| frame.shadows.iter().position(|shadow| *shadow == Some(reg)))
            .flatten();
        if let Some(slot) = shadowed {
            return frame.first_writes.get(&(slot as Reg)).copied();
        }
        match frame.acquired.get(&reg) {
            Some(event) if event.binding => Some(event.pc),
            _ if (reg as usize) < slots
                && frame.slot_ownership.get(reg as usize) == Some(&OwnershipClass::Counted) =>
            {
                frame.first_writes.get(&reg).copied()
            }
            Some(event) => Some(event.pc),
            None => frame.first_writes.get(&reg).copied(),
        }
    }

    fn emit_cleanup(&mut self, entries: Vec<CleanupDrop>, at: At) {
        let cleanup = self.intern_plan(CleanupPlan::scope(entries));
        let mark = self.mark();
        let scratch = self.temp();
        self.emit(Op::Cleanup(scratch, cleanup), at);
        self.release(mark);
    }

    fn complete_expr(&mut self, expr: ExprId, value: Reg, site: Site, discard: bool) {
        self.complete_expr_with_owners(expr, value, site, discard, Vec::new());
    }

    fn complete_expr_with_owners(
        &mut self,
        expr: ExprId,
        value: Reg,
        site: Site,
        discard: bool,
        mut entries: Vec<CleanupDrop>,
    ) {
        let at = self.at(site);
        let tables = self.frame_tables();
        let result = tables.linear_temp(expr);
        entries.extend(
            tables
                .drops(self.frame().body, site)
                .into_iter()
                .flatten()
                .filter(|drop| (Some(drop.slot) == result) == discard)
                .filter_map(|drop| self.owner_drop(drop)),
        );
        if entries.is_empty() {
            return;
        }
        let cleanup = self.intern_plan(CleanupPlan::scope(entries));
        let mark = self.mark();
        let scratch = self.temp();
        if !discard && self.owns_result(expr) {
            let continuation = self.scope_plan(at.site);
            let mut remaining = self.program.cleanups[continuation as usize].entries.clone();
            if !remaining.iter().any(|drop| drop.slot == value) {
                remaining.insert(0, self.owner(value));
            }
            let resume = self.intern_plan(CleanupPlan::scope(remaining.clone()));
            let mut active = self.program.cleanups[cleanup as usize].entries.clone();
            if !active.iter().any(|drop| drop.slot == value) {
                active.insert(0, self.owner(value));
            }
            for drop in remaining {
                if !active.iter().any(|owned| owned.slot == drop.slot) {
                    active.push(drop);
                }
            }
            let pending = self.intern_plan(CleanupPlan::pending_call(active, resume));
            self.emit_planned(Op::Cleanup(scratch, cleanup), at, pending);
        } else {
            self.emit(Op::Cleanup(scratch, cleanup), at);
        }
        self.release(mark);
    }
}

pub fn compile(checked: &Checked, units: &[ModuleUnit<'_>]) -> Result<Program, ExecutionError> {
    crate::interp::validate_execution(checked, units)?;
    compile_validated(checked, units, Build::Run)
}

/// A program whose `main` a REPL session resumes entry after entry, keeping its locals.
pub(crate) fn compile_session(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
) -> Result<Program, ExecutionError> {
    crate::interp::validate_execution(checked, units)?;
    compile_validated(checked, units, Build::Session)
}

/// The program without scalar copy propagation, which must run as the propagated one does.
pub fn compile_unpropagated(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
) -> Result<Program, ExecutionError> {
    crate::interp::validate_execution(checked, units)?;
    compile_validated(checked, units, Build::Unpropagated)
}

/// The monomorphized program: each discovered instance lowered under its type arguments
/// ([ADR-0230] item 3). An ordinary image; the VM runs it as it runs the erased one.
pub fn compile_mono(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
) -> Result<Program, ExecutionError> {
    crate::interp::validate_execution(checked, units)?;
    compile_validated(checked, units, Build::Mono)
}

pub fn compile_mono_unpropagated(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
) -> Result<Program, ExecutionError> {
    crate::interp::validate_execution(checked, units)?;
    compile_validated(checked, units, Build::MonoUnpropagated)
}

/// Every function lowered, reached or not, for a report on each one's decisions.
pub fn compile_every(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
) -> Result<Program, ExecutionError> {
    crate::interp::validate_execution(checked, units)?;
    compile_validated(checked, units, Build::Every)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Build {
    Run,
    Session,
    Unpropagated,
    Every,
    Mono,
    MonoUnpropagated,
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
    build: Build,
) -> Result<Program, ExecutionError> {
    let (mut program, movable_inouts) = lower(checked, units, build)?;
    if build == Build::Session
        && let (Some(main), Some(entry)) = (checked.main_fn(), program.main)
    {
        let info = checked.world.fn_info(main);
        let index = program.fns[entry.function.0 as usize].0 as usize;
        let slots = &checked.tables(info.module).bodies[&info.body];
        let params = program.bodies[index].entry.len();
        let persistent: Vec<Type> = slots
            .slot_tys
            .iter()
            .take(slots.slots as usize)
            .skip(params)
            .map(|ty| Type::Owned(intern_type(&mut program.types, ty)))
            .collect();
        let body = &mut program.bodies[index];
        body.persistent = slots.slots;
        body.entry.extend(persistent);
    }
    wizir::types::settle(&mut program);
    wizir::verify::verify(&program)?;
    wizir::memory::optimize(&mut program, &movable_inouts);
    if !matches!(build, Build::Unpropagated | Build::MonoUnpropagated) {
        wizir::memory::propagate(&mut program);
    }
    wizir::types::settle(&mut program);
    let image =
        wizir::image::encode(&program).map_err(|error| ExecutionError::Image(error.to_string()))?;
    let mut program = wizir::image::decode(&image).map_err(|error| match error {
        wizir::image::ImageError::Unverified(error) => error.into(),
        error => ExecutionError::Image(error.to_string()),
    })?;
    program.checked_identity = Some(std::sync::Arc::clone(checked.execution_identity()));
    Ok(program)
}

/// The image's entry for `ty`: a type parameter is the `Param` of the scope it is read in, and an
/// inference variable nothing constrained is Unit ([ADR-0236] item 2).
pub(crate) fn intern_type(types: &mut Types, ty: &Ty) -> TypeId {
    let all = |parts: &[Ty], types: &mut Types| -> Vec<TypeId> {
        parts.iter().map(|part| intern_type(types, part)).collect()
    };
    let shape = match ty {
        Ty::Int => Shape::Int,
        Ty::Float => Shape::Float,
        Ty::Fixed(kind) => Shape::of_number(NumKind::Int(*kind)),
        Ty::Raw(kind) => Shape::Raw(*kind),
        Ty::Bool => Shape::Bool,
        Ty::Str => Shape::Str,
        Ty::Bytes => Shape::Bytes,
        Ty::Tuple(parts) if parts.is_empty() => Shape::Unit,
        Ty::Tuple(parts) => Shape::Tuple(all(parts, types)),
        Ty::List(element) => Shape::List(intern_type(types, element)),
        Ty::Map(key, value) => Shape::Map(intern_type(types, key), intern_type(types, value)),
        Ty::Set(element) => Shape::Set(intern_type(types, element)),
        Ty::Deque(element) => Shape::Deque(intern_type(types, element)),
        Ty::Heap(element) => Shape::Heap(intern_type(types, element)),
        Ty::Fn(params, result, _) => {
            let params = all(params, types);
            Shape::Callable(params, intern_type(types, result))
        }
        Ty::Task(result) => Shape::Task(intern_type(types, result)),
        Ty::Chan(element) => Shape::Chan(intern_type(types, element)),
        Ty::Struct(id, args) => Shape::Struct(*id, all(args, types)),
        Ty::Enum(id, args) => Shape::Enum(*id, all(args, types)),
        Ty::Param(index) => Shape::Param(*index),
        Ty::Var(_) => Shape::Unit,
        Ty::Never | Ty::Error => Shape::Never,
    };
    types.intern(shape)
}

/// The entry of a scalar slot's type.
fn scalar_entry(types: &mut Types, scalar: ScalarType) -> TypeId {
    types.intern(match scalar {
        ScalarType::Int => Shape::Int,
        ScalarType::Float => Shape::Float,
        ScalarType::Fixed(kind) => Shape::Fixed(kind),
        ScalarType::Raw(kind) => Shape::Raw(kind),
        ScalarType::Bool => Shape::Bool,
        ScalarType::Unit => Shape::Unit,
    })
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
    build: Build,
) -> Result<(Program, Vec<Vec<Reg>>), ExecutionError> {
    // The checker adds the prelude whether or not a caller did, so its module needs a unit too.
    assert_eq!(
        units.len(),
        checked.module_tables.len(),
        "every module the checker saw needs a unit to run: assemble the program with `project::with_prelude`"
    );
    let mut compiler = new_compiler(checked, units);
    if matches!(build, Build::Mono | Build::MonoUnpropagated) {
        compiler.mono = Some(instances::Mono::new(crate::mono::discover(checked, units)?));
    }
    compiler.reserve_roots(build == Build::Every);
    compiler.compile_pending_bodies();
    compiler.bind_builtins();
    assert!(
        compiler.program.world.index_sites(),
        "the checker gives every function its own site"
    );
    wizir::memory::annotate_vacancies(&mut compiler.program, &mut compiler.plans);
    compiler.program.complete_failure_metadata();
    Ok((compiler.program, compiler.movable_inouts))
}

/// Each conformance as dictionaries see it, over its own type parameters.
fn conformances(checked: &Checked, types: &mut Types) -> Vec<ConformanceDecl> {
    checked
        .world
        .conformances
        .iter()
        .map(|conformance| {
            let conforming = conformance.conforming_type();
            let args = conformance
                .args
                .iter()
                .chain(&conforming)
                .map(|ty| intern_type(types, ty))
                .collect();
            ConformanceDecl {
                interface: conformance
                    .interface
                    .filter(|_| conforming.is_some())
                    .map(|interface| interface.0),
                generics: conformance.generics,
                args,
                witnesses: conformance
                    .witnesses
                    .iter()
                    .map(|witness| witness_type(types, witness))
                    .collect(),
            }
        })
        .collect()
}

/// A bound's dictionary type: its interface at its arguments, then the type it bounds.
fn witness_type(
    types: &mut Types,
    witness: &crate::check::world::BoundWitness,
) -> (u32, Vec<TypeId>) {
    let mut args: Vec<TypeId> = witness
        .args
        .iter()
        .map(|ty| intern_type(types, ty))
        .collect();
    args.push(types.intern(Shape::Param(witness.param)));
    (witness.interface.0, args)
}

fn new_compiler<'checked>(
    checked: &'checked Checked,
    units: &'checked [ModuleUnit<'checked>],
) -> Compiler<'checked> {
    let mut types = Types::default();
    let world = crate::interp::compiled_world(&checked.world, &mut types);
    let conformances = conformances(checked, &mut types);
    let conformance_slots = wizir::code::conformance_slots(&conformances);
    Compiler {
        checked,
        units,
        program: Program {
            types,
            paths: vec![Vec::new()],
            checked_identity: Some(std::sync::Arc::clone(checked.execution_identity())),
            world,
            #[cfg(not(target_family = "wasm"))]
            components: component_sites(units),
            #[cfg(not(target_family = "wasm"))]
            bindings: binding_sites(units),
            locations: source_locations(checked, units),
            conformances,
            conformance_slots,
            ..Program::default()
        },
        movable_inouts: Vec::new(),
        plans: HashMap::from([(CleanupPlan::EMPTY_SCOPE, 0)]),
        paths: HashMap::from([(Vec::new(), 0)]),
        frames: Vec::new(),
        work: Vec::new(),
        pending: Vec::new(),
        closures: HashMap::new(),
        defaults: HashMap::new(),
        closure_instances: HashMap::new(),
        lexical_fns: HashMap::new(),
        functions: HashMap::new(),
        constants: HashMap::new(),
        builtins: HashMap::new(),
        mono: None,
        instancing: instances::Instancing::default(),
    }
}

pub(super) fn source_locations(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
) -> wizir::run_world::Locations {
    crate::interp::locations(
        units,
        checked.entry.0 as usize - wizir::language::std_modules(),
    )
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn component_sites(units: &[ModuleUnit<'_>]) -> Vec<wizir::code::ComponentSite> {
    let mut sites = Vec::new();
    for (index, unit) in units.iter().enumerate() {
        for (item, def) in unit.ast.items.iter().enumerate() {
            let crate::ast::Item::Foreign(def) = def else {
                continue;
            };
            if let Some(declaration) = crate::foreign::declaration::read(def, unit.ast) {
                sites.push(wizir::code::ComponentSite {
                    module: wizir::ids::ModuleId((index + wizir::language::std_modules()) as u32),
                    item: item as u32,
                    declaration: std::sync::Arc::new(declaration),
                });
            }
        }
    }
    sites
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn binding_sites(units: &[ModuleUnit<'_>]) -> Vec<wizir::code::BindingSite> {
    let mut sites = Vec::new();
    for (index, unit) in units.iter().enumerate() {
        for (item, def) in unit.ast.items.iter().enumerate() {
            let crate::ast::Item::Foreign(def) = def else {
                continue;
            };
            if let Some(binding) = crate::foreign::binding::read(def, unit.ast) {
                sites.push(wizir::code::BindingSite {
                    module: wizir::ids::ModuleId((index + wizir::language::std_modules()) as u32),
                    item: item as u32,
                    binding: std::sync::Arc::new(binding),
                });
            }
        }
    }
    sites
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
