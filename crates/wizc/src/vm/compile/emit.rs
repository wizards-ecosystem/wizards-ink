use crate::ast::{self};
use crate::check::types::{ModuleId, Ty};
use crate::numeric::{Exact, FixedInt, FloatKind, IntKind, RawFloat};
use crate::span::Span;
use crate::vm::code::{
    Callee, CleanupPlan, FailureProbe, FailureProbePhase, FailureSiteId, FailureSiteKind,
    Mode as OperandMode, Number, Op, Operand, OwnershipClass, Place, Reg, Root, ScalarType,
};

use super::{Compiler, ScalarState, scalar_type};

impl Compiler<'_> {
    pub(super) fn emit(&mut self, op: Op, span: Span) -> usize {
        let resume = self.scope_plan(span);
        let plan = if let Op::Cleanup(_, cleanup) = op {
            let mut entries = self.program.cleanups[cleanup as usize].entries.clone();
            for entry in &self.program.cleanups[resume as usize].entries {
                if !entries.iter().any(|owned| owned.slot == entry.slot) {
                    entries.push(entry.clone());
                }
            }
            self.intern_plan(CleanupPlan::pending_call(entries, resume))
        } else {
            resume
        };
        self.emit_planned(op, span, plan)
    }

    pub(super) fn emit_planned(&mut self, op: Op, span: Span, plan: u32) -> usize {
        let assigned = op.assigned_reg();
        let hinted_scalar = assigned
            .and_then(|reg| self.take_scalar_hint(reg))
            .flatten();
        let scalar_result = self.op_scalar_result(op, hinted_scalar);
        self.note_op_scalar_type(op, hinted_scalar);
        let ownership = self.op_ownership(op, assigned, scalar_result, span);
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
            frame.acquisitions.push(crate::vm::memory::Acquisition {
                pc: frame.code.len() - 1,
                reg,
                binding: false,
            });
        }
        frame.code.len() - 1
    }

    pub(super) fn failure_site(&mut self, kind: FailureSiteKind, span: Span) -> FailureSiteId {
        let module = self.module();
        self.frame().failure_metadata.source(kind, module, span)
    }

    pub(super) fn failure_probe(
        &mut self,
        pc: usize,
        site: FailureSiteId,
        phase: FailureProbePhase,
    ) {
        self.frame().failure_metadata.instructions[pc].push(FailureProbe { site, phase });
    }

    pub(super) fn here(&mut self) -> u32 {
        self.frame().code.len() as u32
    }

    pub(super) fn patch(&mut self, at: usize, target: u32) {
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

    pub(super) fn mark(&mut self) -> u32 {
        self.frame().next_temp
    }

    pub(super) fn release(&mut self, mark: u32) {
        self.frame().next_temp = mark;
    }

    pub(super) fn temp(&mut self) -> Reg {
        self.temps(1)
    }

    /// A run of `count` consecutive registers, for a call's argument window.
    pub(super) fn temps(&mut self, count: u32) -> Reg {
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

    pub(super) fn set_scalar_hint(&mut self, reg: Reg, ty: Option<ScalarType>) {
        let frame = self.frame();
        frame
            .scalar_hints
            .resize(frame.max_reg.max(reg + 1) as usize, None);
        frame.scalar_hints[reg as usize] = Some(ty);
    }

    pub(super) fn clear_scalar_hint(&mut self, reg: Reg) {
        if let Some(hint) = self.frame().scalar_hints.get_mut(reg as usize) {
            *hint = None;
        }
    }

    pub(super) fn declare_value(&mut self, reg: Reg, module: ModuleId, ty: &Ty) -> OwnershipClass {
        let ownership = self.ownership_class(module, ty, &self.current_frame().param_bounds);
        self.note_ownership(reg, ownership);
        self.set_scalar_hint(reg, scalar_type(ty));
        ownership
    }

    pub(super) fn note_ownership(&mut self, reg: Reg, ownership: OwnershipClass) {
        let frame = self.frame();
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

    /// An integer constant in the domain the checker gave it.
    pub(super) fn emit_int(&mut self, dst: Reg, value: Exact, ty: Option<&Ty>, span: Span) {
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

    pub(super) fn emit_float(
        &mut self,
        dst: Reg,
        value: ast::FloatLit,
        ty: Option<&Ty>,
        span: Span,
    ) {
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

    fn take_scalar_hint(&mut self, reg: Reg) -> Option<Option<ScalarType>> {
        self.frame()
            .scalar_hints
            .get_mut(reg as usize)
            .and_then(Option::take)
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
                self.note_scalar_type(dst, scalar)
            }
            Op::Numeric(dst, _, _, numeric) | Op::NumericUnary(dst, _, numeric) => {
                self.note_scalar_type(dst, ScalarType::of(numeric.kind))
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
            )
            | Op::Load(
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
        }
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

    fn is_scalar(&self, reg: Reg) -> bool {
        self.frames
            .last()
            .and_then(|frame| frame.scalar.get(reg as usize))
            .copied()
            .flatten()
            .unwrap_or(false)
    }

    fn note_scalar(&mut self, reg: Reg, scalar: bool) {
        let frame = self.frame();
        frame
            .scalar
            .resize(frame.max_reg.max(reg + 1) as usize, None);
        let known = &mut frame.scalar[reg as usize];
        *known = Some(known.unwrap_or(true) && scalar);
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
        | Op::Call(dst, Callee::Struct(_) | Callee::Variant(_, _), _, _, _) => Some(dst),
        _ => None,
    }
}
