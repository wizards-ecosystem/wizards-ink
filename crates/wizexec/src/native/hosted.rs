#![expect(
    clippy::missing_safety_doc,
    reason = "the helper ABI: compiled code is the only caller, passing what each helper's SAFETY comments rely on"
)]

use std::cell::RefCell;

use crate::interp::builtins::{
    Host, OwnedValue, RetainMask, WaitKind, foreign_operation, runs_on_host,
};
use crate::interp::value::{
    Capture, ClosureValue, FnValue, Heap, MapKey, PlaceError, PlaceStep, SliceRequest,
    Value as GuestValue, cleanup_plan, cleanup_values, compare_values, format_value,
    live_iteration_position, numeric_binary, numeric_unary, render_display, take_iter_element,
};
use wizir::code::{
    Body, BodyId, Callee, CaptureSrc, Mode, Op, Place, Program, Proj, Reg, Root, Writeback,
    local_operand, local_place, operand, resume_plan,
};
use wizir::ids::BuiltinId;

use super::cleanup::NativeDelivery;
use super::state::NativeState;
use super::{
    HELPER_DELIVERY, HELPER_FALLBACK, HELPER_RAISED, HELPER_SUCCESS, NativeHost, SLOT_OPAQUE,
    builtin_writeback,
};

/// The live state and the host its entry installed, when every register named is in range.
///
/// # Safety
///
/// `state` is null or an aligned, live `NativeState` to which the caller has exclusive access for
/// the returned lifetime, during the machine entry that installed its host.
unsafe fn entered<'entry>(
    state: *mut NativeState,
    registers: impl IntoIterator<Item = u32>,
) -> Option<(&'entry mut NativeState, &'entry mut dyn NativeHost)> {
    // SAFETY: the caller's contract.
    let state = unsafe { state.as_mut() }?;
    let mut host = state.host?.cast::<&mut dyn NativeHost>();
    // SAFETY: `enter_machine` installs the address of its `&mut dyn NativeHost` only for the
    // entry that calls this helper, leaving that reference unused until the entry returns; the
    // host is a different object from the state.
    let host = unsafe { &mut **host.as_mut() };
    let count = state.register_count();
    registers
        .into_iter()
        .all(|reg| (reg as usize) < count)
        .then_some((state, host))
}

/// The registers `start` to `start + count`, when that run fits `u32`.
fn window(start: u32, count: u32) -> Option<std::ops::Range<u32>> {
    Some(start..start.checked_add(count)?)
}

/// A text literal from the program's string pool.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_text(state: *mut NativeState, dst: u32, index: u32) -> i32 {
    // SAFETY: compiled code passes its own state during the entry, as the helper ABI requires.
    let Some((state, host)) = (unsafe { entered(state, [dst]) }) else {
        return HELPER_FALLBACK;
    };
    if index as usize >= host.program().strings.len() {
        return HELPER_FALLBACK;
    }
    state.write_value(dst, host.literal(index));
    HELPER_SUCCESS
}

/// The display text of each register of a run, joined, as the VM concatenates.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_concat(
    state: *mut NativeState,
    dst: u32,
    start: u32,
    count: u32,
) -> i32 {
    let Some(parts) = window(start, count) else {
        return HELPER_FALLBACK;
    };
    // SAFETY: compiled code passes its own state during the entry, as the helper ABI requires.
    let Some((state, host)) = (unsafe { entered(state, parts.clone().chain([dst])) }) else {
        return HELPER_FALLBACK;
    };
    let world = &host.program().world;
    let mut text = String::new();
    for reg in parts {
        let appended = state.with_value(reg, |value| match value {
            GuestValue::Str(part) => text.push_str(part),
            other => text.push_str(&render_display(other, world)),
        });
        if appended.is_none() {
            return HELPER_FALLBACK;
        }
    }
    state.write_value(dst, GuestValue::str(text));
    HELPER_SUCCESS
}

/// One value formatted by a format specification of the program.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_format(
    state: *mut NativeState,
    dst: u32,
    src: u32,
    spec: u32,
) -> i32 {
    // SAFETY: compiled code passes its own state during the entry, as the helper ABI requires.
    let Some((state, host)) = (unsafe { entered(state, [dst, src]) }) else {
        return HELPER_FALLBACK;
    };
    let program = host.program();
    let Some(spec) = program.specs.get(spec as usize) else {
        return HELPER_FALLBACK;
    };
    let Some(text) = state.with_value(src, |value| format_value(value, spec, &program.world))
    else {
        return HELPER_FALLBACK;
    };
    state.write_value(dst, GuestValue::str(text));
    HELPER_SUCCESS
}

/// A builtin the host runs by itself, called at `pc` with the arguments it takes from a register
/// run as the VM does; a failure is raised for the runtime to deliver at that instruction.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_builtin(
    state: *mut NativeState,
    dst: u32,
    id: u32,
    start: u32,
    count: u32,
    pc: u32,
) -> i32 {
    let Some(arguments) = window(start, count) else {
        return HELPER_FALLBACK;
    };
    // SAFETY: compiled code passes its own state during the entry, as the helper ABI requires.
    let Some((state, host)) = (unsafe { entered(state, arguments.clone().chain([dst])) }) else {
        return HELPER_FALLBACK;
    };
    let program = host.program();
    let Some(&op) = program.body(state.body).code.get(pc as usize) else {
        return HELPER_FALLBACK;
    };
    let Op::Call(target, Callee::Builtin(builtin), first, len, _) = op else {
        return HELPER_FALLBACK;
    };
    if (target, builtin.0, first, len) != (dst, id, start, count)
        || foreign_operation(program.world.builtins[builtin.0 as usize].row.kind)
    {
        return HELPER_FALLBACK;
    }
    call_builtin(state, host, op, builtin, pc)
}

pub(super) fn call_builtin(
    state: &mut NativeState,
    host: &mut dyn NativeHost,
    op: Op,
    builtin: BuiltinId,
    pc: u32,
) -> i32 {
    let kind = host.program().world.builtins[builtin.0 as usize].row.kind;
    if !(runs_on_host(kind) || foreign_operation(kind) && host.schedules_native_tasks()) {
        return HELPER_FALLBACK;
    }
    finish_builtin(state, host, op, pc, BuiltinStep::Immediate(kind))
}

/// A parked call still owns its window and the caller still owns the inout place.
/// Give the driver a snapshot. Cancellation before delivery then needs no rollback.
pub(super) fn wait_arguments(
    state: &mut NativeState,
    program: &Program,
    op: Op,
) -> Result<Vec<GuestValue>, PlaceError> {
    let Op::Call(_, _, start, count, _) = op else {
        return Err(PlaceError::Invalid);
    };
    let mut args = Vec::with_capacity(count as usize);
    if let Some(entry) = builtin_writeback(program, op) {
        let Place { root, path } = entry.source.place;
        let steps = place_steps(state, program, path).ok_or(PlaceError::Invalid)?;
        args.push(
            with_place_root(state, root, |value| {
                value.visit_place(&steps, GuestValue::clone)
            })
            .ok_or(PlaceError::Invalid)??,
        );
    }
    for reg in start + args.len() as Reg..start + count {
        args.push(state.copy_value(reg).ok_or(PlaceError::Invalid)?);
    }
    Ok(args)
}

/// What one builtin call fills and empties, kept by the state so the next call allocates none of it.
#[derive(Debug, Default)]
pub(super) struct BuiltinBuffers {
    args: Vec<GuestValue>,
    retain: RetainMask,
    steps: Vec<PlaceStep>,
}

pub(super) enum BuiltinStep {
    Immediate(wizir::builtin::Builtin),
    Completed(WaitKind, std::io::Result<crate::runtime::host::Reply>),
}

/// Only here do we transfer ownership, seat inout arguments and plan any
/// cleanup due before the caller may observe the return value or failure.
pub(super) fn finish_builtin(
    state: &mut NativeState,
    host: &mut dyn NativeHost,
    op: Op,
    pc: u32,
    step: BuiltinStep,
) -> i32 {
    let Op::Call(dst, callee, start, count, writebacks) = op else {
        return HELPER_FALLBACK;
    };
    let (program, arguments) = (host.program(), start..start + count);
    let (module, span) = site(program, state.body, pc).expect("a checked builtin call has a site");
    let entry = if writebacks == 0 {
        None
    } else {
        let Some(entry) = builtin_writeback(program, op) else {
            return HELPER_FALLBACK;
        };
        Some(entry)
    };
    if !arguments
        .clone()
        .skip(usize::from(entry.is_some()))
        .all(|reg| state.holds_value(reg))
    {
        return HELPER_FALLBACK;
    }
    let mut buffers = std::mem::take(&mut state.builtin_buffers);
    let root = if let Some(entry) = entry {
        match seat_builtin_writeback(state, program, start, entry, &mut buffers.steps) {
            Ok((root, value)) => {
                buffers.args.push(value);
                Some(root)
            }
            Err(PlaceError::Invalid) => return HELPER_FALLBACK,
            Err(error) => {
                state.raised = Some(host.raise(module, entry.span, error.to_string()));
                return HELPER_RAISED;
            }
        }
    } else {
        None
    };
    let plan = program.body(state.body).unwind[pc as usize];
    let scope_plan = resume_plan(&program.cleanups, plan);
    let drops = &program.cleanups[plan as usize].entries;
    buffers.retain.clear();
    for reg in arguments.clone() {
        let param = reg - start;
        buffers.retain.push(
            entry.is_some_and(|entry| entry.param == param)
                || drops
                    .iter()
                    .any(|drop| drop.slot == reg && drop.holds_resource)
                    && !program.reads_param(callee, param as usize),
        );
    }
    buffers.args.extend(
        arguments
            .skip(usize::from(root.is_some()))
            .map(|reg| state.take_value(reg).expect("a held argument")),
    );
    let retain = buffers.retain.as_slice();
    let outcome = match step {
        BuiltinStep::Immediate(kind) if foreign_operation(kind) => {
            host.foreign(kind, &buffers.args, module, span)
        }
        BuiltinStep::Immediate(kind) => {
            (host as &mut dyn Host).builtin(kind, &mut buffers.args, retain, module, span)
        }
        BuiltinStep::Completed(kind, result) => (host as &mut dyn Host).end_wait(
            kind,
            std::mem::take(&mut buffers.args),
            retain,
            result,
            module,
            span,
        ),
    };
    buffers.args.clear();
    let (mut value, mut owned, failure) = match outcome {
        Ok(mut success) => {
            let mut failure = None;
            if let Some(value) = success.writeback {
                let root = root.expect("a checked inout builtin has a place");
                let steps = &buffers.steps;
                let mut value = Some(value);
                let result =
                    with_mut_place_root(state, root, |root| root.write_place(steps, &mut value))
                        .unwrap_or(Err(PlaceError::Invalid));
                if let Err(error) = result {
                    let entry = entry.expect("a checked inout builtin has a writeback");
                    state.return_unwind = Some(entry.return_plan);
                    success.owned.push(OwnedValue {
                        param: entry.param as usize,
                        value: value.expect("a failed write keeps its value"),
                    });
                    failure = Some(host.raise(module, span, error.to_string()));
                }
            }
            (Some(success.value), success.owned, failure)
        }
        Err(failure) => (None, failure.owned, Some(failure.panic)),
    };
    buffers.steps.clear();
    state.builtin_buffers = buffers;
    if failure.is_some() {
        state.return_unwind.get_or_insert(scope_plan);
    }
    owned.sort_by_key(|owned| owned.param);
    let world = &host.program().world;
    let mut leaves = cleanup_values(owned.into_iter().map(|owned| owned.value).collect(), world);
    if leaves.is_empty()
        && failure.is_some()
        && let Some(pending) = value.take()
    {
        leaves = cleanup_plan(pending, world, &[]);
    }
    if !leaves.is_empty() {
        state.delivery = Some(NativeDelivery {
            leaves,
            value,
            failure,
            ownership: None,
            site: None,
        });
        return HELPER_DELIVERY;
    }
    if let Some(failure) = failure {
        state.raised = Some(failure);
        return HELPER_RAISED;
    }
    state.write_value(dst, value.expect("a successful builtin returns a value"));
    HELPER_SUCCESS
}

fn seat_builtin_writeback(
    state: &mut NativeState,
    program: &Program,
    start: Reg,
    entry: Writeback,
    steps: &mut Vec<PlaceStep>,
) -> Result<(Root, GuestValue), PlaceError> {
    if state.registers[start as usize * 2 + 1] == SLOT_OPAQUE {
        return Err(PlaceError::Invalid);
    }
    let Place { root, path } = entry.source.place;
    steps.clear();
    for projection in &program.paths[path as usize] {
        steps.push(place_step(state, program, *projection).ok_or(PlaceError::Invalid)?);
    }
    let value = match entry.source.mode {
        Mode::Copy => with_place_root(state, root, |value| {
            value.visit_place(steps, GuestValue::clone)
        })
        .ok_or(PlaceError::Invalid)??,
        Mode::Move => {
            with_place_root(state, root, |value| value.visit_place(steps, |_| ()))
                .ok_or(PlaceError::Invalid)??;
            with_mut_place_root(state, root, |value| value.take_place(steps))
                .ok_or(PlaceError::Invalid)??
        }
        Mode::Borrow => unreachable!("a checked writeback copies or moves"),
    };
    state.clear_register(start);
    Ok((root, value))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_indexed_place(state: *mut NativeState, pc: u32) -> i32 {
    // SAFETY: the helper ABI requires exclusive access to the live state of this machine entry.
    let Some((state, host)) = (unsafe { entered(state, []) }) else {
        return HELPER_FALLBACK;
    };
    let program = host.program();
    let body = program.body(state.body);
    let (dst, root, path, transfer) = match body.code[pc as usize] {
        Op::Load(dst, local_operand!(root, path, mode @ (Mode::Copy | Mode::Move))) => {
            (Some(dst), root, path, mode == Mode::Move)
        }
        Op::ReadPath(dst, local_operand!(root, path, Mode::Copy))
            if matches!(program.paths[path as usize].as_slice(), [Proj::Index(_)]) =>
        {
            (Some(dst), root, path, false)
        }
        Op::CheckPlace(Root::Local(root), path) => (None, root, path, false),
        _ => return HELPER_FALLBACK,
    };
    let Some(projections) = place_steps(state, program, path) else {
        return HELPER_FALLBACK;
    };
    let result = if transfer {
        if !state.owned(root) {
            return HELPER_FALLBACK;
        }
        let Some(mut value) = state.take_value(root) else {
            return HELPER_FALLBACK;
        };
        let taken = value
            .take_place(&projections)
            .map(|item| dst.map(|dst| (dst, item)));
        state.write_value(root, value);
        taken
    } else {
        let Some(result) = state.with_value(root, |value| {
            value.visit_place(&projections, |item| dst.map(|dst| (dst, item.clone())))
        }) else {
            return HELPER_FALLBACK;
        };
        result
    };
    match result {
        Ok(Some((dst, value))) => {
            state.write_value(dst, value);
            HELPER_SUCCESS
        }
        Ok(None) => HELPER_SUCCESS,
        Err(PlaceError::Invalid) => HELPER_FALLBACK,
        Err(error) => {
            state.raised =
                Some(host.raise(body.module, body.spans[pc as usize], error.to_string()));
            HELPER_RAISED
        }
    }
}

pub(super) fn place_steps(
    state: &mut NativeState,
    program: &Program,
    path: u32,
) -> Option<Vec<PlaceStep>> {
    program.paths[path as usize]
        .iter()
        .map(|projection| place_step(state, program, *projection))
        .collect()
}

fn place_step(state: &mut NativeState, program: &Program, projection: Proj) -> Option<PlaceStep> {
    match projection {
        Proj::Field(field) => Some(PlaceStep::Field(field)),
        Proj::Payload(variant, field) => Some(PlaceStep::Payload(variant, field)),
        Proj::Index(reg) => match state.read(reg)? {
            super::NativeValue::Int(index) => Some(PlaceStep::Index(index)),
            _ => None,
        },
        Proj::Key(reg) => state
            .with_value(reg, MapKey::of)
            .flatten()
            .map(PlaceStep::Key),
        Proj::Slice(reg) => state
            .with_value(reg, |value| {
                SliceRequest::from_value(value, program.world.range)
            })
            .flatten()
            .map(PlaceStep::Slice),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_iter_take(state: *mut NativeState, pc: u32) -> i32 {
    // SAFETY: the helper ABI requires exclusive access to the live state of this machine entry.
    let Some((state, host)) = (unsafe { entered(state, []) }) else {
        return HELPER_FALLBACK;
    };
    let body = host.program().body(state.body);
    let Op::IterElem(dst, local_operand!(src, Mode::Move), cursor) = body.code[pc as usize] else {
        return HELPER_FALLBACK;
    };
    let Some(super::NativeValue::Int(index)) = state.read(cursor) else {
        return HELPER_FALLBACK;
    };
    let selected = usize::try_from(index).ok().and_then(|at| {
        with_mut_place_root(state, Root::Local(src), |value| {
            live_iteration_position(value, at).then(|| take_iter_element(value, at))
        })
        .flatten()
    });
    if let Some(value) = selected {
        state.write_value(dst, value);
        HELPER_SUCCESS
    } else {
        state.raised = Some(host.raise(
            body.module,
            body.spans[pc as usize],
            "invalid WIR iterator position".into(),
        ));
        HELPER_RAISED
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_numeric(state: *mut NativeState, pc: u32) -> i32 {
    // SAFETY: the helper ABI requires exclusive access to the live state of this machine entry.
    let Some((state, host)) = (unsafe { entered(state, []) }) else {
        return HELPER_FALLBACK;
    };
    let program = host.program();
    let body = program.body(state.body);
    let op = body.code[pc as usize];
    let (dst, result) = match op {
        Op::Number(dst, index) => (dst, Some(Ok(program.numbers[index as usize].into()))),
        Op::Numeric(dst, left, right, numeric) => {
            let Some(left) = state.with_value(left, GuestValue::clone) else {
                return HELPER_FALLBACK;
            };
            (
                dst,
                state.with_value(right, |right| numeric_binary(numeric.op, &left, right)),
            )
        }
        Op::NumericUnary(dst, src, numeric) => (
            dst,
            state.with_value(src, |value| numeric_unary(numeric.op, value)),
        ),
        Op::Lt(dst, left, right)
        | Op::Le(dst, left, right)
        | Op::Gt(dst, left, right)
        | Op::Ge(dst, left, right) => {
            let Some(left) = state.with_value(left, GuestValue::clone) else {
                return HELPER_FALLBACK;
            };
            (
                dst,
                state.with_value(right, |right| {
                    let ordering = compare_values(program.world.desc, &left, right);
                    Ok(GuestValue::Bool(match op {
                        Op::Lt(..) => ordering.is_lt(),
                        Op::Le(..) => ordering.is_le(),
                        Op::Gt(..) => ordering.is_gt(),
                        Op::Ge(..) => ordering.is_ge(),
                        _ => unreachable!(),
                    }))
                }),
            )
        }
        _ => return HELPER_FALLBACK,
    };
    match result {
        Some(Ok(value)) => {
            state.write_value(dst, value);
            HELPER_SUCCESS
        }
        Some(Err(message)) => {
            state.raised = Some(host.raise(body.module, body.spans[pc as usize], message));
            HELPER_RAISED
        }
        None => HELPER_FALLBACK,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_some(state: *mut NativeState, pc: u32) -> i32 {
    // SAFETY: the helper ABI requires exclusive access to the live state of this machine entry.
    let Some((state, host)) = (unsafe { entered(state, []) }) else {
        return HELPER_FALLBACK;
    };
    let program = host.program();
    let Op::Some(dst, local_operand!(src, mode @ (Mode::Copy | Mode::Move))) =
        program.body(state.body).code[pc as usize]
    else {
        return HELPER_FALLBACK;
    };
    let Some(value) = cell_operand(state, src, mode) else {
        return HELPER_FALLBACK;
    };
    state.write_value(dst, GuestValue::new_enum(program.world.option, 0, [value]));
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_function_ref(state: *mut NativeState, pc: u32) -> i32 {
    // SAFETY: the helper ABI requires exclusive access to the live state of this machine entry.
    let Some((state, host)) = (unsafe { entered(state, []) }) else {
        return HELPER_FALLBACK;
    };
    let program = host.program();
    let (dst, value) = match program.body(state.body).code[pc as usize] {
        Op::FnRef(dst, id) => {
            let info = program.world.fn_info(id);
            (
                dst,
                GuestValue::Fn(FnValue {
                    module: info.module,
                    site: info.site,
                    instance: info.instance,
                }),
            )
        }
        Op::StructCtorRef(dst, id) => (dst, GuestValue::StructCtor(id)),
        Op::BuiltinRef(dst, id) => (dst, GuestValue::Builtin(id)),
        Op::VariantRef(dst, id, variant) => (dst, GuestValue::VariantCtor(id, variant)),
        _ => return HELPER_FALLBACK,
    };
    state.write_value(dst, value);
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_capture_closure(state: *mut NativeState, pc: u32) -> i32 {
    // SAFETY: the helper ABI requires exclusive access to the live state of this machine entry.
    let Some((state, host)) = (unsafe { entered(state, []) }) else {
        return HELPER_FALLBACK;
    };
    let program = host.program();
    let Op::Closure(dst, target, captures) = program.body(state.body).code[pc as usize] else {
        return HELPER_FALLBACK;
    };
    let Some((module, site, instance)) = program.body(target).site else {
        return HELPER_FALLBACK;
    };
    let sources = &program.captures[captures as usize];
    if !sources.iter().all(|source| match *source {
        CaptureSrc::Shared(root) => state.place_cell(root).is_some(),
        CaptureSrc::Boxed(root)
        | CaptureSrc::Snapshot(operand!(root, 0, Mode::Copy | Mode::Move)) => match root {
            Root::Local(reg) => state.holds_value(reg),
            Root::Capture(index) => state.captures.get(index as usize).is_some(),
        },
        CaptureSrc::Snapshot(_) => false,
    }) {
        return HELPER_FALLBACK;
    }
    let captures = sources
        .iter()
        .map(|source| match *source {
            CaptureSrc::Shared(root) => Capture::Cell(
                state
                    .place_cell(root)
                    .expect("checked shared capture")
                    .clone(),
            ),
            CaptureSrc::Boxed(root) => {
                let value =
                    with_place_root(state, root, GuestValue::clone).expect("checked boxed capture");
                Capture::Cell(Heap::new(RefCell::new(value)))
            }
            CaptureSrc::Snapshot(operand!(root, 0, Mode::Copy)) => Capture::Snapshot(
                with_place_root(state, root, GuestValue::clone).expect("checked snapshot capture"),
            ),
            CaptureSrc::Snapshot(operand!(root, 0, Mode::Move)) => {
                Capture::Snapshot(take_place_root(state, root).expect("checked moved capture"))
            }
            CaptureSrc::Snapshot(_) => unreachable!("checked closure capture"),
        })
        .collect();
    state.write_value(
        dst,
        GuestValue::Closure(Heap::new(ClosureValue {
            module,
            site,
            instance,
            captures,
        })),
    );
    HELPER_SUCCESS
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_cell_place(state: *mut NativeState, pc: u32) -> i32 {
    // SAFETY: the helper ABI requires exclusive access to the live state of this machine entry.
    let Some((state, host)) = (unsafe { entered(state, []) }) else {
        return HELPER_FALLBACK;
    };
    let program = host.program();
    let body = program.body(state.body);
    let result = cell_place(state, program, body, body.code[pc as usize]);
    match result {
        Ok(()) => HELPER_SUCCESS,
        Err(PlaceError::Invalid) => HELPER_FALLBACK,
        Err(error) => {
            state.raised =
                Some(host.raise(body.module, body.spans[pc as usize], error.to_string()));
            HELPER_RAISED
        }
    }
}

fn cell_place(
    state: &mut NativeState,
    program: &Program,
    body: &Body,
    op: Op,
) -> Result<(), PlaceError> {
    let writable = |state: &NativeState, dst| {
        if body.cells.contains(&dst) && !state.cell_writable(dst) {
            Err(PlaceError::Invalid)
        } else {
            Ok(())
        }
    };
    let write = |state: &mut NativeState, dst, value| {
        if body.cells.contains(&dst) {
            state.write_cell(dst, value);
        } else {
            state.write_value(dst, value);
        }
    };
    match op {
        Op::Load(dst, local_operand!(src, path, Mode::Borrow)) => {
            let steps = place_steps(state, program, path).ok_or(PlaceError::Invalid)?;
            state.lend_place(dst, src, steps)?;
        }
        Op::Assign(dst, local_operand!(src, mode @ (Mode::Copy | Mode::Move)))
        | Op::Store(local_place!(dst), local_operand!(src, mode @ (Mode::Copy | Mode::Move))) => {
            writable(state, dst)?;
            let value = cell_operand(state, src, mode).ok_or(PlaceError::Invalid)?;
            write(state, dst, value);
        }
        Op::Store(
            Place {
                root: root @ Root::Capture(_),
                path: 0,
            },
            local_operand!(src, mode @ (Mode::Copy | Mode::Move)),
        ) => {
            let cell = state.place_cell(root).cloned().ok_or(PlaceError::Invalid)?;
            let value = cell_operand(state, src, mode).ok_or(PlaceError::Invalid)?;
            *cell.borrow_mut() = value;
        }
        Op::Load(dst, operand!(root, path, Mode::Copy))
        | Op::ReadPath(dst, operand!(root, path, Mode::Copy)) => {
            writable(state, dst)?;
            let steps = place_steps(state, program, path).ok_or(PlaceError::Invalid)?;
            let value = with_place_root(state, root, |value| {
                let option = matches!(op, Op::ReadPath(..)).then_some(program.world.option);
                value.visit_projection(&steps, option, GuestValue::clone)
            })
            .ok_or(PlaceError::Invalid)??;
            write(state, dst, value);
        }
        Op::Load(dst, operand!(root @ Root::Capture(_), 0, mode @ (Mode::Move | Mode::Borrow))) => {
            writable(state, dst)?;
            let value = if mode == Mode::Move {
                take_place_root(state, root)
            } else {
                with_place_root(state, root, GuestValue::clone)
            }
            .ok_or(PlaceError::Invalid)?;
            write(state, dst, value);
        }
        Op::CheckPlace(root, path) => {
            let steps = place_steps(state, program, path).ok_or(PlaceError::Invalid)?;
            if !steps.is_empty() {
                with_place_root(state, root, |value| value.visit_place(&steps, |_| ()))
                    .ok_or(PlaceError::Invalid)??;
            }
        }
        Op::WritePath(
            Place { root, path },
            local_operand!(src, mode @ (Mode::Copy | Mode::Move)),
        ) => {
            let steps = place_steps(state, program, path).ok_or(PlaceError::Invalid)?;
            let cell = state.place_cell(root).cloned().ok_or(PlaceError::Invalid)?;
            let mut value = Some(cell_operand(state, src, mode).ok_or(PlaceError::Invalid)?);
            let result = cell.borrow_mut().write_place(&steps, &mut value);
            if result.is_err() && mode == Mode::Move {
                write(state, src, value.expect("a failed write keeps its value"));
            }
            result?;
        }
        _ => return Err(PlaceError::Invalid),
    }
    Ok(())
}

fn cell_operand(state: &mut NativeState, reg: Reg, mode: Mode) -> Option<GuestValue> {
    let root = Root::Local(reg);
    match mode {
        Mode::Copy => with_place_root(state, root, GuestValue::clone),
        Mode::Move => take_place_root(state, root),
        Mode::Borrow => None,
    }
}

pub(super) fn with_place_root<T>(
    state: &mut NativeState,
    root: Root,
    read: impl FnOnce(&GuestValue) -> T,
) -> Option<T> {
    if let Some(cell) = state.place_cell(root) {
        return Some(read(&cell.borrow()));
    }
    match root {
        Root::Local(reg) => state.with_value(reg, read),
        Root::Capture(index) => match state.captures.get(index as usize)? {
            Capture::Snapshot(value) => Some(read(value)),
            Capture::Cell(_) => unreachable!(),
        },
    }
}

pub(super) fn with_mut_place_root<T>(
    state: &mut NativeState,
    root: Root,
    update: impl FnOnce(&mut GuestValue) -> T,
) -> Option<T> {
    if let Some(cell) = state.place_cell(root) {
        return Some(update(&mut cell.borrow_mut()));
    }
    let Root::Local(reg) = root else {
        return None;
    };
    let mut value = state.take_value(reg)?;
    let result = update(&mut value);
    state.write_value(reg, value);
    Some(result)
}

fn take_place_root(state: &mut NativeState, root: Root) -> Option<GuestValue> {
    match root {
        Root::Local(reg) => match state.cell(reg) {
            Some(cell) => Some(std::mem::replace(
                &mut *cell.borrow_mut(),
                GuestValue::unit(),
            )),
            None => state.take_value(reg),
        },
        Root::Capture(index) => Some(state.captures.get_mut(index as usize)?.take()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_decompose(state: *mut NativeState, pc: u32) -> i32 {
    // SAFETY: the helper ABI requires exclusive access to the live state of this machine entry.
    let Some((state, host)) = (unsafe { entered(state, []) }) else {
        return HELPER_FALLBACK;
    };
    let program = host.program();
    let body = program.body(state.body);
    let Op::Decompose(dst, operand!(root, 0, Mode::Move), declaration) = body.code[pc as usize]
    else {
        return HELPER_FALLBACK;
    };
    if body.cells.contains(&dst) && !state.cell_writable(dst) {
        return HELPER_FALLBACK;
    }
    let Some(value) = take_place_root(state, root) else {
        return HELPER_FALLBACK;
    };
    let declaration = &program.decompositions[declaration as usize];
    match value.decompose(declaration.nominal, declaration.fields.len()) {
        Ok(product) => {
            if body.cells.contains(&dst) {
                state.write_cell(dst, product);
            } else {
                state.write_value(dst, product);
            }
            HELPER_SUCCESS
        }
        Err(original) => {
            match root {
                Root::Local(reg) if body.cells.contains(&reg) => state.write_cell(reg, original),
                Root::Local(reg) => state.write_value(reg, original),
                Root::Capture(index) => match &mut state.captures[index as usize] {
                    Capture::Cell(cell) => *cell.borrow_mut() = original,
                    Capture::Snapshot(value) => *value = original,
                },
            }
            state.raised = Some(host.raise(
                body.module,
                body.spans[pc as usize],
                "invalid WIR nominal decomposition".into(),
            ));
            HELPER_RAISED
        }
    }
}

fn write_tuple_place(
    state: &mut NativeState,
    program: &Program,
    body: &Body,
    place: Place,
    source: Reg,
    source_path: u32,
) -> Result<(), PlaceError> {
    let source_root = Root::Local(source);
    let steps = place_steps(state, program, source_path).ok_or(PlaceError::Invalid)?;
    let value = with_mut_place_root(state, source_root, |value| value.take_place(&steps))
        .ok_or(PlaceError::Invalid)??;
    let mut value = Some(value);
    let result = write_selected_place(state, program, body, place, &mut value);
    if result.is_err() {
        with_mut_place_root(state, source_root, |source| {
            source.write_place(&steps, &mut value)
        })
        .expect("a tuple assignment retains its source")
        .expect("a tuple assignment can restore its moved element");
    }
    result
}

pub(super) fn write_selected_place(
    state: &mut NativeState,
    program: &Program,
    body: &Body,
    place: Place,
    value: &mut Option<GuestValue>,
) -> Result<(), PlaceError> {
    let steps = place_steps(state, program, place.path).ok_or(PlaceError::Invalid)?;
    if steps.is_empty()
        && let Root::Local(reg) = place.root
    {
        if state.registers[reg as usize * 2 + 1] == SLOT_OPAQUE {
            return Err(PlaceError::Invalid);
        }
        if body.cells.contains(&reg) {
            if !state.cell_writable(reg) {
                return Err(PlaceError::Invalid);
            }
            state.write_cell(reg, value.take().ok_or(PlaceError::Invalid)?);
        } else {
            state.write_value(reg, value.take().ok_or(PlaceError::Invalid)?);
        }
        return Ok(());
    }
    with_mut_place_root(state, place.root, |root| root.write_place(&steps, value))
        .ok_or(PlaceError::Invalid)?
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_write_place(state: *mut NativeState, pc: u32) -> i32 {
    // SAFETY: the helper ABI requires exclusive access to the live state of this machine entry.
    let Some((state, host)) = (unsafe { entered(state, []) }) else {
        return HELPER_FALLBACK;
    };
    let program = host.program();
    let body = program.body(state.body);
    let op = body.code[pc as usize];
    if let Op::TupleWrite(root, path, source, source_path, _) = op {
        return match write_tuple_place(
            state,
            program,
            body,
            Place { root, path },
            source,
            source_path,
        ) {
            Ok(()) => HELPER_SUCCESS,
            Err(PlaceError::Invalid) => HELPER_FALLBACK,
            Err(error) => {
                state.raised =
                    Some(host.raise(body.module, body.spans[pc as usize], error.to_string()));
                HELPER_RAISED
            }
        };
    }
    let Op::WritePath(
        local_place!(root, path),
        local_operand!(src, mode @ (Mode::Copy | Mode::Move)),
    ) = op
    else {
        return HELPER_FALLBACK;
    };
    if !state.owned(root) || (root == src && mode == Mode::Move) {
        return HELPER_FALLBACK;
    }
    let Some(projections) = place_steps(state, program, path) else {
        return HELPER_FALLBACK;
    };
    let input = match mode {
        Mode::Copy => state.with_value(src, GuestValue::clone),
        Mode::Move => state.take_value(src),
        Mode::Borrow => unreachable!("a checked write copies or moves"),
    };
    let Some(input) = input else {
        return HELPER_FALLBACK;
    };
    let Some(mut target) = state.take_value(root) else {
        if mode == Mode::Move {
            state.write_value(src, input);
        }
        return HELPER_FALLBACK;
    };
    let mut new = Some(input);
    let result = target.write_place(&projections, &mut new);
    state.write_value(root, target);
    let Err(error) = result else {
        return HELPER_SUCCESS;
    };
    if mode == Mode::Move {
        state.write_value(src, new.expect("a failed write keeps its value"));
    }
    if matches!(error, PlaceError::Invalid) {
        return HELPER_FALLBACK;
    }
    state.raised = Some(host.raise(body.module, body.spans[pc as usize], error.to_string()));
    HELPER_RAISED
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_slice(
    state: *mut NativeState,
    dst: u32,
    src: u32,
    range: u32,
    pc: u32,
) -> i32 {
    // SAFETY: compiled code passes its own state during the entry, as the helper ABI requires.
    let Some((state, host)) = (unsafe { entered(state, [dst, src, range]) }) else {
        return HELPER_FALLBACK;
    };
    let range_id = host.program().world.range;
    let Some(request) = state
        .with_value(range, |value| SliceRequest::from_value(value, range_id))
        .flatten()
    else {
        return HELPER_FALLBACK;
    };
    let Some(result) = state
        .with_value(src, |value| {
            matches!(value, GuestValue::List(_) | GuestValue::Bytes(_))
                .then(|| request.sequence(value))
        })
        .flatten()
    else {
        return HELPER_FALLBACK;
    };
    match result {
        Ok(value) => {
            state.write_value(dst, value);
            HELPER_SUCCESS
        }
        Err(message) => {
            let Some((module, span)) = site(host.program(), state.body, pc) else {
                return HELPER_FALLBACK;
            };
            state.raised = Some(host.raise(module, span, message));
            HELPER_RAISED
        }
    }
}

/// The panic at `pc` with the text `src` holds, raised as the VM raises it; the text stays in
/// `src` for unwinding to release.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizzy_native_panic(state: *mut NativeState, src: u32, pc: u32) -> i32 {
    // SAFETY: compiled code passes its own state during the entry, as the helper ABI requires.
    let Some((state, host)) = (unsafe { entered(state, [src]) }) else {
        return HELPER_FALLBACK;
    };
    let Some((module, span)) = site(host.program(), state.body, pc) else {
        return HELPER_FALLBACK;
    };
    let Some(text) = state.with_value(src, |value| match value {
        GuestValue::Str(text) => text.to_string(),
        _ => crate::execution::INVALID_PANIC_MESSAGE.into(),
    }) else {
        return HELPER_FALLBACK;
    };
    state.raised = Some(host.raise(module, span, text));
    HELPER_RAISED
}

/// The module and the source span of instruction `pc` of `body`.
fn site(
    program: &wizir::code::Program,
    body: BodyId,
    pc: u32,
) -> Option<(wizir::ids::ModuleId, wizir::span::Span)> {
    let body = program.bodies.get(body.0 as usize)?;
    Some((body.module, *body.spans.get(pc as usize)?))
}
