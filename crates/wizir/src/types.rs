//! Register types derived forward from a body's entry, its narrowings and the program's tables: stage 0
//! computes frames by joining where paths meet ([ADR-0228] item 9), and the verifier checks them in one
//! pass (item 3). A type is an entry of the program's type table ([ADR-0236] item 2).

pub(crate) mod catalogue;

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::convert::Infallible;

use crate::code::{
    Access, Base, Body, BodyId, Callee, Decomposition, Frame, Mode, Number, Op, Operand,
    OwnershipClass, Program, Proj, Reg, ResultRule, Root, Shape, Tables, Type, TypeId, Types,
    Typing,
};
use crate::ids::{EnumId, StructId};
use crate::numeric::IntKind;
use crate::prelude::FAULT;
use crate::run_world::RunWorld;

/// The program's tables an instruction's result is derived from, and the type table it extends.
#[derive(Debug)]
pub struct Context<'program> {
    pub tables: Tables<'program>,
    pub numbers: &'program [Number],
    pub decompositions: &'program [Decomposition],
    pub world: &'program RunWorld,
    pub fns: &'program [BodyId],
    pub consts: &'program [BodyId],
    /// Each body's parameter types and result.
    pub signatures: Vec<(Vec<TypeId>, TypeId)>,
    /// The program's types and every type derived from them.
    pub types: RefCell<Types>,
}

/// Each body's parameter types and result.
pub fn signatures(bodies: &[Body]) -> Vec<(Vec<TypeId>, TypeId)> {
    bodies
        .iter()
        .map(|body| {
            let params = body
                .entry
                .iter()
                .take(body.params.len())
                .filter_map(|ty| ty.id())
                .collect();
            (params, body.result)
        })
        .collect()
}

impl Program {
    pub fn context(&self) -> Context<'_> {
        Context {
            tables: self.tables(),
            numbers: &self.numbers,
            decompositions: &self.decompositions,
            world: &self.world,
            fns: &self.fns,
            consts: &self.consts,
            signatures: signatures(&self.bodies),
            types: RefCell::new(self.types.clone()),
        }
    }
}

#[derive(Debug)]
pub struct Inferred {
    pub frames: Vec<Frame>,
    pub typing: Typing,
    /// Per instruction, whether its narrowing narrows the result its operands give.
    pub narrows: Vec<bool>,
}

/// Stage 0's frame pass: every body's frames, and only the narrowings that narrow.
pub fn settle(program: &mut Program) {
    let context = program.context();
    let inferred: Vec<Inferred> = program
        .bodies
        .iter()
        .map(|body| infer(&context, body))
        .collect();
    let types = context.types.into_inner();
    for (body, inferred) in program.bodies.iter_mut().zip(inferred) {
        for (narrowing, narrows) in body.narrowings.iter_mut().zip(inferred.narrows) {
            if !narrows {
                *narrowing = None;
            }
        }
        // A scalar owns nothing, whether a narrowing or its operands gave the result that type.
        for (pc, class) in body.result_ownership.iter_mut().enumerate() {
            if inferred.typing.result_kind(pc).is_some() {
                *class = OwnershipClass::None;
            }
        }
        body.frames = inferred.frames;
        body.typing = inferred.typing;
    }
    program.types = types;
}

/// The least types that hold on every path at each frame point, computed until they settle, as
/// ASM's `COMPUTE_FRAMES` does; a frame point no path reaches is unreachable.
pub fn infer(context: &Context<'_>, body: &Body) -> Inferred {
    let length = body.code.len();
    let registers = body.registers as usize;
    let points = frame_points(&body.code);
    let mut entry = vec![Type::Void; registers];
    for (slot, &ty) in entry.iter_mut().zip(&body.entry) {
        *slot = ty;
    }
    let mut states: Vec<Option<Vec<Type>>> = vec![None; length];
    let mut pending = BTreeSet::new();
    let walker = Walker { context, body };
    if length > 0 {
        if points[0] {
            states[0] = Some(entry);
            pending.insert(0);
        } else {
            walker.propagate(0, entry, &points, &mut states, &mut pending);
        }
    }
    while let Some(start) = pending.pop_first() {
        let state = states[start].clone().unwrap_or_default();
        walker.propagate(start, state, &points, &mut states, &mut pending);
    }
    let frames: Vec<Frame> = (0..length)
        .filter(|&pc| points[pc])
        .map(|pc| Frame {
            pc: pc as u32,
            registers: states[pc].as_deref().map(|state| {
                state
                    .iter()
                    .enumerate()
                    .filter(|(_, ty)| **ty != Type::Void)
                    .map(|(reg, ty)| (reg as Reg, *ty))
                    .collect()
            }),
        })
        .collect();
    let Ok(walked) = walk(context, body, &frames, |_| Ok::<(), Infallible>(()));
    Inferred {
        frames,
        typing: walked.typing,
        narrows: walked.narrows,
    }
}

/// What the one pass over a body shows its checker, only where a path from the entry may be.
#[derive(Clone, Copy, Debug)]
pub enum Event<'walk> {
    /// The types before an instruction.
    Before(usize, &'walk [Type]),
    /// Control arrives at a frame by falling through, or from the entry at the first instruction.
    Arrives(&'walk [Type], &'walk Frame),
    /// A branch leaves these types for its target's frame, if it has one.
    Branches(usize, &'walk [Type], Option<&'walk Frame>),
}

#[derive(Debug)]
pub struct Walked {
    pub typing: Typing,
    /// Per instruction, whether its narrowing narrows the result its operands give.
    pub narrows: Vec<bool>,
}

/// One pass in instruction order over one type per register, from the entry, taking each frame as
/// the types where it stands ([ADR-0228] item 3): its work is linear in the instructions' operands,
/// the frames' entries and the registers. After an unreachable frame the state is bottom, which
/// `check` is not shown, until the next frame; `check` sees every other instruction.
pub fn walk<E>(
    context: &Context<'_>,
    body: &Body,
    frames: &[Frame],
    mut check: impl FnMut(Event<'_>) -> Result<(), E>,
) -> Result<Walked, E> {
    let length = body.code.len();
    let registers = body.registers as usize;
    let mut framed = vec![None; length];
    for frame in frames {
        if let Some(slot) = framed.get_mut(frame.pc as usize) {
            *slot = Some(frame);
        }
    }
    let walker = Walker { context, body };
    let mut state = vec![Type::Void; registers];
    let mut bottom = false;
    let mut set: Vec<Reg> = Vec::new();
    let mut record = Record {
        typing: Typing {
            reps: vec![None; registers],
            scalar: vec![true; registers],
            results: vec![None; length],
            result_reps: vec![None; length],
            unreachable: vec![false; length],
        },
        held: vec![false; registers],
        narrows: vec![false; length],
    };
    for (reg, &ty) in body.entry.iter().enumerate() {
        if let Some(slot) = state.get_mut(reg) {
            *slot = ty;
            set.push(reg as Reg);
            record.note(context, reg, ty);
        }
    }
    for pc in 0..length {
        let op = body.code[pc];
        if let Some(frame) = framed[pc] {
            let arrives = pc == 0 || falls_through(body.code[pc - 1]);
            if arrives && !bottom {
                check(Event::Arrives(&state, frame))?;
            }
            for reg in set.drain(..) {
                state[reg as usize] = Type::Void;
            }
            bottom = frame.registers.is_none();
            for &(reg, ty) in frame.registers.iter().flatten() {
                if let Some(slot) = state.get_mut(reg as usize) {
                    *slot = ty;
                    set.push(reg);
                }
            }
        }
        if bottom {
            record.typing.unreachable[pc] = true;
            continue;
        }
        check(Event::Before(pc, &state))?;
        let (written, narrowed) = walker.step(pc, &mut state);
        record.typing.results[pc] = written.map(|(_, ty)| ty);
        record.typing.result_reps[pc] = written
            .and_then(|(_, ty)| ty.id())
            .map(|id| context.types.borrow().rep(id));
        record.narrows[pc] = narrowed;
        if let Some((reg, ty)) = written {
            set.push(reg);
            record.note(context, reg as usize, ty);
        }
        if let Some(target) = branch_target(op) {
            check(Event::Branches(
                pc,
                &state,
                framed.get(target as usize).copied().flatten(),
            ))?;
        }
    }
    for (scalar, held) in record.typing.scalar.iter_mut().zip(&record.held) {
        *scalar &= held;
    }
    Ok(Walked {
        typing: record.typing,
        narrows: record.narrows,
    })
}

/// Every instruction a branch targets or that follows one with no fall-through.
pub fn frame_points(code: &[Op]) -> Vec<bool> {
    let mut points = vec![false; code.len()];
    for (pc, &op) in code.iter().enumerate() {
        if let Some(target) = branch_target(op)
            && let Some(point) = points.get_mut(target as usize)
        {
            *point = true;
        }
        if !falls_through(op)
            && let Some(point) = points.get_mut(pc + 1)
        {
            *point = true;
        }
    }
    points
}

pub const fn branch_target(op: Op) -> Option<u32> {
    match op {
        Op::Jump(target)
        | Op::BackEdge(target)
        | Op::IncrementInt(_, target)
        | Op::JumpIfFalse(_, target)
        | Op::JumpIfTrue(_, target)
        | Op::JumpIfIntGe(_, _, target) => Some(target),
        _ => None,
    }
}

pub const fn falls_through(op: Op) -> bool {
    !matches!(
        op,
        Op::Jump(_)
            | Op::BackEdge(_)
            | Op::IncrementInt(..)
            | Op::Return(_)
            | Op::Panic(_)
            | Op::Unreachable
    )
}

struct Record {
    typing: Typing,
    held: Vec<bool>,
    narrows: Vec<bool>,
}

impl Record {
    fn note(&mut self, context: &Context<'_>, reg: usize, ty: Type) {
        let Some(id) = ty.id() else {
            return;
        };
        let rep = context.types.borrow().rep(id);
        let Some(known) = self.typing.reps.get_mut(reg) else {
            return;
        };
        if !self.held[reg] {
            *known = Some(rep);
        } else if *known != Some(rep) {
            *known = None;
        }
        self.held[reg] = true;
        self.typing.scalar[reg] &= rep.scalar().is_some();
    }
}

/// The type of one step of a place from a value of `ty`, `None` where the step does not apply; as a
/// value rather than a place, a map key reads as an option of the value.
pub fn project(
    types: &mut Types,
    world: &RunWorld,
    ty: TypeId,
    proj: Proj,
    place: bool,
) -> Option<TypeId> {
    let shape = types.get(ty)?.clone();
    Some(match (shape, proj) {
        (Shape::Any, _) | (Shape::List(_) | Shape::Bytes, Proj::Slice(_)) => ty,
        (Shape::Struct(id, args), Proj::Field(field)) => {
            let template = *world
                .structs
                .get(id.0 as usize)?
                .field_types
                .get(field as usize)?;
            types.instantiate(template, &args)
        }
        (Shape::Tuple(parts), Proj::Field(field)) => *parts.get(field as usize)?,
        (Shape::Enum(id, args), Proj::Field(field)) => {
            let payloads = &world.enums.get(id.0 as usize)?.payloads;
            let mut found: Option<TypeId> = None;
            let mut agree = true;
            for template in payloads
                .iter()
                .filter_map(|payload| payload.get(field as usize))
            {
                let part = types.instantiate(*template, &args);
                agree &= found.is_none_or(|known| known == part);
                found = Some(part);
            }
            match (found, agree) {
                (Some(part), true) => part,
                (Some(_), false) => types.any(),
                (None, _) => return None,
            }
        }
        (Shape::List(element), Proj::Index(_)) => element,
        (Shape::Bytes, Proj::Index(_)) => types.intern(Shape::Fixed(IntKind::U8)),
        (Shape::Map(_, value), Proj::Key(_)) if place => value,
        (Shape::Map(_, value), Proj::Key(_)) => {
            types.intern(Shape::Enum(world.option, vec![value]))
        }
        _ => return None,
    })
}

/// The instance a constructor builds from its fields' types: each type parameter is what the field at
/// its first occurrence holds there, or Any.
fn bind(types: &Types, templates: &[TypeId], actual: &[TypeId], bound: &mut [Option<TypeId>]) {
    for (&template, &actual) in templates.iter().zip(actual) {
        bind_one(types, template, actual, bound);
    }
}

fn bind_one(types: &Types, template: TypeId, actual: TypeId, bound: &mut [Option<TypeId>]) {
    if !types.is_open(template) {
        return;
    }
    let (Some(shape), Some(held)) = (types.get(template), types.get(actual)) else {
        return;
    };
    if let Shape::Param(index) = *shape {
        if let Some(slot @ None) = bound.get_mut(index as usize) {
            *slot = Some(actual);
        }
        return;
    }
    let same = match (shape, held) {
        (Shape::Struct(id, _), Shape::Struct(other, _)) => id == other,
        (Shape::Enum(id, _), Shape::Enum(other, _)) => id == other,
        (shape, held) => std::mem::discriminant(shape) == std::mem::discriminant(held),
    };
    if same {
        let parts: Vec<(TypeId, TypeId)> = shape.components().zip(held.components()).collect();
        for (template, actual) in parts {
            bind_one(types, template, actual, bound);
        }
    }
}

/// The type arguments a struct or enum variant's fields give, and its fields at them.
pub fn constructed(
    types: &mut Types,
    generics: u32,
    templates: &[TypeId],
    actual: Option<&[TypeId]>,
) -> (Vec<TypeId>, Vec<TypeId>) {
    let mut bound = vec![None; generics as usize];
    if let Some(actual) = actual {
        bind(types, templates, actual, &mut bound);
    }
    let any = types.any();
    let args: Vec<TypeId> = bound.into_iter().map(|arg| arg.unwrap_or(any)).collect();
    let fields = templates
        .iter()
        .map(|&template| types.instantiate(template, &args))
        .collect();
    (args, fields)
}

/// A builtin's parameters and result at the argument types a call passes.
pub fn builtin_signature(
    types: &mut Types,
    world: &RunWorld,
    builtin: u32,
    arguments: &[Option<TypeId>],
) -> Option<(Vec<TypeId>, TypeId)> {
    let declared = world.builtins.get(builtin as usize)?;
    catalogue::instantiate(types, declared.id.0 as usize, arguments)
}

/// The catalogue's declarations, which a program's world begins with, their field types in `types`.
pub fn catalogue_world(
    types: &mut Types,
) -> (
    Vec<crate::run_world::RunStruct>,
    Vec<crate::run_world::RunEnum>,
) {
    catalogue::world(types)
}

struct Walker<'walk, 'program> {
    context: &'walk Context<'program>,
    body: &'walk Body,
}

impl Walker<'_, '_> {
    /// Steps from `start` to the end of its region, joining what leaves it into the frame points it
    /// reaches.
    fn propagate(
        &self,
        start: usize,
        mut state: Vec<Type>,
        points: &[bool],
        states: &mut [Option<Vec<Type>>],
        pending: &mut BTreeSet<usize>,
    ) {
        let mut pc = start;
        loop {
            let op = self.body.code[pc];
            self.step(pc, &mut state);
            if let Some(target) = branch_target(op) {
                self.join(states, pending, target as usize, &state);
            }
            if falls_through(op) && points.get(pc + 1) == Some(&true) {
                self.join(states, pending, pc + 1, &state);
            }
            pc += 1;
            if !falls_through(op) || pc >= self.body.code.len() || points[pc] {
                return;
            }
        }
    }

    fn join(
        &self,
        states: &mut [Option<Vec<Type>>],
        pending: &mut BTreeSet<usize>,
        target: usize,
        state: &[Type],
    ) {
        let Some(slot) = states.get_mut(target) else {
            return;
        };
        let changed = match slot {
            None => {
                *slot = Some(state.to_vec());
                true
            }
            Some(frame) => {
                let mut types = self.context.types.borrow_mut();
                let mut changed = false;
                for (old, &new) in frame.iter_mut().zip(state) {
                    let joined = match (*old, new) {
                        (Type::Owned(a), Type::Owned(b)) => Type::Owned(types.join(a, b)),
                        (Type::Lent(a), Type::Lent(b)) => Type::Lent(types.join(a, b)),
                        _ => Type::Void,
                    };
                    changed |= joined != *old;
                    *old = joined;
                }
                changed
            }
        };
        if changed {
            pending.insert(target);
        }
    }

    /// Applies one instruction: answers the register it writes, with its type, and whether a
    /// narrowing gave that type.
    fn step(&self, pc: usize, state: &mut [Type]) -> (Option<(Reg, Type)>, bool) {
        let op = self.body.code[pc];
        let effects = op.effects(self.context.tables);
        let mut narrowed = false;
        let derived = self.derive(op, state).map(|ty| {
            let types = self.context.types.borrow();
            match (ty.id(), self.body.narrowings.get(pc).copied().flatten()) {
                (Some(id), Some(narrowing))
                    if narrowing != id && !types.is_open(narrowing) && types.le(narrowing, id) =>
                {
                    narrowed = true;
                    ty.with(narrowing)
                }
                _ => ty,
            }
        });
        for &(reg, access) in &effects.accesses {
            if matches!(access, Access::Take(_) | Access::Drop | Access::Clobber)
                && let Some(slot) = state.get_mut(reg as usize)
            {
                *slot = Type::Void;
            }
        }
        let mut written = None;
        for &(reg, access) in &effects.accesses {
            if access == Access::Write
                && let (Some(slot), Some(ty)) = (state.get_mut(reg as usize), derived)
            {
                *slot = ty;
                written = Some((reg, ty));
            }
        }
        // An instruction that steps its own register in place writes its result there.
        if written.is_none()
            && let (Some(reg), Some(ty)) = (op.assigned_reg(), derived)
            && let Some(slot) = state.get_mut(reg as usize)
        {
            *slot = ty;
            written = Some((reg, ty));
        }
        (written, narrowed)
    }

    fn held(state: &[Type], reg: Reg) -> Option<TypeId> {
        state.get(reg as usize).copied().and_then(Type::id)
    }

    fn derive(&self, op: Op, state: &[Type]) -> Option<Type> {
        let context = self.context;
        let world = context.world;
        let shape = match op.result_rule() {
            ResultRule::Nothing => return None,
            ResultRule::Fixed(base) => {
                let mut types = context.types.borrow_mut();
                let any = types.any();
                match base {
                    Base::Any => Shape::Any,
                    Base::Int => Shape::Int,
                    Base::Float => Shape::Float,
                    Base::Bool => Shape::Bool,
                    Base::Unit => Shape::Unit,
                    Base::Str => Shape::Str,
                    Base::Number(kind) => Shape::of_number(kind),
                    Base::Set => Shape::Set(any),
                    Base::Deque => Shape::Deque(any),
                    Base::Option => Shape::Enum(world.option, vec![any]),
                }
            }
            ResultRule::Number(index) => context
                .numbers
                .get(index as usize)
                .map_or(Shape::Any, |number| Shape::of_number(number.kind())),
            ResultRule::Operand(source) => return Some(self.operand(source, state, true)),
            ResultRule::Path(source) => {
                return Some(self.operand(source, state, source.mode != Mode::Copy));
            }
            ResultRule::Store(target, source) => {
                let Root::Local(root) = target.root else {
                    return None;
                };
                return Some(if self.whole(target.path) {
                    self.operand(source, state, true)
                } else {
                    match state.get(root as usize).copied() {
                        Some(Type::Void) | None => Type::Owned(context.types.borrow_mut().any()),
                        Some(ty) => ty,
                    }
                });
            }
            ResultRule::Function(id) => {
                self.function_value(context.fns.get(id.0 as usize).copied())
            }
            ResultRule::Builtin(id) => {
                let mut types = context.types.borrow_mut();
                match builtin_signature(&mut types, world, id.0, &[]) {
                    Some((params, result)) => Shape::Callable(params, result),
                    None => Shape::Any,
                }
            }
            ResultRule::Constructor(id) => self.constructor(id, None),
            ResultRule::Variant(id, variant) => {
                let shape = self.variant(id, variant, None);
                let payload = world
                    .enums
                    .get(id.0 as usize)
                    .and_then(|info| info.payloads.get(variant as usize))
                    .is_some_and(|payload| !payload.is_empty());
                if payload {
                    shape
                } else {
                    match shape {
                        Shape::Callable(_, result) => return Some(Type::Owned(result)),
                        shape => shape,
                    }
                }
            }
            ResultRule::List(start, count) => {
                let element = self.join_run(state, start, count, 1);
                Shape::List(element)
            }
            ResultRule::Tuple(start, count) => {
                if count == 0 {
                    Shape::Unit
                } else {
                    let any = context.types.borrow_mut().any();
                    Shape::Tuple(
                        (start..start + count)
                            .map(|reg| Self::held(state, reg).unwrap_or(any))
                            .collect(),
                    )
                }
            }
            ResultRule::Map(start, pairs) => {
                let key = self.join_run(state, start, pairs, 2);
                let value = self.join_run(state, start + 1, pairs, 2);
                Shape::Map(key, value)
            }
            ResultRule::Closure(body) => match context.signatures.get(body.0 as usize) {
                Some((params, result)) => Shape::Closure(params.clone(), *result),
                None => Shape::Any,
            },
            ResultRule::Element(tuple, path) => {
                let any = context.types.borrow_mut().any();
                let mut ty = Self::held(state, tuple).unwrap_or(any);
                for &proj in context
                    .tables
                    .paths
                    .get(path as usize)
                    .into_iter()
                    .flatten()
                {
                    let mut types = context.types.borrow_mut();
                    ty = project(&mut types, world, ty, proj, true).unwrap_or(any);
                }
                return Some(Type::Owned(ty));
            }
            ResultRule::Item(source) => {
                let types = context.types.borrow();
                let collection = match source.place.root {
                    Root::Local(reg) => Self::held(state, reg),
                    Root::Capture(_) => None,
                };
                match collection.and_then(|id| types.get(id).cloned()) {
                    Some(
                        Shape::List(element)
                        | Shape::Set(element)
                        | Shape::Deque(element)
                        | Shape::Heap(element),
                    ) => return Some(Type::Owned(element)),
                    Some(Shape::Map(key, value)) => Shape::Tuple(vec![key, value]),
                    Some(Shape::Bytes) => Shape::Fixed(IntKind::U8),
                    _ => Shape::Any,
                }
            }
            ResultRule::Some(source) => {
                let payload = self.operand(source, state, true);
                let mut types = context.types.borrow_mut();
                let any = types.any();
                Shape::Enum(world.option, vec![payload.id().unwrap_or(any)])
            }
            ResultRule::Task(closure) => Shape::Task(self.returned(state, closure)),
            ResultRule::Supervised(closure) => {
                let value = self.returned(state, closure);
                let fault = context
                    .types
                    .borrow_mut()
                    .intern(Shape::Struct(FAULT, Vec::new()));
                Shape::Enum(world.result, vec![value, fault])
            }
            ResultRule::Fields(source, declaration) => {
                let held = self.operand(source, state, true).id();
                let mut types = context.types.borrow_mut();
                let fields = match held.and_then(|id| types.get(id).cloned()) {
                    Some(Shape::Struct(id, args)) => world.structs.get(id.0 as usize).map(|info| {
                        info.field_types
                            .iter()
                            .map(|&template| types.instantiate(template, &args))
                            .collect::<Vec<_>>()
                    }),
                    _ => None,
                };
                let any = types.any();
                Shape::Tuple(fields.unwrap_or_else(|| {
                    let count = context
                        .decompositions
                        .get(declaration as usize)
                        .map_or(0, |declaration| declaration.fields.len());
                    vec![any; count]
                }))
            }
            ResultRule::Constant(id) => {
                return Some(Type::Owned(
                    self.body_result(context.consts.get(id.0 as usize).copied()),
                ));
            }
            ResultRule::Body(body) => return Some(Type::Owned(self.body_result(Some(body)))),
            ResultRule::Call(callee) => {
                return Some(Type::Owned(self.call_result(op, callee, state)));
            }
        };
        Some(Type::Owned(context.types.borrow_mut().intern(shape)))
    }

    fn whole(&self, path: u32) -> bool {
        self.context
            .tables
            .paths
            .get(path as usize)
            .is_none_or(Vec::is_empty)
    }

    /// A whole local keeps its type through a move, is copied owned and borrowed lent; a capture and
    /// a projected part are read owned, a borrowed part lent.
    fn operand(&self, operand: Operand, state: &[Type], place: bool) -> Type {
        let context = self.context;
        let mut types = context.types.borrow_mut();
        let any = types.any();
        let root = match operand.place.root {
            Root::Local(reg) => state.get(reg as usize).copied().unwrap_or(Type::Void),
            Root::Capture(index) => self
                .body
                .captures
                .get(index as usize)
                .map_or(Type::Owned(any), |capture| Type::Owned(capture.ty)),
        };
        let mut ty = root.id().unwrap_or(any);
        let path = context.tables.paths.get(operand.place.path as usize);
        for &proj in path.into_iter().flatten() {
            ty = project(&mut types, context.world, ty, proj, place).unwrap_or(any);
        }
        match (operand.mode, root) {
            (Mode::Borrow, _) => Type::Lent(ty),
            (Mode::Move, Type::Lent(_)) if self.whole(operand.place.path) => Type::Lent(ty),
            _ => Type::Owned(ty),
        }
    }

    fn join_run(&self, state: &[Type], start: Reg, count: u32, step: u32) -> TypeId {
        let mut types = self.context.types.borrow_mut();
        let any = types.any();
        let mut joined: Option<TypeId> = None;
        for index in 0..count {
            let held = Self::held(state, start + index * step).unwrap_or(any);
            joined = Some(match joined {
                None => held,
                Some(known) => types.join(known, held),
            });
        }
        joined.unwrap_or(any)
    }

    /// What a closure register's body returns.
    fn returned(&self, state: &[Type], closure: Reg) -> TypeId {
        let result = Self::held(state, closure)
            .and_then(|id| instance(self.context.types.borrow().get(id)?));
        result.unwrap_or_else(|| self.context.types.borrow_mut().any())
    }

    fn function_value(&self, body: Option<BodyId>) -> Shape {
        match body.and_then(|body| self.context.signatures.get(body.0 as usize)) {
            Some((params, result)) => Shape::Callable(params.clone(), *result),
            None => Shape::Any,
        }
    }

    /// A struct's constructor at the field types given, or as a function value at Any arguments.
    fn constructor(&self, id: StructId, fields: Option<&[TypeId]>) -> Shape {
        let Some(info) = self.context.world.structs.get(id.0 as usize) else {
            return Shape::Any;
        };
        let mut types = self.context.types.borrow_mut();
        let (args, fields) = constructed(&mut types, info.generics, &info.field_types, fields);
        let instance = types.intern(Shape::Struct(id, args));
        Shape::Callable(fields, instance)
    }

    fn variant(&self, id: EnumId, variant: u32, fields: Option<&[TypeId]>) -> Shape {
        let Some(info) = self.context.world.enums.get(id.0 as usize) else {
            return Shape::Any;
        };
        let Some(payload) = info.payloads.get(variant as usize) else {
            return Shape::Any;
        };
        let mut types = self.context.types.borrow_mut();
        let (args, fields) = constructed(&mut types, info.generics, payload, fields);
        let instance = types.intern(Shape::Enum(id, args));
        Shape::Callable(fields, instance)
    }

    /// The type a call writes: its callee's result, a builtin's at its arguments' types, a
    /// constructor's instance at its fields' types.
    fn call_result(&self, op: Op, callee: Callee, state: &[Type]) -> TypeId {
        let context = self.context;
        let Op::Call(_, _, start, count, writebacks) = op else {
            return context.types.borrow_mut().any();
        };
        let arguments: Vec<Option<TypeId>> = (0..count)
            .map(|slot| {
                let seated = context
                    .tables
                    .writebacks
                    .get(writebacks as usize)
                    .and_then(|seated| seated.iter().find(|writeback| writeback.param == slot));
                match seated {
                    Some(writeback) => self.operand(writeback.source, state, true).id(),
                    None => Self::held(state, start + slot),
                }
            })
            .collect();
        let result =
            match callee {
                Callee::Fn(id) => Some(self.body_result(context.fns.get(id.0 as usize).copied())),
                Callee::Dictionary(index) => context
                    .tables
                    .dictionary_calls
                    .get(index as usize)
                    .map(|declaration| {
                        self.body_result(context.fns.get(declaration.function.0 as usize).copied())
                    }),
                Callee::Builtin(id) => {
                    let mut types = context.types.borrow_mut();
                    builtin_signature(&mut types, context.world, id.0, &arguments)
                        .map(|(_, result)| result)
                }
                Callee::Struct(id) => arguments
                    .iter()
                    .copied()
                    .collect::<Option<Vec<_>>>()
                    .and_then(|actual| instance(&self.constructor(id, Some(&actual)))),
                Callee::Variant(id, variant) => arguments
                    .iter()
                    .copied()
                    .collect::<Option<Vec<_>>>()
                    .and_then(|actual| instance(&self.variant(id, variant, Some(&actual)))),
                Callee::Value(reg) => {
                    Self::held(state, reg).and_then(|id| instance(context.types.borrow().get(id)?))
                }
                Callee::Bound(..) => None,
            };
        result.unwrap_or_else(|| context.types.borrow_mut().any())
    }

    fn body_result(&self, body: Option<BodyId>) -> TypeId {
        match body.and_then(|body| self.context.signatures.get(body.0 as usize)) {
            Some((_, result)) => *result,
            None => self.context.types.borrow_mut().any(),
        }
    }
}

/// What a function value of this shape returns.
fn instance(shape: &Shape) -> Option<TypeId> {
    match shape {
        Shape::Closure(_, result) | Shape::Callable(_, result) => Some(*result),
        _ => None,
    }
}
