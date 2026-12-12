//! Register types derived forward from a body's entry, its narrowings and the program's tables: stage 0
//! computes frames by joining where paths meet ([ADR-0228] item 9), and the verifier checks them in one
//! pass (item 3).

pub(crate) mod builtins;

use std::collections::BTreeSet;
use std::convert::Infallible;

use crate::code::{
    Access, Body, BodyId, Callee, Decomposition, DictionaryCallDecl, Frame, Mode, Number, Op,
    Operand, Program, Reg, Rep, ResultRule, Root, Tables, Type, Typing,
};
use crate::ids::EnumId;

/// The program's tables an instruction's result is derived from.
#[derive(Debug)]
pub struct Context<'program> {
    pub tables: Tables<'program>,
    pub numbers: &'program [Number],
    pub decompositions: &'program [Decomposition],
    pub enum_variant_arities: &'program [Vec<u32>],
    pub fns: &'program [BodyId],
    pub consts: &'program [BodyId],
    pub(crate) builtin_results: Vec<Rep>,
    /// Each body's `result`.
    pub results: Vec<Rep>,
    pub option: EnumId,
    pub result: EnumId,
}

impl Program {
    pub fn context(&self) -> Context<'_> {
        Context {
            tables: self.tables(),
            numbers: &self.numbers,
            decompositions: &self.decompositions,
            enum_variant_arities: &self.enum_variant_arities,
            fns: &self.fns,
            consts: &self.consts,
            builtin_results: builtins::results(&self.world.builtins),
            results: self.bodies.iter().map(|body| body.result).collect(),
            option: self.world.option,
            result: self.world.result,
        }
    }
}

#[derive(Debug)]
pub struct Inferred {
    pub frames: Vec<Frame>,
    pub typing: Typing,
    /// Per instruction, whether its narrowing narrows a result its operands leave `Any`.
    pub narrows: Vec<bool>,
}

/// Stage 0's frame pass: every body's frames, and only the narrowings that narrow.
pub fn settle(program: &mut Program) {
    let inferred: Vec<Inferred> = {
        let context = program.context();
        program
            .bodies
            .iter()
            .map(|body| infer(&context, body))
            .collect()
    };
    for (body, inferred) in program.bodies.iter_mut().zip(inferred) {
        for (narrowing, narrows) in body.narrowings.iter_mut().zip(inferred.narrows) {
            if !narrows {
                *narrowing = None;
            }
        }
        body.frames = inferred.frames;
        body.typing = inferred.typing;
    }
}

/// The least types that hold on every path at each frame point, computed until they settle, as
/// ASM's `COMPUTE_FRAMES` does; a frame point no path reaches holds nothing and passes nothing on.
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
            registers: states[pc].as_deref().map_or_else(Vec::new, |state| {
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

/// What the one pass over a body shows its checker.
#[derive(Clone, Copy, Debug)]
pub enum Event<'walk> {
    /// The types before an instruction a path reaches.
    Before(usize, &'walk [Type]),
    /// Control arrives at a frame by falling through, or from the entry at the first instruction.
    Arrives(&'walk [Type], &'walk Frame),
    /// A branch a path reaches leaves these types for its target's frame, if it has one.
    Branches(usize, &'walk [Type], Option<&'walk Frame>),
}

#[derive(Debug)]
pub struct Walked {
    pub typing: Typing,
    /// Per instruction, whether its narrowing narrows a result its operands leave `Any`.
    pub narrows: Vec<bool>,
}

/// One pass in instruction order over one type per register, from the entry, taking each frame as
/// the types where it stands ([ADR-0228] item 3): its work is linear in the instructions' operands,
/// the frames' entries and the registers. `check` sees each instruction a path from the entry
/// reaches; the types of one no path reaches come from its frame, unchecked.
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
    let live = reachable(&body.code);
    let walker = Walker { context, body };
    let mut state = vec![Type::Void; registers];
    let mut set: Vec<Reg> = Vec::new();
    let mut record = Record {
        typing: Typing {
            reps: vec![None; registers],
            scalar: vec![true; registers],
            results: vec![None; length],
        },
        held: vec![false; registers],
        narrows: vec![false; length],
    };
    for (reg, &ty) in body.entry.iter().enumerate() {
        if let Some(slot) = state.get_mut(reg) {
            *slot = ty;
            set.push(reg as Reg);
            if let Some(rep) = ty.rep() {
                record.note(reg, rep);
            }
        }
    }
    for pc in 0..length {
        let op = body.code[pc];
        if let Some(frame) = framed[pc] {
            let arrives = pc == 0 || (live[pc - 1] && falls_through(body.code[pc - 1]));
            if arrives && live[pc] {
                check(Event::Arrives(&state, frame))?;
            }
            for reg in set.drain(..) {
                state[reg as usize] = Type::Void;
            }
            for &(reg, ty) in &frame.registers {
                if let Some(slot) = state.get_mut(reg as usize) {
                    *slot = ty;
                    set.push(reg);
                }
            }
        }
        if live[pc] {
            check(Event::Before(pc, &state))?;
        }
        let (written, narrowed) = walker.step(pc, &mut state);
        record.typing.results[pc] = written.map(|(_, ty)| ty);
        record.narrows[pc] = narrowed;
        if let Some((reg, ty)) = written {
            set.push(reg);
            if let Some(rep) = ty.rep() {
                record.note(reg as usize, rep);
            }
        }
        if live[pc]
            && let Some(target) = branch_target(op)
        {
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

/// Every instruction a path from the entry reaches.
pub fn reachable(code: &[Op]) -> Vec<bool> {
    let mut live = vec![false; code.len()];
    let mut pending = vec![0];
    while let Some(pc) = pending.pop() {
        let Some(seen) = live.get_mut(pc) else {
            continue;
        };
        if *seen {
            continue;
        }
        *seen = true;
        let op = code[pc];
        if falls_through(op) {
            pending.push(pc + 1);
        }
        if let Some(target) = branch_target(op) {
            pending.push(target as usize);
        }
    }
    live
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
    fn note(&mut self, reg: usize, rep: Rep) {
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
                join(states, pending, target as usize, &state);
            }
            if falls_through(op) && points.get(pc + 1) == Some(&true) {
                join(states, pending, pc + 1, &state);
            }
            pc += 1;
            if !falls_through(op) || pc >= self.body.code.len() || points[pc] {
                return;
            }
        }
    }

    /// Applies one instruction: answers the register it writes, with its type, and whether a
    /// narrowing gave that type.
    fn step(&self, pc: usize, state: &mut [Type]) -> (Option<(Reg, Type)>, bool) {
        let op = self.body.code[pc];
        let effects = op.effects(self.context.tables);
        let mut narrowed = false;
        let derived = self.derive(op, state).map(|ty| {
            match (ty.rep(), self.body.narrowings.get(pc).copied().flatten()) {
                (Some(Rep::Any), Some(narrowing)) if narrowing != Rep::Any => {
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

    fn derive(&self, op: Op, state: &[Type]) -> Option<Type> {
        let context = self.context;
        let rep = match op.result_rule() {
            ResultRule::Nothing => return None,
            ResultRule::Fixed(rep) => rep,
            ResultRule::OptionEnum => Rep::Enum(context.option),
            ResultRule::ResultEnum => Rep::Enum(context.result),
            ResultRule::Number(index) => context
                .numbers
                .get(index as usize)
                .map_or(Rep::Any, |number| Rep::of_number(number.kind())),
            ResultRule::Operand(source) => return Some(self.operand(source, state)),
            ResultRule::Store(target, source) => {
                let Root::Local(_) = target.root else {
                    return None;
                };
                return Some(if target.path == 0 {
                    self.operand(source, state)
                } else {
                    Type::Owned(Rep::Any)
                });
            }
            ResultRule::Variant(id, variant) => context
                .enum_variant_arities
                .get(id.0 as usize)
                .and_then(|variants| variants.get(variant as usize))
                .map_or(Rep::Any, |&arity| {
                    if arity == 0 {
                        Rep::Enum(id)
                    } else {
                        Rep::Callable
                    }
                }),
            ResultRule::Decomposition(declaration) => context
                .decompositions
                .get(declaration as usize)
                .map_or(Rep::Any, |declaration| {
                    Rep::Tuple(declaration.fields.len() as u32)
                }),
            ResultRule::Constant(id) => {
                self.body_result(context.consts.get(id.0 as usize).copied())
            }
            ResultRule::Body(body) => self.body_result(Some(body)),
            ResultRule::Call(callee) => self.callee_result(callee),
        };
        Some(Type::Owned(rep))
    }

    /// A whole local keeps its type through a move, is copied owned and borrowed lent; a capture and
    /// a projected part are read owned, a borrowed part lent.
    fn operand(&self, operand: Operand, state: &[Type]) -> Type {
        let whole = self
            .context
            .tables
            .paths
            .get(operand.place.path as usize)
            .is_none_or(Vec::is_empty);
        if !whole {
            return match operand.mode {
                Mode::Borrow => Type::Lent(Rep::Any),
                Mode::Copy | Mode::Move => Type::Owned(Rep::Any),
            };
        }
        match operand.place.root {
            Root::Local(reg) => {
                let ty = state.get(reg as usize).copied().unwrap_or(Type::Void);
                let rep = ty.rep().unwrap_or(Rep::Any);
                match (operand.mode, ty) {
                    (Mode::Borrow, _) => Type::Lent(rep),
                    (Mode::Copy, _) | (Mode::Move, Type::Void) => Type::Owned(rep),
                    (Mode::Move, ty) => ty,
                }
            }
            Root::Capture(index) => Type::Owned(
                self.body
                    .captures
                    .get(index as usize)
                    .map_or(Rep::Any, |capture| capture.rep),
            ),
        }
    }

    fn callee_result(&self, callee: Callee) -> Rep {
        let context = self.context;
        match callee {
            Callee::Fn(id) => self.function_result(id.0),
            Callee::Dictionary(index) => context
                .tables
                .dictionary_calls
                .get(index as usize)
                .map_or(Rep::Any, |declaration: &DictionaryCallDecl| {
                    self.function_result(declaration.function.0)
                }),
            Callee::Struct(id) => Rep::Struct(id),
            Callee::Variant(id, _) => Rep::Enum(id),
            Callee::Builtin(id) => context
                .builtin_results
                .get(id.0 as usize)
                .copied()
                .unwrap_or(Rep::Any),
            Callee::Value(_) | Callee::Bound(..) => Rep::Any,
        }
    }

    fn function_result(&self, function: u32) -> Rep {
        self.body_result(self.context.fns.get(function as usize).copied())
    }

    fn body_result(&self, body: Option<BodyId>) -> Rep {
        body.and_then(|body| self.context.results.get(body.0 as usize))
            .copied()
            .unwrap_or(Rep::Any)
    }
}

fn join(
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
            let mut changed = false;
            for (old, &new) in frame.iter_mut().zip(state) {
                let joined = old.join(new);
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
