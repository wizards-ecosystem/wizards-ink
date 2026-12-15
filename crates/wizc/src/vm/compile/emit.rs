use crate::ast;
use crate::check::types::Ty;
use wizir::code::{
    Callee, CleanupPlan, FailureProbe, FailureProbePhase, FailureSiteId, FailureSiteKind,
    Mode as OperandMode, Number, Op, Operand, OwnershipClass, Place, Reg, Root, ScalarType, TypeId,
    local_operand, local_place, operand,
};
use wizir::ids::ModuleId;
use wizir::numeric::{Exact, FixedInt, FloatKind, IntKind, RawFloat};
use wizir::span::Span;

use super::{At, Compiler, HeldTemp};

impl Compiler<'_> {
    pub(super) fn emit(&mut self, op: Op, at: At) -> usize {
        let resume = self.scope_plan(at.site);
        // A cleanup may release an owner older than one it leaves, as a pattern's residue: its
        // plan keeps the one newest-first order every plan of the body shares.
        let plan = if let Op::Cleanup(_, cleanup) = op {
            let cleaned = &self.program.cleanups[cleanup as usize].entries;
            let mut owned = self.program.cleanups[resume as usize].entries.clone();
            for entry in &mut owned {
                if let Some(cleaned) = cleaned.iter().find(|drop| drop.slot == entry.slot) {
                    *entry = cleaned.clone();
                }
            }
            let temps_start = self.frame().temps_start();
            let newer = cleaned
                .iter()
                .filter(|drop| owned.iter().all(|entry| entry.slot != drop.slot))
                .map(|drop| {
                    let fresh = if drop.slot < temps_start {
                        0
                    } else {
                        usize::MAX
                    };
                    (drop.clone(), self.acquired(drop.slot).unwrap_or(fresh))
                })
                .collect();
            let entries = self.by_age(owned, newer);
            self.intern_plan(CleanupPlan::pending_call(entries, resume))
        } else {
            resume
        };
        self.emit_planned(op, at, plan)
    }

    pub(super) fn emit_planned(&mut self, op: Op, at: At, plan: u32) -> usize {
        let span = at.span;
        let assigned = op.assigned_reg();
        let hinted_scalar = assigned.and_then(|reg| self.take_scalar_hint(reg));
        let hinted_boxed = assigned.and_then(|reg| {
            self.frame_mut()
                .boxed_hints
                .get_mut(reg as usize)
                .and_then(Option::take)
        });
        let scalar_result = self.op_scalar_result(op, hinted_scalar);
        self.note_op_scalar_type(op, hinted_scalar);
        let ownership = self.op_ownership(op, assigned, scalar_result, span);
        // A copy of a whole local has the type its source holds there.
        let narrowing = match op {
            Op::Assign(_, local_operand!(_, _))
            | Op::Load(_, local_operand!(_, _))
            | Op::Store(_, local_operand!(_, _)) => None,
            _ => scalar_result
                .map(|scalar| self.scalar_type_of(scalar))
                .or(hinted_boxed),
        };
        if let Some(dst) = assigned {
            if let Op::Store(local_place!(_), local_operand!(src, _)) = op {
                self.copy_ownership(dst, src);
            } else {
                self.note_ownership(dst, ownership);
            }
        }
        let frame = self.frame_mut();
        frame.code.push(op);
        frame.failure_metadata.instructions.push(Vec::new());
        frame.spans.push(span);
        frame.unwind.push(plan);
        frame.annotations.push(narrowing);
        frame.result_ownership.push(ownership);
        if let Some(reg) = assigned {
            frame
                .first_writes
                .entry(reg)
                .or_insert(frame.code.len() - 1);
        }
        if !ownership.is_linear()
            && let Some(reg) = assigned
            && frame.held_results.contains_key(&reg)
        {
            frame.held_temps.push((frame.code.len() - 1, reg));
        }
        if ownership.is_linear()
            && let Some(reg) = assigned
            && frame.result_contexts.contains_key(&reg)
        {
            frame.acquire(wizir::memory::Acquisition {
                pc: frame.code.len() - 1,
                reg,
                binding: false,
            });
        }
        frame.code.len() - 1
    }

    pub(super) fn failure_site(&mut self, kind: FailureSiteKind, span: Span) -> FailureSiteId {
        let module = self.module();
        self.frame_mut().failure_metadata.source(kind, module, span)
    }

    pub(super) fn failure_probe(
        &mut self,
        pc: usize,
        site: FailureSiteId,
        phase: FailureProbePhase,
    ) {
        self.frame_mut().failure_metadata.instructions[pc].push(FailureProbe { site, phase });
    }

    pub(super) fn note_field(&mut self, pc: usize, ty: &Ty) {
        let ty = self.type_of(ty);
        self.narrow(pc, ty);
    }

    /// Offers the source type of the result written at `pc` as its annotation unless one is offered
    /// already; the frame pass keeps it only where the operands leave the result unbound. A scalar
    /// owns nothing.
    pub(super) fn narrow(&mut self, pc: usize, ty: TypeId) {
        let tables = self.program.tables();
        let rep = self.program.types.rep(ty);
        let Some(frame) = self.frames.last_mut() else {
            return;
        };
        let op = frame.code[pc];
        let scalar = rep.scalar().is_some();
        if frame.annotations[pc].is_some() || (scalar && op.effects(tables).borrows.is_some()) {
            return;
        }
        frame.annotations[pc] = Some(ty);
        if scalar {
            frame.result_ownership[pc] = OwnershipClass::None;
            if let Some(reg) = op.assigned_reg() {
                self.note_ownership(reg, OwnershipClass::None);
            }
        }
    }

    pub(super) fn here(&mut self) -> u32 {
        self.frame_mut().code.len() as u32
    }

    pub(super) fn patch(&mut self, at: usize, target: u32) {
        let frame = self.frame_mut();
        match &mut frame.code[at] {
            Op::Jump(jump)
            | Op::BackEdge(jump)
            | Op::JumpIfFalse(_, jump)
            | Op::JumpIfTrue(_, jump)
            | Op::JumpIfIntGe(_, _, jump)
            | Op::IncrementInt(_, jump) => *jump = target,
            other => unreachable!("not a jump: {other:?}"),
        }
    }

    pub(super) fn mark(&mut self) -> u32 {
        self.frame_mut().next_temp
    }

    pub(super) fn release(&mut self, mark: u32) {
        let frame = self.frame_mut();
        frame.next_temp = mark;
        frame.evaluated.retain(|temp| temp.reg < mark);
    }

    /// The held temporary in `reg` is evaluated, and an exit before its consumer releases it.
    pub(super) fn evaluated_temp(&mut self, reg: Reg, lexical: bool) {
        if self
            .frame()
            .ownership
            .get(reg as usize)
            .copied()
            .flatten()
            .is_some_and(OwnershipClass::is_linear)
        {
            return;
        }
        let frame = self.frame_mut();
        let temp = HeldTemp {
            reg,
            stamp: frame.code.len(),
            scopes: frame.scopes.len() as u32,
            lexical,
        };
        frame.evaluated.retain(|evaluated| evaluated.reg != reg);
        frame.evaluated.push(temp);
    }

    /// The exit at hand takes the held temporary in `reg` itself.
    pub(super) fn consume_temp(&mut self, reg: Reg) {
        self.frame_mut()
            .evaluated
            .retain(|evaluated| evaluated.reg != reg);
    }

    pub(super) fn temp(&mut self) -> Reg {
        self.temps(1)
    }

    /// A run of `count` consecutive registers, for a call's argument window.
    pub(super) fn temps(&mut self, count: u32) -> Reg {
        let frame = self.frame_mut();
        let start = frame.next_temp;
        frame.next_temp += count;
        frame.max_reg = frame.max_reg.max(frame.next_temp);
        frame
            .current_scalar_types
            .resize(frame.max_reg as usize, None);
        frame.ownership.resize(frame.max_reg as usize, None);
        frame.ownership[start as usize..frame.next_temp as usize].fill(None);
        start
    }

    pub(super) fn set_scalar_hint(&mut self, reg: Reg, ty: Option<ScalarType>) {
        let frame = self.frame_mut();
        frame
            .scalar_hints
            .resize(frame.max_reg.max(reg + 1) as usize, None);
        frame.scalar_hints[reg as usize] = Some(ty);
    }

    pub(super) fn clear_scalar_hint(&mut self, reg: Reg) {
        if let Some(hint) = self.frame_mut().scalar_hints.get_mut(reg as usize) {
            *hint = None;
        }
    }

    pub(super) fn declare_value(&mut self, reg: Reg, module: ModuleId, ty: &Ty) -> OwnershipClass {
        let ownership = self.ownership_class(module, ty, &self.frame().param_bounds);
        self.note_ownership(reg, ownership);
        self.set_scalar_hint(reg, self.scalar_of(ty));
        let ty = self.type_of(ty);
        let rep = self.program.types.rep(ty);
        let frame = self.frame_mut();
        frame
            .boxed_hints
            .resize(frame.max_reg.max(reg + 1) as usize, None);
        frame.boxed_hints[reg as usize] = rep.scalar().is_none().then_some(ty);
        ownership
    }

    pub(super) fn note_ownership(&mut self, reg: Reg, ownership: OwnershipClass) {
        let frame = self.frame_mut();
        frame
            .ownership
            .resize(frame.max_reg.max(reg + 1) as usize, None);
        frame.ownership[reg as usize] = Some(ownership);
    }

    pub(super) fn copy_ownership(&mut self, dst: Reg, src: Reg) {
        let ownership = self
            .frames
            .last()
            .and_then(|frame| frame.ownership.get(src as usize))
            .copied()
            .flatten()
            .unwrap_or_else(|| panic!("register {src} is copied before it declares a class"));
        self.note_ownership(dst, ownership);
    }

    pub(super) fn emit_int(&mut self, dst: Reg, value: Exact, ty: Option<&Ty>, at: At) {
        let kind = ty.and_then(Ty::int_kind).unwrap_or(IntKind::I64);
        let value =
            FixedInt::from_exact(kind, value).expect("the checker admits only literals that fit");
        if kind == IntKind::I64 {
            self.emit(Op::Int(dst, value.as_i64()), at);
        } else {
            let index = self.program.intern_number(Number::Fixed(value));
            self.emit(Op::Number(dst, index), at);
        }
    }

    pub(super) fn emit_float(&mut self, dst: Reg, value: ast::FloatLit, ty: Option<&Ty>, at: At) {
        let raw = match ty {
            Some(Ty::Raw(FloatKind::F32)) => RawFloat::from_f32(
                value
                    .single
                    .expect("the checker admits only binary32 literals that fit"),
            ),
            Some(Ty::Raw(FloatKind::F64)) => RawFloat::from_f64(value.double),
            _ => {
                self.emit(Op::Float(dst, value.double), at);
                return;
            }
        };
        let index = self.program.intern_number(Number::Raw(raw));
        self.emit(Op::Number(dst, index), at);
    }

    fn take_scalar_hint(&mut self, reg: Reg) -> Option<ScalarType> {
        self.frame_mut()
            .scalar_hints
            .get_mut(reg as usize)
            .and_then(Option::take)
            .flatten()
    }

    fn op_scalar_result(&self, op: Op, hinted_scalar: Option<ScalarType>) -> Option<ScalarType> {
        if let Some((_, scalar)) = fixed_scalar_write(op) {
            return Some(scalar);
        }
        match op {
            Op::Number(_, index) => ScalarType::of(self.program.numbers[index as usize].kind()),
            Op::Numeric(.., numeric) | Op::NumericUnary(.., numeric) => {
                ScalarType::of(numeric.kind)
            }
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
            | Op::Supervise(..)
            | Op::Call(_, Callee::Struct(_) | Callee::Variant(_, _), _, _, _) => None,
            Op::Assign(_, local_operand!(src, _)) | Op::Load(_, local_operand!(src, _)) => self
                .frames
                .last()
                .and_then(|frame| frame.current_scalar_types.get(src as usize))
                .copied()
                .flatten(),
            _ => hinted_scalar,
        }
    }

    fn note_op_scalar_type(&mut self, op: Op, hinted_scalar: Option<ScalarType>) {
        if let Some((reg, scalar)) = fixed_scalar_write(op) {
            return self.note_scalar_type(reg, Some(scalar));
        }
        if let Some(reg) = heap_write(op) {
            return self.note_scalar_type(reg, None);
        }
        match op {
            Op::Number(dst, index) => {
                let scalar = ScalarType::of(self.program.numbers[index as usize].kind());
                self.note_scalar_type(dst, scalar);
            }
            Op::Numeric(dst, _, _, numeric) | Op::NumericUnary(dst, _, numeric) => {
                self.note_scalar_type(dst, ScalarType::of(numeric.kind));
            }
            Op::Assign(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move))
            | Op::Load(
                dst,
                local_operand!(
                    src,
                    OperandMode::Copy | OperandMode::Borrow | OperandMode::Move
                ),
            ) => {
                self.copy_scalar_type(dst, src);
                self.copy_ownership(dst, src);
            }
            Op::Load(
                dst,
                operand!(
                    Root::Capture(src),
                    0,
                    OperandMode::Copy | OperandMode::Borrow | OperandMode::Move
                ),
            ) => {
                let ownership = self.frame_mut().captures[src as usize].ownership;
                self.note_scalar_type(dst, hinted_scalar);
                self.note_ownership(dst, ownership);
            }
            Op::Store(
                local_place!(dst),
                local_operand!(src, OperandMode::Copy | OperandMode::Move),
            ) => self.copy_scalar_type(dst, src),
            other => {
                if let Some(dst) = other.assigned_reg() {
                    self.note_scalar_type(dst, hinted_scalar);
                }
            }
        }
    }

    fn op_ownership(
        &mut self,
        op: Op,
        assigned: Option<Reg>,
        scalar_result: Option<ScalarType>,
        span: Span,
    ) -> OwnershipClass {
        if scalar_result.is_some() || assigned.is_none() || matches!(op, Op::Store(..)) {
            OwnershipClass::None
        } else {
            let known = assigned.and_then(|reg| {
                self.frame_mut()
                    .ownership
                    .get(reg as usize)
                    .copied()
                    .flatten()
            });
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
                (Op::Closure(_, target, _), _) => self.program.bodies[target.0 as usize]
                    .captures
                    .iter()
                    .map(|capture| capture.ownership)
                    .filter(|class| class.is_linear())
                    .fold(OwnershipClass::Counted, OwnershipClass::max),
                (
                    Op::Str(..)
                    | Op::FnRef(..)
                    | Op::BuiltinRef(..)
                    | Op::StructCtorRef(..)
                    | Op::Concat(..)
                    | Op::Format(..)
                    | Op::Number(..)
                    | Op::Numeric(..)
                    | Op::NumericUnary(..),
                    _,
                ) => OwnershipClass::Counted,
                (_, Some(class)) if class.is_linear() => class,
                (_, Some(_)) => OwnershipClass::Counted,
                (op, None) => {
                    panic!("{op:?} writes a register with no declared class at {span:?}")
                }
            }
        }
    }

    fn note_scalar_type(&mut self, reg: Reg, ty: Option<ScalarType>) {
        let frame = self.frame_mut();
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
}

fn fixed_scalar_write(op: Op) -> Option<(Reg, ScalarType)> {
    let write = match op {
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
        | Op::NegInt(dst, _)
        | Op::IterLen(dst, _)
        | Op::IterAdvance(dst, _)
        | Op::IncrementInt(dst, _) => (dst, ScalarType::Int),
        Op::Float(dst, _)
        | Op::AddFloat(dst, _, _)
        | Op::SubFloat(dst, _, _)
        | Op::MulFloat(dst, _, _)
        | Op::DivFloat(dst, _, _)
        | Op::RemFloat(dst, _, _)
        | Op::NegFloat(dst, _) => (dst, ScalarType::Float),
        Op::Bool(dst, _)
        | Op::Not(dst, _)
        | Op::Eq(dst, _, _)
        | Op::Ne(dst, _, _)
        | Op::Lt(dst, _, _)
        | Op::Le(dst, _, _)
        | Op::Gt(dst, _, _)
        | Op::Ge(dst, _, _)
        | Op::IsVariant(dst, _, _, _) => (dst, ScalarType::Bool),
        Op::Unit(dst) => (dst, ScalarType::Unit),
        _ => return None,
    };
    Some(write)
}

fn heap_write(op: Op) -> Option<Reg> {
    match op {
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
        | Op::Some(dst, local_operand!(_, OperandMode::Copy | OperandMode::Move))
        | Op::None(dst)
        | Op::Spawn(dst, _)
        | Op::Supervise(dst, _, _)
        | Op::Call(dst, Callee::Struct(_) | Callee::Variant(_, _), _, _, _) => Some(dst),
        _ => None,
    }
}
