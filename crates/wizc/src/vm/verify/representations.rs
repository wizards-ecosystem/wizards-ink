use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::numeric::{IntKind, NumKind, NumOp};
use crate::vm::code::{Mode, Operand, ScalarType, local_place, unary};

use super::{Body, Callee, CodeLocation, ExecutionError, Op, Program, Reg, Root, successors};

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
        body(program, entry, id)?;
    }
    Ok(())
}

fn body(program: &Program, body: &Body, id: usize) -> Result<(), ExecutionError> {
    if body.code.is_empty() {
        return Ok(());
    }
    let watched = watched_registers(program, body);
    let starts = block_starts(body);
    let entries = block_entries(program, body, &watched, &starts);
    for (block, entry) in entries.into_iter().enumerate() {
        let Some(mut state) = entry else {
            continue;
        };
        for pc in starts[block]..starts[block + 1] {
            let site = CodeLocation::in_body(id).at(pc);
            instruction(program, body, &state, site, pc)?;
            transfer(program, body, &watched, &mut state, pc);
        }
    }
    Ok(())
}

#[expect(
    clippy::unnested_or_patterns,
    reason = "an instruction family macro sits beside single instructions"
)]
fn watched_registers(program: &Program, body: &Body) -> BTreeSet<Reg> {
    let mut watched = BTreeSet::new();
    for &op in &body.code {
        match op {
            Op::AddInt(_, left, right)
            | Op::SubInt(_, left, right)
            | Op::MulInt(_, left, right)
            | Op::DivInt(_, left, right)
            | Op::RemInt(_, left, right)
            | Op::JumpIfIntGe(left, right, _)
            | Op::AddFloat(_, left, right)
            | Op::SubFloat(_, left, right)
            | Op::MulFloat(_, left, right)
            | Op::DivFloat(_, left, right)
            | Op::RemFloat(_, left, right)
            | Op::Numeric(_, left, right, _) => {
                watched.extend([left, right]);
            }
            unary!(_, src)
            | Op::IncrementInt(src, _)
            | Op::IterAdvance(src, _)
            | Op::IterElem(_, _, src)
            | Op::JumpIfFalse(src, _)
            | Op::JumpIfTrue(src, _) => {
                watched.insert(src);
            }
            Op::Return(src) if body.result_scalar.is_some() => {
                watched.insert(src);
            }
            Op::Spawn(_, closure) | Op::Supervise(_, closure, None) => {
                watched.insert(closure);
            }
            Op::Supervise(_, closure, Some(policy)) => {
                watched.extend([closure, policy]);
            }
            Op::Assign(_, source)
            | Op::Load(_, source)
            | Op::Store(_, source)
            | Op::WritePath(_, source)
            | Op::ReadPath(_, source) => {
                watched.extend(whole_local(source));
            }
            Op::Call(_, callee, start, count, writebacks) if program.function(callee).is_some() => {
                let target = function_target(program, callee);
                for writeback in &program.writebacks[writebacks as usize] {
                    watched.extend(whole_local(writeback.source));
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
    watched
}

// A jump to the next instruction starts no block here: the worklist's first visit of a
// join, and so the failure a bad program reports, follows this partition.
fn block_starts(body: &Body) -> Vec<usize> {
    let mut starts = BTreeSet::from([0]);
    for (pc, &op) in body.code.iter().enumerate() {
        let next = pc + 1;
        let targets: Vec<_> = successors(op, next).into_iter().flatten().collect();
        if targets != [next] {
            starts.extend(
                targets
                    .into_iter()
                    .chain([next])
                    .filter(|&target| target < body.code.len()),
            );
        }
    }
    let mut starts: Vec<_> = starts.into_iter().collect();
    starts.push(body.code.len());
    starts
}

fn block_entries(
    program: &Program,
    body: &Body,
    watched: &BTreeSet<Reg>,
    starts: &[usize],
) -> Vec<Option<State>> {
    let mut entry = State::new();
    for reg in 0..body.param_count() {
        if watched.contains(&reg)
            && let Some(kind) = body.scalar_types[reg as usize]
        {
            entry.insert(reg, scalar(kind));
        }
    }
    let mut entries = vec![None; starts.len() - 1];
    entries[0] = Some(entry);
    let mut queue = VecDeque::from([0]);
    while let Some(block) = queue.pop_front() {
        let end = starts[block + 1];
        let mut state = entries[block]
            .clone()
            .expect("scheduled representation block");
        for pc in starts[block]..end {
            transfer(program, body, watched, &mut state, pc);
        }
        for next in successors(body.code[end - 1], end).into_iter().flatten() {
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
                Some(previous) => meet(previous, &state),
            };
            if changed && !queue.contains(&target) {
                queue.push_back(target);
            }
        }
    }
    entries
}

fn instruction(
    program: &Program,
    body: &Body,
    state: &State,
    site: CodeLocation,
    pc: usize,
) -> Result<(), ExecutionError> {
    let require = |reg, expected| {
        site.require(
            compatible(value(state, reg), expected),
            "a typed operation reads its pointwise representation",
        )
    };
    match body.code[pc] {
        Op::AddInt(_, left, right)
        | Op::SubInt(_, left, right)
        | Op::MulInt(_, left, right)
        | Op::DivInt(_, left, right)
        | Op::RemInt(_, left, right)
        | Op::JumpIfIntGe(left, right, _) => {
            require(left, INT)?;
            require(right, INT)?;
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
        Op::AddFloat(_, left, right)
        | Op::SubFloat(_, left, right)
        | Op::MulFloat(_, left, right)
        | Op::DivFloat(_, left, right)
        | Op::RemFloat(_, left, right) => {
            require(left, FLOAT)?;
            require(right, FLOAT)?;
        }
        Op::NegFloat(_, src) => require(src, FLOAT)?,
        Op::Numeric(_, left, right, numeric) => {
            let operands = numeric_mask(numeric.kind);
            require(left, operands)?;
            if matches!(numeric.op, NumOp::Shl | NumOp::Shr) {
                require(right, INT)?;
            } else {
                require(right, operands)?;
            }
        }
        Op::NumericUnary(_, src, numeric) => require(src, numeric_mask(numeric.kind))?,
        Op::Not(_, src) | Op::JumpIfFalse(src, _) | Op::JumpIfTrue(src, _) => require(src, BOOL)?,
        Op::Spawn(_, closure) | Op::Supervise(_, closure, None) => require(closure, NONSCALAR)?,
        Op::Supervise(_, closure, Some(policy)) => {
            require(closure, NONSCALAR)?;
            require(policy, NONSCALAR)?;
        }
        Op::Return(src) => {
            if let Some(kind) = body.result_scalar {
                require(src, scalar(kind))?;
            }
        }
        Op::Call(_, callee, start, count, writebacks) if program.function(callee).is_some() => {
            let target = function_target(program, callee);
            let seated = seat(program, state, start, writebacks);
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

fn transfer(program: &Program, body: &Body, watched: &BTreeSet<Reg>, state: &mut State, pc: usize) {
    let op = body.code[pc];
    let mut output = result(program, body, state, pc);
    if output == UNKNOWN
        && let Some(kind) = body.scalar_results[pc]
    {
        output = scalar(kind);
    }
    match op {
        Op::Release(reg) | Op::TupleWrite(Root::Local(reg), 0, ..) => {
            state.remove(&reg);
        }
        Op::WritePath(local_place!(reg), source) => {
            record(watched, state, reg, operand(state, source));
        }
        Op::Cleanup(_, plan) => {
            for drop in &program.cleanups[plan as usize].entries {
                state.remove(&drop.slot);
            }
        }
        Op::Call(_, _, _, _, writebacks) => {
            for writeback in &program.writebacks[writebacks as usize] {
                if let Some(reg) = whole_local(writeback.source) {
                    state.remove(&reg);
                }
            }
        }
        _ => {}
    }
    if matches!(
        op,
        Op::Call(..) | Op::CallDefault(..) | Op::ScopeExit | Op::Spawn(..) | Op::Supervise(..)
    ) {
        for cell in &body.cells {
            state.remove(cell);
        }
    }
    if let Some(dst) = op.assigned_reg() {
        record(watched, state, dst, output);
    }
    if let Op::Store(place, _) = op
        && let Root::Local(dst) = place.root
        && place.path == 0
    {
        record(watched, state, dst, output);
    }
}

fn whole_local(source: Operand) -> Option<Reg> {
    match source.place {
        local_place!(reg) => Some(reg),
        _ => None,
    }
}

fn function_target(program: &Program, callee: Callee) -> &Body {
    let function = program
        .function(callee)
        .expect("a function behind the guarded callee");
    program.body(program.fns[function.0 as usize])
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

fn meet(into: &mut State, from: &State) -> bool {
    let old = into.clone();
    for (&reg, &mask) in from {
        let met = value(into, reg) | mask;
        into.insert(reg, met);
    }
    for (&reg, &mask) in &old {
        if !from.contains_key(&reg) {
            into.insert(reg, mask | UNKNOWN);
        }
    }
    *into != old
}

fn compatible(actual: u32, expected: u32) -> bool {
    actual & !(expected | UNKNOWN) == 0
}

fn value(state: &State, reg: Reg) -> u32 {
    state.get(&reg).copied().unwrap_or(UNKNOWN)
}

/// The representation a numeric instruction's operands and result have.
fn numeric_mask(kind: NumKind) -> u32 {
    ScalarType::of(kind).map_or(NONSCALAR, scalar)
}

fn seat(program: &Program, state: &State, start: Reg, writebacks: u32) -> State {
    let mut seated = State::new();
    for writeback in &program.writebacks[writebacks as usize] {
        let local = whole_local(writeback.source);
        let actual = local.map_or(UNKNOWN, |reg| {
            seated
                .get(&reg)
                .copied()
                .unwrap_or_else(|| value(state, reg))
        });
        if writeback.source.mode == Mode::Move
            && let Some(reg) = local
        {
            seated.insert(reg, UNKNOWN);
        }
        let reg = start + writeback.param;
        seated.insert(reg, actual);
    }
    seated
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
        Op::Call(_, callee, ..) if program.function(callee).is_some() => {
            function_target(program, callee)
                .result_scalar
                .map_or(UNKNOWN, scalar)
        }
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
        | Op::Spawn(..)
        | Op::Supervise(..) => NONSCALAR,
        Op::Call(..)
        | Op::IterElem(..)
        | Op::Release(..)
        | Op::Cleanup(..)
        | Op::WritePath(..)
        | Op::TupleWrite(..)
        | Op::CheckPlace(..)
        | Op::Jump(..)
        | Op::BackEdge(..)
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

fn record(watched: &BTreeSet<Reg>, state: &mut State, dst: Reg, output: u32) {
    if watched.contains(&dst) {
        if output == UNKNOWN {
            state.remove(&dst);
        } else {
            state.insert(dst, output);
        }
    }
}

fn operand(state: &State, source: Operand) -> u32 {
    whole_local(source).map_or(UNKNOWN, |reg| value(state, reg))
}
