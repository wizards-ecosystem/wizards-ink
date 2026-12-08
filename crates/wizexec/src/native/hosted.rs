#![expect(
    clippy::missing_safety_doc,
    reason = "the helper ABI: compiled code is the only caller, passing what each helper's SAFETY comments rely on"
)]

use crate::interp::builtins::{Host, runs_on_host};
use crate::interp::value::{Value as GuestValue, format_value, render_display};
use wizir::code::BodyId;

use super::state::NativeState;
use super::{HELPER_FALLBACK, HELPER_RAISED, HELPER_SUCCESS, NativeHost};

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
    let mut host = state.host?;
    // SAFETY: `run_chunk` installs the host only for the entry that calls this helper, and the
    // host is a different object from the state, which nothing else reaches until it returns.
    let host = unsafe { host.as_mut() };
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
    let Some((kind, module, span)) = site(host.program(), state.body, id, pc) else {
        return HELPER_FALLBACK;
    };
    if !runs_on_host(kind) || !arguments.clone().all(|reg| state.holds_value(reg)) {
        return HELPER_FALLBACK;
    }
    let args = arguments
        .map(|reg| state.take_value(reg).expect("a held argument"))
        .collect();
    let host: &mut dyn Host = host;
    match host.builtin(kind, args, &[], module, span) {
        Ok(success) => {
            debug_assert!(
                success.writeback.is_none() && success.owned.is_empty(),
                "a builtin call without writebacks retains nothing"
            );
            state.write_value(dst, success.value);
            HELPER_SUCCESS
        }
        Err(failure) => {
            state.raised = Some(failure.panic);
            HELPER_RAISED
        }
    }
}

fn site(
    program: &wizir::code::Program,
    body: BodyId,
    id: u32,
    pc: u32,
) -> Option<(
    wizir::builtin::Builtin,
    wizir::ids::ModuleId,
    wizir::span::Span,
)> {
    let kind = program.world.builtins.get(id as usize)?.row.kind;
    let body = program.bodies.get(body.0 as usize)?;
    Some((kind, body.module, *body.spans.get(pc as usize)?))
}
