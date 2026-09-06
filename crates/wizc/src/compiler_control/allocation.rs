use std::alloc::{Layout, alloc};
use std::mem::MaybeUninit;
use std::ptr::NonNull;

use super::CompilerError;
use super::materialize::Budget;

pub(crate) struct BoxReservation<T>(Box<MaybeUninit<T>>);

impl<T> BoxReservation<T> {
    pub(crate) fn write(self, value: T) -> Box<T> {
        Box::write(self.0, value)
    }
}

pub(crate) fn prepare_box<T>(meter: &dyn Budget) -> Result<BoxReservation<T>, CompilerError> {
    meter.poll()?;
    let layout = Layout::new::<MaybeUninit<T>>();
    let pointer = if layout.size() == 0 {
        NonNull::<MaybeUninit<T>>::dangling()
    } else {
        // Layout is nonzero here; null is a recoverable allocation failure.
        let pointer = unsafe { alloc(layout) }.cast::<MaybeUninit<T>>();
        NonNull::new(pointer).ok_or_else(|| meter.stop_error(CompilerError::AllocationFailed))?
    };
    // Aligned global storage is valid for MaybeUninit<T>; Box owns its release.
    let reservation = BoxReservation(unsafe { Box::from_raw(pointer.as_ptr()) });
    meter.poll()?;
    Ok(reservation)
}

#[cfg(test)]
mod tests;
