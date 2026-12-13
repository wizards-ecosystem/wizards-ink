use wizexec::interp::builtins::{foreign_operation, runs_on_host, wait_kind};
use wizexec::native::{NativeSchedule, builtin_writeback, local_call_writebacks};
use wizir::builtin::Builtin;
use wizir::code::Program;
use wizir::code::{
    Body, BodyId, Callee, CaptureSrc, Mode as OperandMode, Op, OwnershipClass, PlanKind, Proj, Reg,
    Rep, Root, local_operand, local_place, operand,
};

use super::ScalarType;
use super::dataflow::{
    entry_reaches_without_write, forward, kills, op_successors, reaching_writes,
    unique_reaching_assignment,
};
use super::emit::{native_number, native_numeric};
use super::preparation::scalar_kind_at;
use super::registers::{is_builtin, native_regs};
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

/// Only reads, including drops, see a register's incoming class. A write starts a new value.
pub(super) fn value_refusal(
    pc: usize,
    body: &Body,
    program: &Program,
    classes: &[OwnershipClass],
    admission: Admission,
) -> Option<&'static str> {
    let op = body.code[pc];
    let mut class = body.result_ownership[pc];
    if admission.linear && class != OwnershipClass::Resource {
        for (slot, access) in op.effects(program.tables()).accesses {
            if access.reads() {
                class = class.max(classes[slot as usize]);
            }
        }
    }
    let reason = if class.is_linear() {
        "a linear or resource value"
    } else if body.holds_channels && !admission.scheduling {
        "a body whose bindings hold a channel"
    } else {
        return None;
    };
    if admission.scheduling && class != OwnershipClass::Resource && task_owners_are_native(op)
        || admission.standalone && resource_op_is_native(pc, body, program)
    {
        return None;
    }
    Some(reason)
}

fn resource_op_is_native(pc: usize, body: &Body, program: &Program) -> bool {
    let op = body.code[pc];
    match op {
        Op::Call(_, Callee::Builtin(id), _, _, _) => {
            let kind = program.world.builtins[id.0 as usize].row.kind;
            runs_on_host(kind) || wait_kind(kind).is_some() || foreign_operation(kind)
        }
        Op::Load(_, local_operand!(_, path, OperandMode::Copy | OperandMode::Move)) => {
            (path == 0
                || field_path(program, path).is_some()
                || matches!(op, Op::Load(_, local_operand!(_, _, OperandMode::Move)))
                    && projected_move(program, path))
                && (body.result_ownership[pc] != OwnershipClass::Resource
                    || matches!(op, Op::Load(_, local_operand!(_, _, OperandMode::Move))))
        }
        Op::Assign(_, local_operand!(_, OperandMode::Move))
        | Op::Load(
            _,
            local_operand!(_, _, OperandMode::Borrow)
            | operand!(Root::Capture(_), 0, OperandMode::Move),
        )
        | Op::Store(local_place!(_), local_operand!(_, OperandMode::Move))
        | Op::CheckPlace(..)
        | Op::ReadPath(..)
        | Op::WritePath(..)
        | Op::TupleWrite(..)
        | Op::Call(
            _,
            Callee::Fn(_)
            | Callee::Dictionary(_)
            | Callee::Struct(_)
            | Callee::Variant(_, _)
            | Callee::Value(_),
            _,
            _,
            _,
        )
        | Op::CallDefault(..)
        | Op::VariantRef(..)
        | Op::None(..)
        | Op::Decompose(..)
        | Op::List(..)
        | Op::Tuple(..)
        | Op::MapLit(..)
        | Op::Some(_, local_operand!(_, OperandMode::Move))
        | Op::Closure(..)
        | Op::IterLen(..)
        | Op::IterAdvance(..)
        | Op::IterElem(_, local_operand!(_, OperandMode::Move), _)
        | Op::Release(..)
        | Op::IsVariant(..)
        | Op::Cleanup(..)
        | Op::Return(..) => true,
        _ => false,
    }
}

pub(super) fn schedule_op(
    op: Op,
    program: &Program,
) -> Option<(wizexec::native::ScheduleOp, Reg, Reg, Reg)> {
    use wizexec::native::ScheduleOp;
    match op {
        Op::ScopeEnter => Some((ScheduleOp::ScopeEnter, 0, 0, 0)),
        Op::ScopeExit => Some((ScheduleOp::ScopeExit, 0, 0, 0)),
        Op::Supervise(dst, closure, policy) => Some((
            ScheduleOp::Supervise,
            dst,
            closure,
            policy.unwrap_or(Reg::MAX),
        )),
        Op::Call(dst, Callee::Builtin(id), start, count, writebacks) => {
            let kind = program.world.builtins.get(id.0 as usize)?.row.kind;
            let schedule = NativeSchedule::builtin(kind, dst, start, count)?;
            if writebacks != 0
                && (!matches!(schedule, NativeSchedule::HostWait(_))
                    || builtin_writeback(program, op).is_none())
            {
                return None;
            }
            Some((ScheduleOp::Builtin, dst, start, count))
        }
        _ => None,
    }
}

pub(super) fn schedules_builtin_ref(op: Op, program: &Program) -> bool {
    let Op::BuiltinRef(dst, id) = op else {
        return false;
    };
    let row = program.world.builtins[id.0 as usize].row;
    NativeSchedule::builtin(row.kind, dst, 0, row.params.len() as u32).is_some()
}

fn task_owners_are_native(op: Op) -> bool {
    matches!(
        op,
        Op::Spawn(..)
            | Op::Cleanup(..)
            | Op::Release(..)
            | Op::Load(_, local_operand!(_, OperandMode::Move))
            | Op::Assign(_, local_operand!(_, OperandMode::Move))
            | Op::Store(local_place!(_), local_operand!(_, OperandMode::Move))
    )
}

#[derive(Clone, Copy)]
pub(super) struct Admission {
    pub standalone: bool,
    pub scheduling: bool,
    pub linear: bool,
}

pub(super) fn op_is_native(
    pc: usize,
    body: &Body,
    kinds: &[Option<ScalarType>],
    program: &Program,
    value_refusal: Option<&str>,
    admission: Admission,
) -> bool {
    let op = body.code[pc];
    let local = |reg: Reg| !body.cells.contains(&reg);
    if let Op::BuiltinRef(dst, id) = op {
        let kind = program.world.builtins[id.0 as usize].row.kind;
        return local(dst)
            && (runs_on_host(kind) || admission.standalone && schedules_builtin_ref(op, program));
    }
    if admission.standalone && (schedule_op(op, program).is_some() || matches!(op, Op::Spawn(..))) {
        return admission.scheduling
            && native_regs(op, program).into_iter().all(local)
            && (!matches!(op, Op::Call(_, _, _, _, 1..))
                || builtin_call_is_native(op, body, kinds, program));
    }
    if value_refusal.is_some() {
        return false;
    }
    if let Op::Cleanup(scratch, plan) = op {
        return local(scratch)
            && program.cleanups[plan as usize].vacancies.is_empty()
            && (admission.standalone || !cleanup_needs_runtime(body, program, plan));
    }
    if hosted_place_is_native(op, body, program)
        || closure_is_native(op, body, program, admission.standalone)
    {
        return true;
    }
    if let Op::TupleWrite(root, path, _, _, class) = op {
        return (admission.standalone || !class.is_linear())
            && root_is_writable(body, root)
            && selectors_are_local(&program.paths[path as usize], local);
    }
    if !body.cells.is_empty()
        && op
            .assigned_reg()
            .into_iter()
            .chain(native_regs(op, program))
            .any(|reg| !local(reg))
        && !matches!(
            op,
            Op::Release(_)
                | Op::Call(
                    _,
                    Callee::Fn(_) | Callee::Dictionary(_) | Callee::Builtin(_),
                    _,
                    _,
                    1..
                )
        )
    {
        return false;
    }
    if plain_op_is_native(op, program) {
        return true;
    }
    match op {
        Op::Number(..)
        | Op::Numeric(..)
        | Op::NumericUnary(..)
        | Op::None(..)
        | Op::Decompose(..) => true,
        Op::Some(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move)) => {
            local(dst) && local(src)
        }
        Op::Load(..) => load_is_native(op, body, kinds, program, admission),
        Op::Store(local_place!(dst), local_operand!(_, OperandMode::Copy | OperandMode::Move))
        | Op::CallDefault(dst, _)
        | Op::ConstRef(dst, _)
        | Op::Str(dst, _)
        | Op::FnRef(dst, _)
        | Op::StructCtorRef(dst, _)
        | Op::VariantRef(dst, _, _) => local(dst),
        Op::CheckPlace(Root::Local(root), path) => {
            local(root)
                && program
                    .paths
                    .get(path as usize)
                    .is_some_and(|parts| selectors_are_local(parts, local))
        }
        Op::ReadPath(dst, local_operand!(src, path, OperandMode::Copy)) => {
            local(dst)
                && local(src)
                && (list_index(program, path).is_some_and(local)
                    || map_key(program, path).is_some_and(local)
                    || slice_range(program, path).is_some_and(local))
        }
        Op::WritePath(
            local_place!(root, path),
            local_operand!(value, mode @ (OperandMode::Copy | OperandMode::Move)),
        ) => {
            local(root)
                && local(value)
                && (root != value || mode == OperandMode::Copy)
                && program
                    .paths
                    .get(path as usize)
                    .is_some_and(|parts| !parts.is_empty() && selectors_are_local(parts, local))
        }
        Op::Spawn(dst, src) => {
            (!admission.standalone || admission.scheduling) && local(dst) && local(src)
        }
        Op::IterLen(dst, src)
        | Op::IterAdvance(dst, src)
        | Op::IsVariant(dst, src, _, _)
        | Op::Format(dst, src, _) => local(dst) && local(src),
        Op::IterElem(dst, local_operand!(src, OperandMode::Copy), index) => {
            local(dst) && local(src) && local(index)
        }
        Op::IterElem(dst, local_operand!(src, OperandMode::Move), index) => {
            admission.standalone && local(dst) && local(src) && local(index)
        }
        Op::Call(dst, callee @ Callee::Bound(reg, _), start, count, 0) => {
            let width = wizir::code::call_window(
                &program.bound_calls,
                &program.dictionary_calls,
                callee,
                count,
            );
            local(dst) && local(reg) && window_is_local(body, start, width)
        }
        Op::Call(dst, Callee::Value(callee), start, count, 0) => {
            local(dst) && local(callee) && window_is_local(body, start, count)
        }
        Op::Call(dst, Callee::Struct(_) | Callee::Variant(_, _), start, count, 0)
        | Op::List(dst, start, count)
        | Op::Tuple(dst, start, count)
        | Op::Concat(dst, start, count) => local(dst) && window_is_local(body, start, count),
        Op::MapLit(dst, start, pairs, displaced) => {
            (!displaced || admission.standalone)
                && local(dst)
                && window_is_local(body, start, pairs * 2)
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
        Op::Call(_, Callee::Builtin(id), _, _, _) => {
            let kind = program.world.builtins[id.0 as usize].row.kind;
            if foreign_operation(kind) {
                let declared = if wizexec::interp::builtins::component_operation(kind) {
                    !program.components.is_empty()
                } else {
                    !program.bindings.is_empty()
                };
                return admission.standalone
                    && declared
                    && matches!(op, Op::Call(dst, _, start, 1, 0) if local(dst) && local(start));
            }
            wait_kind(kind).is_none()
                && builtin_call_is_native(op, body, kinds, program)
                && (admission.standalone
                    || !builtin_writeback(program, op)
                        .is_some_and(|entry| entry.ownership.is_linear()))
        }
        Op::Panic(src) | Op::Return(src) => local(src),
        _ => false,
    }
}

pub(super) fn native_capture_preloads(body: &Body, program: &Program) -> Option<Vec<(Reg, usize)>> {
    let mut loads = Vec::new();
    let mut prefix = true;
    for op in &body.code {
        match capture_copy(*op) {
            Some((dst, index)) if prefix => loads.push((dst, index as usize)),
            Some(_) => return None,
            None if accesses_capture(*op, program) => return None,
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
        result_scalar: program.types.rep(program.body(body).result).scalar(),
    })
}

fn accesses_capture(op: Op, program: &Program) -> bool {
    match op {
        Op::Load(_, operand!(Root::Capture(_), _, _))
        | Op::Decompose(_, operand!(Root::Capture(_), _, _), _)
        | Op::CheckPlace(Root::Capture(_), _)
        | Op::Store(
            wizir::code::Place {
                root: Root::Capture(_),
                ..
            },
            _,
        )
        | Op::WritePath(
            wizir::code::Place {
                root: Root::Capture(_),
                ..
            },
            _,
        ) => true,
        Op::Closure(_, _, captures) => program.captures[captures as usize].iter().any(|source| {
            matches!(
                source,
                CaptureSrc::Shared(Root::Capture(_))
                    | CaptureSrc::Boxed(Root::Capture(_))
                    | CaptureSrc::Snapshot(operand!(Root::Capture(_), _, _))
            )
        }),
        _ => false,
    }
}

fn closure_is_native(op: Op, body: &Body, program: &Program, standalone: bool) -> bool {
    let Op::Closure(dst, target, captures) = op else {
        return false;
    };
    !body.cells.contains(&dst)
        && (standalone || !program.body(target).has_linear())
        && program.captures[captures as usize]
            .iter()
            .all(|source| match *source {
                CaptureSrc::Shared(root)
                | CaptureSrc::Boxed(root)
                | CaptureSrc::Snapshot(operand!(root, 0, OperandMode::Copy)) => {
                    root_is_copyable(body, root)
                }
                CaptureSrc::Snapshot(operand!(root, 0, OperandMode::Move)) => {
                    standalone || root_is_copyable(body, root)
                }
                CaptureSrc::Snapshot(_) => false,
            })
}

fn root_is_writable(body: &Body, root: Root) -> bool {
    root_is_copyable(body, root)
        && match root {
            Root::Local(_) => true,
            Root::Capture(index) => {
                body.captures[index as usize].storage == wizir::code::CaptureStorage::Cell
            }
        }
}

fn root_is_copyable(body: &Body, root: Root) -> bool {
    match root {
        Root::Local(_) => true,
        Root::Capture(index) => !body.captures[index as usize].ownership.is_linear(),
    }
}

pub(super) fn cleanup_needs_runtime(body: &Body, program: &Program, plan: u32) -> bool {
    program.cleanups[plan as usize]
        .entries
        .iter()
        .any(|drop| drop.holds_resource || body.cells.contains(&drop.slot))
}

pub(super) fn field_path(program: &Program, path: u32) -> Option<&[Proj]> {
    let fields = program.paths.get(path as usize)?;
    (!fields.is_empty() && fields.iter().all(|field| matches!(field, Proj::Field(_))))
        .then_some(fields)
}

pub(super) fn path_is_empty(program: &Program, path: u32) -> bool {
    program.paths.get(path as usize).is_some_and(Vec::is_empty)
}

pub(super) fn indexed_path(program: &Program, path: u32) -> Option<&[Proj]> {
    let parts = program.paths.get(path as usize)?;
    (parts.iter().any(|part| matches!(part, Proj::Index(_)))
        && parts
            .iter()
            .all(|part| matches!(part, Proj::Field(_) | Proj::Index(_))))
    .then_some(parts)
}

pub(super) fn hosted_place_is_native(op: Op, body: &Body, program: &Program) -> bool {
    let cell = |reg: Reg| body.cells.contains(&reg);
    let path_ok = |path: u32| {
        program
            .paths
            .get(path as usize)
            .is_some_and(|parts| selectors_are_local(parts, |reg| !cell(reg)))
    };
    let is_hosted_root = |root: Root| match root {
        Root::Local(reg) => cell(reg),
        Root::Capture(_) => root_is_copyable(body, root),
    };
    match op {
        Op::Assign(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move))
        | Op::Store(
            local_place!(dst),
            local_operand!(src, OperandMode::Copy | OperandMode::Move),
        ) => cell(dst) || cell(src),
        Op::Store(
            wizir::code::Place {
                root: root @ Root::Capture(_),
                path: 0,
            },
            local_operand!(_, OperandMode::Copy | OperandMode::Move),
        )
        | Op::Load(_, operand!(root @ Root::Capture(_), 0, OperandMode::Borrow)) => {
            root_is_copyable(body, root)
        }
        Op::Load(_, operand!(Root::Capture(_), 0, OperandMode::Move)) => true,
        Op::Load(dst, operand!(root, path, OperandMode::Copy)) => {
            (path != 0 && matches!(root, Root::Capture(_))
                || is_hosted_root(root)
                || cell(dst) && root_is_copyable(body, root))
                && path_ok(path)
        }
        Op::ReadPath(dst, local_operand!(src, path, OperandMode::Copy)) => {
            path_ok(path)
                && !path_is_empty(program, path)
                && (cell(src)
                    || cell(dst)
                    || !matches!(
                        program.paths[path as usize].as_slice(),
                        [Proj::Index(_) | Proj::Key(_) | Proj::Slice(_)]
                    ))
        }
        Op::CheckPlace(root, path) => is_hosted_root(root) && path_ok(path),
        Op::WritePath(
            wizir::code::Place { root, path },
            local_operand!(src, mode @ (OperandMode::Copy | OperandMode::Move)),
        ) => {
            is_hosted_root(root)
                && (root != Root::Local(src) || mode == OperandMode::Copy)
                && path_ok(path)
        }
        _ => false,
    }
}

fn selectors_are_local(parts: &[Proj], local: impl Fn(Reg) -> bool) -> bool {
    parts.iter().all(|part| match *part {
        Proj::Field(_) | Proj::Payload(..) => true,
        Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => local(reg),
    })
}

pub(super) fn projected_move(program: &Program, path: u32) -> bool {
    program
        .paths
        .get(path as usize)
        .is_some_and(|parts| parts.iter().any(|part| !matches!(part, Proj::Field(_))))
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

pub(super) fn slice_range(program: &Program, path: u32) -> Option<Reg> {
    match program.paths.get(path as usize)?.as_slice() {
        [Proj::Slice(reg)] => Some(*reg),
        _ => None,
    }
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

fn load_is_native(
    op: Op,
    body: &Body,
    kinds: &[Option<ScalarType>],
    program: &Program,
    admission: Admission,
) -> bool {
    let local = |reg: Reg| !body.cells.contains(&reg);
    match op {
        Op::Load(_, local_operand!(src, _)) => local(src),
        Op::Load(dst, local_operand!(src, path, OperandMode::Borrow))
            if admission.standalone && admission.linear =>
        {
            local(dst)
                && local(src)
                && dst != src
                && selectors_are_local(&program.paths[path as usize], local)
        }
        Op::Load(dst, local_operand!(src, path, OperandMode::Copy))
            if indexed_path(program, path).is_some() =>
        {
            local(dst)
                && local(src)
                && indexed_path(program, path)
                    .is_some_and(|parts| selectors_are_local(parts, local))
        }
        Op::Load(dst, local_operand!(src, path, OperandMode::Move))
            if projected_move(program, path) =>
        {
            local(dst) && local(src) && selectors_are_local(&program.paths[path as usize], local)
        }
        Op::Load(dst, local_operand!(src, path, _)) if list_index(program, path).is_some() => {
            local(dst)
                && local(src)
                && kinds[dst as usize] == Some(ScalarType::Int)
                && list_index(program, path).is_some_and(local)
        }
        Op::Load(dst, local_operand!(src, path, _)) => {
            local(dst) && local(src) && field_path(program, path).is_some() && dst != src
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
        Op::Call(dst, Callee::Builtin(_), start, count, 1..) => {
            local(dst)
                && window_is_local(body, start, count)
                && builtin_writeback(program, op).is_some_and(|entry| {
                    let place = entry.source.place;
                    root_is_writable(body, place.root)
                        && selectors_are_local(&program.paths[place.path as usize], local)
                })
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
