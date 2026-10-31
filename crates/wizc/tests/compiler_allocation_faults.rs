//! Allocation failure at the compiler allocator, driven through the public
//! checking API (FD-07 for the compiler).
//!
//! `prepare_box` in `compiler_control/allocation.rs` reserves storage through
//! `std::alloc::alloc` and reports a null return through the operation's meter.
//! This binary owns the process allocator, so it can refuse one reservation by
//! layout: the planned event fires at the Nth block on the checking thread
//! whose layout is exactly a `Ty` slot's, the layout the checker reserves for
//! every boxed type, and only when that block is asked for through `alloc`.
//! The success control counts those blocks; a failure is then injected a
//! quarter, half and three quarters of the way through the count, which is
//! well past the start of the check and inside the checker's own reservations.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use std::mem::MaybeUninit;

use wizc::RootDatabase;
use wizc::check::types::Ty;
use wizc::compiler_control::{CancellationHandle, CompilerError, CompilerProfile, CompilerRequest};
use wizc::project;

thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static PLAN: Cell<Option<Plan>> = const { Cell::new(None) };
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static CANCEL: RefCell<Option<CancellationHandle>> = const { RefCell::new(None) };
}

#[global_allocator]
static ALLOCATOR: Injecting = Injecting;

const SOURCE: &str = include_str!(
    "fixtures/embedded/programs/project/an_import_matches_the_file_name_exactly-02.wzi"
);

const TYPED_HOLE_SITE: &str = include_str!("../../../examples/site/diagnostics/typed_hole.wzi");
const CLEAN_PREFIX_SITE: &str = include_str!(
    "fixtures/embedded/programs/compiler_allocation_faults/a_prefix_query_ends_at_allocation_failure_and_leaves_its_session_published-01.wzi"
);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Event {
    Fail,
    Cancel,
}

/// One thread's plan: act once, at the `at`th block of `layout` the thread
/// creates, and count that layout's blocks created and freed on every allocator
/// path for the whole trial.
#[derive(Clone, Copy)]
struct Plan {
    layout: Layout,
    event: Option<(Event, usize)>,
    seen: usize,
    freed: usize,
    injected: bool,
    live: isize,
}

struct Injecting;

// SAFETY: every method forwards the caller's pointer and layout to `System`
// unchanged; the bookkeeping is thread-local, allocation-free and never unwinds.
unsafe impl GlobalAlloc for Injecting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        match created(layout.size(), layout.align(), true) {
            Some(Event::Fail) => return std::ptr::null_mut(),
            Some(Event::Cancel) => cancel_operation(),
            None => {}
        }
        // SAFETY: `GlobalAlloc` gives this method a valid layout.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            account(layout.size() as isize);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        released(layout);
        account(-(layout.size() as isize));
        // SAFETY: the caller preserves `System`'s allocation and layout.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller supplies `System`'s block, layout, and new size.
        let moved = unsafe { System.realloc(pointer, layout, new_size) };
        if !moved.is_null() {
            released(layout);
            created(new_size, layout.align(), false);
            account(new_size as isize - layout.size() as isize);
        }
        moved
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        created(layout.size(), layout.align(), false);
        // SAFETY: `GlobalAlloc` gives this method a valid layout.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            account(layout.size() as isize);
        }
        pointer
    }
}

struct Trial {
    checked: Result<bool, CompilerError>,
    poll: Result<(), CompilerError>,
    publish: Result<(), CompilerError>,
    plan: Plan,
}

fn with_plan<R>(update: impl FnOnce(&mut Plan) -> R) -> Option<R> {
    PLAN.try_with(|slot| {
        let mut plan = slot.get()?;
        let result = update(&mut plan);
        slot.set(Some(plan));
        Some(result)
    })
    .ok()
    .flatten()
}

/// A block of `size` at `align` comes into existence. The planned event fires
/// only from `alloc`, the path `prepare_box` takes; zeroed and reallocated
/// blocks of the layout are counted and never refused.
fn created(size: usize, align: usize, refusable: bool) -> Option<Event> {
    with_plan(|plan| {
        if (plan.layout.size(), plan.layout.align()) != (size, align) {
            return None;
        }
        plan.seen += 1;
        let (event, at) = plan.event?;
        if !refusable || at != plan.seen {
            return None;
        }
        plan.injected = true;
        Some(event)
    })
    .flatten()
}

fn released(layout: Layout) {
    with_plan(|plan| {
        if plan.layout == layout {
            plan.freed += 1;
        }
    });
}

fn account(bytes: isize) {
    with_plan(|plan| plan.live += bytes);
}

fn cancel_operation() {
    let handle = CANCEL.try_with(|slot| slot.borrow().clone()).ok().flatten();
    if let Some(handle) = handle {
        handle.cancel();
    }
}

/// One check of the fixture under `event`, with the whole trial's allocations
/// of the reservation layout counted and every owner dropped before the plan is
/// read back.
fn check_under(event: Option<(Event, usize)>) -> Trial {
    check_source_under(SOURCE, event)
}

fn check_source_under(source: &str, event: Option<(Event, usize)>) -> Trial {
    CANCEL.with(|slot| *slot.borrow_mut() = None);
    PLAN.with(|slot| {
        slot.set(Some(Plan {
            layout: Layout::new::<MaybeUninit<Ty>>(),
            event,
            seen: 0,
            freed: 0,
            injected: false,
            live: 0,
        }))
    });
    let (checked, poll, publish) = {
        let request = CompilerRequest::new(CompilerProfile::default());
        let db = RootDatabase::default();
        let module = project::analyze_source_with_request(
            &request,
            &db,
            "main",
            "main.wzi",
            source.to_string(),
        )
        .expect("the fixture analyzes");
        let modules = project::with_prelude_with_request(&request, &db, vec![module])
            .expect("the prelude analyzes");
        CANCEL.with(|slot| *slot.borrow_mut() = Some(request.cancel_handle()));
        let checked = project::check_modules_with_request(&request, &db, &modules, 0)
            .map(|checked| checked.has_errors());
        CANCEL.with(|slot| *slot.borrow_mut() = None);
        (checked, request.poll(), request.try_publish())
    };
    let plan = PLAN
        .with(|slot| slot.replace(None))
        .expect("the plan stays armed for the trial");
    Trial {
        checked,
        poll,
        publish,
        plan,
    }
}

/// The reservation count of a clean check, which every injected depth is
/// measured against.
fn reservations() -> usize {
    let control = check_under(None);
    assert_eq!(control.checked, Ok(false), "the fixture checks cleanly");
    assert!(
        control.plan.seen >= 64,
        "the check reserves at least sixty-four slots, not {}",
        control.plan.seen
    );
    control.plan.seen
}

fn assert_nothing_retained(trial: &Trial) {
    let refused = matches!(trial.plan.event, Some((Event::Fail, _))) && trial.plan.injected;
    assert_eq!(
        trial.plan.seen - usize::from(refused),
        trial.plan.freed,
        "every reservation that was granted is released"
    );
    assert_eq!(trial.plan.live, 0, "the trial retains no bytes");
}

/// One prefix-typability query on an already published session under `event`.
fn prefix_under(
    session: &wizc::api::Session,
    offset: u32,
    event: Option<(Event, usize)>,
) -> (
    Result<Option<wizc::api::PrefixVerdict>, CompilerError>,
    Plan,
) {
    PLAN.with(|slot| {
        slot.set(Some(Plan {
            layout: Layout::new::<MaybeUninit<Ty>>(),
            event,
            seen: 0,
            freed: 0,
            injected: false,
            live: 0,
        }))
    });
    let answered = {
        let request = CompilerRequest::new(CompilerProfile::default());
        CANCEL.with(|slot| *slot.borrow_mut() = Some(request.cancel_handle()));
        let answered = session
            .prefix_typability_with_request(&request, "main.wzi", offset, 0)
            .map(|answer| answer.map(|answer| answer.verdict));
        CANCEL.with(|slot| *slot.borrow_mut() = None);
        answered.and_then(|verdict| request.try_publish().map(|()| verdict))
    };
    let plan = PLAN
        .with(|slot| slot.replace(None))
        .expect("the plan stays armed for the trial");
    (answered, plan)
}

/// A prefix query at the end of `needle`, ended by allocation failure at a
/// quarter, half and three quarters of its type reservations and by
/// cancellation halfway.
fn prefix_ends_at_allocation_failure(source: &str, needle: &str) {
    let published = || {
        let modules =
            vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
        wizc::api::Session::from_modules(modules, 0).unwrap()
    };
    let session = published();
    let offset = (source.find(needle).unwrap() + needle.len()) as u32;
    let diagnostics = serde_json::to_value(session.diagnostics().unwrap()).unwrap();
    let (control, plan) = prefix_under(&session, offset, None);
    assert_eq!(control, Ok(Some(wizc::api::PrefixVerdict::Possible)));
    assert!(plan.seen >= 16, "the query reserves types: {}", plan.seen);
    for at in [plan.seen / 4, plan.seen / 2, plan.seen * 3 / 4] {
        let session = published();
        let (refused, trial) = prefix_under(&session, offset, Some((Event::Fail, at)));
        assert!(trial.injected, "the failure at reservation {at} landed");
        assert_eq!(
            refused,
            Err(CompilerError::AllocationFailed),
            "reservation {at}"
        );
        assert_eq!(
            serde_json::to_value(session.diagnostics().unwrap()).unwrap(),
            diagnostics
        );
        let (again, _) = prefix_under(&session, offset, None);
        assert_eq!(again, Ok(Some(wizc::api::PrefixVerdict::Possible)));
    }
    let (cancelled, trial) =
        prefix_under(&published(), offset, Some((Event::Cancel, plan.seen / 2)));
    assert!(trial.injected);
    assert_eq!(cancelled, Err(CompilerError::Cancelled));
}

#[test]
fn a_clean_check_publishes_and_retains_nothing() {
    let count = reservations();
    let control = check_under(None);
    assert_eq!(control.checked, Ok(false));
    assert_eq!(control.poll, Ok(()));
    assert_eq!(control.publish, Ok(()));
    assert!(!control.plan.injected);
    assert_eq!(
        control.plan.seen, count,
        "the reservation sequence is stable"
    );
    assert_nothing_retained(&control);
}

#[test]
fn an_allocation_failure_ends_at_the_compiler_allocator_boundary_and_stays_stopped() {
    let count = reservations();
    for at in [count / 4, count / 2, count * 3 / 4] {
        let trial = check_under(Some((Event::Fail, at)));
        assert!(
            trial.plan.injected,
            "the failure at reservation {at} landed"
        );
        assert_eq!(
            trial.checked,
            Err(CompilerError::AllocationFailed),
            "reservation {at}"
        );
        assert_eq!(
            CompilerError::AllocationFailed.code(),
            "compiler-allocation-failed"
        );
        assert_eq!(trial.poll, Err(CompilerError::AllocationFailed));
        assert_eq!(trial.publish, Err(CompilerError::AllocationFailed));
        assert_nothing_retained(&trial);
    }
}

#[test]
fn a_cancellation_at_the_same_depth_ends_at_cancelled_with_the_same_cleanup() {
    let count = reservations();
    let trial = check_under(Some((Event::Cancel, count / 2)));
    assert!(trial.plan.injected);
    assert_eq!(trial.checked, Err(CompilerError::Cancelled));
    assert_eq!(trial.poll, Err(CompilerError::Cancelled));
    assert_eq!(trial.publish, Err(CompilerError::Cancelled));
    assert_nothing_retained(&trial);
}

#[test]
fn a_failure_planned_past_the_last_reservation_is_never_injected() {
    let count = reservations();
    let trial = check_under(Some((Event::Fail, count + 1)));
    assert!(!trial.plan.injected);
    assert_eq!(trial.checked, Ok(false));
    assert_eq!(trial.publish, Ok(()));
    assert_nothing_retained(&trial);
}

#[test]
fn a_prefix_query_ends_at_allocation_failure_and_leaves_its_session_published() {
    prefix_ends_at_allocation_failure(TYPED_HOLE_SITE, "else { ");
    prefix_ends_at_allocation_failure(CLEAN_PREFIX_SITE, "else { ");
}

#[test]
fn retained_recovery_operands_retire_after_failure_and_cancellation() {
    let source = include_str!("fixtures/embedded/syntax-errors/faucet/recovery_operands-01.wzi");
    let baseline = check_source_under(source, None);
    assert_eq!(baseline.checked, Ok(true));
    assert_eq!(baseline.poll, Ok(()));
    assert_eq!(baseline.publish, Ok(()));
    assert_nothing_retained(&baseline);
    let count = baseline.plan.seen;
    assert!(count >= 64);
    for at in [count / 4, count / 2, count * 3 / 4] {
        for (event, error) in [
            (Event::Fail, CompilerError::AllocationFailed),
            (Event::Cancel, CompilerError::Cancelled),
        ] {
            let trial = check_source_under(source, Some((event, at)));
            assert!(trial.plan.injected, "{event:?} at {at}");
            assert_eq!(trial.checked, Err(error.clone()));
            assert_eq!(trial.poll, Err(error.clone()));
            assert_eq!(trial.publish, Err(error));
            assert_nothing_retained(&trial);
        }
    }
}
