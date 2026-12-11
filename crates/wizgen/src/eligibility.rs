use wizexec::interp::builtins::runs_on_host;
use wizexec::native::{local_builtin_writeback, local_call_writebacks};
use wizir::builtin::Builtin;
use wizir::code::Program;
use wizir::code::{
    Body, BodyId, Callee, CaptureSrc, Mode as OperandMode, Op, OwnershipClass, PlanKind, Proj, Reg,
    Rep, Root, local_operand, local_place, operand,
};
use wizir::ids::EnumId;

use super::ScalarType;
use super::dataflow::{
    entry_reaches_without_write, forward, kills, op_successors, reaching_writes,
    unique_reaching_assignment,
};
use super::emit::{native_number, native_numeric};
use super::preparation::scalar_kind_at;
use super::registers::{is_builtin, list_push_writeback, native_regs};
use super::tasks::{ScalarCapture, ScalarClosurePlan};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectParameterKind {
    Scalar(ScalarType),
    Block,
    Tagged,
}

pub(super) struct DirectParameterAnalysis {
    pub(super) kinds: Vec<Vec<DirectParameterKind>>,
    /// Whether every return of a direct body delivers a block.
    pub(super) block_results: Vec<bool>,
}

struct BlockFacts<'facts> {
    program: &'facts Program,
    parameters: &'facts [Vec<DirectParameterKind>],
    results: &'facts [bool],
}

pub(super) fn result_kind(body: &Body, kinds: &[Option<ScalarType>]) -> Option<ScalarType> {
    let mut result = None;
    for op in &body.code {
        let Op::Return(reg) = *op else {
            continue;
        };
        let kind = kinds[reg as usize]?;
        match result {
            Some(existing) if existing != kind => return None,
            _ => result = Some(kind),
        }
    }
    result
}

pub(super) fn region_register_kinds(body: &Body) -> Vec<Option<ScalarType>> {
    let mut kinds = body.typing.kinds();
    for op in &body.code {
        let (Op::VariantRef(dst, _, _)
        | Op::Call(
            dst,
            Callee::Fn(_) | Callee::Dictionary(_) | Callee::Struct(_) | Callee::Variant(_, _),
            _,
            _,
            _,
        )) = *op
        else {
            continue;
        };
        kinds[dst as usize] = None;
    }
    kinds
}

pub(super) fn native_capture_kinds(body: &Body) -> Option<Vec<ScalarType>> {
    let count = body
        .code
        .iter()
        .filter_map(|op| capture_copy(*op))
        .map(|(_, index)| index as usize + 1)
        .max()
        .unwrap_or(0);
    let mut captures = vec![None; count];
    for op in &body.code {
        let Some((dst, index)) = capture_copy(*op) else {
            continue;
        };
        let kind = body.typing.kind(dst)?;
        match captures[index as usize] {
            Some(existing) if existing != kind => return None,
            _ => captures[index as usize] = Some(kind),
        }
    }
    captures.into_iter().collect()
}

/// Bodies of direct calls and operations; the only text one holds is a panic's message, which the
/// frame builds after handing itself to its resumable entry.
pub(super) fn direct_body_candidates(program: &Program, excluded: &[bool]) -> Vec<bool> {
    let direct: Vec<_> = program
        .bodies
        .iter()
        .zip(excluded)
        .map(|(body, excluded)| {
            !excluded
                && body.cells.is_empty()
                && !body.holds_channels
                && !body.has_linear()
                && body
                    .code
                    .iter()
                    .copied()
                    .enumerate()
                    .all(|(pc, op)| direct_shape(op, body, program) || panic_message(body, pc))
        })
        .collect();
    clear_to_fixpoint(direct, program, |direct, body| {
        !body.code.iter().all(|op| match *op {
            Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, 0) => program
                .callee_body(callee)
                .is_some_and(|target| direct[target.0 as usize]),
            _ => true,
        })
    })
}

/// The instruction before `pc` is its only predecessor.
pub(super) fn fallthrough_only(body: &Body, pc: usize) -> bool {
    body.code
        .iter()
        .enumerate()
        .filter(|(predecessor, _)| op_successors(body, *predecessor).contains(&pc))
        .map(|(predecessor, _)| predecessor)
        .eq(std::iter::once(pc - 1))
}

pub(super) fn direct_parameter_analysis(
    program: &Program,
    direct_bodies: &[bool],
) -> DirectParameterAnalysis {
    let mut parameters = program
        .bodies
        .iter()
        .enumerate()
        .map(|(body_id, body)| {
            (0..body.param_count())
                .map(|reg| match body.typing.kind(reg) {
                    Some(kind) => DirectParameterKind::Scalar(kind),
                    None if direct_bodies[body_id] => DirectParameterKind::Block,
                    None => DirectParameterKind::Tagged,
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut results = direct_bodies.to_vec();
    loop {
        let facts = BlockFacts {
            program,
            parameters: &parameters,
            results: &results,
        };
        let analyses = (0..program.bodies.len())
            .map(|body| block_states(&facts, BodyId(body as u32)))
            .collect::<Vec<_>>();
        let mut changed = false;
        for (body_id, body) in program.bodies.iter().enumerate() {
            if results[body_id] && !returns_block(body, &analyses[body_id]) {
                results[body_id] = false;
                changed = true;
            }
        }
        for (target, body) in program.bodies.iter().enumerate() {
            for param in 0..body.param_count() as usize {
                if parameters[target][param] != DirectParameterKind::Block {
                    continue;
                }
                let facts = BlockFacts {
                    program,
                    parameters: &parameters,
                    results: &results,
                };
                if !every_call_passes_block(&facts, &analyses, target, param) {
                    parameters[target][param] = DirectParameterKind::Tagged;
                    changed = true;
                }
            }
        }
        if !changed {
            return DirectParameterAnalysis {
                kinds: parameters,
                block_results: results,
            };
        }
    }
}

pub(super) fn selected_field(program: &Program, path: u32) -> Option<u32> {
    match program.paths.get(path as usize)?.as_slice() {
        [Proj::Field(field)] => Some(*field),
        _ => None,
    }
}

/// What refuses the instruction at `pc` whatever its kind: the values it holds or touches.
pub(super) fn value_refusal(
    pc: usize,
    body: &Body,
    program: &Program,
    classes: &[OwnershipClass],
) -> Option<&'static str> {
    if body.holds_channels {
        Some("a body whose bindings hold a channel")
    } else if body.result_ownership[pc].is_linear()
        || native_regs(body.code[pc], program)
            .into_iter()
            .any(|reg| classes[reg as usize].is_linear())
    {
        Some("a linear or resource value")
    } else {
        None
    }
}

pub(super) fn op_is_native(
    pc: usize,
    body: &Body,
    kinds: &[Option<ScalarType>],
    program: &Program,
    classes: &[OwnershipClass],
    standalone: bool,
) -> bool {
    let op = body.code[pc];
    if value_refusal(pc, body, program, classes).is_some() {
        return false;
    }
    let local = |reg: Reg| !body.cells.contains(&reg);
    if plain_op_is_native(op, program) {
        return true;
    }
    match op {
        Op::Cleanup(scratch, plan) => {
            local(scratch) && {
                let plan = &program.cleanups[plan as usize];
                plan.vacancies.is_empty() && plan.entries.iter().all(|drop| local(drop.slot))
            }
        }
        Op::Load(..) => load_is_native(op, body, kinds, program),
        Op::Store(local_place!(dst), local_operand!(_, OperandMode::Copy | OperandMode::Move))
        | Op::List(dst, _, 0)
        | Op::Str(dst, _) => local(dst),
        Op::CheckPlace(Root::Local(root), path) => {
            local(root)
                && (path_is_empty(program, path) || list_index(program, path).is_some_and(local))
        }
        Op::ReadPath(dst, local_operand!(src, path, OperandMode::Copy)) => {
            local(dst)
                && local(src)
                && (list_index(program, path).is_some_and(local)
                    || (map_key(program, path).is_some_and(local)
                        && map_read_option(body, pc, dst).is_some()))
        }
        Op::WritePath(local_place!(root, path), local_operand!(value, OperandMode::Move)) => {
            local(root)
                && local(value)
                && (list_index(program, path).is_some_and(local)
                    || map_key(program, path).is_some_and(local))
        }
        Op::Closure(dst, closure, captures) => {
            local(dst) && scalar_closure_plan(body, kinds, pc, closure, captures, program).is_some()
        }
        Op::Spawn(dst, src) => !standalone && local(dst) && local(src),
        Op::IterLen(dst, src) | Op::IsVariant(dst, src, _, _) | Op::Format(dst, src, _) => {
            local(dst) && local(src)
        }
        Op::IterElem(dst, local_operand!(src, OperandMode::Copy), index) => {
            local(dst) && local(src) && local(index)
        }
        Op::VariantRef(dst, id, variant) => {
            local(dst) && program.enum_variant_arity(id, variant) == Some(0)
        }
        Op::Call(dst, Callee::Struct(_) | Callee::Variant(_, _), start, count, 0) => {
            local(dst) && window_is_local(body, start, count)
        }
        Op::Call(
            dst,
            callee @ (Callee::Fn(_) | Callee::Dictionary(_)),
            start,
            count,
            writebacks,
        ) => {
            local(dst)
                && window_is_local(body, start, count)
                && program
                    .callee_body(callee)
                    .is_some_and(|target| program.body(target).param_count() == count)
                && (writebacks == 0 || local_call_writebacks(program, body, op).is_some())
        }
        Op::Call(_, Callee::Builtin(_), _, _, _) => {
            builtin_call_is_native(op, body, kinds, program)
        }
        Op::Concat(dst, start, count) => local(dst) && window_is_local(body, start, count),
        Op::Panic(src) | Op::Return(src) => local(src),
        _ => false,
    }
}

pub(super) fn native_capture_preloads(body: &Body) -> Option<Vec<(Reg, usize)>> {
    let mut loads = Vec::new();
    let mut prefix = true;
    for op in &body.code {
        match capture_copy(*op) {
            Some((dst, index)) if prefix => loads.push((dst, index as usize)),
            Some(_) => return None,
            None => prefix = false,
        }
    }
    Some(loads)
}

pub(super) fn scalar_closure_plan(
    outer: &Body,
    kinds: &[Option<ScalarType>],
    pc: usize,
    body: BodyId,
    captures: u32,
    program: &Program,
) -> Option<ScalarClosurePlan> {
    let sources = program.captures.get(captures as usize)?;
    let captures = sources
        .iter()
        .map(|source| match *source {
            CaptureSrc::Snapshot(local_operand!(reg, OperandMode::Copy)) => Some((reg, false)),
            CaptureSrc::Snapshot(local_operand!(reg, OperandMode::Move)) => Some((reg, true)),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let captures = captures
        .into_iter()
        .map(|(reg, moved)| {
            (!outer.cells.contains(&reg)
                && scalar_kind_at(outer, program, kinds, pc, reg).is_some())
            .then_some(ScalarCapture { reg, moved })
        })
        .collect::<Option<Vec<_>>>()?;
    let (module, site, instance) = program.body(body).site?;
    Some(ScalarClosurePlan {
        body,
        module,
        site,
        instance,
        captures,
        result_scalar: program.body(body).result.scalar(),
    })
}

pub(super) fn field_path(program: &Program, path: u32) -> Option<&[Proj]> {
    let fields = program.paths.get(path as usize)?;
    (!fields.is_empty() && fields.iter().all(|field| matches!(field, Proj::Field(_))))
        .then_some(fields)
}

pub(super) fn path_is_empty(program: &Program, path: u32) -> bool {
    program.paths.get(path as usize).is_some_and(Vec::is_empty)
}

pub(super) fn list_index(program: &Program, path: u32) -> Option<Reg> {
    match program.paths.get(path as usize)?.as_slice() {
        [Proj::Index(reg)] => Some(*reg),
        _ => None,
    }
}

pub(super) fn map_key(program: &Program, path: u32) -> Option<Reg> {
    match program.paths.get(path as usize)?.as_slice() {
        [Proj::Key(reg)] => Some(*reg),
        _ => None,
    }
}

pub(super) fn map_read_option(body: &Body, pc: usize, result: Reg) -> Option<EnumId> {
    for op in body.code.iter().skip(pc + 1) {
        match *op {
            Op::Release(reg) if reg != result => {}
            Op::IsVariant(_, src, id, _) if src == result => return Some(id),
            _ => return None,
        }
    }
    None
}

pub(super) fn call_retains_linear_cleanup(
    body: &Body,
    program: &Program,
    pc: usize,
    classes: &[OwnershipClass],
) -> bool {
    let Some(&Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), start, count, _)) =
        body.code.get(pc)
    else {
        return false;
    };
    let Some(end) = start.checked_add(count) else {
        return false;
    };
    let Some(plan) = body
        .unwind
        .get(pc)
        .and_then(|id| program.cleanups.get(*id as usize))
    else {
        return false;
    };
    let plan = match plan.kind {
        PlanKind::Scope => plan,
        PlanKind::PendingCall { resume } => {
            let Some(plan) = program.cleanups.get(resume as usize) else {
                return false;
            };
            plan
        }
    };
    plan.kind == PlanKind::Scope
        && plan.entries.iter().any(|drop| {
            !(start..end).contains(&drop.slot)
                && classes
                    .get(drop.slot as usize)
                    .is_some_and(|class| class.is_linear())
        })
}

fn capture_copy(op: Op) -> Option<(Reg, u32)> {
    match op {
        Op::Load(dst, operand!(Root::Capture(index), 0, OperandMode::Copy)) => Some((dst, index)),
        _ => None,
    }
}

fn direct_shape(op: Op, body: &Body, program: &Program) -> bool {
    let local = |reg: Reg| !body.cells.contains(&reg);
    plain_op_is_native(op, program)
        || match op {
            Op::Load(dst, local_operand!(src, OperandMode::Borrow)) => {
                local(src) && body.typing.scalar[src as usize] && body.typing.scalar[dst as usize]
            }
            Op::Load(_, local_operand!(src, OperandMode::Copy | OperandMode::Move)) => local(src),
            Op::Load(dst, local_operand!(src, path, _)) => {
                local(dst) && local(src) && selected_field(program, path).is_some() && dst != src
            }
            Op::Store(
                local_place!(dst),
                local_operand!(_, OperandMode::Copy | OperandMode::Move),
            ) => local(dst),
            Op::VariantRef(dst, id, variant) => {
                local(dst) && program.enum_variant_arity(id, variant) == Some(0)
            }
            Op::Call(
                dst,
                Callee::Struct(_) | Callee::Variant(_, _) | Callee::Fn(_) | Callee::Dictionary(_),
                start,
                count,
                0,
            ) => local(dst) && window_is_local(body, start, count),
            Op::IsVariant(dst, src, _, _) => local(dst) && local(src),
            Op::Return(reg) | Op::Panic(reg) => local(reg),
            _ => false,
        }
}

/// A text literal that only a panic reads, passed to it through plain assignments.
fn panic_message(body: &Body, pc: usize) -> bool {
    let Op::Str(mut message, _) = body.code[pc] else {
        return false;
    };
    for next in pc + 1..body.code.len() {
        if !fallthrough_only(body, next) {
            return false;
        }
        match body.code[next] {
            Op::Panic(src) => return src == message,
            Op::Assign(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move))
                if src == message =>
            {
                message = dst;
            }
            _ => return false,
        }
    }
    false
}

fn clear_to_fixpoint(
    mut flags: Vec<bool>,
    program: &Program,
    disqualified: impl Fn(&[bool], &Body) -> bool,
) -> Vec<bool> {
    loop {
        let mut changed = false;
        for (index, body) in program.bodies.iter().enumerate() {
            if flags[index] && disqualified(&flags, body) {
                flags[index] = false;
                changed = true;
            }
        }
        if !changed {
            return flags;
        }
    }
}

fn block_states(facts: &BlockFacts<'_>, body_id: BodyId) -> Vec<Option<Vec<bool>>> {
    let body = facts.program.body(body_id);
    let mut entry = vec![false; body.registers as usize];
    for (reg, kind) in facts.parameters[body_id.0 as usize]
        .iter()
        .copied()
        .enumerate()
    {
        entry[reg] = kind == DirectParameterKind::Block;
    }
    let transfer = |pc: usize, _: usize, input: &Vec<bool>| block_transfer(facts, body, pc, input);
    let join = |_: usize, _: bool, current: &mut Vec<bool>, next: &Vec<bool>| {
        let mut changed = false;
        for (current, next) in current.iter_mut().zip(next) {
            if *current && !*next {
                *current = false;
                changed = true;
            }
        }
        changed
    };
    forward(body, entry, transfer, join).states(transfer)
}

fn returns_block(body: &Body, states: &[Option<Vec<bool>>]) -> bool {
    let mut saw_return = false;
    let block_result = body.code.iter().enumerate().all(|(pc, op)| {
        let Op::Return(reg) = *op else {
            return true;
        };
        let Some(state) = states[pc].as_ref() else {
            return true;
        };
        saw_return = true;
        state[reg as usize]
    });
    saw_return && block_result
}

fn every_call_passes_block(
    facts: &BlockFacts<'_>,
    analyses: &[Vec<Option<Vec<bool>>>],
    target: usize,
    param: usize,
) -> bool {
    let program = facts.program;
    let mut saw_call = false;
    let mut all_blocks = true;
    for (caller, caller_body) in program.bodies.iter().enumerate() {
        for (pc, op) in caller_body.code.iter().copied().enumerate() {
            let Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), start, count, id) =
                op
            else {
                continue;
            };
            if program.callee_body(callee) != Some(BodyId(target as u32)) || param >= count as usize
            {
                continue;
            }
            if analyses[caller][pc].is_none() {
                continue;
            }
            saw_call = true;
            all_blocks &= !program.writebacks[id as usize]
                .iter()
                .any(|entry| entry.param as usize == param)
                && block_argument(facts, BodyId(caller as u32), pc, start + param as u32);
        }
    }
    saw_call && all_blocks
}

fn plain_op_is_native(op: Op, program: &Program) -> bool {
    match op {
        Op::Number(_, index) => native_number(program, index).is_some(),
        Op::Numeric(.., numeric) | Op::NumericUnary(.., numeric) => native_numeric(numeric),
        Op::Int(..)
        | Op::Float(..)
        | Op::Bool(..)
        | Op::Unit(..)
        | Op::Assign(_, operand!(_, _, OperandMode::Copy | OperandMode::Move))
        | Op::Release(..)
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
        | Op::AddFloat(..)
        | Op::SubFloat(..)
        | Op::MulFloat(..)
        | Op::DivFloat(..)
        | Op::NegFloat(..)
        | Op::Not(..)
        | Op::Jump(..)
        | Op::BackEdge(..)
        | Op::JumpIfFalse(..)
        | Op::JumpIfTrue(..)
        | Op::JumpIfIntGe(..)
        | Op::IncrementInt(..)
        | Op::Eq(..)
        | Op::Ne(..)
        | Op::Lt(..)
        | Op::Le(..)
        | Op::Gt(..)
        | Op::Ge(..)
        | Op::Unreachable => true,
        _ => false,
    }
}

fn load_is_native(op: Op, body: &Body, kinds: &[Option<ScalarType>], program: &Program) -> bool {
    let local = |reg: Reg| !body.cells.contains(&reg);
    match op {
        Op::Load(_, local_operand!(src, _)) => local(src),
        Op::Load(dst, local_operand!(src, path, _)) if list_index(program, path).is_some() => {
            local(dst)
                && local(src)
                && kinds[dst as usize] == Some(ScalarType::Int)
                && list_index(program, path).is_some_and(local)
        }
        Op::Load(dst, local_operand!(src, path, _)) => {
            local(dst) && local(src) && field_path(program, path).is_some() && dst != src
        }
        Op::Load(dst, _) if capture_copy(op).is_some() => {
            kinds[dst as usize].is_some() && native_capture_preloads(body).is_some()
        }
        _ => false,
    }
}

fn window_is_local(body: &Body, start: Reg, count: u32) -> bool {
    start
        .checked_add(count)
        .is_some_and(|end| (start..end).all(|reg| !body.cells.contains(&reg)))
}

fn builtin_call_is_native(
    op: Op,
    body: &Body,
    kinds: &[Option<ScalarType>],
    program: &Program,
) -> bool {
    let local = |reg: Reg| !body.cells.contains(&reg);
    match op {
        Op::Call(dst, Callee::Builtin(id), start, 2, writebacks)
            if is_builtin(program, id, Builtin::ListPush) =>
        {
            local(dst)
                && start.checked_add(1).is_some_and(local)
                && list_push_writeback(program, writebacks).is_some_and(local)
        }
        Op::Call(dst, Callee::Builtin(id), _, 0, 0) if is_builtin(program, id, Builtin::MapNew) => {
            local(dst)
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0)
            if is_builtin(program, id, Builtin::CountOnes)
                && inline_count_ones(kinds, dst, start) =>
        {
            local(dst) && local(start)
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0)
            if is_builtin(program, id, Builtin::TaskJoin) =>
        {
            local(dst) && local(start)
        }
        Op::Call(dst, Callee::Builtin(_), start, 1, 1..) => {
            local(dst)
                && local(start)
                && local_builtin_writeback(program, op).is_some_and(|entry| local(entry.root))
        }
        Op::Call(dst, Callee::Builtin(id), start, count, 0) => {
            local(dst)
                && window_is_local(body, start, count)
                && program
                    .world
                    .builtins
                    .get(id.0 as usize)
                    .is_some_and(|builtin| runs_on_host(builtin.row.kind))
        }
        _ => false,
    }
}

/// `count_ones` of a machine integer into an `Int`, which compiled code counts in place.
pub(super) fn inline_count_ones(kinds: &[Option<ScalarType>], dst: Reg, src: Reg) -> bool {
    kinds.get(dst as usize) == Some(&Some(ScalarType::Int))
        && matches!(
            kinds.get(src as usize),
            Some(Some(ScalarType::Int | ScalarType::Fixed(_)))
        )
}

/// Which registers hold a block: compiled code still checks each block it relies on.
fn block_transfer(facts: &BlockFacts<'_>, body: &Body, pc: usize, input: &[bool]) -> Vec<bool> {
    let program = facts.program;
    let mut outgoing = input.to_vec();
    match body.code[pc] {
        Op::Assign(dst, local_operand!(src, OperandMode::Copy))
        | Op::Load(dst, local_operand!(src, OperandMode::Copy | OperandMode::Borrow))
        | Op::Store(local_place!(dst), local_operand!(src, OperandMode::Copy)) => {
            outgoing[dst as usize] = outgoing[src as usize];
        }
        Op::Assign(dst, local_operand!(src, OperandMode::Move))
        | Op::Load(dst, local_operand!(src, OperandMode::Move))
        | Op::Store(local_place!(dst), local_operand!(src, OperandMode::Move)) => {
            outgoing[dst as usize] = outgoing[src as usize];
            outgoing[src as usize] = false;
        }
        Op::Load(dst, local_operand!(src, path, _)) if path != 0 => {
            outgoing[dst as usize] = outgoing[src as usize]
                && selected_field(program, path).is_some()
                && body.typing.result(pc).is_some_and(Rep::is_block);
        }
        Op::VariantRef(dst, id, variant) => {
            outgoing[dst as usize] = program.enum_variant_arity(id, variant) == Some(0);
        }
        Op::Call(dst, Callee::Struct(_) | Callee::Variant(_, _), _, _, 0) => {
            outgoing[dst as usize] = true;
        }
        Op::Call(dst, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, 0) => {
            outgoing[dst as usize] = program
                .callee_body(callee)
                .is_some_and(|target| facts.results[target.0 as usize]);
        }
        Op::Release(reg) => outgoing[reg as usize] = false,
        op => {
            for reg in kills(op, program) {
                outgoing[reg as usize] = false;
            }
        }
    }
    outgoing
}

fn block_argument(
    facts: &BlockFacts<'_>,
    body_id: BodyId,
    mut before: usize,
    mut reg: Reg,
) -> bool {
    let program = facts.program;
    let mut visiting = Vec::new();
    let body = program.body(body_id);
    for _ in 0..body.code.len().max(1) {
        if visiting.contains(&(before, reg)) {
            return false;
        }
        visiting.push((before, reg));
        let Some((pc, op)) = unique_reaching_assignment(body, program, before, reg) else {
            return reaching_writes(body, program, before, reg).is_empty()
                && entry_reaches_without_write(body, program, before, reg)
                && (reg < body.param_count())
                && facts.parameters[body_id.0 as usize][reg as usize]
                    == DirectParameterKind::Block;
        };
        match op {
            Op::VariantRef(_, id, variant) => {
                return program.enum_variant_arity(id, variant) == Some(0);
            }
            Op::Call(_, Callee::Struct(_) | Callee::Variant(_, _), _, _, 0) => {
                return true;
            }
            Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, 0) => {
                return program
                    .callee_body(callee)
                    .is_some_and(|target| facts.results[target.0 as usize]);
            }
            Op::Load(_, local_operand!(src, path, _)) if path != 0 => {
                if selected_field(program, path).is_none()
                    || !body.typing.result(pc).is_some_and(Rep::is_block)
                {
                    return false;
                }
                before = pc;
                reg = src;
            }
            Op::Assign(_, local_operand!(src, OperandMode::Copy | OperandMode::Move))
            | Op::Store(
                local_place!(_),
                local_operand!(src, OperandMode::Copy | OperandMode::Move),
            )
            | Op::Load(_, local_operand!(src, _)) => {
                before = pc;
                reg = src;
            }
            _ => return false,
        }
    }
    false
}
