mod cow;
pub(super) mod faults;
mod literals;

use super::*;

struct DropProbe(Rc<Cell<u64>>);

impl Drop for DropProbe {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

fn no_children<T>(_value: &mut T, _work: &mut Vec<Value>) {}

fn replace<T>(slot: &mut T, value: T) {
    *slot = value;
}

fn test_heap<T: 'static>(value: T) -> Heap<T> {
    Heap::new_with(value, no_children::<T>, replace::<T>)
}

#[test]
fn panicking_fresh_builder_drops_input_and_retires_allocation() {
    reset_counters();
    let drops = Rc::new(Cell::new(0));
    let value = DropProbe(Rc::clone(&drops));

    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = Heap::<DropProbe>::new_built(
            no_children::<DropProbe>,
            replace::<DropProbe>,
            move |previous| {
                assert!(previous.is_none());
                let _value = value;
                panic!("fresh construction failed");
            },
        );
    }));

    assert!(failure.is_err());
    assert_eq!(drops.get(), 1);
    assert_eq!(
        counters(),
        RuntimeCounters {
            allocations: 1,
            system_allocations: 1,
            logical_frees: 1,
            system_frees: 1,
            peak_live: 1,
            ..RuntimeCounters::default()
        }
    );
}

#[test]
fn panicking_reuse_builder_drops_previous_and_retires_block() {
    reset_counters();
    let drops = Rc::new(Cell::new(0));
    let mut frame = FrameContext::new(1);
    drop(test_heap(DropProbe(Rc::clone(&drops))));
    assert_eq!(drops.get(), 0, "the pool still owns the previous value");

    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = Heap::<DropProbe>::new_built(
            no_children::<DropProbe>,
            replace::<DropProbe>,
            |previous| {
                let _previous = previous.expect("the pooled value is reused");
                panic!("reuse construction failed");
            },
        );
    }));
    frame.finish();

    assert!(failure.is_err());
    assert_eq!(drops.get(), 1);
    assert_eq!(
        counters(),
        RuntimeCounters {
            allocations: 2,
            system_allocations: 1,
            reuses: 1,
            releases: 1,
            logical_frees: 2,
            system_frees: 1,
            peak_live: 1,
            peak_pooled: 1,
            ..RuntimeCounters::default()
        }
    );
}

#[test]
fn counts_and_frame_limited_reuse_are_exact() {
    reset_counters();
    let mut frame = FrameContext::new(1);
    let first = test_heap(String::from("first"));
    let address = first.ptr;
    let shared = first.clone();
    assert_eq!(first.strong_count(), 2);
    drop(shared);
    drop(first);

    let second = test_heap(String::from("second"));
    assert_eq!(second.ptr, address);
    drop(second);
    frame.finish();

    assert_eq!(
        counters(),
        RuntimeCounters {
            allocations: 2,
            system_allocations: 1,
            reuses: 1,
            retains: 1,
            releases: 3,
            logical_frees: 2,
            system_frees: 1,
            cow_clones: 0,
            byte_slices: 0,
            byte_slice_retained: 0,
            bytes_copied: 0,
            crossing_moves: 0,
            crossing_copies: 0,
            crossing_promotes: 0,
            immortal_allocations: 0,
            immortal_hits: 0,
            live: 0,
            peak_live: 1,
            pooled: 0,
            peak_pooled: 1,
            deferred: 0,
            peak_deferred: 0,
            deferred_enqueued: 0,
            deferred_drained: 0,
            deferred_turns: 0,
            max_deferred_batch: 0,
            unbudgeted_drained: 0,
        }
    );
}

#[test]
fn active_frames_do_not_share_reuse_cells() {
    reset_counters();
    let mut first = FrameContext::new(1);
    drop(test_heap(1_u64));

    let mut second = FrameContext::new(1);
    let other = test_heap(2_u64);
    assert_eq!(counters().system_allocations, 2);
    drop(other);
    second.finish();

    first.activate();
    let reused = test_heap(3_u64);
    assert_eq!(counters().reuses, 1);
    drop(reused);
    first.finish();
    assert_eq!(counters().pooled, 0);
    assert_eq!(counters().system_allocations, counters().system_frees);
}

#[test]
fn reused_value_vectors_keep_their_payload_storage() {
    let mut frame = FrameContext::new(1);
    let first = Heap::new(vec![Value::Int(1); 8]);
    let node = first.ptr;
    let storage = first.as_ptr();
    drop(first);

    let second = Heap::new(vec![Value::Int(2); 2]);
    assert_eq!(second.ptr, node);
    assert_eq!(second.as_ptr(), storage);
    drop(second);
    frame.finish();
}

#[test]
fn deferred_work_is_budgeted_and_task_local() {
    let mut first = TaskContext::new(TaskActivation::Active);
    reset_counters();
    let children = (0..2048)
        .map(|_| Value::Tuple(Heap::new(Vec::new())))
        .collect();
    drop(Heap::new_with(
        children,
        crate::interp::value::drain_payload::<Vec<Value>>,
        crate::interp::value::reset_payload::<Vec<Value>>,
    ));
    assert_eq!(counters().deferred, 1024);

    let mut second = TaskContext::new(TaskActivation::Active);
    super::super::value::drain_deferred(256);
    assert_eq!(counters().deferred, 1024);
    second.finish();

    first.activate();
    super::super::value::drain_deferred(256);
    assert_eq!(counters().deferred, 768);
    assert_eq!(counters().deferred_drained, 256);
    assert_eq!(counters().deferred_turns, 1);
    assert_eq!(counters().max_deferred_batch, 256);

    // Retirement hands the rest to the scheduler ([ADR-0018]).
    first.finish();
    assert_eq!(counters().deferred, 768);
    assert_eq!(counters().deferred_drained, 256);
    for expected in [512, 256, 0] {
        super::super::value::drain_deferred(256);
        assert_eq!(counters().deferred, expected);
    }
    assert_eq!(counters().deferred_drained, 1024);
    assert_eq!(counters().max_deferred_batch, 256);
    assert_eq!(counters().deferred_turns, 4);
}

#[test]
fn a_departing_machine_leaves_orphans_to_whoever_is_still_running() {
    let mut leaving = TaskContext::new(TaskActivation::Active);
    reset_counters();
    let children = (0..2048)
        .map(|_| Value::Tuple(Heap::new(Vec::new())))
        .collect();
    drop(Heap::new_with(
        children,
        crate::interp::value::drain_payload::<Vec<Value>>,
        crate::interp::value::reset_payload::<Vec<Value>>,
    ));
    assert_eq!(counters().deferred, 1024);

    let mut still_running = TaskContext::new(TaskActivation::Inactive);
    leaving.finish();
    assert!(!orphaned_deferred_remains());
    assert_eq!(
        counters().deferred,
        1024,
        "another machine's tasks still have turns to charge"
    );

    still_running.finish();
    while orphaned_deferred_remains() {
        super::super::value::drain_deferred(256);
    }
    assert_eq!(counters().deferred, 0);
    assert_eq!(counters().deferred_drained, 1024);
    assert_eq!(counters().max_deferred_batch, 256);
}

#[test]
fn orphaned_deferred_work_outlives_its_task_and_is_retired_at_teardown() {
    let mut task = TaskContext::new(TaskActivation::Active);
    reset_counters();
    let children = (0..2048)
        .map(|_| Value::Tuple(Heap::new(Vec::new())))
        .collect();
    drop(Heap::new_with(
        children,
        crate::interp::value::drain_payload::<Vec<Value>>,
        crate::interp::value::reset_payload::<Vec<Value>>,
    ));
    assert_eq!(counters().deferred, 1024);

    task.finish();
    assert_eq!(counters().deferred, 1024, "retirement drains nothing");
    assert_eq!(counters().deferred_drained, 0);

    super::super::value::drain_deferred(256);
    assert_eq!(counters().deferred, 768);
    assert_eq!(counters().max_deferred_batch, 256);

    let mut turns = counters().deferred_turns;
    while orphaned_deferred_remains() {
        super::super::value::drain_deferred(256);
        turns += 1;
        assert_eq!(counters().deferred_turns, turns);
    }
    assert_eq!(counters().deferred, 0);
    assert_eq!(counters().deferred_drained, 1024);
    assert_eq!(
        counters().max_deferred_batch,
        256,
        "no turn exceeds the bound"
    );
}

/// With no heap task, the remainder past the inline budget takes the one drain nothing budgets.
#[test]
fn a_value_dropped_with_no_task_active_is_drained_at_once_and_counted() {
    reset_counters();
    let children = (0..2048)
        .map(|_| Value::Tuple(Heap::new(Vec::new())))
        .collect();
    drop(Heap::new_with(
        children,
        crate::interp::value::drain_payload::<Vec<Value>>,
        crate::interp::value::reset_payload::<Vec<Value>>,
    ));
    assert_eq!(counters().deferred, 0);
    assert_eq!(counters().deferred_enqueued, 0);
    assert_eq!(counters().unbudgeted_drained, 1024);
    assert_eq!(counters().live, 0);
}

#[test]
fn interned_strings_use_the_immortal_count_without_rc_traffic() {
    reset_counters();
    let first = Value::interned_str("heap-test-immortal-string");
    let second = Value::interned_str("heap-test-immortal-string");
    drop(first);
    drop(second);

    let counters = counters();
    assert_eq!(counters.immortal_allocations, 1);
    assert_eq!(counters.immortal_hits, 1);
    assert_eq!(counters.retains, 0);
    assert_eq!(counters.releases, 0);
    assert_eq!(counters.live, 0);
}

#[test]
fn a_secret_is_zeroed_in_its_cell_with_its_last_reference() {
    use crate::interp::value::ZeroedBytes;

    reset_counters();
    let mut frame = FrameContext::new(1);
    let secret = Heap::new(ZeroedBytes::new(vec![0xAB; 32]));
    let (cell, buffer) = (secret.ptr, secret.as_slice().as_ptr());
    let alias = secret.clone();
    drop(secret);
    // SAFETY: `alias` keeps the buffer allocated and unchanged.
    let before = unsafe { std::slice::from_raw_parts(buffer, 32) };
    assert_eq!(before, [0xAB; 32]);
    drop(alias);
    // SAFETY: the frame pool still owns the cell, so its buffer is allocated until `finish`.
    let after = unsafe { std::slice::from_raw_parts(buffer, 32) };
    assert_eq!(after, [0; 32]);
    // SAFETY: the pooled cell is initialized and nothing else references it.
    let emptied = unsafe { (*cell.as_ptr()).value.as_slice().is_empty() };
    assert!(emptied);
    frame.finish();
}
