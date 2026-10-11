//! WZAUDIT: one concrete System allocator observer for instrumented array drivers.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

struct Observer;

#[global_allocator]
static ALLOCATOR: Observer = Observer;
static ACTIVE: AtomicBool = AtomicBool::new(false);
static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static DEALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static REALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static REQUESTED_BYTES: AtomicU64 = AtomicU64::new(0);
static FREED_BYTES: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug)]
pub struct Counts {
    pub allocations: u64,
    pub deallocations: u64,
    pub reallocations: u64,
    pub requested_bytes: u64,
    pub freed_bytes: u64,
}

fn allocated(pointer: *mut u8, size: usize) {
    if !pointer.is_null() && ACTIVE.load(Ordering::Relaxed) {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        REQUESTED_BYTES.fetch_add(size as u64, Ordering::Relaxed);
    }
}

// SAFETY: every operation forwards its unchanged allocator contract to System.
unsafe impl GlobalAlloc for Observer {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        allocated(pointer, layout.size());
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc_zeroed(layout) };
        allocated(pointer, layout.size());
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        if ACTIVE.load(Ordering::Relaxed) {
            DEALLOCATIONS.fetch_add(1, Ordering::Relaxed);
            FREED_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        unsafe { System.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let result = unsafe { System.realloc(pointer, layout, new_size) };
        if !result.is_null() && ACTIVE.load(Ordering::Relaxed) {
            REALLOCATIONS.fetch_add(1, Ordering::Relaxed);
            REQUESTED_BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        }
        result
    }
}

struct Interval;

impl Drop for Interval {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::Relaxed);
    }
}

pub fn measure<T>(work: impl FnOnce() -> T) -> (T, Counts) {
    assert!(!ACTIVE.load(Ordering::Relaxed), "nested allocator interval");
    for counter in [
        &ALLOCATIONS,
        &DEALLOCATIONS,
        &REALLOCATIONS,
        &REQUESTED_BYTES,
        &FREED_BYTES,
    ] {
        counter.store(0, Ordering::Relaxed);
    }
    ACTIVE.store(true, Ordering::Relaxed);
    let interval = Interval;
    let result = work();
    drop(interval);
    let counts = Counts {
        allocations: ALLOCATIONS.load(Ordering::Relaxed),
        deallocations: DEALLOCATIONS.load(Ordering::Relaxed),
        reallocations: REALLOCATIONS.load(Ordering::Relaxed),
        requested_bytes: REQUESTED_BYTES.load(Ordering::Relaxed),
        freed_bytes: FREED_BYTES.load(Ordering::Relaxed),
    };
    (result, counts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hint::black_box;
    use std::panic::catch_unwind;

    #[test]
    fn successful_solver_retains_result_and_closes_interval() {
        let (result, counts) = measure(|| black_box(vec![1_u64; 128]));
        assert_eq!(result.len(), 128);
        assert!(counts.allocations >= 1);
        assert!(counts.requested_bytes >= 1024);
        assert!(!ACTIVE.load(Ordering::Relaxed));
    }

    #[test]
    fn panic_closes_interval_and_next_measurement_is_independent() {
        assert!(catch_unwind(|| measure(|| panic!("observer abnormal exit"))).is_err());
        assert!(!ACTIVE.load(Ordering::Relaxed));
        let (answer, counts) = measure(|| black_box(42));
        assert_eq!(answer, 42);
        assert_eq!(counts.allocations, 0);
    }
}
