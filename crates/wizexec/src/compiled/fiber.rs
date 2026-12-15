use std::convert::Infallible;

use corosensei::stack::{DefaultStack, Stack};
use corosensei::{CoroutineResult, ScopedCoroutine};

use crate::execution::ExecutionProfile;

use super::alloc::Refused;
use super::failure::{Cause, Failure};

const HEADROOM: usize = 64 << 10;

pub(super) fn recovered(here: usize, floor: usize) -> bool {
    here.saturating_sub(floor) >= HEADROOM / 2
}

/// Runs the root task on its reserved coroutine stack.
pub(super) fn run(
    profile: ExecutionProfile,
    frame: usize,
    body: impl FnOnce(usize) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let frames = usize::try_from(profile.max_call_depth()).map_err(|_| exhausted())?;
    let guest = frames.checked_mul(frame).ok_or_else(exhausted)?;
    // A rejected call has already built its frame. Keep space below it for the runtime,
    // and above the call floor for stack setup and uncharged evaluators and closers.
    let usable = guest.checked_add(HEADROOM).ok_or_else(exhausted)?;
    let reserved = usable
        .checked_add(frame)
        .and_then(|bytes| bytes.checked_add(HEADROOM))
        .ok_or_else(exhausted)?;
    let stack = DefaultStack::new(reserved).map_err(|_| exhausted())?;
    let floor = stack
        .base()
        .get()
        .checked_sub(usable)
        .ok_or_else(exhausted)?;
    let coroutine = ScopedCoroutine::<(), Infallible, Result<(), Failure>, _>::with_stack(
        stack,
        move |_, ()| body(floor),
    );
    coroutine.scope(|mut coroutine| match coroutine.as_mut().resume(()) {
        CoroutineResult::Return(result) => result,
        CoroutineResult::Yield(never) => match never {},
    })
}

pub(super) fn exhausted() -> Failure {
    Failure {
        cause: Cause::Memory(Refused::Exhausted),
        trace: Vec::new(),
        suppressed: Vec::new(),
    }
}
