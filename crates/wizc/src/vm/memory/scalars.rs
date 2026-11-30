//! Scalar copy propagation after release insertion: a register holding an immediate scalar owns
//! nothing, so a copy through a temporary, its release, or a constant operand is a wasted dispatch.

use crate::vm::code::{
    Body, FailureMetadata, FailureSiteId, Mode as OperandMode, Op, Operand, PlanKind, Reg, Root,
    ScalarType,
};
use crate::vm::code::{binary, call_window, constant, local_operand, local_place, unary};
use crate::vm::verify;

use super::Tables;
use super::liveness::{Flow, body_flows, solve_liveness};
use super::releases::{clears, consumes};

const ROUNDS: usize = 8;

/// What a register holds before an instruction, on every path that reaches it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    Unknown,
    /// No counted value: a scalar, a moved-out hole, or either on different paths.
    Nothing,
    Scalar(ScalarType),
}

impl Held {
    fn join(self, other: Self) -> Self {
        match (self, other) {
            _ if self == other => self,
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            _ => Self::Nothing,
        }
    }

    fn scalar(self) -> Option<ScalarType> {
        match self {
            Self::Scalar(scalar) => Some(scalar),
            _ => None,
        }
    }
}

pub(super) fn propagate_scalars(body: &mut Body, tables: Tables<'_>) {
    for _ in 0..ROUNDS {
        if body.code.is_empty() || !round(body, tables) {
            return;
        }
    }
}

struct Facts {
    flows: Vec<Flow>,
    live_out: Vec<Vec<bool>>,
    held: Vec<Vec<Held>>,
    starts: Vec<bool>,
    owners: Vec<bool>,
}

fn round(body: &mut Body, tables: Tables<'_>) -> bool {
    let mut flows = body_flows(body, tables);
    // A call writes its whole window, a writeback parameter's register included, which the
    // release planner's flows leave out because a call's window is a temporary run.
    for (flow, &op) in flows.iter_mut().zip(&body.code) {
        if let Op::Call(_, callee, start, count, _) = op {
            for reg in start
                ..start + call_window(tables.bound_calls, tables.dictionary_calls, callee, count)
            {
                if !flow.defs.contains(&reg) {
                    flow.defs.push(reg);
                }
            }
        }
    }
    let (_, live_out) = solve_liveness(&body.code, &flows, body.registers as usize);
    let held = held_before(body, &flows, tables);
    let mut starts = vec![false; body.code.len() + 1];
    for start in verify::block_starts(body) {
        starts[start] = true;
    }
    let facts = Facts {
        flows,
        live_out,
        held,
        starts,
        owners: verify::cleanup_owners(tables.cleanups, body),
    };
    let mut keep = vec![true; body.code.len()];
    let mut touched = vec![false; body.code.len()];
    let mut changed = false;
    for pc in 0..body.code.len() {
        if touched[pc] {
            continue;
        }
        // A lent scalar would leave the callee reading the caller's slot; a copy owns nothing.
        if let Op::Load(dst, local_operand!(src, OperandMode::Borrow)) = body.code[pc]
            && plain(body, src)
            && facts.held[pc][src as usize].scalar().is_some()
        {
            body.code[pc] = Op::Load(dst, Operand::local(src, OperandMode::Copy));
            touched[pc] = true;
            changed = true;
            continue;
        }
        if !removable(body, pc) {
            continue;
        }
        let rewrite = dead_scalar(body, &facts, pc)
            .or_else(|| forwarded(body, &facts, pc))
            .or_else(|| immediate(body, &facts, pc))
            .or_else(|| retargeted(body, &facts, tables, pc))
            .or_else(|| compare_branch(body, &facts, pc));
        let Some(Rewrite { window, at }) = rewrite else {
            continue;
        };
        if touched[window.clone()].iter().any(|&touched| touched) {
            continue;
        }
        for touched in &mut touched[window] {
            *touched = true;
        }
        keep[pc] = false;
        if let Some((user, op)) = at {
            body.code[user] = op;
        }
        changed = true;
    }
    if changed {
        retain(body, &keep);
    }
    changed
}

/// `pc` is deleted; `at` rewrites one other instruction of `window`, which no other rewrite of
/// this round may overlap.
struct Rewrite {
    window: std::ops::RangeInclusive<usize>,
    at: Option<(usize, Op)>,
}

const fn delete(pc: usize) -> Rewrite {
    Rewrite {
        window: pc..=pc,
        at: None,
    }
}

/// An instruction can go when its probes are only the boundary every instruction has; never the
/// first, since a native frame exported at pc 0 is unstarted and must not have trapped there.
fn removable(body: &Body, pc: usize) -> bool {
    pc > 0
        && body.failure_metadata.as_ref().is_none_or(|metadata| {
            let probes = &metadata.instructions[pc];
            metadata.continuation(probes).len() == probes.len()
        })
}

/// A counted value enters and leaves a held binding ([ADR-0209]) only as its plans say.
fn held_binding(body: &Body, facts: &Facts, reg: Reg) -> bool {
    facts.owners[reg as usize]
        || body
            .shadows
            .get(reg as usize)
            .is_some_and(|&shadow| shadow != Reg::MAX)
        || (body.shadow_start..body.shadow_end).contains(&reg)
}

fn plain(body: &Body, reg: Reg) -> bool {
    body.cells.binary_search(&reg).is_err()
}

/// A release of a register holding a scalar, or a scalar no instruction reads again.
fn dead_scalar(body: &Body, facts: &Facts, pc: usize) -> Option<Rewrite> {
    let held = &facts.held[pc];
    match body.code[pc] {
        // Native code clears a moved-out register's tag at its release, so only a scalar's goes.
        Op::Release(reg) if held[reg as usize].scalar().is_some() => Some(delete(pc)),
        Op::Store(local_place!(dst), local_operand!(src, OperandMode::Copy))
            if dst == src && plain(body, src) && held[src as usize].scalar().is_some() =>
        {
            Some(delete(pc))
        }
        Op::Int(dst, _)
        | Op::Float(dst, _)
        | Op::Number(dst, _)
        | Op::Bool(dst, _)
        | Op::Unit(dst)
            if dead(body, facts, pc, dst) =>
        {
            Some(delete(pc))
        }
        Op::Assign(dst, local_operand!(src, _)) | Op::Load(dst, local_operand!(src, _))
            if held[src as usize].scalar().is_some()
                && plain(body, src)
                && dead(body, facts, pc, dst) =>
        {
            Some(delete(pc))
        }
        _ => None,
    }
}

fn dead(body: &Body, facts: &Facts, pc: usize, dst: Reg) -> bool {
    temporary(body, dst) && !facts.live_out[pc][dst as usize]
}

/// Not a session's persistent local: liveness ends it at `main`'s return, but the next entry
/// reads it again.
fn temporary(body: &Body, reg: Reg) -> bool {
    reg >= body.persistent && plain(body, reg)
}

/// A scalar copied into a temporary for one later instruction of its block, which reads the
/// source instead.
fn forwarded(body: &Body, facts: &Facts, pc: usize) -> Option<Rewrite> {
    let (Op::Assign(temp, source) | Op::Load(temp, source) | Op::Store(local_place!(temp), source)) =
        body.code[pc]
    else {
        return None;
    };
    let local_operand!(src, OperandMode::Copy | OperandMode::Move) = source else {
        return None;
    };
    if temp == src
        || !plain(body, src)
        || !temporary(body, temp)
        || facts.held[pc][src as usize].scalar().is_none()
    {
        return None;
    }
    let user = first_use(body, facts, pc, temp, src)?;
    let op = substitute(body.code[user], temp, src)?;
    let redefined = facts.flows[user].defs.contains(&temp);
    (redefined || !facts.live_out[user][temp as usize]).then_some(Rewrite {
        window: pc..=user,
        at: Some((user, op)),
    })
}

/// The first instruction after `pc` in its block that reads `temp`, if `kept` is not redefined
/// and `temp` is not redefined before it.
fn first_use(body: &Body, facts: &Facts, pc: usize, temp: Reg, kept: Reg) -> Option<usize> {
    for user in pc + 1..body.code.len() {
        if facts.starts[user] {
            return None;
        }
        let flow = &facts.flows[user];
        if flow.uses.contains(&temp) {
            return Some(user);
        }
        if flow.defs.contains(&temp) || flow.defs.contains(&kept) || flow.uses.contains(&kept) {
            return None;
        }
    }
    None
}

#[expect(
    clippy::unnested_or_patterns,
    reason = "an instruction family macro sits beside single instructions"
)]
fn substitute(op: Op, from: Reg, to: Reg) -> Option<Op> {
    let swap = |reg: Reg| if reg == from { to } else { reg };
    Some(match op {
        binary!(_, _, _) | unary!(_, _) => map_reads(op, swap),
        Op::JumpIfFalse(reg, target) => Op::JumpIfFalse(swap(reg), target),
        Op::JumpIfTrue(reg, target) => Op::JumpIfTrue(swap(reg), target),
        Op::JumpIfIntGe(left, right, target) => Op::JumpIfIntGe(swap(left), swap(right), target),
        Op::Store(target @ local_place!(_), local_operand!(src, _)) if src == from => {
            Op::Store(target, Operand::local(to, OperandMode::Copy))
        }
        _ => return None,
    })
}

fn map_reads(op: Op, swap: impl Fn(Reg) -> Reg) -> Op {
    match op {
        Op::AddInt(dst, left, right) => Op::AddInt(dst, swap(left), swap(right)),
        Op::SubInt(dst, left, right) => Op::SubInt(dst, swap(left), swap(right)),
        Op::MulInt(dst, left, right) => Op::MulInt(dst, swap(left), swap(right)),
        Op::DivInt(dst, left, right) => Op::DivInt(dst, swap(left), swap(right)),
        Op::RemInt(dst, left, right) => Op::RemInt(dst, swap(left), swap(right)),
        Op::AddFloat(dst, left, right) => Op::AddFloat(dst, swap(left), swap(right)),
        Op::SubFloat(dst, left, right) => Op::SubFloat(dst, swap(left), swap(right)),
        Op::MulFloat(dst, left, right) => Op::MulFloat(dst, swap(left), swap(right)),
        Op::DivFloat(dst, left, right) => Op::DivFloat(dst, swap(left), swap(right)),
        Op::RemFloat(dst, left, right) => Op::RemFloat(dst, swap(left), swap(right)),
        Op::Numeric(dst, left, right, numeric) => {
            Op::Numeric(dst, swap(left), swap(right), numeric)
        }
        Op::Eq(dst, left, right) => Op::Eq(dst, swap(left), swap(right)),
        Op::Ne(dst, left, right) => Op::Ne(dst, swap(left), swap(right)),
        Op::Lt(dst, left, right) => Op::Lt(dst, swap(left), swap(right)),
        Op::Le(dst, left, right) => Op::Le(dst, swap(left), swap(right)),
        Op::Gt(dst, left, right) => Op::Gt(dst, swap(left), swap(right)),
        Op::Ge(dst, left, right) => Op::Ge(dst, swap(left), swap(right)),
        Op::NegInt(dst, src) => Op::NegInt(dst, swap(src)),
        Op::NegFloat(dst, src) => Op::NegFloat(dst, swap(src)),
        Op::NumericUnary(dst, src, numeric) => Op::NumericUnary(dst, swap(src), numeric),
        Op::Not(dst, src) => Op::Not(dst, swap(src)),
        Op::AddIntImm(dst, src, value) => Op::AddIntImm(dst, swap(src), value),
        Op::SubIntImm(dst, src, value) => Op::SubIntImm(dst, swap(src), value),
        Op::MulIntImm(dst, src, value) => Op::MulIntImm(dst, swap(src), value),
        Op::DivIntImm(dst, src, value) => Op::DivIntImm(dst, swap(src), value),
        Op::RemIntImm(dst, src, value) => Op::RemIntImm(dst, swap(src), value),
        other => other,
    }
}

/// An `Int` constant whose one reader is integer arithmetic takes the immediate form.
fn immediate(body: &Body, facts: &Facts, pc: usize) -> Option<Rewrite> {
    let Op::Int(constant, value) = body.code[pc] else {
        return None;
    };
    if !temporary(body, constant) {
        return None;
    }
    let user = first_use(body, facts, pc, constant, constant)?;
    let op = match body.code[user] {
        Op::AddInt(dst, src, right) | Op::AddInt(dst, right, src)
            if right == constant && src != constant =>
        {
            Op::AddIntImm(dst, src, value)
        }
        Op::MulInt(dst, src, right) | Op::MulInt(dst, right, src)
            if right == constant && src != constant =>
        {
            Op::MulIntImm(dst, src, value)
        }
        Op::SubInt(dst, src, right) if right == constant && src != constant => {
            Op::SubIntImm(dst, src, value)
        }
        Op::DivInt(dst, src, right) if right == constant && src != constant => {
            Op::DivIntImm(dst, src, value)
        }
        Op::RemInt(dst, src, right) if right == constant && src != constant => {
            Op::RemIntImm(dst, src, value)
        }
        _ => return None,
    };
    let redefined = facts.flows[user].defs.contains(&constant);
    (redefined || !facts.live_out[user][constant as usize]).then_some(Rewrite {
        window: pc..=user,
        at: Some((user, op)),
    })
}

/// A value moved or stored out of the temporary that was just written is written to its
/// destination instead, when no plan between the two names either register.
fn retargeted(body: &Body, facts: &Facts, tables: Tables<'_>, pc: usize) -> Option<Rewrite> {
    let (dst, temp) = match body.code[pc] {
        Op::Assign(dst, source) | Op::Store(local_place!(dst), source)
            if let local_operand!(temp, OperandMode::Move) = source =>
        {
            (dst, temp)
        }
        Op::Store(local_place!(dst), local_operand!(temp, OperandMode::Copy))
            if facts.held[pc][temp as usize].scalar().is_some() =>
        {
            (dst, temp)
        }
        _ => return None,
    };
    if facts.starts[pc]
        || dst == temp
        || !plain(body, dst)
        || !temporary(body, temp)
        || facts.live_out[pc][temp as usize]
    {
        return None;
    }
    let scalar = facts.held[pc][temp as usize].scalar().is_some();
    if !scalar && held_binding(body, facts, temp) {
        return None;
    }
    let mut producer = pc;
    loop {
        if producer == 0 || facts.starts[producer] {
            return None;
        }
        producer -= 1;
        let flow = &facts.flows[producer];
        if flow.defs.contains(&temp) {
            break;
        }
        if flow.uses.contains(&temp)
            || flow.uses.contains(&dst)
            || flow.defs.contains(&dst)
            || !simple(body.code[producer])
            || mentions(tables, body.unwind[producer], temp)
            || mentions(tables, body.unwind[producer], dst)
        {
            return None;
        }
    }
    // Delivery may exit before any instruction, whose plan would then miss an earlier-held binding.
    if !scalar && held_binding(body, facts, dst) && producer + 1 != pc {
        return None;
    }
    let flow = &facts.flows[producer];
    if flow.defs.contains(&dst)
        || flow.uses.contains(&temp)
        || (flow.uses.contains(&dst) && !scalar)
        || facts.held[producer][dst as usize] == Held::Unknown
    {
        return None;
    }
    let op = with_dst(body.code[producer], temp, dst)?;
    Some(Rewrite {
        window: producer..=pc,
        at: Some((producer, op)),
    })
}

/// An instruction that cannot leave the frame, park or call.
#[expect(
    clippy::unnested_or_patterns,
    reason = "an instruction family macro sits beside single instructions"
)]
fn simple(op: Op) -> bool {
    matches!(
        op,
        constant!(_)
            | binary!(_, _, _)
            | unary!(_, _)
            | Op::Assign(..)
            | Op::Load(..)
            | Op::Store(..)
            | Op::Release(_)
            | Op::IsVariant(..)
            | Op::Some(..)
    )
}

fn mentions(tables: Tables<'_>, plan: u32, reg: Reg) -> bool {
    let plan = &tables.cleanups[plan as usize];
    plan.entries.iter().any(|entry| entry.slot == reg)
        || plan.retiring == Some(reg)
        || plan
            .vacancies
            .iter()
            .any(|vacancy| vacancy.root == Root::Local(reg))
        || matches!(plan.kind, PlanKind::PendingCall { resume } if mentions(tables, resume, reg))
}

fn with_dst(op: Op, from: Reg, to: Reg) -> Option<Op> {
    let set = |dst: Reg| (dst == from).then_some(to);
    Some(match op {
        Op::Int(dst, value) => Op::Int(set(dst)?, value),
        Op::Float(dst, value) => Op::Float(set(dst)?, value),
        Op::Number(dst, index) => Op::Number(set(dst)?, index),
        Op::Bool(dst, value) => Op::Bool(set(dst)?, value),
        Op::Str(dst, index) => Op::Str(set(dst)?, index),
        Op::Unit(dst) => Op::Unit(set(dst)?),
        Op::FnRef(dst, id) => Op::FnRef(set(dst)?, id),
        Op::BuiltinRef(dst, id) => Op::BuiltinRef(set(dst)?, id),
        Op::StructCtorRef(dst, id) => Op::StructCtorRef(set(dst)?, id),
        Op::VariantRef(dst, id, variant) => Op::VariantRef(set(dst)?, id, variant),
        Op::Set(dst) => Op::Set(set(dst)?),
        Op::Deque(dst) => Op::Deque(set(dst)?),
        Op::None(dst) => Op::None(set(dst)?),
        Op::Assign(dst, source) => Op::Assign(set(dst)?, source),
        Op::Load(dst, source) => Op::Load(set(dst)?, source),
        Op::Some(dst, source) => Op::Some(set(dst)?, source),
        Op::IsVariant(dst, src, id, variant) => Op::IsVariant(set(dst)?, src, id, variant),
        Op::AddInt(dst, left, right) => Op::AddInt(set(dst)?, left, right),
        Op::SubInt(dst, left, right) => Op::SubInt(set(dst)?, left, right),
        Op::MulInt(dst, left, right) => Op::MulInt(set(dst)?, left, right),
        Op::DivInt(dst, left, right) => Op::DivInt(set(dst)?, left, right),
        Op::RemInt(dst, left, right) => Op::RemInt(set(dst)?, left, right),
        Op::AddFloat(dst, left, right) => Op::AddFloat(set(dst)?, left, right),
        Op::SubFloat(dst, left, right) => Op::SubFloat(set(dst)?, left, right),
        Op::MulFloat(dst, left, right) => Op::MulFloat(set(dst)?, left, right),
        Op::DivFloat(dst, left, right) => Op::DivFloat(set(dst)?, left, right),
        Op::RemFloat(dst, left, right) => Op::RemFloat(set(dst)?, left, right),
        Op::Numeric(dst, left, right, numeric) => Op::Numeric(set(dst)?, left, right, numeric),
        Op::Eq(dst, left, right) => Op::Eq(set(dst)?, left, right),
        Op::Ne(dst, left, right) => Op::Ne(set(dst)?, left, right),
        Op::Lt(dst, left, right) => Op::Lt(set(dst)?, left, right),
        Op::Le(dst, left, right) => Op::Le(set(dst)?, left, right),
        Op::Gt(dst, left, right) => Op::Gt(set(dst)?, left, right),
        Op::Ge(dst, left, right) => Op::Ge(set(dst)?, left, right),
        Op::NegInt(dst, src) => Op::NegInt(set(dst)?, src),
        Op::NegFloat(dst, src) => Op::NegFloat(set(dst)?, src),
        Op::NumericUnary(dst, src, numeric) => Op::NumericUnary(set(dst)?, src, numeric),
        Op::Not(dst, src) => Op::Not(set(dst)?, src),
        Op::AddIntImm(dst, src, value) => Op::AddIntImm(set(dst)?, src, value),
        Op::SubIntImm(dst, src, value) => Op::SubIntImm(set(dst)?, src, value),
        Op::MulIntImm(dst, src, value) => Op::MulIntImm(set(dst)?, src, value),
        Op::DivIntImm(dst, src, value) => Op::DivIntImm(set(dst)?, src, value),
        Op::RemIntImm(dst, src, value) => Op::RemIntImm(set(dst)?, src, value),
        _ => return None,
    })
}

/// An `Int` comparison whose only reader is the branch right after it becomes `JumpIfIntGe`.
fn compare_branch(body: &Body, facts: &Facts, pc: usize) -> Option<Rewrite> {
    let branch = pc + 1;
    if branch >= body.code.len() || facts.starts[branch] {
        return None;
    }
    let held = &facts.held[pc];
    let int = |reg: Reg| held[reg as usize] == Held::Scalar(ScalarType::Int);
    let (condition, left, right) = match (body.code[pc], body.code[branch]) {
        (Op::Lt(c, a, b), Op::JumpIfFalse(t, _)) | (Op::Ge(c, a, b), Op::JumpIfTrue(t, _))
            if c == t =>
        {
            (c, a, b)
        }
        (Op::Gt(c, a, b), Op::JumpIfFalse(t, _)) | (Op::Le(c, a, b), Op::JumpIfTrue(t, _))
            if c == t =>
        {
            (c, b, a)
        }
        _ => return None,
    };
    let (Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target)) = body.code[branch] else {
        unreachable!("matched as a branch")
    };
    (removable(body, branch)
        && int(left)
        && int(right)
        && temporary(body, condition)
        && !facts.live_out[branch][condition as usize])
        .then_some(Rewrite {
            window: pc..=branch,
            at: Some((branch, Op::JumpIfIntGe(left, right, target))),
        })
}

fn held_before(body: &Body, flows: &[Flow], tables: Tables<'_>) -> Vec<Vec<Held>> {
    let registers = body.registers as usize;
    let mut entry = vec![Held::Nothing; registers];
    let params = body.param_count() as usize;
    for (held, (&scalar, &kind)) in entry
        .iter_mut()
        .zip(body.scalar.iter().zip(&body.scalar_types))
        .take(params)
    {
        *held = match (scalar, kind) {
            (true, Some(kind)) => Held::Scalar(kind),
            _ => Held::Unknown,
        };
    }
    let mut before: Vec<Option<Vec<Held>>> = vec![None; body.code.len()];
    before[0] = Some(entry);
    let mut queue = std::collections::VecDeque::from([0_usize]);
    while let Some(pc) = queue.pop_front() {
        let mut state = before[pc].clone().expect("a scheduled instruction");
        transfer(body, flows, tables, pc, &mut state);
        for next in verify::successors(body.code[pc], pc + 1)
            .into_iter()
            .flatten()
        {
            if next >= body.code.len() {
                continue;
            }
            let changed = match &mut before[next] {
                Some(previous) => {
                    let mut changed = false;
                    for (old, new) in previous.iter_mut().zip(&state) {
                        let joined = old.join(*new);
                        changed |= joined != *old;
                        *old = joined;
                    }
                    changed
                }
                slot @ None => {
                    *slot = Some(state.clone());
                    true
                }
            };
            if changed && !queue.contains(&next) {
                queue.push_back(next);
            }
        }
    }
    before
        .into_iter()
        .map(|state| state.unwrap_or_else(|| vec![Held::Unknown; registers]))
        .collect()
}

fn transfer(body: &Body, flows: &[Flow], tables: Tables<'_>, pc: usize, state: &mut [Held]) {
    let op = body.code[pc];
    let copied = match op {
        Op::Assign(_, local_operand!(src, _)) | Op::Load(_, local_operand!(src, _)) => {
            Some(state[src as usize])
        }
        Op::Store(_, local_operand!(src, _)) => Some(state[src as usize]),
        _ => None,
    };
    for &reg in &flows[pc].defs {
        let assigned = op.assigned_reg() == Some(reg) && !matches!(op, Op::Store(..));
        let borrowed = matches!(
            op,
            Op::Load(
                _,
                Operand {
                    mode: OperandMode::Borrow,
                    ..
                }
            )
        );
        state[reg as usize] = if !plain(body, reg) || (assigned && borrowed) {
            Held::Unknown
        } else if assigned {
            match (body.scalar_results[pc], op) {
                // A move takes the slot itself, so a lent source stays a loan.
                (
                    _,
                    Op::Assign(_, local_operand!(_, OperandMode::Move))
                    | Op::Load(_, local_operand!(_, OperandMode::Move)),
                ) => copied.unwrap_or(Held::Unknown),
                (Some(scalar), _) => Held::Scalar(scalar),
                (None, Op::Assign(..) | Op::Load(_, local_operand!(_, _))) => {
                    copied.unwrap_or(Held::Unknown)
                }
                _ => Held::Unknown,
            }
        } else {
            match op {
                Op::Store(local_place!(dst), _) if dst == reg => copied.unwrap_or(Held::Unknown),
                Op::Load(_, local_operand!(src, OperandMode::Move)) if src == reg => Held::Nothing,
                Op::Release(_) => Held::Nothing,
                _ => Held::Unknown,
            }
        };
    }
    for &reg in &flows[pc].uses {
        if plain(body, reg)
            && !flows[pc].defs.contains(&reg)
            && (consumes(op, reg, tables.captures) || clears(op, reg))
        {
            state[reg as usize] = Held::Nothing;
        }
    }
    if let Op::Call(dst, callee, start, count, _) = op {
        for reg in
            start..start + call_window(tables.bound_calls, tables.dictionary_calls, callee, count)
        {
            if reg != dst && plain(body, reg) {
                state[reg as usize] = Held::Nothing;
            }
        }
    }
}

fn retain(body: &mut Body, keep: &[bool]) {
    let mut mapping = Vec::with_capacity(keep.len() + 1);
    let mut next = 0_u32;
    for &kept in keep {
        mapping.push(next);
        next += u32::from(kept);
    }
    mapping.push(next);
    let target = |target: u32| mapping[target as usize];
    let kept = |index: usize| keep[index];
    let code = std::mem::take(&mut body.code);
    body.code = code
        .into_iter()
        .enumerate()
        .filter(|(pc, _)| kept(*pc))
        .map(|(_, op)| match op {
            Op::Jump(to) => Op::Jump(target(to)),
            Op::BackEdge(to) => Op::BackEdge(target(to)),
            Op::JumpIfFalse(reg, to) => Op::JumpIfFalse(reg, target(to)),
            Op::JumpIfTrue(reg, to) => Op::JumpIfTrue(reg, target(to)),
            Op::JumpIfIntGe(left, right, to) => Op::JumpIfIntGe(left, right, target(to)),
            Op::IncrementInt(reg, to) => Op::IncrementInt(reg, target(to)),
            other => other,
        })
        .collect();
    retain_column(&mut body.spans, keep);
    retain_column(&mut body.scalar_results, keep);
    retain_column(&mut body.block_fields, keep);
    retain_column(&mut body.result_ownership, keep);
    retain_column(&mut body.unwind, keep);
    if let Some(metadata) = &mut body.failure_metadata {
        retain_column(&mut metadata.instructions, keep);
        retain_sites(metadata);
    }
}

/// The boundary sites of removed instructions are no longer declared.
fn retain_sites(metadata: &mut FailureMetadata) {
    let mut used = vec![false; metadata.sites.len()];
    let probes = metadata.instructions.iter().flatten();
    for probe in probes.chain(&metadata.entry_probes) {
        used[probe.site.0 as usize] = true;
    }
    let mut renumbered = Vec::with_capacity(used.len());
    let mut next = 0_u32;
    for &used in &used {
        renumbered.push(FailureSiteId(next));
        next += u32::from(used);
    }
    retain_column(&mut metadata.sites, &used);
    let probes = metadata.instructions.iter_mut().flatten();
    for probe in probes.chain(&mut metadata.entry_probes) {
        probe.site = renumbered[probe.site.0 as usize];
    }
}

fn retain_column<T>(column: &mut Vec<T>, keep: &[bool]) {
    let mut index = 0;
    column.retain(|_| {
        index += 1;
        keep[index - 1]
    });
}
