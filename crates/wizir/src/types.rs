//! Register types derived forward from a body's entry, its annotations and the program's tables:
//! stage 0 computes frames by joining where paths meet ([ADR-0228] item 9), and the verifier checks
//! them in one pass (item 3). A type is an entry of the program's type table ([ADR-0236] item 2);
//! generic code is typed once over its type parameters, and a call into it by instantiation.

pub mod catalogue;

use std::cell::{Cell, RefCell};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::code::{
    Access, Base, Binding, Body, BodyId, Callee, CaptureDecl, CaptureSrc, ConformanceDecl,
    Decomposition, Frame, Mode, Number, Op, Operand, OwnershipClass, ParamMode, Place, Program,
    Proj, Reg, Rep, ResultRule, Root, Shape, Tables, Type, TypeId, Types, Typing,
};
use crate::ids::{EnumId, StructId};
use crate::image::{MAX_VERIFIER_FACTS, TOO_MANY_FACTS};
use crate::numeric::IntKind;
use crate::prelude::FAULT;
use crate::run_world::{RunStruct, RunWorld};

use catalogue::Signature;

/// The program's tables an instruction's result is derived from, and the type table it extends.
#[derive(Debug)]
pub struct Context<'program> {
    pub tables: Tables<'program>,
    pub numbers: &'program [Number],
    pub decompositions: &'program [Decomposition],
    pub world: &'program RunWorld,
    pub fns: &'program [BodyId],
    pub consts: &'program [BodyId],
    pub conformances: &'program [ConformanceDecl],
    /// Each body's parameter types and result.
    pub signatures: Vec<(Vec<TypeId>, TypeId)>,
    pub parameter_modes: Vec<Vec<ParamMode>>,
    pub borrowable: Vec<Vec<bool>>,
    /// Each body's type parameter count and capture declarations, which a closure of it meets.
    pub closures: Vec<(u32, Vec<CaptureDecl>)>,
    /// The program's types and every type derived from them.
    pub types: RefCell<Types>,
    builtins: RefCell<HashMap<u32, Signature>>,
}

/// Each body's type parameter count and capture declarations.
pub fn closures(bodies: &[Body]) -> Vec<(u32, Vec<CaptureDecl>)> {
    bodies
        .iter()
        .map(|body| (body.generics, body.captures.clone()))
        .collect()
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
        let tables = self.tables();
        Context {
            tables,
            numbers: &self.numbers,
            decompositions: &self.decompositions,
            world: &self.world,
            fns: &self.fns,
            consts: &self.consts,
            conformances: &self.conformances,
            signatures: signatures(&self.bodies),
            parameter_modes: self
                .bodies
                .iter()
                .map(|body| body.params.iter().map(|param| param.mode).collect())
                .collect(),
            borrowable: crate::memory::borrowable_params(&self.bodies, tables),
            closures: closures(&self.bodies),
            types: RefCell::new(self.types.clone()),
            builtins: RefCell::new(HashMap::new()),
        }
    }
}

impl<'program> Context<'program> {
    /// A context over parts of a program whose bodies change while it is in use.
    #[expect(
        clippy::too_many_arguments,
        reason = "the program's tables, borrowed apart from its bodies"
    )]
    pub fn of_parts(
        tables: Tables<'program>,
        numbers: &'program [Number],
        decompositions: &'program [Decomposition],
        world: &'program RunWorld,
        fns: &'program [BodyId],
        consts: &'program [BodyId],
        conformances: &'program [ConformanceDecl],
        bodies: &[Body],
        types: &Types,
    ) -> Self {
        Self {
            tables,
            numbers,
            decompositions,
            world,
            fns,
            consts,
            conformances,
            signatures: signatures(bodies),
            parameter_modes: bodies
                .iter()
                .map(|body| body.params.iter().map(|param| param.mode).collect())
                .collect(),
            borrowable: crate::memory::borrowable_params(bodies, tables),
            closures: closures(bodies),
            types: RefCell::new(types.clone()),
            builtins: RefCell::new(HashMap::new()),
        }
    }

    /// A builtin's signature as templates of this program's table.
    pub fn builtin(&self, builtin: u32) -> Option<Signature> {
        if let Some(known) = self.builtins.borrow().get(&builtin) {
            return Some(known.clone());
        }
        let declared = self.world.builtins.get(builtin as usize)?;
        let signature = catalogue::signature(&mut self.types.borrow_mut(), declared.id.0 as usize)?;
        self.builtins
            .borrow_mut()
            .insert(builtin, signature.clone());
        Some(signature)
    }

    fn intern(&self, shape: Shape) -> TypeId {
        self.types.borrow_mut().intern(shape)
    }

    /// `Param(0..count)`, a template's variables.
    fn params(&self, count: u32) -> Vec<TypeId> {
        (0..count)
            .map(|index| self.intern(Shape::Param(index)))
            .collect()
    }
}

#[derive(Debug)]
pub struct Inferred {
    pub frames: Vec<Frame>,
    pub typing: Typing,
    /// Per instruction, whether its result needed its annotation.
    pub annotated: Vec<bool>,
}

/// Stage 0's frame pass: every body's frames, and only the annotations a result needs.
pub fn settle(program: &mut Program) {
    let context = program.context();
    let inferred: Vec<Inferred> = program
        .bodies
        .iter()
        .map(|body| infer(&context, body))
        .collect();
    let types = context.types.into_inner();
    for (body, inferred) in program.bodies.iter_mut().zip(inferred) {
        for (annotation, &annotated) in body.annotations.iter_mut().zip(&inferred.annotated) {
            if !annotated {
                *annotation = None;
            }
        }
        // A scalar owns nothing, whether an annotation or its operands gave the result that type.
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

/// The types that hold on every path at each frame point, computed until they settle, as ASM's
/// `COMPUTE_FRAMES` does; a frame point no path reaches is unreachable. An instruction the
/// verifier would refuse writes nothing readable here.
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
    let walker = Walker {
        context,
        body,
        uses: None,
        bound: Cell::default(),
        pc: Cell::default(),
    };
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
    let walked = walk(context, body, &frames, |_| Ok(()), false)
        .unwrap_or_else(|_| unreachable!("a lenient walk refuses nothing"));
    Inferred {
        frames,
        typing: walked.typing,
        annotated: walked.annotated,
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

/// An instruction or frame the verifier refuses, and why.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Refused {
    pub pc: usize,
    pub invariant: &'static str,
}

#[derive(Debug)]
pub struct Walked {
    pub typing: Typing,
    /// Per instruction, whether its result needed its annotation.
    pub annotated: Vec<bool>,
    /// Each generic code a strict walk saw named, with its type parameters bound, and where first.
    pub(crate) uses: BTreeMap<(Generic, Binding), usize>,
    /// How many types `uses` binds.
    pub(crate) bound: usize,
}

/// Code whose type parameters an instruction binds.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Generic {
    Body(BodyId),
    Builtin(u32),
    Struct(StructId),
    Conformance(u32),
}

type Checked<T> = Result<T, &'static str>;

/// One pass in instruction order over one type per register, from the entry, taking each frame as
/// the types where it stands ([ADR-0228] item 3): its work is linear in the instructions' operands,
/// the frames' entries and the registers. After an unreachable frame the state is bottom, which
/// `check` is not shown, until the next frame. A strict walk refuses every instruction whose
/// operands do not have the types it reads and writes; a lenient one leaves its result `Void`.
pub fn walk(
    context: &Context<'_>,
    body: &Body,
    frames: &[Frame],
    mut check: impl FnMut(Event<'_>) -> Checked<()>,
    strict: bool,
) -> Result<Walked, Refused> {
    let length = body.code.len();
    let registers = body.registers as usize;
    let mut framed = vec![None; length];
    for frame in frames {
        if let Some(slot) = framed.get_mut(frame.pc as usize) {
            *slot = Some(frame);
        }
    }
    let walker = Walker {
        context,
        body,
        uses: strict.then(RefCell::default),
        bound: Cell::default(),
        pc: Cell::default(),
    };
    let mut state = vec![Type::Void; registers];
    let mut bottom = false;
    let mut set: Vec<Reg> = Vec::new();
    let mut record = Record {
        typing: Typing {
            reps: vec![None; registers],
            scalar: vec![true; registers],
            results: vec![None; length],
            result_reps: vec![None; length],
            result_holes: Default::default(),
        },
        held: vec![false; registers],
        annotated: vec![false; length],
    };
    for (reg, &ty) in body.entry.iter().enumerate() {
        if let Some(slot) = state.get_mut(reg) {
            *slot = ty;
            set.push(reg as Reg);
            record.note(context, reg, ty);
        }
    }
    for pc in 0..length {
        let refuse = |invariant| Refused { pc, invariant };
        let op = body.code[pc];
        if let Some(frame) = framed[pc] {
            let arrives = pc == 0 || falls_through(body.code[pc - 1]);
            if arrives && !bottom {
                check(Event::Arrives(&state, frame)).map_err(refuse)?;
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
            continue;
        }
        check(Event::Before(pc, &state)).map_err(refuse)?;
        walker.pc.set(pc);
        let (written, annotated) = match walker.step(pc, &mut state) {
            Ok(step) => step,
            Err(invariant) if strict => return Err(refuse(invariant)),
            Err(_) => (walker.apply(op, &mut state, None), false),
        };
        if strict && !annotated && body.annotations.get(pc).copied().flatten().is_some() {
            return Err(refuse(
                "an annotation instantiates only a result its operands leave unbound",
            ));
        }
        record.typing.results[pc] = written.map(|(_, ty)| ty);
        record.typing.result_reps[pc] = written
            .and_then(|(_, ty)| ty.id())
            .map(|id| context.types.borrow().rep(id));
        record.annotated[pc] = annotated;
        if let Some((reg, ty)) = written {
            set.push(reg);
            record.note(context, reg as usize, ty);
        }
        if let Some(target) = branch_target(op) {
            check(Event::Branches(
                pc,
                &state,
                framed.get(target as usize).copied().flatten(),
            ))
            .map_err(refuse)?;
        }
    }
    for (scalar, held) in record.typing.scalar.iter_mut().zip(&record.held) {
        *scalar &= held;
    }
    Ok(Walked {
        typing: record.typing,
        annotated: record.annotated,
        uses: walker.uses.map(RefCell::into_inner).unwrap_or_default(),
        bound: walker.bound.get(),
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

/// The register an instruction's result goes to.
pub fn written(op: Op, tables: Tables<'_>) -> Option<Reg> {
    op.assigned_reg().or_else(|| {
        op.effects(tables)
            .accesses
            .into_iter()
            .find_map(|(reg, access)| (access == Access::Write).then_some(reg))
    })
}

struct Record {
    typing: Typing,
    held: Vec<bool>,
    annotated: Vec<bool>,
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

fn accessible_struct(world: &RunWorld, id: StructId) -> Option<&RunStruct> {
    world
        .structs
        .get(id.0 as usize)
        .filter(|_| !catalogue::opaque(id))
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
    match (shape, proj) {
        (Shape::Never, _) | (Shape::List(_) | Shape::Bytes, Proj::Slice(_)) => Some(ty),
        (Shape::Struct(id, args), Proj::Field(field)) => {
            let template = *accessible_struct(world, id)?
                .field_types
                .get(field as usize)?;
            types.instantiate(template, &Binding::of(&args))
        }
        (Shape::Tuple(parts), Proj::Field(field)) => parts.get(field as usize).copied(),
        (Shape::Enum(id, args), Proj::Payload(variant, field)) => {
            let template = *world
                .enums
                .get(id.0 as usize)?
                .payloads
                .get(variant as usize)?
                .get(field as usize)?;
            types.instantiate(template, &Binding::of(&args))
        }
        (Shape::List(element), Proj::Index(_)) => Some(element),
        (Shape::Bytes, Proj::Index(_)) => Some(types.intern(Shape::Fixed(IntKind::U8))),
        (Shape::Map(_, value), Proj::Key(_)) if place => Some(value),
        (Shape::Map(_, value), Proj::Key(_)) => {
            Some(types.intern(Shape::Enum(world.option, vec![value])))
        }
        _ => None,
    }
}

struct Walker<'walk, 'program> {
    context: &'walk Context<'program>,
    body: &'walk Body,
    uses: Option<RefCell<BTreeMap<(Generic, Binding), usize>>>,
    bound: Cell<usize>,
    pc: Cell<usize>,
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
            if self.step(pc, &mut state).is_err() {
                self.apply(op, &mut state, None);
            }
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
                        (Type::Owned(a), Type::Owned(b)) => {
                            types.join(a, b).map_or(Type::Void, Type::Owned)
                        }
                        (Type::Lent(a), Type::Lent(b)) => {
                            types.join(a, b).map_or(Type::Void, Type::Lent)
                        }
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

    /// Applies one instruction: answers the register it writes, with its type, and whether it took
    /// its annotation; refuses one whose operands do not have the types it reads and writes.
    fn step(&self, pc: usize, state: &mut [Type]) -> Checked<(Option<(Reg, Type)>, bool)> {
        let op = self.body.code[pc];
        let annotation = self.body.annotations.get(pc).copied().flatten();
        let mut taken = false;
        let derived = self.derive(op, state, annotation, &mut taken)?;
        let derived = derived.map(|ty| self.cell_write(op, ty)).transpose()?;
        Ok((self.apply(op, state, derived), taken))
    }

    /// A write of a cell register stores into the cell, whose type is its own for the whole frame.
    fn cell_write(&self, op: Op, ty: Type) -> Checked<Type> {
        let Some(reg) = self.written(op) else {
            return Ok(ty);
        };
        let Some(index) = self.body.cells.iter().position(|&cell| cell == reg) else {
            return Ok(ty);
        };
        let cell = *self
            .body
            .cell_types
            .get(index)
            .ok_or("every cell has its type")?;
        let types = self.context.types.borrow();
        if ty.id().is_some_and(|id| types.within(id, cell)) {
            Ok(Type::Owned(cell))
        } else {
            Err("a cell holds its one type")
        }
    }

    fn written(&self, op: Op) -> Option<Reg> {
        written(op, self.context.tables)
    }

    /// Empties what the instruction consumes and writes its result: `None` leaves the written
    /// register `Void`.
    fn apply(&self, op: Op, state: &mut [Type], derived: Option<Type>) -> Option<(Reg, Type)> {
        let effects = op.effects(self.context.tables);
        for &(reg, access) in &effects.accesses {
            if matches!(access, Access::Take(_) | Access::Drop | Access::Clobber)
                && let Some(slot) = state.get_mut(reg as usize)
            {
                *slot = Type::Void;
            }
        }
        // A callee may write any function value into the place it was lent.
        if let Op::Call(_, _, _, _, writebacks) = op
            && let Some(lent) = self.context.tables.writebacks.get(writebacks as usize)
        {
            for reg in lent
                .iter()
                .filter_map(|back| self.whole_local(back.source.place))
            {
                if let Some(Type::Owned(ty)) = state.get_mut(reg as usize) {
                    *ty = self.widen(*ty);
                }
            }
        }
        let reg = self.written(op)?;
        let slot = state.get_mut(reg as usize)?;
        *slot = derived.unwrap_or(Type::Void);
        derived.map(|ty| (reg, ty))
    }

    fn held(state: &[Type], reg: Reg) -> Option<TypeId> {
        state.get(reg as usize).copied().and_then(Type::id)
    }

    fn value(state: &[Type], reg: Reg) -> Checked<TypeId> {
        Self::held(state, reg).ok_or("an operand holds a value")
    }

    fn shape(&self, ty: TypeId) -> Shape {
        self.context.types.borrow().shape(ty).clone()
    }

    fn never(&self, ty: TypeId) -> bool {
        self.context.types.borrow().is_never(ty)
    }

    fn within(&self, ty: TypeId, other: TypeId) -> bool {
        self.context.types.borrow().within(ty, other)
    }

    fn widen(&self, ty: TypeId) -> TypeId {
        self.context.types.borrow_mut().widen(ty)
    }

    fn uses(&self, generic: Generic, binding: &Binding) -> Result<(), &'static str> {
        let types = binding.iter().count();
        if let Some(uses) = &self.uses
            && types > 0
            && let Entry::Vacant(first) = uses.borrow_mut().entry((generic, binding.clone()))
        {
            first.insert(self.pc.get());
            self.bound.set(self.bound.get().saturating_add(types));
            if self.bound.get() > MAX_VERIFIER_FACTS {
                return Err(TOO_MANY_FACTS);
            }
        }
        Ok(())
    }

    /// The result `template` at `binding`, its free variables given by the annotation.
    fn result(
        &self,
        template: TypeId,
        binding: &mut Binding,
        annotation: Option<TypeId>,
        taken: &mut bool,
    ) -> Checked<TypeId> {
        let mut types = self.context.types.borrow_mut();
        if !types.free(template, binding) {
            return types
                .instantiate(template, binding)
                .ok_or("a result names only its template's variables");
        }
        let annotation = annotation.ok_or("a result its operands leave unbound is annotated")?;
        *taken = true;
        let instance = types.bind(template, annotation, binding)
            && types.instantiate(template, binding) == Some(annotation);
        instance
            .then_some(annotation)
            .ok_or("an annotation is an instance of its result")
    }

    #[expect(clippy::too_many_lines, reason = "one arm per result rule")]
    fn derive(
        &self,
        op: Op,
        state: &[Type],
        annotation: Option<TypeId>,
        taken: &mut bool,
    ) -> Checked<Option<Type>> {
        let context = self.context;
        let world = context.world;
        self.check(op, state)?;
        let owned = |ty: TypeId| -> Checked<Option<Type>> { Ok(Some(Type::Owned(ty))) };
        let leaf = |shape: Shape| owned(context.intern(shape));
        let open = |shape: fn(TypeId) -> Shape, taken: &mut bool| {
            let variable = context.intern(Shape::Param(0));
            let template = context.intern(shape(variable));
            owned(self.result(template, &mut Binding::default(), annotation, taken)?)
        };
        match op.result_rule() {
            ResultRule::Nothing => Ok(None),
            ResultRule::Fixed(base) => match base {
                Base::Int => leaf(Shape::Int),
                Base::Float => leaf(Shape::Float),
                Base::Bool => leaf(Shape::Bool),
                Base::Unit => leaf(Shape::Unit),
                Base::Str => leaf(Shape::Str),
                Base::Number(kind) => leaf(Shape::of_number(kind)),
                Base::Set => open(Shape::Set, taken),
                Base::Deque => open(Shape::Deque, taken),
                Base::Option => {
                    let variable = context.intern(Shape::Param(0));
                    let template = context.intern(Shape::Enum(world.option, vec![variable]));
                    owned(self.result(template, &mut Binding::default(), annotation, taken)?)
                }
            },
            ResultRule::Number(index) => {
                let number = context
                    .numbers
                    .get(index as usize)
                    .ok_or("a number names an entry of the pool")?;
                leaf(Shape::of_number(number.kind()))
            }
            ResultRule::Operand(source) => self.operand(source, state, true).map(Some),
            ResultRule::Path(source) => self
                .operand(source, state, source.mode != Mode::Copy)
                .map(Some),
            ResultRule::Store(target, source) => self.store(target, source, state),
            ResultRule::Function(id) => {
                let body = self.function(id.0)?;
                owned(self.signature_value(body, annotation, taken)?)
            }
            ResultRule::Builtin(id) => {
                let signature = context
                    .builtin(id.0)
                    .ok_or("a builtin names its catalogue row")?;
                let template = context.intern(Shape::Callable(signature.params, signature.result));
                let mut binding = Binding::default();
                let value = self.result(template, &mut binding, annotation, taken)?;
                self.uses(Generic::Builtin(id.0), &binding)?;
                owned(value)
            }
            ResultRule::Constructor(id) => {
                let info = accessible_struct(world, id)
                    .ok_or("a constructor names an accessible struct")?;
                let instance = context.intern(Shape::Struct(id, context.params(info.generics)));
                let template = context.intern(Shape::Callable(info.field_types.clone(), instance));
                let mut binding = Binding::default();
                let value = self.result(template, &mut binding, annotation, taken)?;
                self.uses(Generic::Struct(id), &binding)?;
                owned(value)
            }
            ResultRule::Variant(id, variant) => {
                let (instance, payload) = self.variant_template(id, variant)?;
                let template = if payload.is_empty() {
                    instance
                } else {
                    context.intern(Shape::Callable(payload, instance))
                };
                owned(self.result(template, &mut Binding::default(), annotation, taken)?)
            }
            ResultRule::List(start, count) => {
                let element = context.intern(Shape::Param(0));
                let template = context.intern(Shape::List(element));
                let mut binding = Binding::default();
                self.bind_run(state, start, count, 1, element, &mut binding)?;
                owned(self.result(template, &mut binding, annotation, taken)?)
            }
            ResultRule::Map(start, pairs) => {
                let key = context.intern(Shape::Param(0));
                let value = context.intern(Shape::Param(1));
                let template = context.intern(Shape::Map(key, value));
                let mut binding = Binding::default();
                self.bind_run(state, start, pairs, 2, key, &mut binding)?;
                self.bind_run(state, start + 1, pairs, 2, value, &mut binding)?;
                owned(self.result(template, &mut binding, annotation, taken)?)
            }
            ResultRule::Tuple(start, count) => {
                if count == 0 {
                    return leaf(Shape::Unit);
                }
                let parts = (start..start + count)
                    .map(|reg| Self::value(state, reg).map(|ty| self.widen(ty)))
                    .collect::<Checked<Vec<_>>>()?;
                leaf(Shape::Tuple(parts))
            }
            ResultRule::Closure(body) => {
                let Op::Closure(_, _, captures) = op else {
                    return Err("a closure rule belongs to a closure");
                };
                let made = self.closure(body, captures, state)?;
                if self.body.generics > 0 {
                    let own = context.params(self.body.generics);
                    self.uses(Generic::Body(body), &Binding::of(&own))?;
                }
                Ok(made)
            }
            ResultRule::Dictionary(conformance, start, count) => {
                self.dictionary(conformance, start, count, state, annotation, taken)
            }
            ResultRule::Element(tuple, path) => {
                let mut ty = Self::value(state, tuple)?;
                for &proj in self.path(path)? {
                    ty = self.step_type(ty, proj, true)?;
                }
                owned(ty)
            }
            ResultRule::Item(source) => {
                let Root::Local(reg) = source.place.root else {
                    return Err("an iteration element reads a local collection");
                };
                let collection = Self::value(state, reg)?;
                match self.shape(collection) {
                    Shape::List(element) | Shape::Set(element) | Shape::Deque(element) => {
                        owned(element)
                    }
                    Shape::Map(key, value) => leaf(Shape::Tuple(vec![key, value])),
                    Shape::Bytes => leaf(Shape::Fixed(IntKind::U8)),
                    Shape::Never => owned(collection),
                    _ => Err("an iteration element reads a collection"),
                }
            }
            ResultRule::Some(source) => {
                let payload = self.operand(source, state, true)?;
                let payload = self.widen(payload.id().ok_or("an operand holds a value")?);
                leaf(Shape::Enum(world.option, vec![payload]))
            }
            ResultRule::Task(closure) => leaf(Shape::Task(self.thunk(state, closure)?)),
            ResultRule::Supervised(closure) => {
                let value = self.thunk(state, closure)?;
                let fault = context.intern(Shape::Struct(FAULT, Vec::new()));
                leaf(Shape::Enum(world.result, vec![value, fault]))
            }
            ResultRule::Fields(source, declaration) => {
                let held = self
                    .operand(source, state, true)?
                    .id()
                    .ok_or("an operand holds a value")?;
                let nominal = context
                    .decompositions
                    .get(declaration as usize)
                    .ok_or("a decomposition names an existing declaration")?
                    .nominal;
                let Shape::Struct(id, args) = self.shape(held) else {
                    return Err("a decomposition takes apart its struct");
                };
                let info = accessible_struct(world, id)
                    .filter(|_| id == nominal)
                    .ok_or(
                        "a decomposition takes apart an accessible struct of its declared type",
                    )?;
                let binding = Binding::of(&args);
                let mut types = context.types.borrow_mut();
                let fields = info
                    .field_types
                    .iter()
                    .map(|&template| types.instantiate(template, &binding))
                    .collect::<Option<Vec<_>>>()
                    .ok_or("a declaration's fields name only its parameters")?;
                drop(types);
                leaf(Shape::Tuple(fields))
            }
            ResultRule::Constant(id) => {
                let body = *context
                    .consts
                    .get(id.0 as usize)
                    .ok_or("a constant index names an existing constant")?;
                owned(self.body_result(body)?)
            }
            ResultRule::Body(body) => {
                let mut binding = Binding::default();
                let value =
                    self.result(self.body_result(body)?, &mut binding, annotation, taken)?;
                self.uses(Generic::Body(body), &binding)?;
                owned(value)
            }
            ResultRule::Call(callee) => {
                let Op::Call(_, _, start, count, writebacks) = op else {
                    return Err("a call rule belongs to a call");
                };
                let result =
                    self.call(callee, state, (start, count), writebacks, annotation, taken)?;
                owned(result)
            }
        }
    }

    fn path(&self, path: u32) -> Checked<&[Proj]> {
        self.context
            .tables
            .paths
            .get(path as usize)
            .map(Vec::as_slice)
            .ok_or("a path index names an existing path")
    }

    fn step_type(&self, ty: TypeId, proj: Proj, place: bool) -> Checked<TypeId> {
        project(
            &mut self.context.types.borrow_mut(),
            self.context.world,
            ty,
            proj,
            place,
        )
        .ok_or("a projection matches its input type and fields")
    }

    /// The type a place's root holds, then each step's; a map key is within the map's key type and a
    /// slice is selected by a Range.
    fn place(&self, place: Place, state: &[Type], as_place: bool) -> Checked<(Type, TypeId)> {
        let root = match place.root {
            Root::Local(reg) => state.get(reg as usize).copied().unwrap_or(Type::Void),
            Root::Capture(index) => Type::Owned(
                self.body
                    .captures
                    .get(index as usize)
                    .ok_or("a capture root lies within its declared arity")?
                    .ty,
            ),
        };
        let mut ty = root.id().ok_or("an operand holds a value")?;
        for &proj in self.path(place.path)? {
            match (proj, self.shape(ty)) {
                (Proj::Key(selector), Shape::Map(key, _)) => {
                    let selector = Self::value(state, selector)?;
                    if !self.within(selector, key) {
                        return Err("a map key has the map's key type");
                    }
                }
                (Proj::Slice(selector), _) => {
                    let range = Self::value(state, selector)?;
                    if !matches!(self.shape(range), Shape::Struct(id, _) if id == self.context.world.range)
                    {
                        return Err("a slice selector is a Range");
                    }
                }
                _ => {}
            }
            ty = self.step_type(ty, proj, as_place)?;
        }
        Ok((root, ty))
    }

    /// A whole local keeps its type through a move, is copied owned and borrowed lent; a capture and
    /// a projected part are read owned, a borrowed part lent.
    fn operand(&self, operand: Operand, state: &[Type], place: bool) -> Checked<Type> {
        let (root, ty) = self.place(operand.place, state, place)?;
        let whole = self.path(operand.place.path)?.is_empty();
        Ok(match (operand.mode, root) {
            (Mode::Borrow, _) => Type::Lent(ty),
            (Mode::Move, Type::Lent(_))
                if whole && matches!(operand.place.root, Root::Local(_)) =>
            {
                Type::Lent(ty)
            }
            _ => Type::Owned(ty),
        })
    }

    fn value_of(&self, operand: Operand, state: &[Type]) -> Checked<TypeId> {
        self.operand(operand, state, true)?
            .id()
            .ok_or("an operand holds a value")
    }

    fn store(&self, target: Place, source: Operand, state: &[Type]) -> Checked<Option<Type>> {
        let written = self.operand(source, state, true)?;
        let value = written.id().ok_or("an operand holds a value")?;
        let whole = self.path(target.path)?.is_empty();
        match target.root {
            Root::Local(_) if whole => Ok(Some(written)),
            Root::Local(root) => {
                let (_, place) = self.place(target, state, true)?;
                if !self.within(value, place) {
                    return Err("a written value has its place's type");
                }
                Ok(Some(state[root as usize]))
            }
            Root::Capture(_) => {
                let (_, place) = self.place(target, state, true)?;
                if !self.within(value, place) {
                    return Err("a written value has its place's type");
                }
                Ok(None)
            }
        }
    }

    fn function(&self, id: u32) -> Checked<BodyId> {
        self.context
            .fns
            .get(id as usize)
            .copied()
            .ok_or("a function index names an existing function")
    }

    fn body_result(&self, id: BodyId) -> Checked<TypeId> {
        self.context
            .signatures
            .get(id.0 as usize)
            .map(|(_, result)| *result)
            .ok_or("an instruction names an existing body")
    }

    /// A function body as a value: a function value of its signature over its type parameters.
    fn signature_value(
        &self,
        body: BodyId,
        annotation: Option<TypeId>,
        taken: &mut bool,
    ) -> Checked<TypeId> {
        let (params, result) = self
            .context
            .signatures
            .get(body.0 as usize)
            .cloned()
            .ok_or("an instruction names an existing body")?;
        let template = self.context.intern(Shape::Callable(params, result));
        let mut binding = Binding::default();
        let value = self.result(template, &mut binding, annotation, taken)?;
        self.uses(Generic::Body(body), &binding)?;
        Ok(value)
    }

    /// An enum over its type parameters and a variant's payload templates.
    fn variant_template(&self, id: EnumId, variant: u32) -> Checked<(TypeId, Vec<TypeId>)> {
        let info = self
            .context
            .world
            .enums
            .get(id.0 as usize)
            .ok_or("a constructor names an existing variant")?;
        let payload = info
            .payloads
            .get(variant as usize)
            .ok_or("a constructor names an existing variant")?
            .clone();
        let instance = self
            .context
            .intern(Shape::Enum(id, self.context.params(info.generics)));
        Ok((instance, payload))
    }

    fn bind_run(
        &self,
        state: &[Type],
        start: Reg,
        count: u32,
        step: u32,
        variable: TypeId,
        binding: &mut Binding,
    ) -> Checked<()> {
        for index in 0..count {
            let held = Self::value(state, start + index * step)?;
            if !self
                .context
                .types
                .borrow_mut()
                .bind(variable, held, binding)
            {
                return Err("a collection's elements have one type");
            }
        }
        Ok(())
    }

    fn closure(&self, body: BodyId, captures: u32, state: &[Type]) -> Checked<Option<Type>> {
        let (generics, declarations) = self
            .context
            .closures
            .get(body.0 as usize)
            .ok_or("an instruction names an existing body")?;
        if *generics != self.body.generics {
            return Err("a closure body shares its maker's type parameters");
        }
        let sources = self
            .context
            .tables
            .captures
            .get(captures as usize)
            .ok_or("a capture index names an existing capture list")?;
        if sources.len() != declarations.len() {
            return Err("a closure capture list agrees with its body's declared arity");
        }
        for (&source, declaration) in sources.iter().zip(declarations) {
            let shared = match source {
                CaptureSrc::Shared(Root::Local(reg)) => {
                    let index = self
                        .body
                        .cells
                        .iter()
                        .position(|&cell| cell == reg)
                        .ok_or("a shared capture is a cell")?;
                    self.body.cell_types.get(index).copied()
                }
                CaptureSrc::Shared(Root::Capture(index)) => self
                    .body
                    .captures
                    .get(index as usize)
                    .filter(|capture| capture.storage == crate::code::CaptureStorage::Cell)
                    .map(|capture| capture.ty),
                CaptureSrc::Boxed(root) => {
                    let ty = self.value_of(Operand::new(root, Mode::Copy), state)?;
                    if !self.within(ty, declaration.ty) {
                        return Err("a capture has its declared type");
                    }
                    continue;
                }
                CaptureSrc::Snapshot(operand) => {
                    let ty = self.value_of(operand, state)?;
                    if !self.within(ty, declaration.ty) {
                        return Err("a capture has its declared type");
                    }
                    continue;
                }
            };
            if shared != Some(declaration.ty) {
                return Err("a shared capture's cell has the capture's type");
            }
        }
        let (params, result) = self
            .context
            .signatures
            .get(body.0 as usize)
            .cloned()
            .ok_or("an instruction names an existing body")?;
        Ok(Some(Type::Owned(
            self.context.intern(Shape::Closure(params, result)),
        )))
    }

    fn dictionary(
        &self,
        conformance: u32,
        start: Reg,
        count: u32,
        state: &[Type],
        annotation: Option<TypeId>,
        taken: &mut bool,
    ) -> Checked<Option<Type>> {
        let declared = self
            .context
            .conformances
            .get(conformance as usize)
            .ok_or("a dictionary names an existing conformance")?;
        let interface = declared
            .interface
            .ok_or("a dictionary's conformance has an interface")?;
        if declared.witnesses.len() != count as usize {
            return Err("a dictionary takes its conformance's bounds' dictionaries");
        }
        let mut binding = Binding::default();
        for (index, (bound, args)) in (0..).zip(&declared.witnesses) {
            let template = self.context.intern(Shape::Dict(*bound, args.clone()));
            let held = Self::value(state, start + index)?;
            if !self
                .context
                .types
                .borrow_mut()
                .bind(template, held, &mut binding)
            {
                return Err("a dictionary takes its conformance's bounds' dictionaries");
            }
        }
        let template = self
            .context
            .intern(Shape::Dict(interface, declared.args.clone()));
        let ty = self.result(template, &mut binding.clone(), annotation, taken)?;
        let mut types = self.context.types.borrow_mut();
        if !types.bind(template, ty, &mut binding) {
            return Err("a dictionary takes its conformance's bounds' dictionaries");
        }
        for (index, (bound, args)) in (0..).zip(&declared.witnesses) {
            let held = Self::value(state, start + index)?;
            if types.is_never(held) {
                continue;
            }
            let witness = types.intern(Shape::Dict(*bound, args.clone()));
            if types.instantiate(witness, &binding) != Some(held) {
                return Err("a dictionary takes its conformance's bounds' dictionaries");
            }
        }
        drop(types);
        self.uses(Generic::Conformance(conformance), &binding)?;
        Ok(Some(Type::Owned(ty)))
    }

    /// What a task's thunk returns: it is an owned closure that takes nothing.
    fn thunk(&self, state: &[Type], closure: Reg) -> Checked<TypeId> {
        match state.get(closure as usize).copied() {
            Some(Type::Owned(thunk)) => match self.shape(thunk) {
                Shape::Closure(params, result) if params.is_empty() => Ok(result),
                _ => Err("a task runs an owned closure that takes nothing"),
            },
            _ => Err("a task runs an owned closure that takes nothing"),
        }
    }

    /// Each argument's type: a register's, or for a writeback its place's.
    fn arguments(
        &self,
        state: &[Type],
        (start, count): (Reg, u32),
        writebacks: u32,
    ) -> Checked<Vec<(TypeId, bool)>> {
        let seated = self
            .context
            .tables
            .writebacks
            .get(writebacks as usize)
            .ok_or("a writeback index names an existing plan")?;
        (0..count)
            .map(
                |slot| match seated.iter().find(|writeback| writeback.param == slot) {
                    Some(writeback) => {
                        let place = writeback.source.place;
                        let (_, ty) = self.place(place, state, true)?;
                        let ty = if self.whole_local(place).is_some() {
                            self.widen(ty)
                        } else {
                            ty
                        };
                        Ok((ty, true))
                    }
                    None => Self::value(state, start + slot).map(|ty| (ty, false)),
                },
            )
            .collect()
    }

    /// The register a place is, when it is no part of one and no cell, whose type is fixed.
    fn whole_local(&self, place: Place) -> Option<Reg> {
        match place.root {
            Root::Local(reg)
                if self.path(place.path).is_ok_and(<[Proj]>::is_empty)
                    && !self.body.cells.contains(&reg) =>
            {
                Some(reg)
            }
            _ => None,
        }
    }

    /// Matches each argument against its parameter template, then requires it within the parameter
    /// at that binding, and an inout place's type equal to it.
    fn instantiate_call(
        &self,
        params: &[TypeId],
        arguments: &[(TypeId, bool)],
        binding: &mut Binding,
    ) -> Checked<()> {
        const MISMATCH: &str = "a call's argument has its parameter's type";
        if params.len() != arguments.len() {
            return Err("a call supplies every parameter");
        }
        let mut types = self.context.types.borrow_mut();
        let pairs = params
            .iter()
            .copied()
            .zip(arguments.iter().map(|&(ty, _)| ty));
        if !types.bind_arguments(pairs, binding) {
            return Err(MISMATCH);
        }
        for (&param, &(argument, inout)) in params.iter().zip(arguments) {
            let Some(param) = types.instantiate(param, binding) else {
                if types.is_never(argument) {
                    continue;
                }
                return Err(MISMATCH);
            };
            let fits = if inout {
                argument == param
            } else {
                types.within(argument, param)
            };
            if !fits {
                return Err(MISMATCH);
            }
        }
        Ok(())
    }

    fn call(
        &self,
        callee: Callee,
        state: &[Type],
        window: (Reg, u32),
        writebacks: u32,
        annotation: Option<TypeId>,
        taken: &mut bool,
    ) -> Checked<TypeId> {
        let context = self.context;
        let arguments = self.arguments(state, window, writebacks)?;
        for (slot, &(_, writeback)) in arguments.iter().enumerate() {
            if !writeback
                && matches!(state.get(window.0 as usize + slot), Some(Type::Lent(_)))
                && !self.accepts_lent(callee, slot)
            {
                return Err("a by-value call argument is owned");
            }
        }
        if matches!(callee, Callee::Struct(_) | Callee::Variant(..))
            && let (start, count) = window
            && (start..start + count)
                .any(|reg| !matches!(state.get(reg as usize), Some(Type::Owned(_))))
        {
            return Err("a constructor's fields are owned");
        }
        let mut binding = Binding::default();
        let (generic, params, result) = match callee {
            Callee::Fn(_) | Callee::Dictionary(_) => {
                let function = match callee {
                    Callee::Dictionary(index) => {
                        context
                            .tables
                            .dictionary_calls
                            .get(index as usize)
                            .ok_or("a dictionary call names an existing declaration")?
                            .function
                            .0
                    }
                    Callee::Fn(id) => id.0,
                    _ => unreachable!("matched as a function call"),
                };
                let body = self.function(function)?;
                let (params, result) = context
                    .signatures
                    .get(body.0 as usize)
                    .cloned()
                    .ok_or("a call names an existing function")?;
                (Generic::Body(body), params, result)
            }
            Callee::Builtin(id) => {
                let signature = context
                    .builtin(id.0)
                    .ok_or("a call names an existing builtin")?;
                (Generic::Builtin(id.0), signature.params, signature.result)
            }
            Callee::Struct(id) => {
                let info = accessible_struct(context.world, id)
                    .ok_or("a constructor names an accessible struct")?;
                let instance = context.intern(Shape::Struct(id, context.params(info.generics)));
                (Generic::Struct(id), info.field_types.clone(), instance)
            }
            Callee::Variant(id, variant) => {
                let (instance, payload) = self.variant_template(id, variant)?;
                self.instantiate_call(&payload, &arguments, &mut binding)?;
                return self.result(instance, &mut binding, annotation, taken);
            }
            Callee::Value(reg) => {
                let callee = Self::value(state, reg)?;
                let (params, result) = match self.shape(callee) {
                    Shape::Closure(params, result) | Shape::Callable(params, result) => {
                        (params, result)
                    }
                    Shape::Never => return Ok(callee),
                    _ => return Err("a value call's callee is a function value"),
                };
                if params.len() != arguments.len()
                    || params
                        .iter()
                        .zip(&arguments)
                        .any(|(&param, &(argument, _))| !self.within(argument, param))
                {
                    return Err("a call's argument has its parameter's type");
                }
                return Ok(result);
            }
            Callee::Bound(dictionary, index) => {
                return self.bound(state, dictionary, index, &arguments);
            }
        };
        self.instantiate_call(&params, &arguments, &mut binding)?;
        let result = self.result(result, &mut binding, annotation, taken)?;
        self.uses(generic, &binding)?;
        Ok(result)
    }

    fn accepts_lent(&self, callee: Callee, slot: usize) -> bool {
        let context = self.context;
        match callee {
            Callee::Fn(id) => {
                let body = context.fns.get(id.0 as usize).map(|body| body.0 as usize);
                body.is_some_and(|body| {
                    context
                        .parameter_modes
                        .get(body)
                        .and_then(|modes| modes.get(slot))
                        == Some(&ParamMode::Read)
                        || context
                            .borrowable
                            .get(body)
                            .and_then(|borrowable| borrowable.get(slot))
                            == Some(&true)
                })
            }
            Callee::Dictionary(index) => context
                .tables
                .dictionary_calls
                .get(index as usize)
                .is_some_and(|call| {
                    let param = call.params.get(slot);
                    param.is_some_and(|param| param.mode == ParamMode::Read)
                        || (param.is_some_and(|param| !param.ownership.is_linear())
                            && context
                                .fns
                                .get(call.function.0 as usize)
                                .and_then(|body| context.borrowable.get(body.0 as usize))
                                .and_then(|borrowable| borrowable.get(slot))
                                == Some(&true))
                }),
            Callee::Bound(_, index) => context
                .tables
                .bound_calls
                .get(index as usize)
                .and_then(|call| call.params.get(slot))
                .is_some_and(|param| param.mode == ParamMode::Read),
            Callee::Builtin(id) => {
                slot == 0
                    && context
                        .world
                        .builtins
                        .get(id.0 as usize)
                        .is_some_and(|builtin| builtin.row.first_read)
            }
            Callee::Value(_) | Callee::Struct(_) | Callee::Variant(..) => false,
        }
    }

    /// A requirement call through a dictionary of its interface: the requirement's types at the
    /// dictionary's arguments.
    fn bound(
        &self,
        state: &[Type],
        dictionary: Reg,
        index: u32,
        arguments: &[(TypeId, bool)],
    ) -> Checked<TypeId> {
        let declared = self
            .context
            .tables
            .bound_calls
            .get(index as usize)
            .ok_or("a bound call names an existing declaration")?;
        let held = Self::value(state, dictionary)?;
        let Shape::Dict(interface, args) = self.shape(held) else {
            return Err("a bound call's dictionary is one of its interface");
        };
        if interface != declared.interface {
            return Err("a bound call's dictionary is one of its interface");
        }
        let binding = Binding::of(&args);
        let mut types = self.context.types.borrow_mut();
        let params = declared
            .types
            .iter()
            .map(|&param| types.instantiate(param, &binding))
            .collect::<Option<Vec<_>>>()
            .ok_or("a requirement names only its interface's arguments")?;
        let result = types
            .instantiate(declared.result, &binding)
            .ok_or("a requirement names only its interface's arguments")?;
        let fits = params.len() == arguments.len()
            && params
                .iter()
                .zip(arguments)
                .all(|(&param, &(argument, inout))| {
                    if inout {
                        argument == param
                    } else {
                        types.within(argument, param)
                    }
                });
        if fits {
            Ok(result)
        } else {
            Err("a call's argument has its parameter's type")
        }
    }

    /// The checks an instruction makes of types it writes nowhere.
    fn check(&self, op: Op, state: &[Type]) -> Checked<()> {
        match op {
            Op::Eq(_, left, right)
            | Op::Ne(_, left, right)
            | Op::Lt(_, left, right)
            | Op::Le(_, left, right)
            | Op::Gt(_, left, right)
            | Op::Ge(_, left, right) => {
                let (left, right) = (Self::value(state, left)?, Self::value(state, right)?);
                let same =
                    self.widen(left) == self.widen(right) || self.never(left) || self.never(right);
                if same {
                    Ok(())
                } else {
                    Err("a comparison's operands have one type")
                }
            }
            Op::Supervise(_, _, Some(policy)) => {
                let limit = match self.shape(Self::value(state, policy)?) {
                    Shape::Struct(id, _) => accessible_struct(self.context.world, id)
                        .filter(|info| info.close.is_none()),
                    _ => None,
                };
                let types = self.context.types.borrow();
                match limit.map(|info| info.field_types.as_slice()) {
                    Some(&[field]) if types.rep(field) == Rep::Int => Ok(()),
                    _ => Err("a restart policy is one Int limit"),
                }
            }
            Op::IsVariant(_, source, id, _) => {
                let held = Self::value(state, source)?;
                match self.shape(held) {
                    Shape::Enum(enumeration, _) if enumeration == id => Ok(()),
                    Shape::Never => Ok(()),
                    _ => Err("a variant test reads a value of its enum"),
                }
            }
            Op::IterLen(_, collection) => {
                let held = Self::value(state, collection)?;
                match self.shape(held) {
                    Shape::List(_)
                    | Shape::Map(..)
                    | Shape::Set(_)
                    | Shape::Deque(_)
                    | Shape::Bytes
                    | Shape::Never => Ok(()),
                    _ => Err("an iteration length reads a collection"),
                }
            }
            Op::IterAdvance(_, collection) => {
                let held = Self::value(state, collection)?;
                match self.shape(held) {
                    Shape::Map(..) | Shape::Set(_) | Shape::Never => Ok(()),
                    _ => Err("an iteration cursor skips tombstones in a map or set"),
                }
            }
            Op::IterElem(_, source, _) => {
                let Root::Local(collection) = source.place.root else {
                    return Err("an iteration element reads a local collection");
                };
                match state.get(collection as usize).copied() {
                    Some(Type::Owned(_)) => Ok(()),
                    Some(Type::Lent(_)) if source.mode == Mode::Copy => Ok(()),
                    _ => Err("an iteration element moves only from an owned collection"),
                }
            }
            Op::WritePath(place, source) => {
                let value = self.value_of(source, state)?;
                let (_, ty) = self.place(place, state, true)?;
                if self.within(value, ty) {
                    Ok(())
                } else {
                    Err("a written value has its place's type")
                }
            }
            Op::CheckPlace(root, path) => self.place(Place { root, path }, state, true).map(drop),
            Op::TupleWrite(root, path, tuple, source_path, _) => {
                let mut element = Self::value(state, tuple)?;
                for &proj in self.path(source_path)? {
                    element = self.step_type(element, proj, true)?;
                }
                let whole = self.path(path)?.is_empty();
                if whole && matches!(root, Root::Local(_)) {
                    return Ok(());
                }
                let (_, ty) = self.place(Place { root, path }, state, true)?;
                if self.within(element, ty) {
                    Ok(())
                } else {
                    Err("a written value has its place's type")
                }
            }
            Op::Return(source) => {
                let held = Self::value(state, source)?;
                if !matches!(state.get(source as usize), Some(Type::Owned(_))) {
                    return Err("a return delivers an owned value");
                }
                if !self.within(held, self.body.result) {
                    return Err("a return delivers its body's result type");
                }
                for (slot, param) in self.body.params.iter().enumerate() {
                    if param.mode == ParamMode::Inout {
                        let restored = match (state.get(slot), self.body.entry.get(slot)) {
                            (Some(Type::Owned(held)), Some(Type::Owned(entry))) => {
                                self.within(*held, *entry)
                            }
                            _ => false,
                        };
                        if !restored {
                            return Err("a return restores each inout parameter's type");
                        }
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}
