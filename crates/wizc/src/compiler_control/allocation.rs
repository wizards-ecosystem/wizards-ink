use std::alloc::{Layout, alloc};
use std::mem::MaybeUninit;
use std::ptr::NonNull;

use super::CompilerError;
use super::budget::Budget;

pub(crate) struct BoxReservation<T>(Box<MaybeUninit<T>>);

impl<T> BoxReservation<T> {
    #[expect(
        clippy::unnecessary_box_returns,
        reason = "the box is the prepaid allocation"
    )]
    pub(crate) fn write(self, value: T) -> Box<T> {
        Box::write(self.0, value)
    }
}

pub(crate) fn prepare_box<T>(budget: &dyn Budget) -> Result<BoxReservation<T>, CompilerError> {
    budget.poll()?;
    let layout = Layout::new::<MaybeUninit<T>>();
    let pointer = if layout.size() == 0 {
        NonNull::<MaybeUninit<T>>::dangling()
    } else {
        // SAFETY: `Layout::new` is valid and this branch excludes zero size.
        let pointer = unsafe { alloc(layout) }.cast::<MaybeUninit<T>>();
        NonNull::new(pointer).ok_or_else(|| budget.stop_error(CompilerError::AllocationFailed))?
    };
    // SAFETY: the pointer is uniquely owned, aligned, and either allocated with
    // this layout or the canonical dangling pointer for a zero-sized value.
    let reservation = BoxReservation(unsafe { Box::from_raw(pointer.as_ptr()) });
    budget.poll()?;
    Ok(reservation)
}

#[cfg(test)]
mod tests;
