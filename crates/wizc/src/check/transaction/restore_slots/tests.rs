use std::alloc::{GlobalAlloc, Layout, System};

use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), allow(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static ALLOCATIONS: Cell<Option<usize>> = const { Cell::new(None) };
}

struct Allocator;

fn record_allocation() {
    let _ = ALLOCATIONS.try_with(|allocations| {
        if let Some(count) = allocations.get() {
            allocations.set(Some(count + 1));
        }
    });
}

unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record_allocation();
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record_allocation();
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        record_allocation();
        unsafe { System.realloc(pointer, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

struct Recording;

impl Drop for Recording {
    fn drop(&mut self) {
        ALLOCATIONS.with(|allocations| allocations.set(None));
    }
}

fn measure(run: impl FnOnce()) -> usize {
    ALLOCATIONS.with(|allocations| {
        assert!(allocations.get().is_none());
        allocations.set(Some(0));
    });
    let recording = Recording;
    run();
    let count = ALLOCATIONS.with(|allocations| allocations.get().unwrap());
    drop(recording);
    count
}

fn limited(work: u64, storage: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

#[test]
fn removal_credit_is_fully_prepared_before_membership_changes() {
    for (work, storage) in [(2, 112), (3, 113), (1, 112), (2, 111)] {
        let budget = limited(work, storage);
        let retained = MapStorage::default();
        let mut values = HashMap::from([(1u32, true)]);
        let result = retained.prepare_remove(&budget, &mut values);
        assert_eq!(values.get(&1), Some(&true));
        if work >= 2 && storage >= 112 {
            let credit = result.unwrap();
            assert_eq!(retained.issued(), 1);
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 2,
                    storage: 112,
                    ..CompilerUsage::default()
                }
            );
            let before = budget.usage();
            assert_eq!(measure(|| drop(credit)), 0);
            assert_eq!(retained.issued(), 0);
            assert_eq!(retained.capacity.get(), 4);
            assert_eq!(budget.usage(), before);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(retained.issued(), 0);
        }
    }
}

#[test]
fn cancelled_preparation_does_not_create_an_owner_or_credit() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let retained = MapStorage::default();
    let mut values = HashMap::from([(1u32, true)]);
    assert!(budget.cancel_handle().cancel());
    assert!(matches!(
        retained.prepare_remove(&budget, &mut values),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(budget.usage(), CompilerUsage::default());
    assert!(retained.credits.get().is_none());
    assert_eq!(retained.capacity.get(), 0);
    assert_eq!(values.get(&1), Some(&true));
}

#[test]
fn pending_credits_survive_bank_moves_and_only_cover_their_own_map() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let retained = MapStorage::default();
    let independent = MapStorage::default();
    let mut values = HashMap::from([(1u32, true), (2, false)]);
    let first = retained.prepare_remove(&budget, &mut values).unwrap();
    let second = retained.prepare_remove(&budget, &mut values).unwrap();
    let moved = Box::new(retained);
    assert_eq!(moved.issued(), 2);
    assert_eq!(independent.issued(), 0);
    drop(first);
    assert_eq!(moved.issued(), 1);
    let capacity = moved.capacity.get();
    drop(moved);
    assert_eq!(measure(|| drop(second)), 0);
    assert!(capacity >= values.len() as u64 + 2);
    assert_eq!(values.len(), 2);
}

#[test]
fn nested_removals_restore_without_allocating_after_cancellation() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let retained = MapStorage::default();
    let mut values = HashMap::new();
    for key in 0u32..12 {
        retained.reserve_insert(&budget, &mut values, true).unwrap();
        values.insert(key, key);
    }
    let original = values.clone();
    let outer = retained.prepare_remove(&budget, &mut values).unwrap();
    let outer_value = values.remove(&2).unwrap();
    let inner = retained.prepare_remove(&budget, &mut values).unwrap();
    let inner_value = values.remove(&6).unwrap();
    retained.reserve_insert(&budget, &mut values, true).unwrap();
    values.insert(20, 20);
    retained
        .reserve_insert(&budget, &mut values, false)
        .unwrap();
    let replaced = values.insert(7, 70).unwrap();
    retained.reserve_existing(&budget, &mut values).unwrap();
    let capacity = retained.capacity.get();
    assert!(budget.cancel_handle().cancel());
    let before = budget.usage();
    let allocations = measure(|| {
        values.insert(7, replaced);
        values.remove(&20);
        values.insert(6, inner_value);
        drop(inner);
        values.insert(2, outer_value);
        drop(outer);
    });
    assert_eq!(allocations, 0);
    assert_eq!(values, original);
    assert_eq!(retained.issued(), 0);
    assert_eq!(retained.capacity.get(), capacity);
    assert_eq!(budget.usage(), before);
    assert_eq!(budget.poll(), Err(CompilerError::Cancelled));
}

#[test]
fn committed_removal_releases_its_credit_without_refunding_capacity() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let retained = MapStorage::default();
    let mut values = HashMap::from([(1u32, true), (2, false)]);
    let outer = retained.prepare_remove(&budget, &mut values).unwrap();
    let saved = values.remove(&1).unwrap();
    let inner = retained.prepare_remove(&budget, &mut values).unwrap();
    values.remove(&2);
    let capacity = retained.capacity.get();
    let before = budget.usage();
    assert_eq!(measure(|| drop(inner)), 0);
    assert_eq!(retained.issued(), 1);
    assert_eq!(retained.capacity.get(), capacity);
    assert_eq!(budget.usage(), before);
    assert_eq!(
        measure(|| {
            values.insert(1, saved);
            drop(outer);
        }),
        0
    );
    assert_eq!(values, HashMap::from([(1, true)]));
    assert_eq!(retained.issued(), 0);
}
