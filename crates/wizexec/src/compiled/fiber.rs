use corosensei::stack::{DefaultStack, Stack};
use corosensei::{Coroutine, Yielder};

use crate::execution::ExecutionProfile;

use super::alloc::Refused;
use super::failure::{Cause, Failure};

const HEADROOM: usize = 64 << 10;

pub(super) fn recovered(here: usize, floor: usize) -> bool {
    here.saturating_sub(floor) >= HEADROOM / 2
}

/// The bytes a nest of closes is refused at. Each resume counts as the stack `recovered` asks for, up to the
/// memory limit and the headroom.
pub(super) fn refuses_resume(resumes: u64, limit: u64) -> Option<usize> {
    let bytes = resumes * (HEADROOM as u64 / 2);
    (bytes > limit + HEADROOM as u64).then_some(bytes as usize)
}

/// Creates a task on its reserved coroutine stack.
pub(super) fn create<I: 'static, Y: 'static, R: 'static>(
    profile: ExecutionProfile,
    frame: usize,
    body: impl FnOnce(&Yielder<I, Y>, usize, usize, I) -> R + 'static,
) -> Result<Coroutine<I, Y, R>, Failure> {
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
    let top = stack.base().get();
    let floor = top.checked_sub(usable).ok_or_else(exhausted)?;
    Ok(Coroutine::with_stack(stack, move |yielder, input| {
        body(yielder, floor, top, input)
    }))
}

pub(super) struct ForeignStack {
    usable: usize,
    reserved: usize,
    spare: Option<DefaultStack>,
}

impl ForeignStack {
    pub(super) fn new(frame: usize, external: usize) -> Result<Self, Failure> {
        // Dispatch, the foreign frame and a callback can all be live at once.
        let usable = external
            .max(HEADROOM)
            .checked_add(2 * HEADROOM)
            .ok_or_else(exhausted)?;
        let reserved = usable
            .checked_add(HEADROOM)
            .and_then(|n| n.checked_add(frame))
            .ok_or_else(exhausted)?;
        Ok(Self {
            usable,
            reserved,
            spare: None,
        })
    }

    pub(super) fn acquire(&mut self, floor: usize) -> Result<Option<Segment>, Failure> {
        if std::ptr::from_ref(&floor).addr().saturating_sub(floor) >= self.usable {
            return Ok(None);
        }
        let stack = match self.spare.take() {
            Some(stack) => stack,
            None => DefaultStack::new(self.reserved).map_err(|_| exhausted())?,
        };
        let floor = stack
            .base()
            .get()
            .checked_sub(self.usable)
            .ok_or_else(exhausted)?;
        Ok(Some(Segment { stack, floor }))
    }

    pub(super) fn release(&mut self, segment: Segment) {
        self.spare = Some(segment.stack);
    }
}

pub(super) struct Segment {
    stack: DefaultStack,
    floor: usize,
}

impl Segment {
    pub(super) unsafe fn run<R>(
        &mut self,
        context: *mut super::abi::Context,
        body: impl FnOnce() -> R,
    ) -> R {
        // SAFETY: A dirty call never suspends. Restore the task's floor before any switch.
        unsafe {
            let previous = std::mem::replace(&mut (*context).floor, self.floor);
            let cursor = std::mem::replace(&mut (*context).stack_cursor, self.stack.base().get());
            let result = corosensei::on_stack(&mut self.stack, body);
            (*context).stack_cursor = cursor;
            (*context).floor = previous;
            result
        }
    }
}

pub(super) fn exhausted() -> Failure {
    Failure::new(Cause::Memory(Refused::Exhausted))
}
