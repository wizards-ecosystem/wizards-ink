use std::convert::Infallible;

use corosensei::stack::{DefaultStack, Stack};
use corosensei::{CoroutineResult, ScopedCoroutine};

use crate::execution::ExecutionProfile;

use super::alloc::Refused;
use super::failure::{Cause, Failure};

const HEADROOM: usize = 64 << 10;

/// Runs the root task on its reserved coroutine stack.
pub(super) fn run(
    profile: ExecutionProfile,
    frame: usize,
    body: impl FnOnce(usize) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let frames = usize::try_from(profile.max_call_depth()).map_err(|_| exhausted())?;
    let guest = frames
        .checked_add(1)
        .and_then(|including_refusal| including_refusal.checked_mul(frame))
        .ok_or_else(exhausted)?;
    let reserved = HEADROOM.checked_add(guest).ok_or_else(exhausted)?;
    let stack = DefaultStack::new(reserved).map_err(|_| exhausted())?;
    let floor = stack
        .base()
        .get()
        .checked_sub(guest)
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
