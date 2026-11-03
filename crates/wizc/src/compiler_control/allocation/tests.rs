use super::*;

use std::cell::Cell;

use crate::compiler_control::{CompilerControl, CompilerProfile, CompilerUsage};

#[repr(align(64))]
struct Aligned(u64);

#[repr(align(64))]
struct Empty;

struct Tracked<'cell>(&'cell Cell<usize>);

impl Drop for Tracked<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

struct CancelAfterAllocation {
    control: CompilerControl,
    polls: Cell<usize>,
}

impl Budget for CancelAfterAllocation {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let polls = self.polls.get() + 1;
        self.polls.set(polls);
        if polls == 2 {
            assert!(self.control.cancel_handle().cancel());
        }
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

#[test]
fn reservations_preserve_alignment_for_owned_and_zero_sized_values() {
    let meter = CompilerControl::new(CompilerProfile::default());
    let value = prepare_box::<Aligned>(&meter).unwrap().write(Aligned(37));
    assert_eq!(value.0, 37);
    assert_eq!(std::ptr::from_ref(value.as_ref()) as usize % 64, 0);
    assert_eq!(std::mem::size_of::<Empty>(), 0);
    let empty = prepare_box::<Empty>(&meter).unwrap().write(Empty);
    assert_eq!(std::ptr::from_ref(empty.as_ref()) as usize % 64, 0);
    assert_eq!(meter.usage(), CompilerUsage::default());
}

#[test]
fn uninitialized_storage_has_no_payload_drop_and_initialization_transfers_ownership() {
    let meter = CompilerControl::new(CompilerProfile::default());
    let drops = Cell::new(0);
    drop(prepare_box::<Tracked<'_>>(&meter).unwrap());
    assert_eq!(drops.get(), 0);
    let reservation = prepare_box::<Tracked<'_>>(&meter).unwrap();
    assert!(meter.cancel_handle().cancel());
    let value = reservation.write(Tracked(&drops));
    assert_eq!(drops.get(), 0);
    drop(value);
    assert_eq!(drops.get(), 1);
    assert_eq!(meter.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn cancellation_before_or_after_reservation_never_returns_storage() {
    let stopped = CompilerControl::new(CompilerProfile::default());
    assert!(stopped.cancel_handle().cancel());
    assert!(matches!(
        prepare_box::<Aligned>(&stopped),
        Err(CompilerError::Cancelled)
    ));
    let late = CancelAfterAllocation {
        control: CompilerControl::new(CompilerProfile::default()),
        polls: Cell::new(0),
    };
    assert!(matches!(
        prepare_box::<Aligned>(&late),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(late.polls.get(), 2);
    assert_eq!(late.control.try_publish(), Err(CompilerError::Cancelled));
    assert_eq!(late.control.usage(), CompilerUsage::default());
    let fresh = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        prepare_box::<Aligned>(&fresh).unwrap().write(Aligned(9)).0,
        9
    );
}
