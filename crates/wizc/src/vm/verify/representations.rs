use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::numeric::{IntKind, NumKind, NumOp};
use crate::vm::code::{Operand, ScalarType};

use super::{Body, ExecutionError, Op, Program, Reg, Root, Site};

const INT: u32 = 1;
const FLOAT: u32 = 2;
const BOOL: u32 = 4;
const UNIT: u32 = 8;
const NONSCALAR: u32 = 16;
const UNKNOWN: u32 = 32;
/// One bit per fixed-width integer and raw float slot representation above it.
const NUMERIC_BASE: u32 = 64;

type State = BTreeMap<Reg, u32>;

pub(super) fn verify(program: &Program) -> Result<(), ExecutionError> {
    for (id, entry) in program.bodies.iter().enumerate() {
        body(program, entry, id as u32)?;
    }
    Ok(())
}

fn body(program: &Program, body: &Body, id: u32) -> Result<(), ExecutionError> {
    if body.code.is_empty() {
        return Ok(());
    }
    let mut watched = BTreeSet::new();
    for &op in &body.code {
        match op {
            Op::AddInt(_, a, b)
            | Op::SubInt(_, a, b)
            | Op::MulInt(_, a, b)
            | Op::DivInt(_, a, b)
            | Op::RemInt(_, a, b)
            | Op::JumpIfIntGe(a, b, _)
            | Op::AddFloat(_, a, b)
            | Op::SubFloat(_, a, b)
            | Op::MulFloat(_, a, b)
            | Op::DivFloat(_, a, b)
            | Op::RemFloat(_, a, b)
            | Op::Numeric(_, a, b, _) => {
                watched.extend([a, b]);
            }
            Op::NumericUnary(_, src, _) => {
                watched.insert(src);
            }
            Op::AddIntImm(_, src, _)
            | Op::SubIntImm(_, src, _)
            | Op::MulIntImm(_, src, _)
            | Op::DivIntImm(_, src, _)
            | Op::RemIntImm(_, src, _)
            | Op::NegInt(_, src)
            | Op::IncrementInt(src, _)
            | Op::IterAdvance(src, _)
            | Op::IterElem(_, _, src)
            | Op::NegFloat(_, src)
            | Op::Not(_, src)
            | Op::JumpIfFalse(src, _)
            | Op::JumpIfTrue(src, _) => {
                watched.insert(src);
            }
            Op::Return(src) if body.result_scalar.is_some() => {
                watched.insert(src);
            }
            Op::Assign(_, source)
            | Op::Load(_, source)
            | Op::Store(_, source)
            | Op::ReadPath(_, source) => {
                if let Root::Local(src) = source.place.root
                    && source.place.path == 0
                {
                    watched.insert(src);
                }
            }
            Op::Call(_, callee, start, count, table) if program.function(callee).is_some() => {
                let function = program
                    .function(callee)
                    .expect("a function behind the guarded callee");
                let target = program.body(program.fns[function.0 as usize]);
                for writeback in &program.writebacks[table as usize] {
                    if let Root::Local(reg) = writeback.source.place.root
                        && writeback.source.place.path == 0
                    {
                        watched.insert(reg);
                    }
                }
                for slot in 0..count {
                    if target.scalar_types[slot as usize].is_some() {
                        watched.insert(start + slot);
                    }
                }
            }
            _ => {}
        }
    }
    let mut starts = BTreeSet::from([0]);
    for pc in 0..body.code.len() {
        let next = successors(body, pc);
        if next != [pc + 1] {
            starts.extend(
                next.into_iter()
                    .chain([pc + 1])
                    .filter(|&next| next < body.code.len()),
            );
        }
    }
    let starts: Vec<_> = starts.into_iter().collect();
    let mut entry = State::new();
    for reg in 0..body.param_count() {
        if watched.contains(&reg)
            && let Some(kind) = body.scalar_types[reg as usize]
        {
            entry.insert(reg, scalar(kind));
        }
    }
    let mut entries = vec![None; starts.len()];
    entries[0] = Some(entry);
    let mut queue = VecDeque::from([0]);
    while let Some(block) = queue.pop_front() {
        let end = starts.get(block + 1).copied().unwrap_or(body.code.len());
        let mut state = entries[block]
            .clone()
            .expect("scheduled representation block");
        for pc in starts[block]..end {
            transfer(program, body, &watched, &mut state, pc);
        }
        for next in successors(body, end - 1) {
            if next >= body.code.len() {
                continue;
            }
            let target = starts
                .binary_search(&next)
                .expect("representation block target");
            let changed = match &mut entries[target] {
                None => {
                    entries[target] = Some(state.clone());
                    true
                }
                Some(previous) => join(previous, &state),
            };
            if changed && !queue.contains(&target) {
                queue.push_back(target);
            }
        }
    }
    for (block, entry) in entries.into_iter().enumerate() {
        let Some(mut state) = entry else {
            continue;
        };
        let end = starts.get(block + 1).copied().unwrap_or(body.code.len());
        for pc in starts[block]..end {
            instruction(
                program,
                body,
                &state,
                Site {
                    body: Some(id),
                    pc: Some(pc as u32),
                },
                pc,
            )?;
            transfer(program, body, &watched, &mut state, pc);
        }
    }
    Ok(())
}

fn successors(body: &Body, pc: usize) -> Vec<usize> {
    match body.code[pc] {
        Op::Jump(target) | Op::IncrementInt(_, target) => vec![target as usize],
        Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target) | Op::JumpIfIntGe(_, _, target) => {
            vec![pc + 1, target as usize]
        }
        Op::Return(_) | Op::Panic(_) | Op::Unreachable => Vec::new(),
        _ => vec![pc + 1],
    }
}

fn scalar(kind: ScalarType) -> u32 {
    match kind {
        ScalarType::Int => INT,
        ScalarType::Float => FLOAT,
        ScalarType::Bool => BOOL,
        ScalarType::Unit => UNIT,
        ScalarType::Fixed(kind) => NUMERIC_BASE << kind as u32,
        ScalarType::Raw(kind) => NUMERIC_BASE << (IntKind::ALL.len() as u32 + kind as u32),
    }
}

fn transfer(program: &Program, body: &Body, watched: &BTreeSet<Reg>, state: &mut State, pc: usize) {
    let op = body.code[pc];
    let mut output = result(program, body, state, pc);
    if output == UNKNOWN
        && let Some(kind) = body.scalar_results[pc]
    {
        output = scalar(kind);
    }
    match op {
        Op::Release(reg) => {
            state.remove(&reg);
        }
        Op::Cleanup(_, plan) => {
            for drop in &program.cleanups[plan as usize].entries {
                state.remove(&drop.slot);
            }
        }
        Op::Call(_, _, _, _, table) => {
            for writeback in &program.writebacks[table as usize] {
                if writeback.source.place.path == 0
                    && let Root::Local(reg) = writeback.source.place.root
                {
                    state.remove(&reg);
                }
            }
        }
        _ => {}
    }
    if matches!(
        op,
        Op::Call(..) | Op::CallDefault(..) | Op::ScopeExit | Op::Spawn(..)
    ) {
        for cell in &body.cells {
            state.remove(cell);
        }
    }
    if let Some(dst) = op.assigned_reg()
        && watched.contains(&dst)
    {
        if output == UNKNOWN {
            state.remove(&dst);
        } else {
            state.insert(dst, output);
        }
    }
    if let Op::Store(place, _) = op
        && let Root::Local(dst) = place.root
        && place.path == 0
        && watched.contains(&dst)
    {
        if output == UNKNOWN {
            state.remove(&dst);
        } else {
            state.insert(dst, output);
        }
    }
}

fn join(into: &mut State, from: &State) -> bool {
    let old = into.clone();
    for (&reg, &mask) in from {
        let joined = value(into, reg) | mask;
        into.insert(reg, joined);
    }
    for (&reg, &mask) in &old {
        if !from.contains_key(&reg) {
            into.insert(reg, mask | UNKNOWN);
        }
    }
    *into != old
}

fn instruction(
    program: &Program,
    body: &Body,
    state: &State,
    site: Site,
    pc: usize,
) -> Result<(), ExecutionError> {
    let require = |reg, expected| {
        site.require(
            compatible(value(state, reg), expected),
            "a typed operation reads its pointwise representation",
        )
    };
    match body.code[pc] {
        Op::AddInt(_, a, b)
        | Op::SubInt(_, a, b)
        | Op::MulInt(_, a, b)
        | Op::DivInt(_, a, b)
        | Op::RemInt(_, a, b)
        | Op::JumpIfIntGe(a, b, _) => {
            require(a, INT)?;
            require(b, INT)?;
        }
        Op::AddIntImm(_, src, _)
        | Op::SubIntImm(_, src, _)
        | Op::MulIntImm(_, src, _)
        | Op::DivIntImm(_, src, _)
        | Op::RemIntImm(_, src, _)
        | Op::NegInt(_, src)
        | Op::IncrementInt(src, _)
        | Op::IterAdvance(src, _)
        | Op::IterElem(_, _, src) => require(src, INT)?,
        Op::AddFloat(_, a, b)
        | Op::SubFloat(_, a, b)
        | Op::MulFloat(_, a, b)
        | Op::DivFloat(_, a, b)
        | Op::RemFloat(_, a, b) => {
            require(a, FLOAT)?;
            require(b, FLOAT)?;
        }
        Op::NegFloat(_, src) => require(src, FLOAT)?,
        Op::Numeric(_, a, b, numeric) => {
            let operands = numeric_mask(numeric.kind);
            require(a, operands)?;
            if matches!(numeric.op, NumOp::Shl | NumOp::Shr) {
                require(b, INT)?;
            } else {
                require(b, operands)?;
            }
        }
        Op::NumericUnary(_, src, numeric) => require(src, numeric_mask(numeric.kind))?,
        Op::Not(_, src) | Op::JumpIfFalse(src, _) | Op::JumpIfTrue(src, _) => require(src, BOOL)?,
        Op::Return(src) => {
            if let Some(kind) = body.result_scalar {
                require(src, scalar(kind))?;
            }
        }
        Op::Call(_, callee, start, count, table) if program.function(callee).is_some() => {
            let function = program
                .function(callee)
                .expect("a function behind the guarded callee");
            let target = program.body(program.fns[function.0 as usize]);
            let seated = seat(program, state, start, table);
            for slot in 0..count {
                if let Some(kind) = target.scalar_types[slot as usize] {
                    let reg = start + slot;
                    let actual = seated
                        .get(&reg)
                        .copied()
                        .unwrap_or_else(|| value(state, reg));
                    site.require(
                        compatible(actual, scalar(kind)),
                        "a typed operation reads its pointwise representation",
                    )?;
                }
            }
        }
        _ => {}
    }
    if let Some(dst) = body.code[pc].assigned_reg() {
        let actual = result(program, body, state, pc);
        if let Some(kind) = body.scalar_results[pc] {
            site.require(
                compatible(actual, scalar(kind)),
                "a result annotation agrees with its pointwise representation",
            )?;
        }
        if let Some(kind) = body.scalar_types[dst as usize] {
            site.require(
                compatible(actual, scalar(kind)),
                "a register-wide annotation agrees with every reaching write",
            )?;
        }
        site.require(
            !body.scalar[dst as usize] || actual & NONSCALAR == 0,
            "a scalar register never receives a nonscalar result",
        )?;
    }
    Ok(())
}

fn result(program: &Program, body: &Body, state: &State, pc: usize) -> u32 {
    match body.code[pc] {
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
        | Op::IncrementInt(..)
        | Op::IterLen(..)
        | Op::IterAdvance(..) => INT,
        Op::Number(_, index) => numeric_mask(program.numbers[index as usize].kind()),
        Op::Numeric(.., numeric) | Op::NumericUnary(.., numeric) => numeric_mask(numeric.kind),
        Op::Float(..)
        | Op::AddFloat(..)
        | Op::SubFloat(..)
        | Op::MulFloat(..)
        | Op::DivFloat(..)
        | Op::RemFloat(..)
        | Op::NegFloat(..) => FLOAT,
        Op::Bool(..)
        | Op::Not(..)
        | Op::Eq(..)
        | Op::Ne(..)
        | Op::Lt(..)
        | Op::Le(..)
        | Op::Gt(..)
        | Op::Ge(..)
        | Op::IsVariant(..) => BOOL,
        Op::Unit(..) => UNIT,
        Op::Assign(_, source)
        | Op::Load(_, source)
        | Op::Store(_, source)
        | Op::ReadPath(_, source) => operand(state, source),
        Op::Call(_, callee, ..) if program.function(callee).is_some() => program
            .body(
                program.fns[program
                    .function(callee)
                    .expect("a function behind the guarded callee")
                    .0 as usize],
            )
            .result_scalar
            .map_or(UNKNOWN, scalar),
        Op::CallDefault(_, target) => program.body(target).result_scalar.map_or(UNKNOWN, scalar),
        Op::ConstRef(_, target) => program
            .body(program.consts[target.0 as usize])
            .result_scalar
            .map_or(UNKNOWN, scalar),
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
        | Op::Decompose(..)
        | Op::Concat(..)
        | Op::Format(..)
        | Op::Some(..)
        | Op::None(..)
        | Op::Spawn(..) => NONSCALAR,
        Op::Call(..) | Op::IterElem(..) => UNKNOWN,
        Op::Release(..)
        | Op::Cleanup(..)
        | Op::WritePath(..)
        | Op::TupleWrite(..)
        | Op::CheckPlace(..)
        | Op::Jump(..)
        | Op::JumpIfFalse(..)
        | Op::JumpIfTrue(..)
        | Op::JumpIfIntGe(..)
        | Op::Return(..)
        | Op::Panic(..)
        | Op::Unreachable
        | Op::ScopeEnter
        | Op::ScopeExit => UNKNOWN,
    }
}

fn value(state: &State, reg: Reg) -> u32 {
    state.get(&reg).copied().unwrap_or(UNKNOWN)
}

fn compatible(actual: u32, expected: u32) -> bool {
    actual & !(expected | UNKNOWN) == 0
}

/// The representation a numeric instruction's operands and result have.
fn numeric_mask(kind: NumKind) -> u32 {
    ScalarType::of(kind).map_or(NONSCALAR, scalar)
}

fn seat(program: &Program, state: &State, start: Reg, table: u32) -> State {
    let mut seated = State::new();
    for writeback in &program.writebacks[table as usize] {
        let actual = match (writeback.source.place.root, writeback.source.place.path) {
            (Root::Local(reg), 0) => seated
                .get(&reg)
                .copied()
                .unwrap_or_else(|| value(state, reg)),
            _ => UNKNOWN,
        };
        if writeback.source.mode == crate::vm::code::Mode::Move
            && writeback.source.place.path == 0
            && let Root::Local(reg) = writeback.source.place.root
        {
            seated.insert(reg, UNKNOWN);
        }
        let reg = start + writeback.param;
        seated.insert(reg, actual);
    }
    seated
}

fn operand(state: &State, source: Operand) -> u32 {
    match (source.place.root, source.place.path) {
        (Root::Local(reg), 0) => value(state, reg),
        _ => UNKNOWN,
    }
}

#[cfg(test)]
mod tests;
