#![expect(
    clippy::missing_safety_doc,
    reason = "the helper ABI: compiled code is the only caller, passing what each helper's SAFETY comments rely on"
)]

use crate::interp::builtins::{Host, runs_on_host};
use crate::interp::value::{Value as GuestValue, format_value, render_display};
use wizir::code::{BodyId, Callee, Op};

use super::state::NativeState;
use super::{HELPER_FALLBACK, HELPER_RAISED, HELPER_SUCCESS, NativeHost, local_builtin_writeback};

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
    let (Some(kind), Some((module, span))) = (
        program
            .world
            .builtins
            .get(id as usize)
            .map(|builtin| builtin.row.kind),
        site(program, state.body, pc),
    ) else {
        return HELPER_FALLBACK;
    };
    let op = program.body(state.body).code[pc as usize];
    let Op::Call(target, Callee::Builtin(builtin), first, len, writebacks) = op else {
        return HELPER_FALLBACK;
    };
    if (target, builtin.0, first, len) != (dst, id, start, count) || !runs_on_host(kind) {
        return HELPER_FALLBACK;
    }
    let writeback = if writebacks == 0 {
        if !arguments.clone().all(|reg| state.holds_value(reg)) {
            return HELPER_FALLBACK;
        }
        None
    } else {
        let Some(entry) = local_builtin_writeback(program, op) else {
            return HELPER_FALLBACK;
        };
        if !state.seat_writebacks(start, std::slice::from_ref(&entry)) {
            return HELPER_FALLBACK;
        }
        Some(entry)
    };
    let args = arguments
        .map(|reg| state.take_value(reg).expect("a held argument"))
        .collect();
    let host: &mut dyn Host = host;
    let retain: &[bool] = if writeback.is_some() { &[true] } else { &[] };
    match host.builtin(kind, args, retain, module, span) {
        Ok(success) => {
            debug_assert!(success.owned.is_empty());
            match (writeback, success.writeback) {
                (Some(entry), Some(value)) => state.write_value(entry.root, value),
                (None, None) => {}
                _ => unreachable!("the builtin delivers the checked writeback"),
            }
            state.write_value(dst, success.value);
            HELPER_SUCCESS
        }
        Err(failure) => {
            state.raised = Some(failure.panic);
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
    let Some(Some(text)) = state.with_value(src, |value| match value {
        GuestValue::Str(text) => Some(text.to_string()),
        _ => None,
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
